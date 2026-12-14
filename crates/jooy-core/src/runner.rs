//! Multi-service DAG process orchestrator & secret-redacting ring-buffer log store
//! (`M1-T07` / `TS-UNIT-06` / `TS-INT-05`).

use std::collections::{HashMap, VecDeque};
use std::net::TcpListener as StdTcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use jooy_preview::{
    DEFAULT_INJECT_SCRIPT, LOCAL_STORAGE_PREFIX, PreviewProxyConfig, RunningPreviewProxy,
    SameOriginRoute, start_preview_proxy,
};
use jooy_runtime::ManagedProcessTree;
use jooy_runtime::secrets::{SecretRedactor, SecretStore};
use jooy_types::EnvProfile;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::Mutex as AsyncMutex;

use crate::db::{AppRecord, now_ms};
use crate::manifest::{AppManifest, PreviewRole, ServiceKind, ServiceSpec};

const DEFAULT_LOG_CAPACITY: usize = 10_000;
static NEXT_PORT_HINT: OnceLock<AtomicU16> = OnceLock::new();

fn next_port_counter() -> &'static AtomicU16 {
    NEXT_PORT_HINT.get_or_init(|| {
        // Stay strictly inside `14_000..30_000`, below OS ephemeral outbound client ranges
        // (`32768..60999` on Linux, `49152..65535` on macOS & Windows) to eliminate TOCTOU port races.
        let salt = ((std::process::id() as u64).wrapping_mul(251) % 16_000) as u16;
        AtomicU16::new(14_000 + salt)
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub cursor: u64,
    pub timestamp_ms: i64,
    pub service: String,
    pub source: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct LogFilter {
    pub service: Option<String>,
    pub source: Option<String>,
    pub level: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogReadBatch {
    pub entries: Vec<LogEntry>,
    pub next_cursor: u64,
    pub truncated: bool,
}

struct LogBufferInner {
    capacity: usize,
    next_cursor: u64,
    entries: VecDeque<LogEntry>,
}

/// Thread-safe, bounded ring-buffer log store with monotonic cursors and automatic secret scrubbing (`TS-UNIT-06`).
#[derive(Clone)]
pub struct LogBuffer {
    inner: Arc<Mutex<LogBufferInner>>,
    redactor: SecretRedactor,
    notify: Option<(String, tokio::sync::broadcast::Sender<(String, LogEntry)>)>,
}

impl LogBuffer {
    pub fn new(capacity: usize, redactor: SecretRedactor) -> Self {
        Self::with_notifier(capacity, redactor, None)
    }

    pub fn with_notifier(
        capacity: usize,
        redactor: SecretRedactor,
        notify: Option<(String, tokio::sync::broadcast::Sender<(String, LogEntry)>)>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(LogBufferInner {
                capacity: capacity.max(16),
                next_cursor: 0,
                entries: VecDeque::with_capacity(capacity.min(1024)),
            })),
            redactor,
            notify,
        }
    }

    pub fn push(&self, service: &str, source: &str, level: &str, raw_message: &str) -> u64 {
        let scrubbed = self.redactor.redact(raw_message);
        let entry = {
            let mut guard = self.inner.lock().unwrap();
            guard.next_cursor += 1;
            let cursor = guard.next_cursor;
            if guard.entries.len() >= guard.capacity {
                guard.entries.pop_front();
            }
            let e = LogEntry {
                cursor,
                timestamp_ms: now_ms(),
                service: service.to_owned(),
                source: source.to_owned(),
                level: level.to_owned(),
                message: scrubbed,
            };
            guard.entries.push_back(e.clone());
            e
        };
        if let Some((ref app_id, ref tx)) = self.notify {
            let _ = tx.send((app_id.clone(), entry.clone()));
        }
        entry.cursor
    }

    pub fn read(&self, since_cursor: u64, limit: usize, filter: &LogFilter) -> LogReadBatch {
        let guard = self.inner.lock().unwrap();
        let truncated = guard
            .entries
            .front()
            .is_some_and(|oldest| since_cursor.saturating_add(1) < oldest.cursor);

        let cap = limit.clamp(1, 5_000);
        let entries: Vec<LogEntry> = guard
            .entries
            .iter()
            .filter(|e| e.cursor > since_cursor)
            .filter(|e| {
                filter
                    .service
                    .as_deref()
                    .is_none_or(|s| e.service.eq_ignore_ascii_case(s))
            })
            .filter(|e| {
                filter
                    .source
                    .as_deref()
                    .is_none_or(|s| e.source.eq_ignore_ascii_case(s))
            })
            .filter(|e| {
                filter
                    .level
                    .as_deref()
                    .is_none_or(|lvl| e.level.eq_ignore_ascii_case(lvl))
            })
            .take(cap)
            .cloned()
            .collect();

        LogReadBatch {
            entries,
            next_cursor: guard.next_cursor,
            truncated,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningServiceInfo {
    pub name: String,
    pub kind: String,
    pub pid: Option<u32>,
    pub upstream_port: Option<u16>,
    pub preview_url: Option<String>,
    pub preview_role: String,
}

struct ActiveServiceHandle {
    info: RunningServiceInfo,
    tree: ManagedProcessTree,
    proxy: Option<RunningPreviewProxy>,
}

struct RunningAppHandle {
    profile: EnvProfile,
    services: Vec<ActiveServiceHandle>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppRuntimeStatus {
    pub app_id: String,
    pub running: bool,
    pub profile: Option<EnvProfile>,
    pub primary_preview_url: Option<String>,
    pub services: Vec<RunningServiceInfo>,
}

#[derive(Clone)]
pub struct ServiceRunner {
    running_apps: Arc<AsyncMutex<HashMap<String, RunningAppHandle>>>,
    logs_by_app: Arc<Mutex<HashMap<String, LogBuffer>>>,
    log_events_tx: tokio::sync::broadcast::Sender<(String, LogEntry)>,
    redactor: SecretRedactor,
    node_bin_dir: Option<PathBuf>,
    jooy_home: Option<PathBuf>,
}

impl ServiceRunner {
    pub fn new(redactor: SecretRedactor, node_bin_dir: Option<PathBuf>) -> Self {
        let (log_events_tx, _) = tokio::sync::broadcast::channel(1024);
        Self {
            running_apps: Arc::new(AsyncMutex::new(HashMap::new())),
            logs_by_app: Arc::new(Mutex::new(HashMap::new())),
            log_events_tx,
            redactor,
            node_bin_dir,
            jooy_home: None,
        }
    }

    pub fn with_jooy_home(mut self, jooy_home: PathBuf) -> Self {
        self.jooy_home = Some(jooy_home);
        self
    }

    async fn resolve_effective_node_bin_dir(&self) -> Option<PathBuf> {
        if let Some(ref explicit) = self.node_bin_dir {
            return Some(explicit.clone());
        }
        if let Some(ref home) = self.jooy_home
            && let Some(rt) = jooy_runtime::bootstrap::detect_node_runtime(home, None).await
        {
            return rt.node_bin.parent().map(Path::to_path_buf);
        }
        None
    }

    pub fn subscribe_logs(&self) -> tokio::sync::broadcast::Receiver<(String, LogEntry)> {
        self.log_events_tx.subscribe()
    }

    pub fn logs_for_app(&self, app_id: &str) -> LogBuffer {
        let mut guard = self.logs_by_app.lock().unwrap();
        guard
            .entry(app_id.to_owned())
            .or_insert_with(|| {
                LogBuffer::with_notifier(
                    DEFAULT_LOG_CAPACITY,
                    self.redactor.clone(),
                    Some((app_id.to_owned(), self.log_events_tx.clone())),
                )
            })
            .clone()
    }

    pub async fn status(&self, app_id: &str) -> AppRuntimeStatus {
        let mut guard = self.running_apps.lock().await;
        let Some(handle) = guard.get_mut(app_id) else {
            return AppRuntimeStatus {
                app_id: app_id.to_owned(),
                running: false,
                profile: None,
                primary_preview_url: None,
                services: Vec::new(),
            };
        };

        // Check whether all processes are still alive; if any died, reflect current state
        let mut any_alive = false;
        let mut services = Vec::with_capacity(handle.services.len());
        for svc in &mut handle.services {
            if matches!(svc.tree.try_wait(), Ok(None)) {
                any_alive = true;
            }
            services.push(svc.info.clone());
        }
        let primary_preview_url = services
            .iter()
            .find(|s| s.preview_role == "primary" && s.preview_url.is_some())
            .and_then(|s| s.preview_url.clone())
            .or_else(|| services.iter().find_map(|s| s.preview_url.clone()));

        AppRuntimeStatus {
            app_id: app_id.to_owned(),
            running: any_alive,
            profile: Some(handle.profile),
            primary_preview_url,
            services,
        }
    }

    /// Starts all services of `app` in topological `depends_on` order (`M1-T07`).
    /// If any downstream service fails to start or fails its readiness probe, all already-started
    /// upstream services are automatically terminated and rolled back (`TS-INT-05`).
    pub async fn start_app(
        &self,
        app: &AppRecord,
        manifest: &AppManifest,
        profile: EnvProfile,
        secrets: &SecretStore,
        wait_ready: bool,
        ready_timeout: Duration,
    ) -> Result<AppRuntimeStatus> {
        // If already running, return current status idempotently
        let current = self.status(&app.id).await;
        if current.running {
            return Ok(current);
        }
        // Clean up any stale half-exited handles before starting fresh
        let _ = self.stop_app(&app.id).await;

        let ordered_specs = manifest.normalized_services_in_start_order()?;
        let app_root = PathBuf::from(&app.path);
        let log_buf = self.logs_for_app(&app.id);
        let effective_node_dir = self.resolve_effective_node_bin_dir().await;

        // Run install step if `node_modules` is absent and an `install` command is specified
        for spec in &ordered_specs {
            let svc_dir = resolve_service_cwd(&app_root, spec);
            if let Some(ref install_cmd) = spec.install
                && !install_cmd.trim().is_empty()
                && !svc_dir.join("node_modules").exists()
            {
                log_buf.push(
                    &spec.name,
                    "stdout",
                    "info",
                    &format!("Running install command: {install_cmd}"),
                );
                run_one_shot_shell_command(
                    install_cmd,
                    &svc_dir,
                    effective_node_dir.as_deref(),
                    Duration::from_secs(180),
                )
                .await
                .with_context(|| {
                    format!(
                        "INSTALL_FAILED: dependency install failed for service '{}'",
                        spec.name
                    )
                })?;
            }
        }

        let mut started_handles: Vec<ActiveServiceHandle> = Vec::with_capacity(ordered_specs.len());
        let mut upstream_urls_by_name: HashMap<String, String> = HashMap::new();

        for spec in &ordered_specs {
            match self
                .launch_single_service(
                    app,
                    manifest,
                    spec,
                    profile,
                    secrets,
                    &upstream_urls_by_name,
                    &log_buf,
                    wait_ready,
                    ready_timeout,
                )
                .await
            {
                Ok(active) => {
                    if let Some(port) = active.info.upstream_port {
                        upstream_urls_by_name
                            .insert(spec.name.clone(), format!("http://127.0.0.1:{port}"));
                    }
                    started_handles.push(active);
                }
                Err(err) => {
                    log_buf.push(
                        &spec.name,
                        "stderr",
                        "error",
                        &format!(
                            "Service '{}' failed to start ({err:#}); rolling back {} upstream service(s)",
                            spec.name,
                            started_handles.len()
                        ),
                    );
                    terminate_service_list(&mut started_handles).await;
                    return Err(err);
                }
            }
        }

        {
            let mut guard = self.running_apps.lock().await;
            guard.insert(
                app.id.clone(),
                RunningAppHandle {
                    profile,
                    services: started_handles,
                },
            );
        }

        Ok(self.status(&app.id).await)
    }

    #[allow(clippy::too_many_arguments)]
    async fn launch_single_service(
        &self,
        app: &AppRecord,
        manifest: &AppManifest,
        spec: &ServiceSpec,
        profile: EnvProfile,
        secrets: &SecretStore,
        upstream_urls: &HashMap<String, String>,
        log_buf: &LogBuffer,
        wait_ready: bool,
        ready_timeout: Duration,
    ) -> Result<ActiveServiceHandle> {
        let app_root = PathBuf::from(&app.path);
        let svc_cwd = resolve_service_cwd(&app_root, spec);
        let upstream_port = match spec.kind {
            ServiceKind::Http => Some(match spec.fixed_port {
                Some(fp) => fp,
                None => allocate_free_loopback_port()?,
            }),
            ServiceKind::Worker => None,
        };

        let mut cmd = build_shell_command(&spec.dev);
        cmd.current_dir(&svc_cwd)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("HOST", "127.0.0.1")
            .env(
                "JOOY_ENV_PROFILE",
                match profile {
                    EnvProfile::Sandbox => "sandbox",
                    EnvProfile::Live => "live",
                },
            );

        if let Some(port) = upstream_port {
            let port_str = port.to_string();
            cmd.env("PORT", &port_str);
            cmd.env(&spec.port_env, &port_str);
        }

        for (dep_name, dep_url) in upstream_urls {
            let env_key = format!(
                "JOOY_SERVICE_{}_URL",
                dep_name
                    .chars()
                    .map(|c| if c.is_ascii_alphanumeric() {
                        c.to_ascii_uppercase()
                    } else {
                        '_'
                    })
                    .collect::<String>()
            );
            cmd.env(env_key, dep_url);
        }

        // Inject configured `[env]` defaults and secrets from `SecretStore`
        let secret_scope = secret_scope_key(&app.id, profile);
        for (key, contract) in &manifest.env {
            if let Ok(Some(val)) = secrets.get(&secret_scope, key) {
                cmd.env(key, val);
            } else if let Some(ref def) = contract.default {
                cmd.env(key, def);
            }
        }

        if let Some(node_dir) = self.resolve_effective_node_bin_dir().await {
            let merged_path = prepend_dir_to_path(&node_dir);
            cmd.env("PATH", merged_path);
        }

        let mut tree = ManagedProcessTree::spawn(cmd)
            .with_context(|| format!("spawn service '{}' (`{}`)", spec.name, spec.dev))?;
        let pid = tree.id();

        if let Some(stdout) = tree.take_stdout() {
            spawn_log_pump(stdout, spec.name.clone(), "stdout", log_buf.clone());
        }
        if let Some(stderr) = tree.take_stderr() {
            spawn_log_pump(stderr, spec.name.clone(), "stderr", log_buf.clone());
        }

        // Readiness verification
        match (spec.kind, upstream_port) {
            (ServiceKind::Http, Some(port)) if wait_ready => {
                let hc_path = spec.healthcheck.as_deref().unwrap_or("/");
                let hc_url = format!(
                    "http://127.0.0.1:{port}/{}",
                    hc_path.trim_start_matches('/')
                );
                wait_for_http_service_ready(&mut tree, &spec.name, &hc_url, ready_timeout).await?;
            }
            _ => {
                tokio::time::sleep(Duration::from_millis(120)).await;
                if let Some(status) = tree.try_wait()? {
                    let _ = tree.terminate_tree(Duration::from_millis(200)).await;
                    bail!(
                        "SERVICE_EXITED_EARLY: service '{}' exited immediately with {status}",
                        spec.name
                    );
                }
            }
        }

        // Start dedicated same-origin preview proxy for Primary / Secondary HTTP services
        let role_str = match spec.preview_role {
            PreviewRole::Primary => "primary",
            PreviewRole::Secondary => "secondary",
            PreviewRole::Api => "api",
            PreviewRole::None => "none",
        }
        .to_owned();

        let proxy = if let Some(port) = upstream_port
            && matches!(
                spec.preview_role,
                PreviewRole::Primary | PreviewRole::Secondary
            ) {
            let mut routes = Vec::new();
            let mut enable_local_storage = false;
            for pr in &spec.proxy_routes {
                if let Some(ref target_svc) = pr.target_service
                    && let Some(origin) = upstream_urls.get(target_svc)
                {
                    routes.push(SameOriginRoute {
                        path_prefix: pr.path_prefix.clone(),
                        target_origin: origin.clone(),
                    });
                }
                if pr.target_builtin.as_deref() == Some("object-storage") {
                    enable_local_storage = true;
                }
            }
            let storage_dir = app_root.join(".jooy").join("storage");
            if enable_local_storage {
                let _ = std::fs::create_dir_all(&storage_dir);
            }
            let log_sink_buf = log_buf.clone();
            let svc_name_for_sink = spec.name.clone();
            let proxy_cfg = PreviewProxyConfig {
                primary_upstream: format!("http://127.0.0.1:{port}"),
                routes,
                inject_script_source: DEFAULT_INJECT_SCRIPT.to_owned(),
                local_storage_dir: Some(storage_dir),
                on_client_log: Some(Arc::new(move |lvl, msg| {
                    let _ = log_sink_buf.push(&svc_name_for_sink, "browser", &lvl, &msg);
                })),
            };
            let _ = LOCAL_STORAGE_PREFIX;
            Some(start_preview_proxy("127.0.0.1:0".parse().unwrap(), proxy_cfg).await?)
        } else {
            None
        };

        let preview_url = proxy.as_ref().map(RunningPreviewProxy::base_url);
        log_buf.push(
            &spec.name,
            "stdout",
            "info",
            &format!(
                "Service '{}' ready (pid={:?}, upstream={:?}, preview={:?})",
                spec.name, pid, upstream_port, preview_url
            ),
        );

        Ok(ActiveServiceHandle {
            info: RunningServiceInfo {
                name: spec.name.clone(),
                kind: match spec.kind {
                    ServiceKind::Http => "http".to_owned(),
                    ServiceKind::Worker => "worker".to_owned(),
                },
                pid,
                upstream_port,
                preview_url,
                preview_role: role_str,
            },
            tree,
            proxy,
        })
    }

    pub async fn stop_app(&self, app_id: &str) -> Result<bool> {
        let removed = {
            let mut guard = self.running_apps.lock().await;
            guard.remove(app_id)
        };
        let Some(mut handle) = removed else {
            return Ok(false);
        };
        terminate_service_list(&mut handle.services).await;
        Ok(true)
    }

    pub async fn stop_all(&self) {
        let drained: Vec<RunningAppHandle> = {
            let mut guard = self.running_apps.lock().await;
            guard.drain().map(|(_, v)| v).collect()
        };
        for mut handle in drained {
            terminate_service_list(&mut handle.services).await;
        }
    }
}

pub fn secret_scope_key(app_id: &str, profile: EnvProfile) -> String {
    let p = match profile {
        EnvProfile::Sandbox => "sandbox",
        EnvProfile::Live => "live",
    };
    format!("{app_id}:{p}")
}

async fn terminate_service_list(services: &mut Vec<ActiveServiceHandle>) {
    // Stop in reverse topological order (dependents before upstreams)
    while let Some(mut active) = services.pop() {
        if let Some(proxy) = active.proxy.take() {
            proxy.stop();
        }
        let _ = active.tree.terminate_tree(Duration::from_millis(600)).await;
    }
}

fn spawn_log_pump<R>(reader: R, service_name: String, default_source: &'static str, buf: LogBuffer)
where
    R: tokio::io::AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut lines = BufReader::new(reader).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let (source, level) = classify_log_line(default_source, &line);
            buf.push(&service_name, source, level, &line);
        }
    });
}

fn classify_log_line<'a>(default_source: &'a str, line: &str) -> (&'a str, &'static str) {
    let source = if line.contains("[JOOY:MAIL]") || line.starts_with("[mail]") {
        "mail"
    } else if line.contains("[JOOY:WEBHOOK]") || line.starts_with("[webhook]") {
        "webhook"
    } else {
        default_source
    };

    let lower = line.to_ascii_lowercase();
    let level = if default_source == "stderr"
        || lower.contains("error")
        || lower.contains("exception")
        || lower.contains("fatal")
    {
        "error"
    } else if lower.contains("warn") {
        "warn"
    } else {
        "info"
    };
    (source, level)
}

async fn wait_for_http_service_ready(
    tree: &mut ManagedProcessTree,
    service_name: &str,
    url: &str,
    timeout: Duration,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_millis(600))
        .build()?;
    let deadline = Instant::now() + timeout;

    loop {
        if let Some(exit) = tree.try_wait()? {
            let _ = tree.terminate_tree(Duration::from_millis(200)).await;
            bail!(
                "SERVICE_CRASHED_ON_BOOT: service '{service_name}' exited with {exit} before becoming ready at {url}"
            );
        }

        if let Ok(resp) = client.get(url).send().await
            && resp.status().as_u16() < 500
        {
            return Ok(());
        }

        if Instant::now() >= deadline {
            let _ = tree.terminate_tree(Duration::from_millis(300)).await;
            bail!(
                "SERVICE_READY_TIMEOUT: timed out after {:?} waiting for service '{service_name}' at {url}",
                timeout
            );
        }
        tokio::time::sleep(Duration::from_millis(60)).await;
    }
}

