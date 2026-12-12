//! Jooy Daemon IPC JSON-RPC server, three-tier credential verification,
//! `major.minor` protocol handshake, M1 command dispatcher, and idle lifecycle (`M0-T04` / `M1-T13`).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use jooy_agent_host::JsonlFrameDecoder;
use jooy_core::CoreEngine;
use jooy_core::runner::{AppRuntimeStatus, LogFilter};
use jooy_core::templates::builtin_templates;
use jooy_runtime::ensure_private_dir;
use jooy_types::{
    AppCreateParams, AppDeleteParams, AppDeleteResult, AppDetailResult, AppIdParams,
    AppImportParams, AppRunParams, AppStatusResult, AppStopResult, AppsListResult,
    CURRENT_PROTOCOL, ClientRole, CommitInfoWire, DaemonDiscovery, DiagnosticProblemWire,
    DoctorCheckWire, DoctorParams, DoctorResult, DomNodeWire, EnvSchemaParams, EnvSchemaResult,
    EnvSetSecretParams, EnvSetSecretResult, HandshakeParams, HandshakeResult, LogEntryWire,
    LogsReadParams, LogsReadResult, PingParams, PingResult, PreviewScreenshotParams,
    PreviewScreenshotResult, PreviewSnapshotParams, PreviewSnapshotResult, ProblemsCheckResult,
    RpcRequest, RpcResponse, ServiceRuntimeWire, ShutdownResult, SystemInfoResult, TemplateSummary,
    TemplatesListResult, VaultUnlockParams, VaultUnlockResult, VersionCheckpointParams,
    VersionCheckpointResult, VersionCompatibility, VersionDiffParams, VersionDiffResult,
    VersionRevertParams, VersionRevertResult, VersionsListParams, VersionsListResult,
    command_registry,
};
use rand::Rng;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::watch;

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
    engine: CoreEngine,
    active_connections: AtomicUsize,
    last_activity_ms: AtomicU64,
    shutdown_tx: watch::Sender<bool>,
}

