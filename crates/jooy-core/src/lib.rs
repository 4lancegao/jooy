//! Core headless engine for Jooy (`M1-T03`..`M1-T11`):
//! - `db`: WAL SQLite persistence (`CoreDb`) & atomic online SQLite backup
//! - `manifest`: `.jooy/app.toml` single & multi-service e-commerce manifest parser
//! - `templates`: Built-in `react-vite`, `nextjs`, and `minimal-node` templates + `AGENTS.md`
//! - `apps`: Application lifecycle (`create`, `import`, `list`, `get`, `delete`)
//! - `runner`: Multi-service DAG process orchestrator, same-origin preview proxy wiring & ring-buffer log store
//! - `vcs`: Vendored `git2` version engine with dirty-worktree `workspace-autosave` & WAL DB snapshot restore
//! - `checks`: Pluggable static & security check pipeline (`bundle-secrets` + `typecheck`)

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use jooy_integrations::{
    AppContext, CheckProvider, ComposeExportReport, ComposeServiceInput, DatabaseProvider,
    DiagnosticProblem, DockerComposeExporter, SqliteLocalDatabaseProvider, StateSnapshotRef,
};
use jooy_preview::{
    CompactDomSnapshot, extract_compact_dom_snapshot,
    screenshot::{capture_loopback_screenshot_png, discover_headless_browser},
};
use jooy_runtime::{
    bootstrap::{ResolvedNodeRuntime, detect_node_runtime},
    pnpm::resolve_pnpm_store_dir,
    secrets::{SecretBackendMode, SecretRedactor, SecretStore},
};
use jooy_types::{AppSummary, EnvProfile, EnvVarSchemaItem};
use serde::{Deserialize, Serialize};
use url::Url;

pub mod apps;
pub mod checks;
pub mod db;
pub mod fs_sandbox;
pub mod manifest;
pub mod runner;
pub mod templates;
pub mod vcs;

