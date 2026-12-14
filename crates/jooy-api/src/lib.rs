//! Jooy Daemon IPC & loopback HTTP JSON-RPC server, three-tier credential verification,
//! `PolicyEngine` + `ConsentBroker` enforcement, real-time `DaemonEventBus` (IPC `events.stream`
//! + HTTP `/events` SSE), `jooy_agent_host::AgentHost` (`M3-T08`), and anti-DNS-rebinding HTTP middleware (`M2-T01` / `M2-T02`).

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use axum::extract::{Extension, State};
use axum::http::{HeaderMap, Request, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;
use jooy_agent_host::{AgentConsentBridge, AgentEventSink, AgentHost, JsonlFrameDecoder};
use jooy_core::apps::AppManager;
use jooy_core::db::now_ms;
use jooy_core::fs_sandbox::{
    add_dependencies_safely, delete_sandboxed_file, edit_sandboxed_file, list_sandboxed_files,
    read_sandboxed_file, rename_sandboxed_file, search_sandboxed_code, write_sandboxed_file,
};
use jooy_core::packs::{
    assemble_feature_module, install_pack_from_source, list_available_packs,
    register_private_pack_source,
};
use jooy_core::runner::{AppRuntimeStatus, LogFilter};
use jooy_core::templates::builtin_templates;
use jooy_core::{ComponentSelectionInfo, CoreEngine};
use jooy_integrations::{
    AppContext, DeploymentProvider, VercelDeploymentProvider,
    github::{
        GitHubCreateRepoRequest, connect_git_remote, create_github_repository,
        create_or_switch_branch, inspect_git_sync_status, pull_app_repo, push_app_repo,
    },
};
use jooy_runtime::ensure_private_dir;
use jooy_types::{
    AppCreateParams, AppDeleteParams, AppDeleteResult, AppDetailResult, AppIdParams,
    AppImportParams, AppRunParams, AppStatusResult, AppStopResult, AppsListResult,
    CURRENT_PROTOCOL, ChatSendParams, ChatsListResult, ClientRole, CodeSearchMatchWire,
    CodeSearchParams, CodeSearchResult, CommitInfoWire, ComponentSelectionWire, ConsentListResult,
    ConsentRespondParams, ConsentRespondResult, DaemonDiscovery, DaemonEventWire, DbActionResult,
    DeployParams, DeployResult, DeployTarget, DepsAddParams, DepsAddResult, DiagnosticProblemWire,
    DoctorCheckWire, DoctorParams, DoctorResult, DomNodeWire, EnvProfile, EnvSchemaParams,
    EnvSchemaResult, EnvSetSecretParams, EnvSetSecretResult, FileDeleteParams, FileDeleteResult,
    FileEditParams, FileEditResult, FileEntryWire, FileReadParams, FileReadResult,
    FileRenameParams, FileRenameResult, FileWriteParams, FileWriteResult, FilesListParams,
    FilesListResult, GitBranchParams, GitBranchResult, GitRemoteConnectParams,
    GitRemoteConnectResult, GitSyncAction, GitSyncParams, GitSyncResult, HandshakeParams,
    HandshakeResult, JourneyStepWire, LogEntryWire, LogsReadParams, LogsReadResult,
    ModelSetKeyParams, ModelSetKeyResult, ModelsListResult, ModuleAddParams, ModuleAddResult,
    PackInstallParams, PackInstallResult, PackSummaryWire, PacksListResult, PingParams, PingResult,
    PolicyDecision, PolicyListResult, PolicyResetResult, PolicySetParams, PolicySetResult,
    PreviewActParams, PreviewActResult, PreviewScreenshotParams, PreviewScreenshotResult,
    PreviewSelectionGetResult, PreviewSelectionSetParams, PreviewSnapshotParams,
    PreviewSnapshotResult, ProblemsCheckResult, RiskLevel, RpcRequest, RpcResponse,
    ScopedTokenCreateParams, ScopedTokenCreateResult, ScopedTokenInfoWire, ScopedTokenRevokeParams,
    ScopedTokenRevokeResult, ScopedTokensListResult, ServiceRuntimeWire, ShutdownResult,
    SystemInfoResult, TemplateSummary, TemplatesListResult, Toolset, TunnelOpenParams,
    TunnelOpenResult, TurnIdParams, VaultUnlockParams, VaultUnlockResult, VersionCheckpointParams,
    VersionCheckpointResult, VersionCompatibility, VersionDiffParams, VersionDiffResult,
    VersionRevertParams, VersionRevertResult, VersionsListParams, VersionsListResult,
    WebhookDeliveryWire, WebhookLogsParams, WebhookLogsResult, WebhookTriggerParams,
    command_registry,
};
use rand::Rng;
use serde::de::DeserializeOwned;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

pub mod mock_agent;
pub mod policy;

use policy::{
    ConsentBroker, DaemonEventBus, GuiApproverGuard, PolicyEngine, profile_str, role_str,
};

struct DaemonConsentBridge(ConsentBroker);

#[async_trait::async_trait]
impl AgentConsentBridge for DaemonConsentBridge {
    async fn confirm_extension_action(&self, app_id: &str, title: &str, message: &str) -> bool {
        self.0
            .request_approval(
                ClientRole::PiSession,
                "pi",
                "pi.shell_confirm",
                RiskLevel::Destructive,
                EnvProfile::Sandbox,
                format!("[{app_id}] {title}: {message}"),
            )
            .await
            .is_ok()
    }
}

struct DaemonEventSink(DaemonEventBus);

impl AgentEventSink for DaemonEventSink {
    fn emit_event(
        &self,
        event_type: &str,
        app_id: Option<String>,
        client_name: Option<String>,
        detail: String,
    ) {
        self.0.emit(event_type, app_id, client_name, detail);
    }
}

pub const DISCOVERY_FILENAME: &str = "daemon.json";

#[derive(Default)]
pub struct DaemonConfig {
    pub jooy_home: PathBuf,
    pub ipc_endpoint: String,
    pub workspace_root: PathBuf,
    pub idle_timeout: Option<Duration>,
    /// Optional out-of-band privileged GUI token (passed via private env/pipe by Tauri host,
    /// NEVER persisted in `daemon.json`).
    pub privileged_gui_token: Option<String>,
    /// Optional loopback HTTP endpoint (`127.0.0.1:<port>`) serving `/rpc`, `/events`, and `/mcp`.
    pub http_bind_addr: Option<SocketAddr>,
    /// Optional additional HTTP sub-router (used by `jooy-mcp` to mount Streamable HTTP `/mcp`
    /// behind the same `Host`/`Origin` anti-rebinding & Bearer-token guard!).
    pub extra_http_router: Option<Router>,
}

/// Public in-process handle allowing `jooy-mcp` HTTP mode to execute authenticated commands
/// and subscribe to live `DaemonEventBus` events without IPC double-hopping.
#[derive(Clone)]
pub struct DaemonHandle {
    shared: Arc<DaemonShared>,
}

impl DaemonHandle {
    pub fn events(&self) -> &DaemonEventBus {
        &self.shared.events
    }

    pub fn engine(&self) -> &CoreEngine {
        &self.shared.engine
    }

    pub fn agent_host(&self) -> &AgentHost {
        &self.shared.agent_host
    }

    pub async fn execute_in_process(
        &self,
        role: ClientRole,
        client_name: &str,
        req: RpcRequest,
    ) -> RpcResponse {
        Box::pin(execute_authorized_command(
            &self.shared,
            role,
            client_name,
            req,
        ))
        .await
    }
}

#[derive(Debug, Clone)]
pub struct ScopedTokenRecord {
    pub token_id: String,
    pub token: String,
    pub label: String,
    pub workspace_root: PathBuf,
    pub allowed_toolsets: Option<Vec<Toolset>>,
    pub profile: EnvProfile,
    pub created_at_ms: i64,
}

struct DaemonShared {
    cfg_jooy_home: PathBuf,
    cfg_ipc_endpoint: String,
    privileged_gui_token: Option<String>,
    client_token: String,
    scoped_tokens: StdMutex<HashMap<String, ScopedTokenRecord>>,
    engine: CoreEngine,
    policy: PolicyEngine,
    consent: ConsentBroker,
    events: DaemonEventBus,
    agent_host: AgentHost,
    active_connections: AtomicUsize,
    last_activity_ms: AtomicU64,
    shutdown_tx: watch::Sender<bool>,
}

impl DaemonShared {
    fn touch_activity(&self) {
        self.last_activity_ms
            .store(now_unix_ms() as u64, Ordering::Relaxed);
    }

    fn find_scoped_token(&self, bearer_tok: &str) -> Option<ScopedTokenRecord> {
        self.scoped_tokens
            .lock()
            .unwrap()
            .values()
            .find(|rec| rec.token == bearer_tok)
            .cloned()
    }
}

pub struct RunningDaemon {
    pub discovery: DaemonDiscovery,
    pub handle: DaemonHandle,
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

/// Starts the daemon IPC listener (and optional loopback HTTP server) and writes `JOOY_HOME/daemon.json`.
pub async fn start_daemon(cfg: DaemonConfig) -> Result<RunningDaemon> {
    start_daemon_with_router_factory(cfg, |_| None).await
}

/// Starts the daemon and builds an optional sub-router (e.g., `/mcp` Streamable HTTP) initialized
/// with the live `DaemonHandle` before binding the HTTP listener.
pub async fn start_daemon_with_router_factory<F>(
    mut cfg: DaemonConfig,
    router_factory: F,
) -> Result<RunningDaemon>
where
    F: FnOnce(DaemonHandle) -> Option<Router>,
{
    ensure_private_dir(&cfg.jooy_home)?;
    let engine = CoreEngine::open(cfg.jooy_home.clone(), cfg.workspace_root.clone())?;
    let policy = PolicyEngine::new(engine.db().clone());
    let events = DaemonEventBus::new();
    let consent = ConsentBroker::new(policy.clone(), events.clone());
    let agent_host = AgentHost::new(
        cfg.jooy_home.clone(),
        cfg.ipc_endpoint.clone(),
        engine.clone(),
        Arc::new(DaemonConsentBridge(consent.clone())),
        Arc::new(DaemonEventSink(events.clone())),
        Duration::from_secs(600),
    );

    // Forward real-time runner log lines onto `DaemonEventBus` so MCP `jooy://apps/{id}/logs` subscribers wake in < 50ms!
    {
        let mut log_rx = engine.runner().subscribe_logs();
        let ev_bus = events.clone();
        tokio::spawn(async move {
            while let Ok((app_id, entry)) = log_rx.recv().await {
                let kind = if entry.level == "error" {
                    "log.error"
                } else {
                    "log.appended"
                };
                ev_bus.emit(
                    kind,
                    Some(app_id),
                    Some(entry.service),
                    format!("[{}] {}", entry.source, entry.message),
                );
            }
        });
    }

    let client_token = generate_hex_token();
    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let shared = Arc::new(DaemonShared {
        cfg_jooy_home: cfg.jooy_home.clone(),
        cfg_ipc_endpoint: cfg.ipc_endpoint.clone(),
        privileged_gui_token: cfg.privileged_gui_token.clone(),
        client_token: client_token.clone(),
        scoped_tokens: StdMutex::new(HashMap::new()),
        engine,
        policy,
        consent,
        events,
        agent_host,
        active_connections: AtomicUsize::new(0),
        last_activity_ms: AtomicU64::new(now_unix_ms() as u64),
        shutdown_tx: shutdown_tx.clone(),
    });
    let handle = DaemonHandle {
        shared: Arc::clone(&shared),
    };

    if cfg.extra_http_router.is_none() {
        cfg.extra_http_router = router_factory(handle.clone());
    }

    let (http_addr_str, http_task) = if let Some(bind_addr) = cfg.http_bind_addr {
        if !bind_addr.ip().is_loopback() {
            anyhow::bail!(
                "HTTP_NON_LOOPBACK_FORBIDDEN: Jooy HTTP daemon must bind strictly to loopback (127.0.0.1 / ::1), got {bind_addr}"
            );
        }
        let tcp = TcpListener::bind(bind_addr)
            .await
            .with_context(|| format!("bind daemon HTTP server on {bind_addr}"))?;
        let local_addr = tcp.local_addr()?;
        let app = build_protected_http_router(Arc::clone(&shared), cfg.extra_http_router.take());
        let task = tokio::spawn(async move {
            let _ = axum::serve(tcp, app).await;
        });
        (Some(local_addr.to_string()), Some(task))
    } else {
        (None, None)
    };

    let discovery = DaemonDiscovery {
        pid: std::process::id(),
        protocol: CURRENT_PROTOCOL,
        ipc_endpoint: cfg.ipc_endpoint.clone(),
        http_addr: http_addr_str,
        client_token,
        started_at_unix_ms: now_unix_ms(),
    };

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
        if let Some(ht) = http_task {
            ht.abort();
        }
        shared_for_loop.agent_host.shutdown().await;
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
        handle,
        shutdown_tx,
        join_handle,
    })
}