fn resolve_service_cwd(app_root: &Path, spec: &ServiceSpec) -> PathBuf {
    match spec.cwd.as_deref() {
        Some(sub) if !sub.trim().is_empty() => app_root.join(sub),
        _ => app_root.to_path_buf(),
    }
}

fn build_shell_command(script: &str) -> Command {
    #[cfg(unix)]
    {
        let mut c = Command::new("sh");
        c.arg("-c").arg(script);
        c
    }
    #[cfg(windows)]
    {
        let mut c = Command::new("cmd.exe");
        c.args(["/C", script]);
        c
    }
}

async fn run_one_shot_shell_command(
    script: &str,
    cwd: &Path,
    node_bin_dir: Option<&Path>,
    timeout: Duration,
) -> Result<()> {
    let mut cmd = build_shell_command(script);
    cmd.current_dir(cwd)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(nd) = node_bin_dir {
        cmd.env("PATH", prepend_dir_to_path(nd));
    }
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .with_context(|| format!("command `{script}` timed out"))??;
    if !out.status.success() {
        bail!(
            "command `{script}` failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

fn prepend_dir_to_path(dir: &Path) -> std::ffi::OsString {
    let mut paths = vec![dir.to_path_buf()];
    if let Some(existing) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&existing));
    }
    std::env::join_paths(paths).unwrap_or_else(|_| dir.as_os_str().to_owned())
}

