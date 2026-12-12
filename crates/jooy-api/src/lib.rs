//! Jooy Daemon IPC JSON-RPC server, three-tier credential verification,
//! `major.minor` protocol handshake, and idle lifecycle management (`M0-T04`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use jooy_agent_host::JsonlFrameDecoder;
use jooy_core::WorkspaceStore;
use jooy_runtime::ensure_private_dir;
use jooy_types::{
    AppsListResult, CURRENT_PROTOCOL, ClientRole, DaemonDiscovery, HandshakeParams,
    HandshakeResult, PingParams, PingResult, RpcRequest, RpcResponse, SystemInfoResult,
    VersionCompatibility, command_registry,
};
use rand::Rng;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, watch};

pub const DISCOVERY_FILENAME: &str = "daemon.json";

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub jooy_home: PathBuf,
    pub ipc_endpoint: String,
    pub workspace_root: PathBuf,
    pub idle_timeout: Option<Duration>,
    /// Optional out-of-band privileged GUI token (passed via private env/pipe by Tauri host,
    /// NEVER persisted in `daemon.json`).
    pub privileged_gui_token: Option<String>,
}

struct DaemonShared {
    cfg: DaemonConfig,
    client_token: String,
    store: WorkspaceStore,
    active_connections: AtomicUsize,
    activity_notify: Notify,
    shutdown_tx: watch::Sender<bool>,
}

pub struct RunningDaemon {
    pub discovery: DaemonDiscovery,
    shutdown_tx: watch::Sender<bool>,
    join_handle: tokio::task::JoinHandle<Result<()>>,
}

impl RunningDaemon {
    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub async fn wait(self) -> Result<()> {
        self.join_handle.await.context("daemon task panicked")?
    }
}

fn generate_hex_token() -> String {
    let bytes: [u8; 24] = rand::rng().random();
    let mut out = String::with_capacity(48);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn now_unix_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

fn write_discovery_atomic(jooy_home: &Path, discovery: &DaemonDiscovery) -> Result<PathBuf> {
    ensure_private_dir(jooy_home)?;
    let tmp_path = jooy_home.join(format!(".daemon.json.{}.tmp", std::process::id()));
    let final_path = jooy_home.join(DISCOVERY_FILENAME);
    let payload = serde_json::to_vec_pretty(discovery)?;

    std::fs::write(&tmp_path, payload).with_context(|| format!("write {}", tmp_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp_path, &final_path)
        .with_context(|| format!("rename discovery file to {}", final_path.display()))?;
    Ok(final_path)
}

/// Starts the daemon IPC listener and writes `JOOY_HOME/daemon.json`.
pub async fn start_daemon(cfg: DaemonConfig) -> Result<RunningDaemon> {
    ensure_private_dir(&cfg.jooy_home)?;
    let client_token = generate_hex_token();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let discovery = DaemonDiscovery {
        pid: std::process::id(),
        protocol: CURRENT_PROTOCOL,
        ipc_endpoint: cfg.ipc_endpoint.clone(),
        http_addr: None,
        client_token: client_token.clone(),
        started_at_unix_ms: now_unix_ms(),
    };

    let shared = Arc::new(DaemonShared {
        store: WorkspaceStore::new(cfg.workspace_root.clone()),
        cfg: cfg.clone(),
        client_token,
        active_connections: AtomicUsize::new(0),
        activity_notify: Notify::new(),
        shutdown_tx: shutdown_tx.clone(),
    });

    #[cfg(unix)]
    let listener = bind_unix_socket_safely(&cfg.ipc_endpoint).await?;

    #[cfg(windows)]
    let first_pipe = create_windows_named_pipe(&cfg.ipc_endpoint, true)?;

    let discovery_path = write_discovery_atomic(&cfg.jooy_home, &discovery)?;
    let endpoint_cleanup = cfg.ipc_endpoint.clone();
    let idle_timeout = cfg.idle_timeout;
    let shared_for_loop = Arc::clone(&shared);

    let join_handle = tokio::spawn(async move {
        let res = run_accept_loop(
            shared_for_loop,
            #[cfg(unix)]
            listener,
            #[cfg(windows)]
            first_pipe,
            shutdown_rx,
            idle_timeout,
        )
        .await;

        let _ = std::fs::remove_file(&discovery_path);
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&endpoint_cleanup);
        }
        #[cfg(windows)]
        {
            let _ = endpoint_cleanup;
        }
        res
    });

    Ok(RunningDaemon {
        discovery,
        shutdown_tx,
        join_handle,
    })
}