// ============================================================================
// Protected Loopback HTTP Server (`/rpc`, `/events` SSE, `/mcp`) (`TS-INT-01`)
// ============================================================================

fn build_protected_http_router(shared: Arc<DaemonShared>, extra_router: Option<Router>) -> Router {
    let mut base = Router::new()
        .route("/rpc", post(http_rpc_handler))
        .route("/events", get(http_sse_events_handler))
        .with_state(Arc::clone(&shared));

    if let Some(extra) = extra_router {
        base = base.merge(extra);
    }

    base.layer(middleware::from_fn_with_state(
        shared,
        anti_rebinding_and_bearer_guard,
    ))
}

fn is_loopback_host_header(raw_host: &str) -> bool {
    let trimmed = raw_host.trim();
    if let Some(rest) = trimmed.strip_prefix("[::1]") {
        return rest.is_empty() || rest.starts_with(':');
    }
    let host_only = trimmed.split(':').next().unwrap_or("");
    host_only.eq_ignore_ascii_case("127.0.0.1") || host_only.eq_ignore_ascii_case("localhost")
}

fn is_allowed_origin_header(raw_origin: &str) -> bool {
    let lower = raw_origin.trim().to_ascii_lowercase();
    if lower.starts_with("tauri://")
        || lower == "http://tauri.localhost"
        || lower == "https://tauri.localhost"
    {
        return true;
    }
    for prefix in ["http://", "https://"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let authority = rest.split('/').next().unwrap_or("");
            return is_loopback_host_header(authority);
        }
    }
    false
}

async fn anti_rebinding_and_bearer_guard(
    State(shared): State<Arc<DaemonShared>>,
    mut req: Request<axum::body::Body>,
    next: Next,
) -> Response {
    let headers: &HeaderMap = req.headers();

    // 1. Strict `Host` whitelist preventing DNS Rebinding (`Host: evil.com` -> 403) (`TS-INT-01`)!
    let Some(host_val) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) else {
        return (StatusCode::FORBIDDEN, "missing Host header").into_response();
    };
    if !is_loopback_host_header(host_val) {
        return (
            StatusCode::FORBIDDEN,
            "DNS rebinding blocked: non-loopback Host header",
        )
            .into_response();
    }

    // 2. Strict `Origin` validation preventing browser CSRF (`Origin: https://evil.com` -> 403)!
    if let Some(origin_val) = headers.get(header::ORIGIN) {
        let Ok(origin_str) = origin_val.to_str() else {
            return (StatusCode::FORBIDDEN, "malformed Origin header").into_response();
        };
        if !is_allowed_origin_header(origin_str) {
            return (
                StatusCode::FORBIDDEN,
                "cross-origin browser request blocked",
            )
                .into_response();
        }
    }

    // 3. Bearer token verification (`401 Unauthorized` if missing or invalid) (`TS-INT-01`, `TS-E2E-06`)!
    let bearer = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .map(str::trim)
        .map(str::to_owned);

    let Some(tok) = bearer else {
        return (StatusCode::UNAUTHORIZED, "missing Bearer token").into_response();
    };

    let valid_client = tok == shared.client_token;
    let valid_gui = shared
        .privileged_gui_token
        .as_deref()
        .is_some_and(|gt| gt == tok);

    if valid_client || valid_gui {
        req.extensions_mut().insert(None::<ScopedTokenRecord>);
    } else if let Some(scoped) = shared.find_scoped_token(&tok) {
        // Scoped HTTP tokens are strictly confined to `/rpc` and `/events` where workspace boundaries apply.
        if req.uri().path().starts_with("/mcp") {
            return (
                StatusCode::FORBIDDEN,
                "WORKSPACE_SCOPE_FORBIDDEN: Scoped HTTP tokens cannot access global /mcp; use /rpc or /events",
            )
                .into_response();
        }
        req.extensions_mut().insert(Some(scoped));
    } else {
        return (StatusCode::UNAUTHORIZED, "invalid Bearer token").into_response();
    }

    shared.touch_activity();
    next.run(req).await
}

fn strip_windows_verbatim_prefix(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\")
            && !stripped.starts_with(r"UNC\")
        {
            return PathBuf::from(stripped);
        }
        p
    }
    #[cfg(not(windows))]
    {
        p
    }
}