use apps::AppManager;
use checks::{BundleSecretsCheckProvider, CheckRegistry};
use db::{AppRecord, CoreDb};
use manifest::AppManifest;
use runner::{AppRuntimeStatus, LogFilter, LogReadBatch, ServiceRunner, secret_scope_key};
use vcs::{CommitInfo, RevertOutcome};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorCheckItem {
    pub name: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DoctorReport {
    pub healthy: bool,
    pub checks: Vec<DoctorCheckItem>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ComponentSelectionInfo {
    pub app_id: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub tag: Option<String>,
    pub snippet: Option<String>,
    pub updated_at_ms: i64,
}

/// Unified domain facade coordinating persistence, runtime secrets, multi-service execution,
/// version control, preview snapshots/screenshots, and static checks.
#[derive(Clone)]
pub struct CoreEngine {
    jooy_home: PathBuf,
    db: CoreDb,
    apps: AppManager,
    runner: ServiceRunner,
    secrets: SecretStore,
    redactor: SecretRedactor,
    selections: Arc<Mutex<HashMap<String, ComponentSelectionInfo>>>,
}

impl CoreEngine {
    pub fn open(jooy_home: PathBuf, workspace_root: PathBuf) -> Result<Self> {
        let db = CoreDb::open(&jooy_home.join("jooy.sqlite"))?;
        let redactor = SecretRedactor::new();
        let backend_mode = select_secret_backend_mode(&jooy_home);
        let secrets = SecretStore::new(jooy_home.clone(), backend_mode, redactor.clone());
        let apps = AppManager::new(db.clone(), workspace_root);
        let runner = ServiceRunner::new(redactor.clone(), None).with_jooy_home(jooy_home.clone());

        Ok(Self {
            jooy_home,
            db,
            apps,
            runner,
            secrets,
            redactor,
            selections: Arc::new(Mutex::new(HashMap::new())),
        })
    }

    pub fn db(&self) -> &CoreDb {
        &self.db
    }

    pub fn set_selection(&self, sel: ComponentSelectionInfo) {
        self.selections
            .lock()
            .unwrap()
            .insert(sel.app_id.clone(), sel);
    }

    pub fn get_selection(&self, app_id: &str) -> Option<ComponentSelectionInfo> {
        self.selections.lock().unwrap().get(app_id).cloned()
    }

    pub fn jooy_home(&self) -> &Path {
        &self.jooy_home
    }

    pub fn apps(&self) -> &AppManager {
        &self.apps
    }

    pub fn runner(&self) -> &ServiceRunner {
        &self.runner
    }

    pub fn secrets(&self) -> &SecretStore {
        &self.secrets
    }

    pub fn redactor(&self) -> &SecretRedactor {
        &self.redactor
    }

    pub async fn list_app_summaries(&self) -> Result<Vec<AppSummary>> {
        let records = self.apps.list_apps()?;
        let mut out = Vec::with_capacity(records.len());
        for rec in records {
            let rt = self.runner.status(&rec.id).await;
            out.push(AppSummary {
                id: rec.id,
                slug: rec.slug,
                name: rec.name,
                path: rec.path,
                status: if rt.running {
                    "running".to_owned()
                } else {
                    "stopped".to_owned()
                },
                primary_preview_url: rt.primary_preview_url,
            });
        }
        Ok(out)
    }

    pub async fn resolve_app(&self, id_or_slug: &str) -> Result<(AppRecord, AppManifest)> {
        self.apps.get_app(id_or_slug)
    }

    pub async fn delete_app_safely(&self, id_or_slug: &str, purge: bool) -> Result<AppRecord> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        // Always stop running services first so Windows file handles are released before directory purge!
        let _ = self.runner.stop_app(&rec.id).await;
        self.apps.delete_app(&rec.id, purge).await
    }

    pub fn read_logs(
        &self,
        app_id: &str,
        since_cursor: u64,
        limit: usize,
        filter: &LogFilter,
    ) -> LogReadBatch {
        self.runner
            .logs_for_app(app_id)
            .read(since_cursor, limit, filter)
    }

    pub async fn check_problems(&self, id_or_slug: &str) -> Result<Vec<DiagnosticProblem>> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        let node = detect_node_runtime(&self.jooy_home, None)
            .await
            .map(|r| r.node_bin);
        let registry = CheckRegistry::with_builtins(node);
        registry
            .run_all(&AppContext {
                app_id: rec.id,
                root_dir: rec.path,
            })
            .await
    }

    /// Mandatory pre-deploy gate (`M5-T03` / `TS-E2E-07`): scans source and built client bundles
    /// via `BundleSecretsCheckProvider` and blocks deployment immediately if any secret leak exists.
    pub async fn enforce_pre_deploy_bundle_secrets(&self, id_or_slug: &str) -> Result<()> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        let scanner = BundleSecretsCheckProvider::new();
        let leaks = scanner
            .run(&AppContext {
                app_id: rec.id,
                root_dir: rec.path,
            })
            .await?;
        if let Some(first) = leaks.first() {
            let loc = match (&first.file, first.line) {
                (Some(f), Some(l)) => format!("{f}:{l}"),
                (Some(f), None) => f.clone(),
                _ => rec.slug,
            };
            bail!(
                "BUNDLE_SECRETS_DETECTED: deployment blocked due to {} secret leak(s) (first at {}: [{}] {})",
                leaks.len(),
                loc,
                first.code.as_deref().unwrap_or("SECRET"),
                first.message
            );
        }
        Ok(())
    }

    /// Exports multi-service (`http` + `worker`) `Dockerfile` + `docker-compose.yml` from `.jooy/app.toml` (`M5-T02`).
    pub fn export_docker_compose(&self, id_or_slug: &str) -> Result<ComposeExportReport> {
        let (rec, manifest) = self.apps.get_app(id_or_slug)?;
        let ordered = manifest.normalized_services_in_start_order()?;
        let env_keys: Vec<String> = manifest.env.keys().cloned().collect();

        let mut next_port: u16 = 3000;
        let services: Vec<ComposeServiceInput> = ordered
            .into_iter()
            .map(|svc| {
                let is_worker = svc.kind == manifest::ServiceKind::Worker;
                let assigned_port = if is_worker {
                    None
                } else {
                    let p = svc.fixed_port.unwrap_or(next_port);
                    next_port = p.saturating_add(1);
                    Some(p)
                };
                ComposeServiceInput {
                    name: svc.name,
                    kind: if is_worker {
                        "worker".to_owned()
                    } else {
                        "http".to_owned()
                    },
                    command: svc.dev,
                    cwd: svc.cwd,
                    port: assigned_port,
                    health_path: svc.healthcheck,
                    depends_on: svc.depends_on,
                    env_keys: env_keys.clone(),
                }
            })
            .collect();

        let exporter = DockerComposeExporter { services };
        exporter.export_to_dir(Path::new(&rec.path), &rec.slug)
    }

    /// Resolves a global integration token (e.g. `"github"`, `"vercel"`) from environment or `SecretStore`.
    pub fn resolve_integration_token(&self, provider: &str, env_var: &str) -> Option<String> {
        if let Ok(val) = std::env::var(env_var)
            && !val.trim().is_empty()
        {
            return Some(val.trim().to_owned());
        }
        self.secrets
            .get("provider", &provider.to_ascii_lowercase())
            .ok()
            .flatten()
            .filter(|s| !s.trim().is_empty())
    }

    pub async fn capture_dom_snapshot(
        &self,
        id_or_slug: &str,
        route_path: Option<&str>,
    ) -> Result<CompactDomSnapshot> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        let rt: AppRuntimeStatus = self.runner.status(&rec.id).await;
        let base_url = rt.primary_preview_url.ok_or_else(|| {
            anyhow::anyhow!(
                "APP_NOT_RUNNING: application '{}' is not running; start it with `jooy run {}` first",
                rec.slug,
                rec.slug
            )
        })?;
        let suffix = route_path.unwrap_or("/");
        let target_url = format!(
            "{}/{}",
            base_url.trim_end_matches('/'),
            suffix.trim_start_matches('/')
        );
        let html = reqwest::get(&target_url)
            .await
            .with_context(|| format!("fetch preview HTML from {target_url}"))?
            .text()
            .await?;
        Ok(extract_compact_dom_snapshot(&html, &target_url))
    }

    pub async fn capture_screenshot(
        &self,
        id_or_slug: &str,
        route_path: Option<&str>,
        viewport: (u32, u32),
        output_path: Option<&Path>,
    ) -> Result<(PathBuf, u64)> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        let rt = self.runner.status(&rec.id).await;
        let base_url = rt.primary_preview_url.ok_or_else(|| {
            anyhow::anyhow!(
                "APP_NOT_RUNNING: application '{}' is not running; start it with `jooy run {}` first",
                rec.slug,
                rec.slug
            )
        })?;
        let browser = discover_headless_browser().ok_or_else(|| {
            anyhow::anyhow!(
                "BROWSER_NOT_AVAILABLE: no headless Chromium/Chrome/Edge binary found; use `jooy snapshot` for DOM inspection or run `jooy doctor`"
            )
        })?;

        let suffix = route_path.unwrap_or("/");
        let target = Url::parse(&format!(
            "{}/{}",
            base_url.trim_end_matches('/'),
            suffix.trim_start_matches('/')
        ))?;

        let shots_dir = self.jooy_home.join("screenshots");
        std::fs::create_dir_all(&shots_dir)?;
        let dest = match output_path {
            Some(p) => {
                if let Some(parent) = p.parent()
                    && !parent.as_os_str().is_empty()
                {
                    std::fs::create_dir_all(parent)?;
                }
                p.to_path_buf()
            }
            None => shots_dir.join(format!("{}-{}.png", rec.slug, db::now_ms())),
        };

        let work_tmp = tempfile::tempdir()?;
        let _elapsed =
            capture_loopback_screenshot_png(&browser, &target, viewport, &dest, work_tmp.path())
                .await?;
        let bytes_len = std::fs::metadata(&dest)?.len();
        Ok((dest, bytes_len))
    }

    pub async fn checkpoint_app(
        &self,
        id_or_slug: &str,
        message: &str,
        actor: &str,
    ) -> Result<Option<String>> {
        self.checkpoint_app_with_metadata(id_or_slug, message, actor, None, None)
            .await
    }

    pub async fn checkpoint_app_with_metadata(
        &self,
        id_or_slug: &str,
        message: &str,
        actor: &str,
        turn_id: Option<&str>,
        pi_entry_id: Option<&str>,
    ) -> Result<Option<String>> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        let app_dir = PathBuf::from(&rec.path);
        let db_provider = SqliteLocalDatabaseProvider::default();
        let snap = db_provider
            .snapshot(&AppContext {
                app_id: rec.id.clone(),
                root_dir: rec.path.clone(),
            })
            .await?;
        let snap_str = snap.as_ref().map(|s| s.0.as_str());

        let sha_opt = vcs::create_checkpoint(&app_dir, message, actor, turn_id, snap_str)?;
        if let Some(ref sha) = sha_opt {
            self.db
                .record_version(&rec.id, sha, actor, turn_id, message, snap_str, pi_entry_id)?;
            let _ = vcs::prune_snapshots_lru(&app_dir, 25);
        }
        Ok(sha_opt)
    }

    /// Reverts code via `git2` (auto-saving dirty files first!) AND if a DB snapshot is linked to
    /// the target commit, automatically pauses running services, restores the SQLite snapshot cleanly,
    /// and restarts services (`M1-T08` / `TS-INT-06`).
    pub async fn revert_app(
        &self,
        id_or_slug: &str,
        target_rev: &str,
        actor: &str,
    ) -> Result<(RevertOutcome, bool)> {
        let (rec, manifest) = self.apps.get_app(id_or_slug)?;
        let app_dir = PathBuf::from(&rec.path);

        let prev_status = self.runner.status(&rec.id).await;
        let was_running = prev_status.running;
        let active_profile = prev_status.profile.unwrap_or(EnvProfile::Sandbox);

        let outcome = vcs::revert_to_revision(&app_dir, target_rev, actor)?;
        if let Some(ref auto_sha) = outcome.autosave_commit {
            let _ = self.db.record_version(
                &rec.id,
                auto_sha,
                "workspace-autosave",
                None,
                "Autosave dirty workspace (pre-revert)",
                None,
                None,
            );
        }

        let snap_ref_opt = self
            .db
            .find_snapshot_for_commit(&rec.id, &outcome.target_commit)?;
        let mut db_restored = false;

        if let Some(ref snap_rel) = snap_ref_opt {
            if was_running {
                let _ = self.runner.stop_app(&rec.id).await;
            }
            let db_provider = SqliteLocalDatabaseProvider::default();
            db_provider
                .restore(
                    &AppContext {
                        app_id: rec.id.clone(),
                        root_dir: rec.path.clone(),
                    },
                    &StateSnapshotRef(snap_rel.clone()),
                )
                .await?;
            db_restored = true;
            if was_running {
                let _ = self
                    .runner
                    .start_app(
                        &rec,
                        &manifest,
                        active_profile,
                        &self.secrets,
                        true,
                        std::time::Duration::from_secs(20),
                    )
                    .await?;
            }
        }

        self.db.record_version(
            &rec.id,
            &outcome.revert_commit,
            actor,
            None,
            &format!(
                "Revert to {}",
                &outcome.target_commit[..7.min(outcome.target_commit.len())]
            ),
            snap_ref_opt.as_deref(),
            None,
        )?;

        Ok((outcome, db_restored))
    }

    pub fn list_commits(&self, id_or_slug: &str, limit: usize) -> Result<Vec<CommitInfo>> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        vcs::list_commits(Path::new(&rec.path), limit)
    }

    pub fn diff_app(
        &self,
        id_or_slug: &str,
        from_rev: Option<&str>,
        to_rev: Option<&str>,
    ) -> Result<String> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        vcs::unified_diff(Path::new(&rec.path), from_rev, to_rev)
    }

    pub fn env_schema(
        &self,
        id_or_slug: &str,
        profile: EnvProfile,
    ) -> Result<(String, Vec<EnvVarSchemaItem>)> {
        let (rec, manifest) = self.apps.get_app(id_or_slug)?;
        let scope = secret_scope_key(&rec.id, profile);
        let mut items = Vec::new();
        for (key, contract) in &manifest.env {
            if !contract.profiles.is_empty() && !contract.profiles.contains(&profile) {
                continue;
            }
            let is_configured = self.secrets.get(&scope, key).ok().flatten().is_some()
                || contract.default.is_some();
            items.push(EnvVarSchemaItem {
                key: key.clone(),
                required: contract.required,
                secret: contract.secret,
                is_configured,
                description: contract.description.clone(),
            });
        }
        Ok((rec.id, items))
    }

    pub fn set_env_secret(
        &self,
        id_or_slug: &str,
        key: &str,
        value: &str,
        profile: EnvProfile,
    ) -> Result<()> {
        let (rec, manifest) = self.apps.get_app(id_or_slug)?;
        if key.trim().is_empty() {
            bail!("INVALID_ENV_KEY: environment variable key cannot be empty");
        }
        // Global safety net (`TS-E2E-07`): NEVER allow a live secret (`sk_live_*`) into Sandbox even if manifest omitted `validator_prefix`!
        if profile == EnvProfile::Sandbox && value.trim().starts_with("sk_live_") {
            bail!(
                "ENV_PREFIX_VIOLATION: refusing to store a live Stripe secret key ('sk_live_*') in Sandbox profile"
            );
        }
        manifest.validate_env_value(key, profile, value)?;
        let scope = secret_scope_key(&rec.id, profile);
        self.secrets.set(&scope, key, value)
    }

    pub async fn doctor(&self) -> DoctorReport {
        let mut checks = Vec::new();
        let mut warnings = Vec::new();
        let mut healthy = true;

        // 1. Node 22+ runtime check
        match detect_node_runtime(&self.jooy_home, None).await {
            Some(ResolvedNodeRuntime {
                node_bin,
                version,
                source,
            }) => {
                checks.push(DoctorCheckItem {
                    name: "node_runtime".to_owned(),
                    status: "ok".to_owned(),
                    detail: format!("{version} ({source:?} at {})", node_bin.display()),
                });
            }
            None => {
                healthy = false;
                checks.push(DoctorCheckItem {
                    name: "node_runtime".to_owned(),
                    status: "missing".to_owned(),
                    detail: "Node.js >= 22.19.0 not found; run `jooy doctor --fix` to bootstrap managed runtime.".to_owned(),
                });
            }
        }

        // 2. Embedded vendored git2 check (always ready without system git!)
        checks.push(DoctorCheckItem {
            name: "embedded_git2".to_owned(),
            status: "ok".to_owned(),
            detail: "vendored libgit2 active (zero system git dependency)".to_owned(),
        });

        // 3. Volume-local pnpm-store check
        let pnpm_store = resolve_pnpm_store_dir(&self.jooy_home, self.apps.workspace_root());
        checks.push(DoctorCheckItem {
            name: "pnpm_store".to_owned(),
            status: "ok".to_owned(),
            detail: pnpm_store.to_string_lossy().into_owned(),
        });

        // 4. Headless screenshot browser check
        match discover_headless_browser() {
            Some(bin) => {
                checks.push(DoctorCheckItem {
                    name: "headless_browser".to_owned(),
                    status: "ok".to_owned(),
                    detail: bin.to_string_lossy().into_owned(),
                });
            }
            None => {
                warnings.push(
                    "No local Chromium/Chrome/Edge detected for PNG screenshots; `jooy snapshot` (A11y DOM snapshot) remains available.".to_owned(),
                );
                checks.push(DoctorCheckItem {
                    name: "headless_browser".to_owned(),
                    status: "degraded".to_owned(),
                    detail: "absent (DOM snapshot fallback active)".to_owned(),
                });
            }
        }

        // 5. Secret store backend & honest Linux headless warning (`P0-7` / `TS-INT-09`)
        if let Some(sec_warn) = self.secrets.security_warning() {
            warnings.push(sec_warn.to_owned());
        }
        checks.push(DoctorCheckItem {
            name: "secret_store".to_owned(),
            status: "ok".to_owned(),
            detail: format!("mode={:?}", self.secrets.mode()),
        });

        DoctorReport {
            healthy,
            checks,
            warnings,
        }
    }
}