#[cfg(unix)]
async fn bind_unix_socket_safely(socket_path_str: &str) -> Result<tokio::net::UnixListener> {
    use anyhow::bail;
    use std::os::unix::fs::PermissionsExt;
    let sock_path = Path::new(socket_path_str);
    if let Some(parent) = sock_path.parent() {
        ensure_private_dir(parent)?;
    }

    // Probe stale socket before unlinking (`P1-1`: never unlink a live daemon's socket!).
    if sock_path.exists() {
        match tokio::time::timeout(
            Duration::from_millis(250),
            tokio::net::UnixStream::connect(sock_path),
        )
        .await
        {
            Ok(Ok(_live_stream)) => {
                bail!("another jooy daemon is already listening on {socket_path_str}");
            }
            _ => {
                tracing::info!(socket = socket_path_str, "removing stale Unix socket");
                let _ = std::fs::remove_file(sock_path);
            }
        }
    }

    let listener = tokio::net::UnixListener::bind(sock_path)
        .with_context(|| format!("failed to bind Unix socket {socket_path_str}"))?;
    std::fs::set_permissions(sock_path, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("failed to chmod 0600 {socket_path_str}"))?;
    Ok(listener)
}

#[cfg(windows)]
fn create_windows_named_pipe(
    pipe_name: &str,
    first_instance: bool,
) -> Result<tokio::net::windows::named_pipe::NamedPipeServer> {
    use tokio::net::windows::named_pipe::ServerOptions;
    let mut opts = ServerOptions::new();
    opts.first_pipe_instance(first_instance)
        .reject_remote_clients(true);
    opts.create(pipe_name)
        .with_context(|| format!("failed to create Windows named pipe {pipe_name}"))
}

async fn run_accept_loop(
    shared: Arc<DaemonShared>,
    #[cfg(unix)] listener: tokio::net::UnixListener,
    #[cfg(windows)] mut current_pipe: tokio::net::windows::named_pipe::NamedPipeServer,
    mut shutdown_rx: watch::Receiver<bool>,
    idle_timeout: Option<Duration>,
) -> Result<()> {
    loop {
        let idle_sleep = async {
            match idle_timeout {
                Some(d) => tokio::time::sleep(d).await,
                None => std::future::pending::<()>().await,
            }
        };

        #[cfg(unix)]
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = shared.activity_notify.notified() => {
                continue;
            }
            () = idle_sleep => {
                if shared.active_connections.load(Ordering::SeqCst) == 0 {
                    tracing::info!("daemon idle timeout reached with 0 active connections; exiting");
                    break;
                }
            }
            accept_res = listener.accept() => {
                let (stream, _) = accept_res.context("UnixListener accept failed")?;
                let peer_shared = Arc::clone(&shared);
                peer_shared.active_connections.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    if let Err(err) = serve_connection(peer_shared.clone(), stream).await {
                        tracing::debug!(error = %err, "IPC connection closed with error");
                    }
                    peer_shared.active_connections.fetch_sub(1, Ordering::SeqCst);
                    peer_shared.activity_notify.notify_one();
                });
            }
        }

        #[cfg(windows)]
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            _ = shared.activity_notify.notified() => {
                continue;
            }
            () = idle_sleep => {
                if shared.active_connections.load(Ordering::SeqCst) == 0 {
                    tracing::info!("daemon idle timeout reached with 0 active connections; exiting");
                    break;
                }
            }
            connect_res = current_pipe.connect() => {
                connect_res.context("NamedPipeServer connect failed")?;
                let connected_stream = current_pipe;
                current_pipe = create_windows_named_pipe(&shared.cfg.ipc_endpoint, false)?;
                let peer_shared = Arc::clone(&shared);
                peer_shared.active_connections.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    if let Err(err) = serve_connection(peer_shared.clone(), connected_stream).await {
                        tracing::debug!(error = %err, "Named pipe connection closed with error");
                    }
                    peer_shared.active_connections.fetch_sub(1, Ordering::SeqCst);
                    peer_shared.activity_notify.notify_one();
                });
            }
        }
    }
    Ok(())
}

