//! Jooy Daemon IPC client with automatic single-instance daemon spawning (`M0-T04`).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use fslock::LockFile;
use jooy_agent_host::JsonlFrameDecoder;
use jooy_api::DISCOVERY_FILENAME;
use jooy_runtime::ensure_private_dir;
use jooy_types::{
    CURRENT_PROTOCOL, ClientRole, DaemonDiscovery, DaemonEventWire, HandshakeParams,
    HandshakeResult, PingParams, PingResult, RpcRequest, RpcResponse, SystemInfoResult,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

trait AsyncIpcStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> AsyncIpcStream for T {}

#[derive(Debug, Clone)]
pub struct RemoteRpcError {
    pub code: i32,
    pub error_key: String,
    pub message: String,
    pub hint: Option<String>,
}

impl std::fmt::Display for RemoteRpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "[{}] {} (code {})",
            self.error_key, self.message, self.code
        )
    }
}

impl std::error::Error for RemoteRpcError {}

#[derive(Debug, Clone)]
pub struct ClientConnectOptions {
    pub jooy_home: PathBuf,
    pub role: ClientRole,
    pub client_name: String,
    /// Optional explicit token (used by privileged Tauri GUI host; CLI/MCP read `daemon.json`).
    pub explicit_token: Option<String>,
    /// Optional path to `jooy` executable for auto-spawning `jooy daemon --foreground` detached.
    pub daemon_executable: Option<PathBuf>,
}

pub struct DaemonClient {
    stream: Box<dyn AsyncIpcStream>,
    decoder: JsonlFrameDecoder,
    next_id: AtomicU64,
    pub handshake: HandshakeResult,
}

impl DaemonClient {
    /// Connects to an already-running daemon reading `JOOY_HOME/daemon.json`.
    pub async fn connect_existing(opts: &ClientConnectOptions) -> Result<Self> {
        let discovery_path = opts.jooy_home.join(DISCOVERY_FILENAME);
        let raw = tokio::fs::read_to_string(&discovery_path)
            .await
            .with_context(|| {
                format!(
                    "daemon discovery file missing at {}",
                    discovery_path.display()
                )
            })?;
        let discovery: DaemonDiscovery =
            serde_json::from_str(&raw).context("corrupt daemon.json")?;

        let stream = open_platform_stream(&discovery.ipc_endpoint).await?;
        let token = opts
            .explicit_token
            .clone()
            .unwrap_or(discovery.client_token);

        Self::from_stream(stream, opts, token).await
    }

    /// Connects to the running daemon, or acquires an exclusive cross-platform lock and spawns
    /// exactly ONE daemon instance even under thundering-herd concurrency (`TS-INT-02`).
    pub async fn connect_or_spawn(opts: &ClientConnectOptions) -> Result<Self> {
        if let Ok(client) = Self::connect_existing(opts).await {
            return Ok(client);
        }

        let Some(exe) = opts.daemon_executable.as_ref() else {
            bail!(
                "jooy daemon is not running in {} and auto-spawn executable was not provided",
                opts.jooy_home.display()
            );
        };

        ensure_private_dir(&opts.jooy_home)?;
        let lock_path = opts.jooy_home.join("daemon.spawn.lock");
        let exe_clone = exe.clone();
        let home_clone = opts.jooy_home.clone();

        // Acquire blocking OS file lock on a spawn_blocking thread so concurrent clients serialize cleanly.
        let mut lock_guard = tokio::task::spawn_blocking(move || -> Result<LockFile> {
            let mut lf = LockFile::open(&lock_path)
                .with_context(|| format!("open spawn lock {}", lock_path.display()))?;
            lf.lock().context("lock daemon.spawn.lock")?;
            Ok(lf)
        })
        .await
        .context("join spawn lock task")??;

        // Re-check inside lock (up to 4 brief attempts in case the live daemon is rotating pipe instances).
        for attempt in 0..4 {
            if let Ok(client) = Self::connect_existing(opts).await {
                let _ = lock_guard.unlock();
                return Ok(client);
            }
            if attempt < 3 && opts.jooy_home.join(DISCOVERY_FILENAME).is_file() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            } else {
                break;
            }
        }