fn select_secret_backend_mode(jooy_home: &Path) -> SecretBackendMode {
    if let Ok(explicit) = std::env::var("JOOY_SECRET_BACKEND") {
        match explicit.trim() {
            "os_keychain" => return SecretBackendMode::OsKeychain,
            "encrypted_vault" => return SecretBackendMode::EncryptedVault,
            "file_unencrypted_0600" | "file-unencrypted-0600" => {
                return SecretBackendMode::FileUnencrypted0600;
            }
            _ => {}
        }
    }
    if std::env::var("JOOY_VAULT_PASSPHRASE")
        .ok()
        .is_some_and(|v| !v.is_empty())
        || jooy_home.join("vault.enc.json").is_file()
    {
        return SecretBackendMode::EncryptedVault;
    }
    // In custom `JOOY_HOME` sandboxes (CI / isolated in-process or CLI E2E tests) or headless Linux
    // without D-Bus, avoid polluting or blocking on interactive OS Keychain modal dialogs.
    if std::env::var_os("JOOY_HOME").is_some()
        || jooy_runtime::jooy_home().ok().as_deref() != Some(jooy_home)
    {
        return SecretBackendMode::FileUnencrypted0600;
    }
    #[cfg(target_os = "linux")]
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
        return SecretBackendMode::FileUnencrypted0600;
    }
    SecretBackendMode::OsKeychain
}

/// Legacy M0 compatibility alias retained for incremental migrations.
pub type WorkspaceStore = CoreEngine;