async fn serve_connection<S>(shared: Arc<DaemonShared>, mut stream: S) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut decoder = JsonlFrameDecoder::new();
    let mut buf = [0u8; 8192];
    let mut authenticated_role: Option<ClientRole> = None;

    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        shared.activity_notify.notify_one();
        let requests: Vec<RpcRequest> = match decoder.push_bytes(&buf[..n]) {
            Ok(reqs) => reqs,
            Err(err) => {
                let resp = RpcResponse::err(
                    "",
                    -32700,
                    "PARSE_ERROR",
                    format!("Malformed JSON-RPC frame: {err}"),
                    None,
                );
                let encoded = JsonlFrameDecoder::encode_record(&resp)?;
                stream.write_all(&encoded).await?;
                continue;
            }
        };

        for req in requests {
            let (resp, should_close) =
                dispatch_request(&shared, &mut authenticated_role, req).await;
            let encoded = JsonlFrameDecoder::encode_record(&resp)?;
            stream.write_all(&encoded).await?;
            stream.flush().await?;
            if should_close {
                return Ok(());
            }
        }
    }
    Ok(())
}

async fn dispatch_request(
    shared: &DaemonShared,
    authenticated_role: &mut Option<ClientRole>,
    req: RpcRequest,
) -> (RpcResponse, bool) {
    if req.method == "session.handshake" {
        let params: HandshakeParams = match serde_json::from_value(req.params) {
            Ok(p) => p,
            Err(err) => {
                return (
                    RpcResponse::err(
                        req.id,
                        -32602,
                        "INVALID_PARAMS",
                        format!("invalid handshake params: {err}"),
                        None,
                    ),
                    true,
                );
            }
        };

        // Three-tier credential enforcement (`P0-3` / `TS-INT-01`):
        // Ordinary clients reading `daemon.json` MUST NEVER self-declare `ClientRole::Gui`!
        let granted_role = match params.requested_role {
            ClientRole::Gui => {
                let Some(expected_gui) = shared.cfg.privileged_gui_token.as_deref() else {
                    return (
                        RpcResponse::err(
                            req.id,
                            -32001,
                            "ROLE_ESCALATION_DENIED",
                            "GUI role cannot be claimed without an out-of-band privileged GUI token.",
                            Some("Connect with ClientRole::Cli or ClientRole::Mcp when authenticating via daemon.json.".to_owned()),
                        ),
                        true,
                    );
                };
                if params.token != expected_gui {
                    return (
                        RpcResponse::err(
                            req.id,
                            -32001,
                            "ROLE_ESCALATION_DENIED",
                            "Invalid privileged GUI token; daemon.json token cannot escalate to GUI role.",
                            None,
                        ),
                        true,
                    );
                }
                ClientRole::Gui
            }
            ClientRole::Cli | ClientRole::Mcp => {
                let valid_client = params.token == shared.client_token;
                let valid_gui = shared
                    .cfg
                    .privileged_gui_token
                    .as_deref()
                    .is_some_and(|gt| gt == params.token);
                if !valid_client && !valid_gui {
                    return (
                        RpcResponse::err(
                            req.id,
                            -32001,
                            "UNAUTHORIZED",
                            "Invalid daemon authentication token.",
                            None,
                        ),
                        true,
                    );
                }
                params.requested_role
            }
            other => {
                return (
                    RpcResponse::err(
                        req.id,
                        -32001,
                        "UNSUPPORTED_HANDSHAKE_ROLE",
                        format!("Role {other:?} is not supported on this transport."),
                        None,
                    ),
                    true,
                );
            }
        };

        let compatibility = CURRENT_PROTOCOL.check_client(params.client_protocol);
        if compatibility == VersionCompatibility::IncompatibleMajor {
            return (
                RpcResponse::err(
                    req.id,
                    -32002,
                    "PROTOCOL_INCOMPATIBLE",
                    format!(
                        "Daemon protocol {}.{} is incompatible with client {}.{}",
                        CURRENT_PROTOCOL.major,
                        CURRENT_PROTOCOL.minor,
                        params.client_protocol.major,
                        params.client_protocol.minor
                    ),
                    Some("Restart the daemon with `jooy daemon stop` so the matching major version launches.".to_owned()),
                ),
                true,
            );
        }

        *authenticated_role = Some(granted_role);
        let result = HandshakeResult {
            daemon_pid: std::process::id(),
            daemon_protocol: CURRENT_PROTOCOL,
            compatibility,
            granted_role,
        };
        return (
            RpcResponse::ok(req.id, serde_json::to_value(result).unwrap()),
            false,
        );
    }

    if authenticated_role.is_none() {
        return (
            RpcResponse::err(
                req.id,
                -32001,
                "HANDSHAKE_REQUIRED",
                "Client must complete `session.handshake` before invoking RPC commands.",
                None,
            ),
            true,
        );
    }

    match req.method.as_str() {
        "system.ping" => {
            let params: PingParams = serde_json::from_value(req.params).unwrap_or_default();
            let res = PingResult {
                pong: true,
                echo: params.echo,
                daemon_pid: std::process::id(),
                protocol: CURRENT_PROTOCOL,
            };
            (
                RpcResponse::ok(req.id, serde_json::to_value(res).unwrap()),
                false,
            )
        }
        "system.info" => {
            let res = SystemInfoResult {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                protocol: CURRENT_PROTOCOL,
                os: std::env::consts::OS.to_owned(),
                arch: std::env::consts::ARCH.to_owned(),
                jooy_home: shared.cfg.jooy_home.to_string_lossy().into_owned(),
                ipc_endpoint: shared.cfg.ipc_endpoint.clone(),
                registered_commands: command_registry().len() as u32,
            };
            (
                RpcResponse::ok(req.id, serde_json::to_value(res).unwrap()),
                false,
            )
        }
        "api.schema" => {
            let specs = command_registry();
            (
                RpcResponse::ok(req.id, serde_json::to_value(specs).unwrap()),
                false,
            )
        }
        "apps.list" => match shared.store.list_apps() {
            Ok(apps) => (
                RpcResponse::ok(
                    req.id,
                    serde_json::to_value(AppsListResult { apps }).unwrap(),
                ),
                false,
            ),
            Err(err) => (
                RpcResponse::err(req.id, -32010, "INTERNAL_ERROR", err.to_string(), None),
                false,
            ),
        },
        "system.shutdown" => {
            let _ = shared.shutdown_tx.send(true);
            (
                RpcResponse::ok(req.id, serde_json::json!({ "stopping": true })),
                true,
            )
        }
        unknown => (
            RpcResponse::err(
                req.id,
                -32601,
                "METHOD_NOT_FOUND",
                format!("Unknown RPC method: {unknown}"),
                Some("Run `jooy api schema` to inspect available commands.".to_owned()),
            ),
            false,
        ),
    }
}