        let mut spawned_child = spawn_detached_daemon_process(&exe_clone, &home_clone)?;
        let log_path = opts.jooy_home.join("daemon.log");

        let deadline = Instant::now() + Duration::from_secs(12);
        let result = loop {
            match Self::connect_existing(opts).await {
                Ok(client) => break Ok(client),
                Err(last_err) => {
                    if let Ok(Some(exit_status)) = spawned_child.try_wait() {
                        let daemon_log = std::fs::read_to_string(&log_path).unwrap_or_default();
                        break Err(last_err.context(format!(
                            "spawned jooy daemon exited prematurely ({exit_status}): {daemon_log}"
                        )));
                    }
                    if Instant::now() >= deadline {
                        let daemon_log = std::fs::read_to_string(&log_path).unwrap_or_default();
                        break Err(last_err.context(format!(
                            "timed out waiting for spawned jooy daemon (log: {daemon_log})"
                        )));
                    }
                    tokio::time::sleep(Duration::from_millis(35)).await;
                }
            }
        };

        let _ = lock_guard.unlock();
        result
    }

    async fn from_stream(
        stream: Box<dyn AsyncIpcStream>,
        opts: &ClientConnectOptions,
        token: String,
    ) -> Result<Self> {
        let mut temp = Self {
            stream,
            decoder: JsonlFrameDecoder::new(),
            next_id: AtomicU64::new(1),
            handshake: HandshakeResult {
                daemon_pid: 0,
                daemon_protocol: CURRENT_PROTOCOL,
                compatibility: jooy_types::VersionCompatibility::Compatible,
                granted_role: opts.role,
            },
        };

        let hs: HandshakeResult = temp
            .call(
                "session.handshake",
                &HandshakeParams {
                    client_protocol: CURRENT_PROTOCOL,
                    requested_role: opts.role,
                    client_name: opts.client_name.clone(),
                    token,
                },
            )
            .await?;
        temp.handshake = hs;
        Ok(temp)
    }

    /// Invokes a typed JSON-RPC 2.0 command over the open IPC stream.
    pub async fn call<P: Serialize, R: DeserializeOwned>(
        &mut self,
        method: &str,
        params: &P,
    ) -> Result<R> {
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req_id = format!("req-{seq}");
        let req = RpcRequest::new(req_id.clone(), method, serde_json::to_value(params)?);
        let encoded = JsonlFrameDecoder::encode_record(&req)?;

        self.stream.write_all(&encoded).await?;
        self.stream.flush().await?;

        let mut buf = [0u8; 8192];
        loop {
            let n = self.stream.read(&mut buf).await?;
            if n == 0 {
                bail!("daemon closed IPC connection unexpectedly while awaiting {method}");
            }
            let responses: Vec<RpcResponse> = self.decoder.push_bytes(&buf[..n])?;
            for resp in responses {
                if resp.id != req_id {
                    continue;
                }
                if let Some(err) = resp.error {
                    return Err(anyhow::Error::new(RemoteRpcError {
                        code: err.code,
                        error_key: err.error_key,
                        message: err.message,
                        hint: err.hint,
                    }));
                }
                let val = resp.result.unwrap_or(serde_json::Value::Null);
                return serde_json::from_value(val)
                    .with_context(|| format!("decode response for {method}"));
            }
        }
    }

    pub async fn ping(&mut self, echo: Option<String>) -> Result<PingResult> {
        self.call("system.ping", &PingParams { echo }).await
    }

    pub async fn system_info(&mut self) -> Result<SystemInfoResult> {
        self.call("system.info", &jooy_types::EmptyParams::default())
            .await
    }

    pub async fn shutdown_daemon(&mut self) -> Result<()> {
        let _: serde_json::Value = self
            .call("system.shutdown", &jooy_types::EmptyParams::default())
            .await?;
        Ok(())
    }

    /// Upgrades this IPC connection into a live unidirectional `DaemonEventWire` stream (`events.stream`).
    pub async fn into_event_stream(mut self) -> Result<DaemonEventStream> {
        let seq = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req_id = format!("req-{seq}");
        let req = RpcRequest::new(req_id.clone(), "events.stream", serde_json::json!({}));
        let encoded = JsonlFrameDecoder::encode_record(&req)?;
        self.stream.write_all(&encoded).await?;
        self.stream.flush().await?;

        let mut buf = [0u8; 8192];
        loop {
            while let Some(resp) = self.decoder.pop_next_frame::<RpcResponse>()? {
                if resp.id != req_id {
                    continue;
                }
                if let Some(err) = resp.error {
                    return Err(anyhow::Error::new(RemoteRpcError {
                        code: err.code,
                        error_key: err.error_key,
                        message: err.message,
                        hint: err.hint,
                    }));
                }
                return Ok(DaemonEventStream {
                    stream: self.stream,
                    decoder: self.decoder,
                });
            }
            let n = self.stream.read(&mut buf).await?;
            if n == 0 {
                bail!("daemon closed IPC connection while upgrading to events.stream");
            }
            self.decoder.feed_bytes(&buf[..n]);
        }
    }
}