fn normalize_canonical_for_scope(p: &Path) -> PathBuf {
    let c =
        strip_windows_verbatim_prefix(std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()));
    #[cfg(windows)]
    {
        PathBuf::from(c.to_string_lossy().to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        c
    }
}

fn is_path_within_scoped_workspace(candidate: &Path, workspace_root: &Path) -> bool {
    let norm_cand = normalize_canonical_for_scope(candidate);
    let norm_ws = normalize_canonical_for_scope(workspace_root);
    norm_cand == norm_ws || norm_cand.starts_with(&norm_ws)
}

fn forbidden_scope_response(req_id: String, key: &str, msg: impl Into<String>) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(RpcResponse::err(req_id, -32003, key, msg, None)),
    )
        .into_response()
}

async fn http_rpc_handler(
    State(shared): State<Arc<DaemonShared>>,
    Extension(scoped_opt): Extension<Option<ScopedTokenRecord>>,
    headers: HeaderMap,
    Json(req): Json<RpcRequest>,
) -> Response {
    if let Some(scoped) = scoped_opt {
        return Box::pin(handle_scoped_http_rpc(&shared, scoped, req)).await;
    }

    let client_name = headers
        .get("x-jooy-client")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("http-rpc")
        .to_owned();
    let resp = Box::pin(execute_authorized_command(
        &shared,
        ClientRole::Mcp,
        &client_name,
        req,
    ))
    .await;
    Json(resp).into_response()
}

/// Enforces strict Multi-Workspace Scoped HTTP Token isolation (`M6-T06` / `TS-E2E-06`):
/// Cross-workspace enumeration, inspection, file read/write, run/stop, webhook trigger, or turn access
/// 100% returns HTTP `403 Forbidden`!
async fn handle_scoped_http_rpc(
    shared: &DaemonShared,
    scoped: ScopedTokenRecord,
    req: RpcRequest,
) -> Response {
    // 1. Block global / administrative methods unconditionally (`403`)
    if matches!(
        req.method.as_str(),
        "token.create"
            | "token.list"
            | "token.revoke"
            | "policy.list"
            | "policy.set"
            | "policy.reset"
            | "consent.list"
            | "consent.respond"
            | "models.set_key"
            | "vault.unlock"
            | "system.shutdown"
            | "pack.install"
    ) {
        return forbidden_scope_response(
            req.id,
            "WORKSPACE_SCOPE_FORBIDDEN",
            format!(
                "Scoped HTTP token '{}' is not permitted to invoke global method '{}'.",
                scoped.label, req.method
            ),
        );
    }

    // 2. Enforce `allowed_toolsets` whitelist (`403`)
    let spec_opt = command_registry()
        .into_iter()
        .find(|s| s.name == req.method);
    if let Some(ref allowed) = scoped.allowed_toolsets {
        let allowed_ok = spec_opt
            .as_ref()
            .is_some_and(|s| allowed.contains(&s.toolset));
        if !allowed_ok {
            return forbidden_scope_response(
                req.id,
                "TOOLSET_SCOPE_FORBIDDEN",
                format!(
                    "Method '{}' is outside allowed toolsets {:?} for scoped token '{}'.",
                    req.method, allowed, scoped.label
                ),
            );
        }
    }

    // 3. Enforce `env_profile` boundary (`403`)
    if req.method == "deploy.production" && scoped.profile != EnvProfile::Live {
        return forbidden_scope_response(
            req.id,
            "PROFILE_SCOPE_FORBIDDEN",
            "Scoped token bound to Sandbox profile cannot trigger deploy.production.",
        );
    }
    if let Some(explicit_prof) = req
        .params
        .get("profile")
        .and_then(|v| serde_json::from_value::<EnvProfile>(v.clone()).ok())
        && explicit_prof != scoped.profile
    {
        return forbidden_scope_response(
            req.id,
            "PROFILE_SCOPE_FORBIDDEN",
            format!(
                "Scoped token '{}' is locked to profile {:?}, rejected {:?}.",
                scoped.label, scoped.profile, explicit_prof
            ),
        );
    }

    // 4. Special workspace-scoped handlers for `apps.list`, `app.create`, `app.import`
    match req.method.as_str() {
        "apps.list" => {
            return match shared.engine.list_app_summaries().await {
                Ok(all_apps) => {
                    let filtered = all_apps
                        .into_iter()
                        .filter(|a| {
                            is_path_within_scoped_workspace(
                                Path::new(&a.path),
                                &scoped.workspace_root,
                            )
                        })
                        .collect();
                    Json(RpcResponse::ok(
                        req.id,
                        serde_json::to_value(AppsListResult { apps: filtered }).unwrap(),
                    ))
                    .into_response()
                }
                Err(err) => Json(map_domain_error(req.id, err)).into_response(),
            };
        }
        "app.create" => {
            let params: AppCreateParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return Json(r).into_response(),
            };
            let scoped_mgr =
                AppManager::new(shared.engine.db().clone(), scoped.workspace_root.clone());
            let actor = format!("scoped:{}", scoped.label);
            let create_res = if let Some(ref pack_id) = params.pack {
                scoped_mgr.create_app_from_pack(
                    &shared.cfg_jooy_home,
                    &params.name,
                    params.slug.as_deref(),
                    pack_id,
                    params.pack_params.as_ref(),
                    &actor,
                )
            } else {
                let tpl = params.template.as_deref().unwrap_or("minimal-node");
                scoped_mgr.create_app(&params.name, params.slug.as_deref(), tpl, &actor)
            };
            return match create_res {
                Ok((rec, _, sha)) => {
                    shared.events.emit(
                        "app.created",
                        Some(rec.id.clone()),
                        Some(actor),
                        rec.slug.clone(),
                    );
                    let wire = AppDetailResult {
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
                    Json(RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap()))
                        .into_response()
                }
                Err(err) => Json(map_domain_error(req.id, err)).into_response(),
            };
        }
        "app.import" => {
            let Some(import_path) = req.params.get("path").and_then(|v| v.as_str()) else {
                return Json(RpcResponse::err(
                    req.id,
                    -32602,
                    "INVALID_PARAMS",
                    "missing `path` parameter",
                    None,
                ))
                .into_response();
            };
            if !is_path_within_scoped_workspace(Path::new(import_path), &scoped.workspace_root) {
                return forbidden_scope_response(
                    req.id,
                    "WORKSPACE_SCOPE_FORBIDDEN",
                    "Import path lies outside scoped token's workspace_root.",
                );
            }
        }
        _ => {}
    }

    // 5. Strict `app_id` / `turn_id` ownership check (`403` on ANY cross-workspace target!)
    if let Some(target_app) = req.params.get("app_id").and_then(|v| v.as_str()) {
        match shared.engine.resolve_app(target_app).await {
            Ok((rec, _)) => {
                if !is_path_within_scoped_workspace(Path::new(&rec.path), &scoped.workspace_root) {
                    return forbidden_scope_response(
                        req.id,
                        "WORKSPACE_SCOPE_FORBIDDEN",
                        format!(
                            "Application '{target_app}' does not belong to scoped token '{}''s workspace.",
                            scoped.label
                        ),
                    );
                }
            }
            Err(_) => {
                // Return uniform 403 so Token A cannot distinguish nonexistent apps from Token B's apps!
                return forbidden_scope_response(
                    req.id,
                    "WORKSPACE_SCOPE_FORBIDDEN",
                    format!(
                        "Application '{target_app}' is not accessible in scoped workspace '{}'.",
                        scoped.label
                    ),
                );
            }
        }
    }

    if let Some(turn_id) = req.params.get("turn_id").and_then(|v| v.as_str()) {
        let allowed_turn = if let Some(st) = shared.agent_host.turn_status(turn_id)
            && let Ok((rec, _)) = shared.engine.resolve_app(&st.app_id).await
        {
            is_path_within_scoped_workspace(Path::new(&rec.path), &scoped.workspace_root)
        } else {
            false
        };
        if !allowed_turn {
            return forbidden_scope_response(
                req.id,
                "WORKSPACE_SCOPE_FORBIDDEN",
                format!("Turn '{turn_id}' is not accessible in scoped workspace."),
            );
        }
    }

    let resp = Box::pin(execute_authorized_command(
        shared,
        ClientRole::HttpScoped,
        &scoped.label,
        req,
    ))
    .await;
    Json(resp).into_response()
}

async fn http_sse_events_handler(
    State(shared): State<Arc<DaemonShared>>,
    Extension(scoped_opt): Extension<Option<ScopedTokenRecord>>,
) -> Sse<impl Stream<Item = std::result::Result<SseEvent, Infallible>>> {
    let stream = async_stream_from_broadcast(
        Arc::clone(&shared),
        scoped_opt.map(|s| s.workspace_root),
        shared.events.subscribe(),
    );
    Sse::new(stream).keep_alive(KeepAlive::default())
}