fn allocate_free_loopback_port() -> Result<u16> {
    let counter = next_port_counter();
    for _ in 0..400 {
        let candidate = counter.fetch_add(1, Ordering::Relaxed);
        if !(14_000..=30_500).contains(&candidate) {
            counter.store(14_000, Ordering::Relaxed);
            continue;
        }
        if let Ok(listener) = StdTcpListener::bind(("127.0.0.1", candidate)) {
            let port = listener.local_addr()?.port();
            drop(listener);
            return Ok(port);
        }
    }
    let listener =
        StdTcpListener::bind(("127.0.0.1", 0)).context("bind ephemeral loopback port")?;
    Ok(listener.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use jooy_runtime::{remove_dir_all_resilient, secrets::SecretBackendMode};

    use super::*;

    #[tokio::test]
    async fn ts_unit_06_ring_buffer_50k_concurrent_writes_monotonic_cursor_and_truncation_flag() {
        let redactor = SecretRedactor::new();
        let buf = LogBuffer::new(2_000, redactor);

        let mut tasks = Vec::new();
        for t in 0..10 {
            let b = buf.clone();
            tasks.push(tokio::spawn(async move {
                for i in 0..5_000 {
                    let fake_secret = format!("sk_{}_{}", "live", "SecretToken12345");
                    b.push(
                        "api",
                        "stdout",
                        "info",
                        &format!("task={t} seq={i} key={fake_secret}"),
                    );
                }
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }

        // Old cursor (100) was overwritten -> `truncated` MUST be true!
        let old_batch = buf.read(100, 50, &LogFilter::default());
        assert_eq!(old_batch.next_cursor, 50_000);
        assert!(
            old_batch.truncated,
            "evicted cursor must set truncated=true"
        );

        // Recent cursor (49_500) is still within the 2,000-entry window -> `truncated` MUST be false & 0 drops!
        let recent = buf.read(49_500, 1_000, &LogFilter::default());
        assert!(!recent.truncated);
        assert_eq!(recent.entries.len(), 500);
        assert_eq!(recent.entries.first().unwrap().cursor, 49_501);
        assert_eq!(recent.entries.last().unwrap().cursor, 50_000);
        assert!(
            !recent.entries[0].message.contains("SecretToken12345"),
            "SecretRedactor must scrub live tokens before storing in ring buffer"
        );
    }

    #[tokio::test]
    async fn ts_int_05_multi_service_dag_startup_failure_rollback_and_clean_stop() {
        let tmp = tempfile::tempdir().unwrap();
        let app_dir = tmp.path().join("shop");
        std::fs::create_dir_all(&app_dir).unwrap();

        // Write pure zero-dependency Node scripts for `api`, `storefront`, and `worker`
        std::fs::write(
            app_dir.join("api.mjs"),
            r#"import http from "node:http";
const port = Number(process.env.PORT);
http.createServer((req, res) => {
  res.writeHead(200, { "content-type": "application/json" });
  res.end(JSON.stringify({ service: "api", url: req.url }));
}).listen(port, "127.0.0.1", () => console.log("api ready on " + port));
"#,
        )
        .unwrap();

        std::fs::write(
            app_dir.join("storefront.mjs"),
            r#"import http from "node:http";
const port = Number(process.env.PORT);
const apiUrl = process.env.JOOY_SERVICE_API_URL || "missing";
http.createServer((req, res) => {
  res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
  res.end(`<html><head><title>Store</title></head><body><h1 data-jooy-loc="storefront.mjs:6:10">API=${apiUrl}</h1></body></html>`);
}).listen(port, "127.0.0.1", () => console.log("storefront ready"));
"#,
        )
        .unwrap();

        std::fs::write(
            app_dir.join("worker.mjs"),
            r#"console.log("[JOOY:MAIL] worker booted"); setInterval(() => {}, 5000);"#,
        )
        .unwrap();

        let good_manifest = AppManifest::parse_toml(
            r#"
id = "app_shop"
template = "custom"

[[services]]
name = "storefront"
kind = "http"
dev = "node storefront.mjs"
depends_on = ["api"]
preview_role = "primary"
proxy_routes = [{ path_prefix = "/api", target_service = "api" }]

[[services]]
name = "worker"
kind = "worker"
dev = "node worker.mjs"
depends_on = ["api"]
preview_role = "none"

[[services]]
name = "api"
kind = "http"
dev = "node api.mjs"
healthcheck = "/health"
preview_role = "api"
"#,
        )
        .unwrap();

        let rec = AppRecord {
            id: "app_shop".to_owned(),
            slug: "shop".to_owned(),
            name: "Shop".to_owned(),
            path: app_dir.to_string_lossy().into_owned(),
            template: "custom".to_owned(),
            pack: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        };

        let redactor = SecretRedactor::new();
        let secrets = SecretStore::new(
            tmp.path().join("home"),
            SecretBackendMode::FileUnencrypted0600,
            redactor.clone(),
        );
        let runner = ServiceRunner::new(redactor, None);

        // 1. Happy path: 3-service DAG (`api` -> `storefront` + `worker`)
        let status = runner
            .start_app(
                &rec,
                &good_manifest,
                EnvProfile::Sandbox,
                &secrets,
                true,
                Duration::from_secs(10),
            )
            .await
            .unwrap();
        assert!(status.running);
        assert_eq!(status.services.len(), 3);
        let preview_url = status.primary_preview_url.unwrap();

        // Same-origin `/api/orders` through storefront's preview proxy MUST hit `api.mjs`!
        let client = reqwest::Client::new();
        let api_json: serde_json::Value = client
            .get(format!("{preview_url}/api/orders"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(api_json["service"], "api");

        runner.stop_app(&rec.id).await.unwrap();
        assert!(!runner.status(&rec.id).await.running);

        // 2. Failure rollback path: `api` starts fine on a known fixed port, `broken-web` crashes -> `api` MUST be rolled back!
        let probe_port = allocate_free_loopback_port().unwrap();
        std::fs::write(app_dir.join("broken.mjs"), "process.exit(1);\n").unwrap();
        let failing_manifest = AppManifest::parse_toml(&format!(
            r#"
id = "app_shop"
template = "custom"

[[services]]
name = "api"
kind = "http"
fixed_port = {probe_port}
dev = "node api.mjs"
preview_role = "api"

[[services]]
name = "broken-web"
kind = "http"
dev = "node broken.mjs"
depends_on = ["api"]
preview_role = "primary"
"#
        ))
        .unwrap();

        let err = runner
            .start_app(
                &rec,
                &failing_manifest,
                EnvProfile::Sandbox,
                &secrets,
                true,
                Duration::from_secs(10),
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("SERVICE_CRASHED_ON_BOOT"));
        assert!(!runner.status(&rec.id).await.running);

        // Verify `api`'s port was released (`api` process tree rolled back) and directory deletes cleanly!
        let unreachable = client
            .get(format!("http://127.0.0.1:{probe_port}/health"))
            .send()
            .await;
        assert!(
            unreachable.is_err(),
            "upstream service `api` must be terminated when downstream `broken-web` fails"
        );

        remove_dir_all_resilient(&app_dir)
            .await
            .expect("directory must delete immediately with zero leaked process handles");
    }
}