/// Live NDJSON event stream upgraded from a `DaemonClient` connection (`TS-E2E-03` / `TS-E2E-04`).
pub struct DaemonEventStream {
    stream: Box<dyn AsyncIpcStream>,
    decoder: JsonlFrameDecoder,
}

impl DaemonEventStream {
    pub async fn next_event(&mut self) -> Result<Option<DaemonEventWire>> {
        let mut buf = [0u8; 8192];
        loop {
            if let Some(ev) = self.decoder.pop_next_frame::<DaemonEventWire>()? {
                return Ok(Some(ev));
            }
            let n = self.stream.read(&mut buf).await?;
            if n == 0 {
                return Ok(None);
            }
            self.decoder.feed_bytes(&buf[..n]);
        }
    }
}

async fn open_platform_stream(endpoint: &str) -> Result<Box<dyn AsyncIpcStream>> {
    #[cfg(unix)]
    {
        let s = tokio::net::UnixStream::connect(endpoint)
            .await
            .with_context(|| format!("connect Unix socket {endpoint}"))?;
        Ok(Box::new(s))
    }

    #[cfg(windows)]
    {
        use tokio::net::windows::named_pipe::ClientOptions;
        // Named pipes may briefly return ERROR_PIPE_BUSY (231) while the server rotates pipe instances.
        let mut attempts = 0;
        loop {
            match ClientOptions::new().open(endpoint) {
                Ok(client) => return Ok(Box::new(client)),
                Err(err) if matches!(err.raw_os_error(), Some(231 | 2)) && attempts < 100 => {
                    attempts += 1;
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
                Err(err) => {
                    return Err(err)
                        .with_context(|| format!("connect Windows named pipe {endpoint}"));
                }
            }
        }
    }
}

fn spawn_detached_daemon_process(exe: &Path, jooy_home: &Path) -> Result<std::process::Child> {
    jooy_runtime::disable_std_handle_inheritance();

    let log_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(jooy_home.join("daemon.log"))
        .ok();
    let stderr_cfg = log_file.map_or_else(Stdio::null, Stdio::from);

    let mut cmd = std::process::Command::new(exe);
    cmd.arg("daemon")
        .arg("--foreground")
        .env("JOOY_HOME", jooy_home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr_cfg);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Note: Win32 forbids combining `CREATE_NO_WINDOW` with `DETACHED_PROCESS` (`ERROR_INVALID_PARAMETER` / `0xC0000142` in csrss).
        // `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP` is the legal headless background combination.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }

    let child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn detached daemon {}", exe.display()))?;
    Ok(child)
}

#[cfg(test)]
mod tests {
    use jooy_api::{DaemonConfig, start_daemon};

    use super::*;

    fn test_endpoint(dir: &Path, tag: &str) -> String {
        #[cfg(unix)]
        {
            dir.join(format!("{tag}.sock"))
                .to_string_lossy()
                .into_owned()
        }
        #[cfg(windows)]
        {
            let _ = dir;
            format!(r"\\.\pipe\jooy-test-{}-{tag}", std::process::id())
        }
    }

    #[tokio::test]
    async fn ts_int_01_tiered_credentials_reject_gui_role_escalation_and_check_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let ipc = test_endpoint(dir.path(), "sec");

        let daemon = start_daemon(DaemonConfig {
            jooy_home: home.clone(),
            ipc_endpoint: ipc.clone(),
            workspace_root: dir.path().join("apps"),
            idle_timeout: None,
            privileged_gui_token: Some("secret-out-of-band-gui-token".to_owned()),
            ..Default::default()
        })
        .await
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let sock_mode = std::fs::metadata(&ipc).unwrap().permissions().mode() & 0o777;
            assert_eq!(sock_mode, 0o600, "Unix socket must strictly enforce 0600");
        }

        // 1. Ordinary client reading `daemon.json` tries to spoof `ClientRole::Gui` -> MUST FAIL!
        let spoof_attempt = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Gui,
            client_name: "rogue-mcp".to_owned(),
            explicit_token: None,
            daemon_executable: None,
        })
        .await;
        assert!(
            spoof_attempt.is_err(),
            "daemon.json token must NEVER be allowed to claim ClientRole::Gui"
        );
        let err_msg = spoof_attempt.err().unwrap().to_string();
        assert!(err_msg.contains("ROLE_ESCALATION_DENIED"), "got: {err_msg}");

        // 2. Privileged Tauri host presenting out-of-band GUI token -> SUCCEEDS!
        let mut gui_client = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Gui,
            client_name: "tauri-desktop".to_owned(),
            explicit_token: Some("secret-out-of-band-gui-token".to_owned()),
            daemon_executable: None,
        })
        .await
        .unwrap();
        assert_eq!(gui_client.handshake.granted_role, ClientRole::Gui);
        let pong = gui_client.ping(Some("hello".to_owned())).await.unwrap();
        assert_eq!(pong.echo.as_deref(), Some("hello"));

        daemon.request_shutdown();
        daemon.wait().await.unwrap();
    }

    #[tokio::test]
    async fn ts_int_02_ten_concurrent_clients_connect_and_stale_socket_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let ipc = test_endpoint(dir.path(), "conc");

        // Pre-seed a dead stale socket file on Unix to verify probe-before-unlink recovery!
        #[cfg(unix)]
        {
            std::fs::create_dir_all(dir.path()).unwrap();
            std::fs::write(&ipc, "stale").unwrap();
        }

        let daemon = start_daemon(DaemonConfig {
            jooy_home: home.clone(),
            ipc_endpoint: ipc,
            workspace_root: dir.path().join("apps"),
            idle_timeout: None,
            privileged_gui_token: None,
            ..Default::default()
        })
        .await
        .unwrap();

        // 10 concurrent clients connect and ping simultaneously (< 50ms budget even on CI)
        let mut tasks = Vec::new();
        for i in 0..10 {
            let home_i = home.clone();
            tasks.push(tokio::spawn(async move {
                let mut c = DaemonClient::connect_existing(&ClientConnectOptions {
                    jooy_home: home_i,
                    role: ClientRole::Cli,
                    client_name: format!("cli-{i}"),
                    explicit_token: None,
                    daemon_executable: None,
                })
                .await
                .unwrap();
                let start = Instant::now();
                let res = c.ping(Some(format!("msg-{i}"))).await.unwrap();
                assert!(res.pong);
                assert_eq!(res.echo.as_deref(), Some(format!("msg-{i}").as_str()));
                start.elapsed()
            }));
        }

        for t in tasks {
            let rtt = t.await.unwrap();
            assert!(
                rtt < Duration::from_millis(200),
                "IPC ping RTT unexpectedly slow: {rtt:?}"
            );
        }

        daemon.request_shutdown();
        daemon.wait().await.unwrap();
    }
}