fn async_stream_from_broadcast(
    shared: Arc<DaemonShared>,
    scoped_ws: Option<PathBuf>,
    rx: tokio::sync::broadcast::Receiver<DaemonEventWire>,
) -> impl Stream<Item = std::result::Result<SseEvent, Infallible>> {
    futures_util::stream::unfold(
        (shared, scoped_ws, rx),
        |(sh, ws_opt, mut receiver)| async move {
            loop {
                match receiver.recv().await {
                    Ok(ev) => {
                        if let Some(ref ws_root) = ws_opt {
                            let Some(ref aid) = ev.app_id else {
                                continue;
                            };
                            let Ok((rec, _)) = sh.engine.apps().get_app(aid) else {
                                continue;
                            };
                            if !is_path_within_scoped_workspace(Path::new(&rec.path), ws_root) {
                                continue;
                            }
                        }
                        let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".to_owned());
                        let sse = SseEvent::default().event(ev.event_type).data(data);
                        return Some((Ok(sse), (sh, ws_opt, receiver)));
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    )
}

// ============================================================================
// Cross-Platform Local IPC Server (`UDS` / `Windows Named Pipes`)
// ============================================================================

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
                let next_standby = create_windows_named_pipe(&shared.cfg_ipc_endpoint, false)?;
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

struct SessionContext {
    role: ClientRole,
    client_name: String,
    _gui_guard: Option<GuiApproverGuard>,
}

async fn serve_connection<S>(shared: Arc<DaemonShared>, mut stream: S) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut decoder = JsonlFrameDecoder::new();
    let mut buf = [0u8; 8192];
    let mut session: Option<SessionContext> = None;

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
            if req.method == "events.stream" {
                // Upgrade this IPC connection into a live unidirectional NDJSON event stream (`TS-E2E-03` / `TS-E2E-04`)!
                if session.is_none() {
                    let resp = RpcResponse::err(
                        req.id,
                        -32001,
                        "HANDSHAKE_REQUIRED",
                        "Complete session.handshake before subscribing to events.stream.",
                        None,
                    );
                    stream
                        .write_all(&JsonlFrameDecoder::encode_record(&resp)?)
                        .await?;
                    return Ok(());
                }
                let ack = RpcResponse::ok(req.id, serde_json::json!({ "streaming": true }));
                stream
                    .write_all(&JsonlFrameDecoder::encode_record(&ack)?)
                    .await?;
                stream.flush().await?;

                let mut ev_rx = shared.events.subscribe();
                let mut close_probe = [0u8; 64];
                loop {
                    tokio::select! {
                        ev_res = ev_rx.recv() => {
                            match ev_res {
                                Ok(ev) => {
                                    let frame = JsonlFrameDecoder::encode_record(&ev)?;
                                    if stream.write_all(&frame).await.is_err() || stream.flush().await.is_err() {
                                        break;
                                    }
                                }
                                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                            }
                        }
                        read_res = stream.read(&mut close_probe) => {
                            if matches!(read_res, Ok(0) | Err(_)) {
                                break;
                            }
                        }
                    }
                }
                return Ok(());
            }

            let (resp, should_close) = dispatch_request(&shared, &mut session, req).await;
            let encoded = JsonlFrameDecoder::encode_record(&resp)?;
            stream.write_all(&encoded).await?;
            stream.flush().await?;
            if should_close {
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
            | "TARGET_DIR_NOT_EMPTY"
            | "FILE_NOT_FOUND"
            | "TURN_NOT_FOUND" => -32004,
            "ENV_PREFIX_VIOLATION"
            | "INVALID_APP_NAME"
            | "INVALID_ENV_KEY"
            | "UNKNOWN_TEMPLATE"
            | "UNKNOWN_PACK"
            | "UNKNOWN_MODULE"
            | "INVALID_PACK_PARAM"
            | "INVALID_PACK_SOURCE"
            | "INVALID_DB_ACTION"
            | "INVALID_PACKAGE_SPEC"
            | "INVALID_EDIT_TARGET"
            | "EDIT_TARGET_NOT_FOUND"
            | "INVALID_REPO_NAME"
            | "INVALID_REMOTE_URL"
            | "INVALID_BRANCH_NAME" => -32602,
            "PATH_OUT_OF_BOUNDS" | "VAULT_LOCKED" | "VAULT_DECRYPT_FAILED" => -32005,
            "BUNDLE_SECRETS_DETECTED" => -32022,
            "SERVICE_READY_TIMEOUT" | "DEPS_ADD_TIMEOUT" => -32024,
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

async fn dispatch_request(
    shared: &DaemonShared,
    session: &mut Option<SessionContext>,
    req: RpcRequest,
) -> (RpcResponse, bool) {
    if req.method == "session.handshake" {
        let params: HandshakeParams = match parse_params(&req.id, req.params) {
            Ok(p) => p,
            Err(resp) => return (resp, true),
        };

        let granted_role = match params.requested_role {
            ClientRole::Gui => {
                let Some(expected_gui) = shared.privileged_gui_token.as_deref() else {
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
            ClientRole::PiSession => {
                if shared
                    .agent_host
                    .validate_pi_session_token(&params.token)
                    .is_none()
                {
                    return (
                        RpcResponse::err(
                            req.id,
                            -32001,
                            "UNAUTHORIZED_PI_SESSION",
                            "Invalid or expired PiSession token.",
                            None,
                        ),
                        true,
                    );
                }
                ClientRole::PiSession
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

        let gui_guard = if granted_role == ClientRole::Gui {
            Some(shared.consent.register_gui_approver())
        } else {
            None
        };
        *session = Some(SessionContext {
            role: granted_role,
            client_name: params.client_name,
            _gui_guard: gui_guard,
        });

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

    let Some(sess) = session.as_ref() else {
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
    };

    let resp = Box::pin(execute_authorized_command(
        shared,
        sess.role,
        &sess.client_name,
        req,
    ))
    .await;
    let should_close = resp
        .result
        .as_ref()
        .and_then(|v| v.get("stopping"))
        .and_then(|v| v.as_bool())
        == Some(true);
    (resp, should_close)
}

async fn execute_authorized_command(
    shared: &DaemonShared,
    role: ClientRole,
    client_name: &str,
    req: RpcRequest,
) -> RpcResponse {
    // Privilege boundary: `consent.respond` and `consent.list` are strictly restricted to `ClientRole::Gui`!
    if matches!(req.method.as_str(), "consent.respond" | "consent.list") && role != ClientRole::Gui
    {
        return RpcResponse::err(
            req.id,
            -32003,
            "GUI_PRIVILEGE_REQUIRED",
            format!(
                "Method '{}' requires privileged ClientRole::Gui.",
                req.method
            ),
            None,
        );
    }

    // Privilege boundary: Scoped HTTP tokens (`token.*`) can ONLY be minted/listed/revoked by `Cli` or `Gui`!
    if matches!(
        req.method.as_str(),
        "token.create" | "token.list" | "token.revoke"
    ) && !matches!(role, ClientRole::Cli | ClientRole::Gui)
    {
        return RpcResponse::err(
            req.id,
            -32003,
            "ADMIN_PRIVILEGE_REQUIRED",
            format!(
                "Method '{}' is restricted to local CLI or Studio GUI administrators.",
                req.method
            ),
            None,
        );
    }

    let spec_opt = command_registry()
        .into_iter()
        .find(|s| s.name == req.method);

    let risk = spec_opt.as_ref().map(|s| s.risk).unwrap_or(RiskLevel::Read);

    let req_profile = if risk == RiskLevel::ExternalLive {
        EnvProfile::Live
    } else {
        req.params
            .get("profile")
            .and_then(|v| serde_json::from_value::<EnvProfile>(v.clone()).ok())
            .unwrap_or(EnvProfile::Sandbox)
    };

    let decision = shared
        .policy
        .evaluate(role, client_name, &req.method, risk, req_profile);

    let scrubbed_params = shared.engine.redactor().redact(&req.params.to_string());

    // Mandatory pre-deploy `bundle-secrets` gate (`M5-T03` / `TS-E2E-07`):
    // Never prompt a user or proceed with deployment if source/bundle secret leaks exist!
    if decision != PolicyDecision::Deny
        && matches!(req.method.as_str(), "deploy.preview" | "deploy.production")
        && let Some(app_id) = req.params.get("app_id").and_then(|v| v.as_str())
        && let Err(err) = shared
            .engine
            .enforce_pre_deploy_bundle_secrets(app_id)
            .await
    {
        let _ = shared.engine.db().record_audit_log(
            role_str(role),
            client_name,
            &req.method,
            profile_str(req_profile),
            &scrubbed_params,
            "blocked_bundle_secrets",
            None,
        );
        return map_domain_error(req.id, err);
    }

    match decision {
        PolicyDecision::Deny => {
            let _ = shared.engine.db().record_audit_log(
                role_str(role),
                client_name,
                &req.method,
                profile_str(req_profile),
                &scrubbed_params,
                "denied",
                None,
            );
            return RpcResponse::err(
                req.id,
                -32003,
                "PERMISSION_DENIED",
                format!(
                    "Policy denied '{}' for client '{}' ({:?}).",
                    req.method, client_name, role
                ),
                Some(format!(
                    "Run `jooy policy set --client {client_name} {} allow` if intended.",
                    req.method
                )),
            );
        }
        PolicyDecision::Ask => {
            let approval = shared
                .consent
                .request_approval(
                    role,
                    client_name,
                    &req.method,
                    risk,
                    req_profile,
                    scrubbed_params.chars().take(160).collect(),
                )
                .await;
            if let Err(reason) = approval {
                let _ = shared.engine.db().record_audit_log(
                    role_str(role),
                    client_name,
                    &req.method,
                    profile_str(req_profile),
                    &scrubbed_params,
                    "consent_rejected",
                    None,
                );
                let hint = format!(
                    "Ask the user to approve in Jooy GUI, or run: jooy policy set --client {client_name} {} allow",
                    req.method
                );
                return RpcResponse::err(
                    req.id,
                    -32003,
                    "PERMISSION_REQUIRED",
                    format!(
                        "'{}' requires interactive user approval ({reason:?}).",
                        req.method
                    ),
                    Some(hint),
                );
            }
        }
        PolicyDecision::Allow => {}
    }

    let actor = match role {
        ClientRole::Gui => "gui",
        ClientRole::Mcp | ClientRole::HttpScoped => client_name,
        ClientRole::PiSession => "pi",
        ClientRole::Cli => "cli",
    };

    let method_name = req.method.clone();
    let app_id_hint = req
        .params
        .get("app_id")
        .and_then(|v| v.as_str())
        .map(ToOwned::to_owned);

    let resp = Box::pin(handle_authenticated_command(shared, actor, req)).await;

    if risk != RiskLevel::Read {
        let outcome = if resp.error.is_none() { "ok" } else { "error" };
        let commit_sha = resp
            .result
            .as_ref()
            .and_then(|r| {
                r.get("commit_sha")
                    .or_else(|| r.get("revert_commit"))
                    .or_else(|| r.get("head_commit"))
            })
            .and_then(|v| v.as_str());
        let _ = shared.engine.db().record_audit_log(
            role_str(role),
            client_name,
            &method_name,
            profile_str(req_profile),
            &scrubbed_params,
            outcome,
            commit_sha,
        );
        shared.events.emit(
            "activity.tool_called",
            app_id_hint,
            Some(client_name.to_owned()),
            format!("{method_name} -> {outcome}"),
        );
    }

    resp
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
                jooy_home: shared.cfg_jooy_home.to_string_lossy().into_owned(),
                ipc_endpoint: shared.cfg_ipc_endpoint.clone(),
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
            let create_res = if let Some(ref pack_id) = params.pack {
                shared.engine.apps().create_app_from_pack(
                    &shared.cfg_jooy_home,
                    &params.name,
                    params.slug.as_deref(),
                    pack_id,
                    params.pack_params.as_ref(),
                    actor,
                )
            } else {
                let tpl = params.template.as_deref().unwrap_or("minimal-node");
                shared
                    .engine
                    .apps()
                    .create_app(&params.name, params.slug.as_deref(), tpl, actor)
            };
            match create_res {
                Ok((rec, _manifest, sha)) => {
                    shared.events.emit(
                        "app.created",
                        Some(rec.id.clone()),
                        Some(actor.to_owned()),
                        rec.slug.clone(),
                    );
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
            if let Ok((rec, _)) = shared.engine.resolve_app(&params.app_id).await {
                // Evict any warm `pi --mode rpc` subprocess whose `cwd` is inside `rec.path`
                // so Windows releases directory handles before `--purge` (`TS-OOTB-02`).
                shared.agent_host.evict_app(&rec.id).await;
            }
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
        "preview.selection_get" => {
            let params: AppIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let selection = shared
                .engine
                .get_selection(&rec.id)
                .map(|s| ComponentSelectionWire {
                    app_id: s.app_id,
                    file: s.file,
                    line: s.line,
                    column: s.column,
                    tag: s.tag,
                    snippet: s.snippet,
                    updated_at_ms: s.updated_at_ms as f64,
                });
            RpcResponse::ok(
                req.id,
                serde_json::to_value(PreviewSelectionGetResult {
                    app_id: rec.id,
                    selection,
                })
                .unwrap(),
            )
        }
        "preview.selection_set" => {
            let params: PreviewSelectionSetParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let ts = now_ms();
            let info = ComponentSelectionInfo {
                app_id: rec.id.clone(),
                file: params.file.clone(),
                line: params.line,
                column: params.column,
                tag: params.tag.clone(),
                snippet: params.snippet.clone(),
                updated_at_ms: ts,
            };
            shared.engine.set_selection(info);
            shared.events.emit(
                "selection.changed",
                Some(rec.id.clone()),
                Some(actor.to_owned()),
                format!("{}:{}:{}", params.file, params.line, params.column),
            );
            RpcResponse::ok(
                req.id,
                serde_json::to_value(PreviewSelectionGetResult {
                    app_id: rec.id.clone(),
                    selection: Some(ComponentSelectionWire {
                        app_id: rec.id,
                        file: params.file,
                        line: params.line,
                        column: params.column,
                        tag: params.tag,
                        snippet: params.snippet,
                        updated_at_ms: ts as f64,
                    }),
                })
                .unwrap(),
            )
        }
        "files.list" => {
            let params: FilesListParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match list_sandboxed_files(Path::new(&rec.path), params.sub_dir.as_deref()) {
                Ok(entries) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(FilesListResult {
                        files: entries
                            .into_iter()
                            .map(|e| FileEntryWire {
                                path: e.path,
                                is_dir: e.is_dir,
                                size_bytes: e.size_bytes as f64,
                            })
                            .collect(),
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "file.read" => {
            let params: FileReadParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match read_sandboxed_file(Path::new(&rec.path), &params.path) {
                Ok(content) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(FileReadResult {
                        path: params.path,
                        content,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "code.search" => {
            let params: CodeSearchParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match search_sandboxed_code(
                Path::new(&rec.path),
                &params.query,
                params.max_results.unwrap_or(50) as usize,
            ) {
                Ok(matches) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(CodeSearchResult {
                        matches: matches
                            .into_iter()
                            .map(|m| CodeSearchMatchWire {
                                file: m.file,
                                line: m.line,
                                text: m.text,
                            })
                            .collect(),
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "file.write" => {
            let params: FileWriteParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match write_sandboxed_file(Path::new(&rec.path), &params.path, &params.content) {
                Ok(()) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(FileWriteResult {
                        path: params.path,
                        written: true,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "file.edit" => {
            let params: FileEditParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match edit_sandboxed_file(
                Path::new(&rec.path),
                &params.path,
                &params.target,
                &params.replacement,
            ) {
                Ok(replacements) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(FileEditResult {
                        path: params.path,
                        replacements,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "file.rename" => {
            let params: FileRenameParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match rename_sandboxed_file(Path::new(&rec.path), &params.from_path, &params.to_path) {
                Ok(()) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(FileRenameResult { renamed: true }).unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "file.delete" => {
            let params: FileDeleteParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match delete_sandboxed_file(Path::new(&rec.path), &params.path) {
                Ok(()) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(FileDeleteResult { deleted: true }).unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "deps.add" => {
            let params: DepsAddParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match add_dependencies_safely(
                Path::new(&rec.path),
                &params.packages,
                params.dev,
                params.dry_run,
            )
            .await
            {
                Ok(argv) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(DepsAddResult {
                        installed: !params.dry_run,
                        argv,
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
            let resolved_id = shared
                .engine
                .resolve_app(&params.app_id)
                .await
                .ok()
                .map(|(r, _)| r.id);
            match shared
                .engine
                .checkpoint_app(&params.app_id, &params.message, actor)
                .await
            {
                Ok(sha_opt) => {
                    if let Some(ref sha) = sha_opt {
                        shared.events.emit(
                            "version.created",
                            resolved_id,
                            Some(actor.to_owned()),
                            sha.clone(),
                        );
                    }
                    RpcResponse::ok(
                        req.id,
                        serde_json::to_value(VersionCheckpointResult {
                            created: sha_opt.is_some(),
                            commit_sha: sha_opt,
                        })
                        .unwrap(),
                    )
                }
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
            let resolved_id = shared
                .engine
                .resolve_app(&params.app_id)
                .await
                .ok()
                .map(|(r, _)| r.id);
            match shared
                .engine
                .revert_app(&params.app_id, &params.target_rev, actor)
                .await
            {
                Ok((outcome, db_restored)) => {
                    shared.events.emit(
                        "version.created",
                        resolved_id,
                        Some(actor.to_owned()),
                        outcome.revert_commit.clone(),
                    );
                    RpcResponse::ok(
                        req.id,
                        serde_json::to_value(VersionRevertResult {
                            autosave_commit: outcome.autosave_commit,
                            revert_commit: outcome.revert_commit,
                            target_commit: outcome.target_commit,
                            db_restored,
                        })
                        .unwrap(),
                    )
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "models.list" => match shared.agent_host.list_models().await {
            Ok(models) => RpcResponse::ok(
                req.id,
                serde_json::to_value(ModelsListResult { models }).unwrap(),
            ),
            Err(err) => map_domain_error(req.id, err),
        },
        "chats.list" => {
            let params: AppIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.agent_host.list_chats(&params.app_id).await {
                Ok(chats) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(ChatsListResult { chats }).unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "chat.send" => {
            let params: ChatSendParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.agent_host.send_chat(params).await {
                Ok(res) => RpcResponse::ok(req.id, serde_json::to_value(res).unwrap()),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "turn.status" => {
            let params: TurnIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared.agent_host.turn_status(&params.turn_id) {
                Some(res) => RpcResponse::ok(req.id, serde_json::to_value(res).unwrap()),
                None => RpcResponse::err(
                    req.id,
                    -32004,
                    "TURN_NOT_FOUND",
                    format!("Unknown turn id: {}", params.turn_id),
                    None,
                ),
            }
        }
        "turn.cancel" => {
            let params: TurnIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let res = shared.agent_host.cancel_turn(&params.turn_id).await;
            RpcResponse::ok(req.id, serde_json::to_value(res).unwrap())
        }
        "system.active_commands" => {
            let commands: Vec<String> = command_registry().into_iter().map(|c| c.name).collect();
            RpcResponse::ok(req.id, serde_json::json!({ "commands": commands }))
        }
        "models.set_key" => {
            let params: ModelSetKeyParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let provider = params.provider.trim().to_owned();
            let api_key = params.api_key.trim().to_owned();
            if provider.is_empty() || api_key.is_empty() {
                return RpcResponse::err(
                    req.id,
                    -32602,
                    "INVALID_PARAMS",
                    "Both `provider` and `api_key` must be non-empty.",
                    None,
                );
            }
            match shared.agent_host.set_provider_key(&provider, &api_key) {
                Ok(()) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(ModelSetKeyResult {
                        provider,
                        saved: true,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "policy.list" => match shared.policy.list_rules() {
            Ok(rules) => RpcResponse::ok(
                req.id,
                serde_json::to_value(PolicyListResult { rules }).unwrap(),
            ),
            Err(err) => map_domain_error(req.id, err),
        },
        "policy.set" => {
            let params: PolicySetParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let risk_hint = command_registry()
                .into_iter()
                .find(|s| s.name == params.tool_name)
                .map(|s| s.risk);
            match shared.policy.set_rule(
                params.role.as_deref(),
                &params.client_name,
                &params.tool_name,
                params.profile,
                params.decision,
                risk_hint,
            ) {
                Ok(effective_decision) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(PolicySetResult {
                        saved: true,
                        effective_decision,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "policy.reset" => match shared.policy.reset_rules() {
            Ok(removed_rules) => RpcResponse::ok(
                req.id,
                serde_json::to_value(PolicyResetResult { removed_rules }).unwrap(),
            ),
            Err(err) => map_domain_error(req.id, err),
        },
        "consent.list" => RpcResponse::ok(
            req.id,
            serde_json::to_value(ConsentListResult {
                pending: shared.consent.list_pending(),
            })
            .unwrap(),
        ),
        "consent.respond" => {
            let params: ConsentRespondParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let resolved = shared.consent.respond(&params.request_id, params.scope);
            RpcResponse::ok(
                req.id,
                serde_json::to_value(ConsentRespondResult { resolved }).unwrap(),
            )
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
        "git.remote.connect" => {
            let params: GitRemoteConnectParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let remote_name = params
                .remote_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("origin")
                .to_owned();

            let (resolved_url, github_html_url) = if let Some(ref repo_name) =
                params.create_github_repo
            {
                let Some(token) = shared
                    .engine
                    .resolve_integration_token("github", "GITHUB_TOKEN")
                else {
                    return map_domain_error(
                        req.id,
                        anyhow::anyhow!(
                            "GITHUB_TOKEN_MISSING: configure a GitHub token via `jooy models set-key github <PAT>` or `GITHUB_TOKEN`"
                        ),
                    );
                };
                let created = match create_github_repository(
                    &token,
                    &GitHubCreateRepoRequest {
                        name: repo_name.clone(),
                        description: Some(format!("{} (managed by Jooy)", rec.name)),
                        private: params.private,
                        api_base: params.github_api_base.clone(),
                    },
                )
                .await
                {
                    Ok(c) => c,
                    Err(err) => return map_domain_error(req.id, err),
                };
                let url = params
                    .remote_url
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| created.clone_url.clone());
                let html = if created.html_url.is_empty() {
                    None
                } else {
                    Some(created.html_url)
                };
                (url, html)
            } else if let Some(ref url) = params.remote_url {
                (url.clone(), None)
            } else {
                return map_domain_error(
                    req.id,
                    anyhow::anyhow!(
                        "INVALID_REMOTE_URL: provide either `remote_url` or `create_github_repo`"
                    ),
                );
            };

            let app_path = PathBuf::from(&rec.path);
            let rname = remote_name.clone();
            let rurl = resolved_url.clone();
            let connect_res =
                tokio::task::spawn_blocking(move || connect_git_remote(&app_path, &rname, &rurl))
                    .await;
            match connect_res {
                Ok(Ok(final_url)) => {
                    shared.events.emit(
                        "git.remote_connected",
                        Some(rec.id),
                        Some(actor.to_owned()),
                        format!("{remote_name} -> {final_url}"),
                    );
                    RpcResponse::ok(
                        req.id,
                        serde_json::to_value(GitRemoteConnectResult {
                            remote_name,
                            remote_url: final_url,
                            github_html_url,
                        })
                        .unwrap(),
                    )
                }
                Ok(Err(err)) => map_domain_error(req.id, err),
                Err(join_err) => map_domain_error(req.id, join_err.into()),
            }
        }
        "git.branch" => {
            let params: GitBranchParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let app_path = PathBuf::from(&rec.path);
            let branch_name = params.branch.clone();
            let checkout = params.checkout;
            let res = tokio::task::spawn_blocking(move || {
                create_or_switch_branch(&app_path, &branch_name, checkout)
            })
            .await;
            match res {
                Ok(Ok(branch)) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(GitBranchResult {
                        branch,
                        checked_out: checkout,
                    })
                    .unwrap(),
                ),
                Ok(Err(err)) => map_domain_error(req.id, err),
                Err(join_err) => map_domain_error(req.id, join_err.into()),
            }
        }
        "git.sync" => {
            let params: GitSyncParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let remote_name = params
                .remote_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("origin")
                .to_owned();
            let token = shared
                .engine
                .resolve_integration_token("github", "GITHUB_TOKEN");
            let app_path = PathBuf::from(&rec.path);
            let action = params.action;
            let branch_override = params.branch.clone();
            let prefer_sys = params.prefer_system_git;

            let sync_res = tokio::task::spawn_blocking(move || -> Result<GitSyncResult> {
                match action {
                    GitSyncAction::Status => {
                        let st = inspect_git_sync_status(&app_path, &remote_name)?;
                        Ok(GitSyncResult {
                            action: "status".to_owned(),
                            transport_used: "git2".to_owned(),
                            remote_name: st.remote_name,
                            remote_url: st.remote_url,
                            branch: st.current_branch,
                            dirty: st.dirty,
                            has_conflicts: st.has_conflicts,
                            conflict_files: st.conflict_files,
                            ahead: st.ahead,
                            behind: st.behind,
                            local_head: st.local_head,
                            remote_head: st.remote_head,
                        })
                    }
                    GitSyncAction::Push => {
                        let outcome = push_app_repo(
                            &app_path,
                            &remote_name,
                            branch_override.as_deref(),
                            token.as_deref(),
                            prefer_sys,
                        )?;
                        let st = inspect_git_sync_status(&app_path, &remote_name)?;
                        Ok(GitSyncResult {
                            action: outcome.action,
                            transport_used: outcome.transport_used,
                            remote_name: st.remote_name,
                            remote_url: Some(outcome.remote_url),
                            branch: outcome.branch,
                            dirty: st.dirty,
                            has_conflicts: st.has_conflicts || !outcome.conflicts.is_empty(),
                            conflict_files: if !outcome.conflicts.is_empty() {
                                outcome.conflicts
                            } else {
                                st.conflict_files
                            },
                            ahead: st.ahead,
                            behind: st.behind,
                            local_head: outcome.local_head,
                            remote_head: outcome.remote_head,
                        })
                    }
                    GitSyncAction::Pull => {
                        if jooy_core::vcs::is_worktree_dirty(&app_path).unwrap_or(false) {
                            let _ = jooy_core::vcs::create_checkpoint(
                                &app_path,
                                "workspace-autosave: dirty tree before git pull",
                                "autosave",
                                None,
                                None,
                            );
                        }
                        let outcome = pull_app_repo(
                            &app_path,
                            &remote_name,
                            branch_override.as_deref(),
                            token.as_deref(),
                            prefer_sys,
                        )?;
                        let st = inspect_git_sync_status(&app_path, &remote_name)?;
                        let has_conflicts = !outcome.conflicts.is_empty() || st.has_conflicts;
                        let conflict_files = if !outcome.conflicts.is_empty() {
                            outcome.conflicts
                        } else {
                            st.conflict_files
                        };
                        Ok(GitSyncResult {
                            action: outcome.action,
                            transport_used: outcome.transport_used,
                            remote_name: st.remote_name,
                            remote_url: Some(outcome.remote_url),
                            branch: outcome.branch,
                            dirty: st.dirty,
                            has_conflicts,
                            conflict_files,
                            ahead: st.ahead,
                            behind: st.behind,
                            local_head: outcome.local_head,
                            remote_head: outcome.remote_head,
                        })
                    }
                }
            })
            .await;

            match sync_res {
                Ok(Ok(wire)) => {
                    shared.events.emit(
                        "git.synced",
                        Some(rec.id),
                        Some(actor.to_owned()),
                        format!(
                            "action={} branch={} transport={} conflicts={}",
                            wire.action,
                            wire.branch,
                            wire.transport_used,
                            wire.conflict_files.len()
                        ),
                    );
                    RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
                }
                Ok(Err(err)) => map_domain_error(req.id, err),
                Err(join_err) => map_domain_error(req.id, join_err.into()),
            }
        }
        "deploy.preview" | "deploy.production" => {
            let is_prod = req.method == "deploy.production";
            let profile = if is_prod {
                EnvProfile::Live
            } else {
                EnvProfile::Sandbox
            };
            let params: DeployParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };

            // Defense-in-depth mandatory `bundle-secrets` check (`M5-T03` / `TS-E2E-07`)
            if let Err(err) = shared
                .engine
                .enforce_pre_deploy_bundle_secrets(&rec.id)
                .await
            {
                return map_domain_error(req.id, err);
            }

            let deploy_res = match params.target {
                DeployTarget::DockerCompose => match shared.engine.export_docker_compose(&rec.id) {
                    Ok(report) => Ok(DeployResult {
                        app_id: rec.id.clone(),
                        target: "docker-compose".to_owned(),
                        profile,
                        url_or_path: report.compose_path,
                        services_exported: Some(report.services_exported as u32),
                    }),
                    Err(err) => Err(err),
                },
                DeployTarget::Vercel => {
                    let Some(token) = shared
                        .engine
                        .resolve_integration_token("vercel", "VERCEL_TOKEN")
                    else {
                        return map_domain_error(
                            req.id,
                            anyhow::anyhow!(
                                "VERCEL_TOKEN_MISSING: configure a Vercel API token via `jooy models set-key vercel <TOKEN>` or `VERCEL_TOKEN`"
                            ),
                        );
                    };
                    let mut provider = VercelDeploymentProvider::new(token);
                    if let Some(ref proj) = params.project_name {
                        provider = provider.with_project_name(proj.clone());
                    }
                    if let Some(ref base) = params.api_base {
                        provider = provider.with_api_base(base.clone());
                    }
                    provider
                        .deploy(
                            &AppContext {
                                app_id: rec.slug.clone(),
                                root_dir: rec.path.clone(),
                            },
                            profile,
                        )
                        .await
                        .map(|url| DeployResult {
                            app_id: rec.id.clone(),
                            target: "vercel".to_owned(),
                            profile,
                            url_or_path: url,
                            services_exported: None,
                        })
                }
            };

            match deploy_res {
                Ok(wire) => {
                    shared.events.emit(
                        "app.deployed",
                        Some(rec.id),
                        Some(actor.to_owned()),
                        format!(
                            "target={} profile={:?} -> {}",
                            wire.target, profile, wire.url_or_path
                        ),
                    );
                    RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "packs.list" => {
            let packs = list_available_packs(&shared.cfg_jooy_home)
                .into_iter()
                .map(|p| PackSummaryWire {
                    id: p.manifest.id,
                    name: p.manifest.name,
                    version: p.manifest.version,
                    domain: p.manifest.domain,
                    description: p.manifest.description,
                    source: p.source_label,
                    modules: p.manifest.modules.into_iter().map(|m| m.id).collect(),
                })
                .collect();
            RpcResponse::ok(
                req.id,
                serde_json::to_value(PacksListResult { packs }).unwrap(),
            )
        }
        "pack.install" => {
            let params: PackInstallParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let home = shared.cfg_jooy_home.clone();
            let src = params.source.clone();
            let reg_name = params.register_source_name.clone();
            let install_res = tokio::task::spawn_blocking(move || {
                if let Some(ref rname) = reg_name {
                    let _ = register_private_pack_source(&home, rname, &src)?;
                }
                install_pack_from_source(&home, &src)
            })
            .await;
            match install_res {
                Ok(Ok(p)) => {
                    let wire = PackInstallResult {
                        pack: PackSummaryWire {
                            id: p.manifest.id.clone(),
                            name: p.manifest.name,
                            version: p.manifest.version,
                            domain: p.manifest.domain,
                            description: p.manifest.description,
                            source: p.source_label,
                            modules: p.manifest.modules.into_iter().map(|m| m.id).collect(),
                        },
                    };
                    shared.events.emit(
                        "pack.installed",
                        None,
                        Some(actor.to_owned()),
                        p.manifest.id,
                    );
                    RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
                }
                Ok(Err(err)) => map_domain_error(req.id, err),
                Err(join_err) => map_domain_error(req.id, join_err.into()),
            }
        }
        "module.add" => {
            let params: ModuleAddParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let home = shared.cfg_jooy_home.clone();
            let app_path = PathBuf::from(&rec.path);
            let mod_id = params.module_id.clone();
            let actor_owned = actor.to_owned();
            let res = tokio::task::spawn_blocking(move || {
                assemble_feature_module(&home, &app_path, &mod_id, &actor_owned)
            })
            .await;
            match res {
                Ok(Ok((updated_manifest, commit_sha))) => {
                    if let Some(ref sha) = commit_sha {
                        let _ = shared.engine.db().record_version(
                            &rec.id,
                            sha,
                            actor,
                            None,
                            &format!("Assemble feature module {}", params.module_id),
                            None,
                            None,
                        );
                    }
                    shared.events.emit(
                        "module.added",
                        Some(rec.id.clone()),
                        Some(actor.to_owned()),
                        params.module_id.clone(),
                    );
                    RpcResponse::ok(
                        req.id,
                        serde_json::to_value(ModuleAddResult {
                            app_id: rec.id,
                            module_id: params.module_id,
                            modules: updated_manifest.modules,
                            commit_sha,
                        })
                        .unwrap(),
                    )
                }
                Ok(Err(err)) => map_domain_error(req.id, err),
                Err(join_err) => map_domain_error(req.id, join_err.into()),
            }
        }
        "db.migrate" | "db.seed" => {
            let action = if req.method == "db.migrate" {
                "migrate"
            } else {
                "seed"
            };
            let params: AppIdParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match shared.engine.run_database_lifecycle(&rec.id, action).await {
                Ok(message) => {
                    shared.events.emit(
                        format!("db.{action}"),
                        Some(rec.id.clone()),
                        Some(actor.to_owned()),
                        message.clone(),
                    );
                    RpcResponse::ok(
                        req.id,
                        serde_json::to_value(DbActionResult {
                            app_id: rec.id,
                            action: action.to_owned(),
                            message,
                        })
                        .unwrap(),
                    )
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "webhook.trigger" => {
            let params: WebhookTriggerParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let overrides = match params.payload_json.as_deref() {
                Some(raw) if !raw.trim().is_empty() => match serde_json::from_str(raw) {
                    Ok(v) => Some(v),
                    Err(err) => {
                        return RpcResponse::err(
                            req.id,
                            -32602,
                            "INVALID_PARAMS",
                            format!("invalid `payload_json`: {err}"),
                            None,
                        );
                    }
                },
                _ => None,
            };
            match shared
                .engine
                .trigger_webhook(
                    &params.app_id,
                    &params.provider,
                    &params.event_type,
                    params.event_id.as_deref(),
                    overrides,
                )
                .await
            {
                Ok(item) => {
                    let wire = WebhookDeliveryWire {
                        event_id: item.event_id.clone(),
                        provider: item.provider.clone(),
                        event_type: item.event_type.clone(),
                        target_url: item.target_url,
                        status_code: item.status_code,
                        duration_ms: item.duration_ms as f64,
                        response_preview: item.response_preview,
                        timestamp_ms: item.timestamp_ms as f64,
                    };
                    shared.events.emit(
                        "webhook.delivered",
                        Some(params.app_id),
                        Some(actor.to_owned()),
                        format!(
                            "{} {} ({}) -> HTTP {}",
                            item.provider, item.event_type, item.event_id, item.status_code
                        ),
                    );
                    RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "webhook.logs" => {
            let params: WebhookLogsParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            match shared
                .engine
                .list_webhook_logs(&params.app_id, params.limit.unwrap_or(50) as usize)
            {
                Ok((app_id, items)) => {
                    let deliveries = items
                        .into_iter()
                        .map(|i| WebhookDeliveryWire {
                            event_id: i.event_id,
                            provider: i.provider,
                            event_type: i.event_type,
                            target_url: i.target_url,
                            status_code: i.status_code,
                            duration_ms: i.duration_ms as f64,
                            response_preview: i.response_preview,
                            timestamp_ms: i.timestamp_ms as f64,
                        })
                        .collect();
                    RpcResponse::ok(
                        req.id,
                        serde_json::to_value(WebhookLogsResult { app_id, deliveries }).unwrap(),
                    )
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "tunnel.open" => {
            let params: TunnelOpenParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            match shared
                .engine
                .open_sandbox_tunnel(&rec.id, params.service.as_deref())
                .await
            {
                Ok((service, local_port, public_url)) => RpcResponse::ok(
                    req.id,
                    serde_json::to_value(TunnelOpenResult {
                        app_id: rec.id,
                        service,
                        local_port,
                        public_url,
                    })
                    .unwrap(),
                ),
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "preview.act" => {
            let params: PreviewActParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let (rec, _) = match shared.engine.resolve_app(&params.app_id).await {
                Ok(pair) => pair,
                Err(err) => return map_domain_error(req.id, err),
            };
            let _ = params.journey;
            match shared.engine.run_preview_journey(&rec.id).await {
                Ok(rep) => {
                    let wire = PreviewActResult {
                        app_id: rec.id,
                        passed: rep.passed,
                        desktop_viewport: rep.desktop_viewport,
                        mobile_viewport: rep.mobile_viewport,
                        order_id: rep.order_id,
                        order_status: rep.order_status,
                        stock_before: rep.stock_before as f64,
                        stock_after_double_webhook: rep.stock_after_double_webhook as f64,
                        mail_outbox_count: rep.mail_outbox_count,
                        seo_errors: rep.seo_errors,
                        steps: rep
                            .steps
                            .into_iter()
                            .map(|s| JourneyStepWire {
                                step: s.step,
                                passed: s.passed,
                                detail: s.detail,
                            })
                            .collect(),
                    };
                    RpcResponse::ok(req.id, serde_json::to_value(wire).unwrap())
                }
                Err(err) => map_domain_error(req.id, err),
            }
        }
        "token.create" => {
            let params: ScopedTokenCreateParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            if params.label.trim().is_empty() || params.workspace_root.trim().is_empty() {
                return RpcResponse::err(
                    req.id,
                    -32602,
                    "INVALID_PARAMS",
                    "`label` and `workspace_root` must not be empty",
                    None,
                );
            }
            let ws_raw = PathBuf::from(params.workspace_root.trim());
            if let Err(err) = std::fs::create_dir_all(&ws_raw) {
                return map_domain_error(req.id, err.into());
            }
            let ws_canon =
                strip_windows_verbatim_prefix(std::fs::canonicalize(&ws_raw).unwrap_or(ws_raw));
            let token_id = format!("tok_{}", &generate_hex_token()[..12]);
            let token = format!("jst_{}", generate_hex_token());
            let record = ScopedTokenRecord {
                token_id: token_id.clone(),
                token: token.clone(),
                label: params.label.trim().to_owned(),
                workspace_root: ws_canon.clone(),
                allowed_toolsets: params.allowed_toolsets.clone(),
                profile: params.profile,
                created_at_ms: now_ms(),
            };
            shared
                .scoped_tokens
                .lock()
                .unwrap()
                .insert(token_id.clone(), record.clone());
            RpcResponse::ok(
                req.id,
                serde_json::to_value(ScopedTokenCreateResult {
                    token_id,
                    token,
                    label: record.label,
                    workspace_root: ws_canon.to_string_lossy().into_owned(),
                    allowed_toolsets: params.allowed_toolsets,
                    profile: params.profile,
                })
                .unwrap(),
            )
        }
        "token.list" => {
            let tokens = shared
                .scoped_tokens
                .lock()
                .unwrap()
                .values()
                .map(|r| ScopedTokenInfoWire {
                    token_id: r.token_id.clone(),
                    label: r.label.clone(),
                    workspace_root: r.workspace_root.to_string_lossy().into_owned(),
                    allowed_toolsets: r.allowed_toolsets.clone(),
                    profile: r.profile,
                    created_at_ms: r.created_at_ms as f64,
                })
                .collect();
            RpcResponse::ok(
                req.id,
                serde_json::to_value(ScopedTokensListResult { tokens }).unwrap(),
            )
        }
        "token.revoke" => {
            let params: ScopedTokenRevokeParams = match parse_params(&req.id, req.params) {
                Ok(p) => p,
                Err(r) => return r,
            };
            let revoked = shared
                .scoped_tokens
                .lock()
                .unwrap()
                .remove(&params.token_id)
                .is_some();
            RpcResponse::ok(
                req.id,
                serde_json::to_value(ScopedTokenRevokeResult { revoked }).unwrap(),
            )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ipc(dir: &Path) -> String {
        #[cfg(unix)]
        {
            dir.join("http-sec.sock").to_string_lossy().into_owned()
        }
        #[cfg(windows)]
        {
            let _ = dir;
            format!(r"\\.\pipe\jooy-http-sec-{}", std::process::id())
        }
    }

    #[tokio::test]
    async fn ts_int_01_http_blocks_missing_token_bad_origin_and_dns_rebinding_host() {
        let tmp = tempfile::tempdir().unwrap();
        let daemon = start_daemon(DaemonConfig {
            jooy_home: tmp.path().join("home"),
            ipc_endpoint: test_ipc(tmp.path()),
            workspace_root: tmp.path().join("apps"),
            idle_timeout: None,
            privileged_gui_token: None,
            http_bind_addr: Some("127.0.0.1:0".parse().unwrap()),
            extra_http_router: None,
        })
        .await
        .unwrap();

        let addr = daemon.discovery.http_addr.clone().unwrap();
        let token = daemon.discovery.client_token.clone();
        let url = format!("http://{addr}/rpc");
        let client = reqwest::Client::new();
        let payload = RpcRequest::new("1", "system.ping", serde_json::json!({}));

        // 1. Missing Bearer token -> 401
        let r_no_tok = client.post(&url).json(&payload).send().await.unwrap();
        assert_eq!(r_no_tok.status(), StatusCode::UNAUTHORIZED);

        // 2. DNS Rebinding (`Host: evil.com`) -> 403
        let r_rebind = client
            .post(&url)
            .header(header::HOST, "evil.com")
            .bearer_auth(&token)
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(r_rebind.status(), StatusCode::FORBIDDEN);

        // 3. Cross-site browser CSRF (`Origin: https://evil.com`) -> 403
        let r_csrf = client
            .post(&url)
            .header(header::ORIGIN, "https://evil.com")
            .bearer_auth(&token)
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(r_csrf.status(), StatusCode::FORBIDDEN);

        // 4. Valid loopback Host + valid Bearer token -> 200 OK
        let r_ok = client
            .post(&url)
            .bearer_auth(&token)
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(r_ok.status(), StatusCode::OK);
        let rpc_resp: RpcResponse = r_ok.json().await.unwrap();
        assert!(rpc_resp.error.is_none());

        daemon.request_shutdown();
        daemon.wait().await.unwrap();
    }
}