impl DaemonShared {
    fn touch_activity(&self) {
        self.last_activity_ms
            .store(now_unix_ms() as u64, Ordering::Relaxed);
    }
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
    let engine = CoreEngine::open(cfg.jooy_home.clone(), cfg.workspace_root.clone())?;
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
        engine,
        cfg: cfg.clone(),
        client_token,
        active_connections: AtomicUsize::new(0),
        last_activity_ms: AtomicU64::new(now_unix_ms() as u64),
        shutdown_tx: shutdown_tx.clone(),
    });

    #[cfg(unix)]
    let listener = bind_unix_socket_safely(&cfg.ipc_endpoint).await?;

    #[cfg(windows)]
    let first_pipe = create_windows_named_pipe(&cfg.ipc_endpoint, true)?;
    #[cfg(windows)]
    let standby_pipe = create_windows_named_pipe(&cfg.ipc_endpoint, false)?;

    let discovery_path = write_discovery_atomic(&cfg.jooy_home, &discovery)?;
    let endpoint_cleanup = cfg.ipc_endpoint.clone();
    let idle_timeout = cfg.idle_timeout;
    let shared_for_loop = Arc::clone(&shared);

    let join_handle = tokio::spawn(async move {
        let idle_watchdog = idle_timeout.map(|timeout_dur| {
            let wd_shared = Arc::clone(&shared_for_loop);
            let tick = (timeout_dur / 2).clamp(Duration::from_millis(100), Duration::from_secs(5));
            let timeout_ms = timeout_dur.as_millis() as u64;
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(tick).await;
                    if wd_shared.active_connections.load(Ordering::SeqCst) == 0 {
                        let last = wd_shared.last_activity_ms.load(Ordering::Relaxed);
                        let now = now_unix_ms() as u64;
                        if now.saturating_sub(last) >= timeout_ms {
                            tracing::info!(
                                "daemon idle timeout reached with 0 active connections; exiting"
                            );
                            let _ = wd_shared.shutdown_tx.send(true);
                            break;
                        }
                    }
                }
            })
        });

        let res = run_accept_loop(
            Arc::clone(&shared_for_loop),
            #[cfg(unix)]
            listener,
            #[cfg(windows)]
            first_pipe,
            #[cfg(windows)]
            standby_pipe,
            shutdown_rx,
        )
        .await;

        if let Some(wd) = idle_watchdog {
            wd.abort();
        }
        shared_for_loop.engine.runner().stop_all().await;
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
    #[cfg(windows)] mut standby_pipe: tokio::net::windows::named_pipe::NamedPipeServer,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<()> {
    loop {
        #[cfg(unix)]
        tokio::select! {
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
            }
            accept_res = listener.accept() => {
                let (stream, _) = accept_res.context("UnixListener accept failed")?;
                let peer_shared = Arc::clone(&shared);
                peer_shared.active_connections.fetch_add(1, Ordering::SeqCst);
                peer_shared.touch_activity();
                tokio::spawn(async move {
                    if let Err(err) = serve_connection(peer_shared.clone(), stream).await {
                        tracing::debug!(error = %err, "IPC connection closed with error");
                    }
                    peer_shared.touch_activity();
                    peer_shared.active_connections.fetch_sub(1, Ordering::SeqCst);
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
            connect_res = current_pipe.connect() => {
                let next_standby = create_windows_named_pipe(&shared.cfg.ipc_endpoint, false)?;
                let connected_stream = std::mem::replace(&mut current_pipe, standby_pipe);
                standby_pipe = next_standby;

                if let Err(err) = connect_res {
                    tracing::debug!(error = %err, "transient NamedPipeServer connect error; rotated instance");
                    continue;
                }

                let peer_shared = Arc::clone(&shared);
                peer_shared.active_connections.fetch_add(1, Ordering::SeqCst);
                peer_shared.touch_activity();
                tokio::spawn(async move {
                    if let Err(err) = serve_connection(peer_shared.clone(), connected_stream).await {
                        tracing::debug!(error = %err, "Named pipe connection closed with error");
                    }
                    peer_shared.touch_activity();
                    peer_shared.active_connections.fetch_sub(1, Ordering::SeqCst);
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
        shared.touch_activity();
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
                // Allow Windows Named Pipe peers to read the rejection JSON frame before `CloseHandle`.
                #[cfg(windows)]
                tokio::time::sleep(Duration::from_millis(30)).await;
                return Ok(());
            }
        }
    }
    Ok(())
}

#[allow(clippy::result_large_err)]
fn parse_params<T: DeserializeOwned>(
    req_id: &str,
    raw: serde_json::Value,
) -> std::result::Result<T, RpcResponse> {
    serde_json::from_value(raw).map_err(|err| {
        RpcResponse::err(
            req_id.to_owned(),
            -32602,
            "INVALID_PARAMS",
            format!("invalid parameters: {err}"),
            None,
        )
    })
}

fn map_domain_error(req_id: String, err: anyhow::Error) -> RpcResponse {
    let msg = format!("{err:#}");
    let (code, key) = if let Some(prefix) = msg
        .split(':')
        .next()
        .filter(|p| p.chars().all(|c| c.is_ascii_uppercase() || c == '_') && p.len() >= 4)
    {
        let c = match prefix {
            "APP_NOT_FOUND"
            | "APP_DIR_NOT_FOUND"
            | "APP_NOT_RUNNING"
            | "APP_ALREADY_EXISTS"
            | "TARGET_DIR_NOT_EMPTY" => -32004,
            "ENV_PREFIX_VIOLATION"
            | "INVALID_APP_NAME"
            | "INVALID_ENV_KEY"
            | "UNKNOWN_TEMPLATE" => -32602,
            "VAULT_LOCKED" | "VAULT_DECRYPT_FAILED" => -32005,
            "SERVICE_READY_TIMEOUT" => -32024,
            _ => -32010,
        };
        (c, prefix.to_owned())
    } else {
        (-32010, "INTERNAL_ERROR".to_owned())
    };
    RpcResponse::err(req_id, code, key, msg, None)
}

fn map_runtime_status(rt: AppRuntimeStatus) -> AppStatusResult {
    AppStatusResult {
        app_id: rt.app_id,
        running: rt.running,
        profile: rt.profile,
        primary_preview_url: rt.primary_preview_url,
        services: rt
            .services
            .into_iter()
            .map(|s| ServiceRuntimeWire {
                name: s.name,
                kind: s.kind,
                pid: s.pid,
                upstream_port: s.upstream_port,
                preview_url: s.preview_url,
                preview_role: s.preview_role,
            })
            .collect(),
    }
}

fn role_actor(role: Option<ClientRole>) -> &'static str {
    match role {
        Some(ClientRole::Gui) => "gui",
        Some(ClientRole::Mcp) => "mcp",
        Some(ClientRole::PiSession) => "pi",
        _ => "cli",
    }
}

async fn dispatch_request(
    shared: &DaemonShared,
    authenticated_role: &mut Option<ClientRole>,
    req: RpcRequest,
) -> (RpcResponse, bool) {
    if req.method == "session.handshake" {
        let params: HandshakeParams = match parse_params(&req.id, req.params) {
            Ok(p) => p,
            Err(resp) => return (resp, true),
        };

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

    let actor = role_actor(*authenticated_role);
    let resp = Box::pin(handle_authenticated_command(shared, actor, req)).await;
    let should_close = resp
        .result
        .as_ref()
        .and_then(|v| v.get("stopping"))
        .and_then(|v| v.as_bool())
        == Some(true);
    (resp, should_close)
}

async fn handle_authenticated_command(
    shared: &DaemonShared,
    actor: &str,
    req: RpcRequest,
) -> RpcResponse {
    match req.method.as_str() {
        "system.ping" => {
            let params: PingParams = serde_json::from_value(req.params).unwrap_or_default();
            let res = PingResult {
                pong: true,
                echo: params.echo,
                daemon_pid: std::process::id(),
                protocol: CURRENT_PROTOCOL,
            };
            RpcResponse::ok(req.id, serde_json::to_value(res).unwrap())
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
            RpcResponse::ok(req.id, serde_json::to_value(res).unwrap())
        }
        "system.doctor" => {
            let _params: DoctorParams = serde_json::from_value(req.params).unwrap_or_default();
            let rep = shared.engine.doctor().await;
            let wire = DoctorResult {
                healthy: rep.healthy,
                checks: rep
                    .checks
                    .into_iter()
                    .map(|c| DoctorCheckWire {
                        name: c.name,
                        status: c.status,
                        detail: c.detail,
                    })
                    .collect(),
                warnings: rep.warnings,
            };
            RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
        }
        "system.shutdown" => {
            let _ = shared.shutdown_tx.send(true);
            RpcResponse::ok(
                req.id,
                serde_json::to_value(ShutdownResult { stopping: true }).unwrap(),
            )
        }
        "api.schema" => RpcResponse::ok(req.id, serde_json::to_value(command_registry()).unwrap()),
        "templates.list" => {
            let templates = builtin_templates()
                .into_iter()
                .map(|t| TemplateSummary {
                    id: t.id,
                    name: t.name,
                    domain: t.domain,
                    description: t.description,
                })
                .collect();
            RpcResponse::ok(
                req.id,
                serde_json::to_value(TemplatesListResult { templates }).unwrap(),
            )
        }
        "apps.list" => match shared.engine.list_app_summaries().await {
            Ok(apps) => RpcResponse::ok(
                req.id,
                serde_json::to_value(AppsListResult { apps }).unwrap(),
            ),
            Err(err) => map_domain_error(req.id, err),
        },
        "app.create" => {
            let params: AppCreateParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let tpl = params.template.as_deref().unwrap_or("minimal-node");
            match shared
                .engine
                .apps()
                .create_app(&params.name, params.slug.as_deref(), tpl, actor)
            {
                Ok((rec, _manifest, sha)) => {
                    let res = AppDetailResult {
                        id: rec.id,
                        slug: rec.slug,
                        name: rec.name,
                        path: rec.path,
                        template: rec.template,
                        pack: rec.pack,
                        status: "stopped".to_owned(),
                        primary_preview_url: None,
                        head_commit: Some(sha),
                    };
                    RpcResponse::ok(req.id, serde_json::to_value(res).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "app.get" => {
            let params: AppIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.engine.resolve_app(&params.app_id).await {
                Ok((rec, _)) => {
                    let rt = shared.engine.runner().status(&rec.id).await;
                    let head = shared
                        .engine
                        .list_commits(&rec.id, 1)
                        .ok()
                        .and_then(|mut c| c.pop().map(|x| x.sha));
                    let res = AppDetailResult {
                        id: rec.id,
                        slug: rec.slug,
                        name: rec.name,
                        path: rec.path,
                        template: rec.template,
                        pack: rec.pack,
                        status: if rt.running {
                            "running".to_owned()
                        } else {
                            "stopped".to_owned()
                        },
                        primary_preview_url: rt.primary_preview_url,
                        head_commit: head,
                    };
                    RpcResponse::ok(req.id, serde_json::to_value(res).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "app.import" => {
            let params: AppImportParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.engine.apps().import_app(
                Path::new(&params.path),
                params.name.as_deref(),
                actor,
            ) {
                Ok((rec, _, sha)) => {
                    let res = AppDetailResult {
                        id: rec.id,
                        slug: rec.slug,
                        name: rec.name,
                        path: rec.path,
                        template: rec.template,
                        pack: rec.pack,
                        status: "stopped".to_owned(),
                        primary_preview_url: None,
                        head_commit: Some(sha),
                    };
                    RpcResponse::ok(req.id, serde_json::to_value(res).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "app.delete" => {
            let params: AppDeleteParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared
                .engine
                .delete_app_safely(&params.app_id, params.purge)
                .await
            {
                Ok(rec) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(AppDeleteResult {
                        id: rec.id,
                        slug: rec.slug,
                        purged: params.purge,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "app.run" => {
            let params: AppRunParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, manifest) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let timeout = Duration::from_secs(u64::from(params.timeout_secs.unwrap_or(25)));
            match shared
                .engine
                .runner()
                .start_app(
                    &rec,
                    &manifest,
                    params.profile,
                    shared.engine.secrets(),
                    params.wait_ready,
                    timeout,
                )
                .await
            {
                Ok(rt) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(map_runtime_status(rt)).unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "app.stop" => {
            let params: AppIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match shared.engine.runner().stop_app(&rec.id).await {
                Ok(stopped) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(AppStopResult {
                        app_id: rec.id,
                        stopped,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "app.restart" => {
            let params: AppRunParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, manifest) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let _ = shared.engine.runner().stop_app(&rec.id).await;
            let timeout = Duration::from_secs(u64::from(params.timeout_secs.unwrap_or(25)));
            match shared
                .engine
                .runner()
                .start_app(
                    &rec,
                    &manifest,
                    params.profile,
                    shared.engine.secrets(),
                    params.wait_ready,
                    timeout,
                )
                .await
            {
                Ok(rt) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(map_runtime_status(rt)).unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "app.status" => {
            let params: AppIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let rt = shared.engine.runner().status(&rec.id).await;
            RpcResponse::ok(
                req.id,
                serde_json::to_value(map_runtime_status(rt)).unwrap(),
            )
        }
        "logs.read" => {
            let params: LogsReadParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let batch = shared.engine.read_logs(
                &rec.id,
                params.since_cursor.max(0.0) as u64,
                params.limit.unwrap_or(200) as usize,
                &LogFilter {
                    service: params.service,
                    source: params.source,
                    level: params.level,
                },
            );
            let wire = LogsReadResult {
                entries: batch
                    .entries
                    .into_iter()
                    .map(|e| LogEntryWire {
                        cursor: e.cursor as f64,
                        timestamp_ms: e.timestamp_ms as f64,
                        service: e.service,
                        source: e.source,
                        level: e.level,
                        message: e.message,
                    })
                    .collect(),
                next_cursor: batch.next_cursor as f64,
                truncated: batch.truncated,
            };
            RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
        }
        "problems.check" => {
            let params: AppIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match shared.engine.check_problems(&rec.id).await {
                Ok(problems) => {
                    let error_count =
                        problems.iter().filter(|p| p.severity == "error").count() as u32;
                    let wire = ProblemsCheckResult {
                        app_id: rec.id,
                        error_count,
                        problems: problems
                            .into_iter()
                            .map(|p| DiagnosticProblemWire {
                                suite: p.suite,
                                severity: p.severity,
                                file: p.file,
                                line: p.line,
                                column: p.column,
                                code: p.code,
                                message: p.message,
                            })
                            .collect(),
                    };
                    RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "preview.snapshot" => {
            let params: PreviewSnapshotParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared
                .engine
                .capture_dom_snapshot(&params.app_id, params.route_path.as_deref())
                .await
            {
                Ok(snap) => {
                    let wire = PreviewSnapshotResult {
                        url: snap.url,
                        title: snap.title,
                        nodes: snap
                            .nodes
                            .into_iter()
                            .map(|n| DomNodeWire {
                                tag: n.tag,
                                role: n.role,
                                text: n.text,
                                source_loc: n.source_loc,
                                href: n.href,
                            })
                            .collect(),
                    };
                    RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "preview.screenshot" => {
            let params: PreviewScreenshotParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let w = params.width.unwrap_or(1280);
            let h = params.height.unwrap_or(720);
            let out_p = params.output_path.as_deref().map(Path::new);
            match shared
                .engine
                .capture_screenshot(&params.app_id, params.route_path.as_deref(), (w, h), out_p)
                .await
            {
                Ok((saved_path, bytes)) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(PreviewScreenshotResult {
                        path: saved_path.to_string_lossy().into_owned(),
                        bytes: bytes as f64,
                        width: w,
                        height: h,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "versions.list" => {
            let params: VersionsListParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared
                .engine
                .list_commits(&params.app_id, params.limit.unwrap_or(30) as usize)
            {
                Ok(commits) => {
                    let wire = VersionsListResult {
                        commits: commits
                            .into_iter()
                            .map(|c| CommitInfoWire {
                                sha: c.sha,
                                short_sha: c.short_sha,
                                summary: c.summary,
                                actor: c.actor,
                                turn_id: c.turn_id,
                                snapshot_ref: c.snapshot_ref,
                                timestamp_secs: c.timestamp_secs as f64,
                            })
                            .collect(),
                    };
                    RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "version.checkpoint" => {
            let params: VersionCheckpointParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared
                .engine
                .checkpoint_app(&params.app_id, &params.message, actor)
                .await
            {
                Ok(sha_opt) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(VersionCheckpointResult {
                        created: sha_opt.is_some(),
                        commit_sha: sha_opt,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "version.diff" => {
            let params: VersionDiffParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.engine.diff_app(
                &params.app_id,
                params.from_rev.as_deref(),
                params.to_rev.as_deref(),
            ) {
                Ok(diff) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(VersionDiffResult { diff }).unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "version.revert" => {
            let params: VersionRevertParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared
                .engine
                .revert_app(&params.app_id, &params.target_rev, actor)
                .await
            {
                Ok((outcome, db_restored)) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(VersionRevertResult {
                        autosave_commit: outcome.autosave_commit,
                        revert_commit: outcome.revert_commit,
                        target_commit: outcome.target_commit,
                        db_restored,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "env.schema" => {
            let params: EnvSchemaParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.engine.env_schema(&params.app_id, params.profile) {
                Ok((resolved_id, variables)) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(EnvSchemaResult {
                        app_id: resolved_id,
                        profile: params.profile,
                        variables,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "env.set_secret" => {
            let params: EnvSetSecretParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.engine.set_env_secret(
                &params.app_id,
                &params.key,
                &params.value,
                params.profile,
            ) {
                Ok(()) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(EnvSetSecretResult { saved: true }).unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "vault.unlock" => {
            let params: VaultUnlockParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.engine.secrets().unlock_vault(&params.passphrase) {
                Ok(()) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(VaultUnlockResult { unlocked: true }).unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        unknown => RpcResponse::err(
            req.id,
            -32601,
            "METHOD_NOT_FOUND",
            format!("Unknown RPC method: {unknown}"),
            Some("Run `jooy api schema` to inspect available commands.".to_owned()),
        ),
    }
}
