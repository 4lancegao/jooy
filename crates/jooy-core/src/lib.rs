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
    AppContext, CheckProvider, CloudflareQuickTunnelProvider, ComposeExportReport,
    ComposeServiceInput, DatabaseProvider, DiagnosticProblem, DockerComposeExporter,
    GenericHmacWebhookSimulator, ShopifyWebhookSimulator, SqliteLocalDatabaseProvider,
    StateSnapshotRef, StripeWebhookSimulator, TunnelProvider, WebhookSimulator,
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
pub mod commerce_checks;
pub mod db;
pub mod fs_sandbox;
pub mod manifest;
pub mod packs;
pub mod runner;
pub mod templates;
pub mod vcs;

use apps::AppManager;
use checks::{BundleSecretsCheckProvider, CheckRegistry};
use commerce_checks::{
    CommerceJourneyReport, CommerceSecurityCheckProvider, SeoJsonLdCheckProvider,
    execute_commerce_funnel_journey, is_commerce_enabled_manifest,
};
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookDeliveryLogItem {
    pub event_id: String,
    pub provider: String,
    pub event_type: String,
    pub target_url: String,
    pub status_code: u16,
    pub duration_ms: u64,
    pub response_preview: String,
    pub timestamp_ms: i64,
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
    webhook_logs: Arc<Mutex<HashMap<String, Vec<WebhookDeliveryLogItem>>>>,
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
            webhook_logs: Arc::new(Mutex::new(HashMap::new())),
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
        let (rec, manifest) = self.apps.get_app(id_or_slug)?;
        let node = detect_node_runtime(&self.jooy_home, None)
            .await
            .map(|r| r.node_bin);
        let mut registry = CheckRegistry::with_builtins(node);

        if is_commerce_enabled_manifest(&manifest) {
            let rt = self.runner.status(&rec.id).await;
            let live_sf = rt.primary_preview_url.clone();
            let live_api = rt
                .services
                .iter()
                .find(|s| s.name == "api" || s.preview_role == "api")
                .and_then(|s| s.upstream_port)
                .map(|p| format!("http://127.0.0.1:{p}"))
                .or_else(|| live_sf.clone());
            let wh_secret = self.resolve_app_env_or_default(
                &rec.id,
                &manifest,
                "STRIPE_WEBHOOK_SECRET",
                EnvProfile::Sandbox,
                "jooy_sandbox_stripe_hmac",
            );

            registry.register(Arc::new(SeoJsonLdCheckProvider {
                live_storefront_url: live_sf.clone(),
            }));
            registry.register(Arc::new(CommerceSecurityCheckProvider {
                live_storefront_url: live_sf,
                live_api_url: live_api,
                stripe_webhook_secret: wh_secret,
            }));
        }

        registry
            .run_all(&AppContext {
                app_id: rec.id,
                root_dir: rec.path,
            })
            .await
    }

    pub fn resolve_app_env_or_default(
        &self,
        app_id: &str,
        manifest: &AppManifest,
        key: &str,
        profile: EnvProfile,
        fallback: &str,
    ) -> String {
        let scope = secret_scope_key(app_id, profile);
        if let Ok(Some(val)) = self.secrets.get(&scope, key)
            && !val.trim().is_empty()
        {
            return val;
        }
        manifest
            .env
            .get(key)
            .and_then(|c| c.default.clone())
            .unwrap_or_else(|| fallback.to_owned())
    }

    /// Triggers a cryptographically-signed local sandbox webhook (`Stripe`, `Shopify`, or `Generic HMAC`)
    /// against the running application service and records the delivery report (`M6-T03` / `TS-E2E-08`).
    pub async fn trigger_webhook(
        &self,
        id_or_slug: &str,
        provider: &str,
        event_type: &str,
        event_id: Option<&str>,
        payload_overrides: Option<serde_json::Value>,
    ) -> Result<WebhookDeliveryLogItem> {
        let (rec, manifest) = self.apps.get_app(id_or_slug)?;
        let rt = self.runner.status(&rec.id).await;
        if !rt.running {
            bail!(
                "APP_NOT_RUNNING: application '{}' is not running; start it with `jooy run {}` before triggering webhooks",
                rec.slug,
                rec.slug
            );
        }

        let prov_norm = provider.trim().to_ascii_lowercase();
        let declared_wh = manifest.webhooks.iter().find(|w| {
            w.provider.eq_ignore_ascii_case(&prov_norm) || w.name.eq_ignore_ascii_case(&prov_norm)
        });

        let (service_name, wh_path) = match declared_wh {
            Some(w) => (w.service.as_str(), w.path.as_str()),
            None => (
                "api",
                match prov_norm.as_str() {
                    "shopify" => "/webhooks/shopify",
                    _ => "/webhooks/stripe",
                },
            ),
        };

        let base_origin = rt
            .services
            .iter()
            .find(|s| s.name == service_name)
            .and_then(|s| s.upstream_port)
            .map(|p| format!("http://127.0.0.1:{p}"))
            .or_else(|| {
                rt.services
                    .iter()
                    .find_map(|s| s.upstream_port.map(|p| format!("http://127.0.0.1:{p}")))
            })
            .or(rt.primary_preview_url)
            .ok_or_else(|| anyhow::anyhow!("APP_NOT_RUNNING: no active HTTP service port found"))?;

        let target_str = format!(
            "{}/{}",
            base_origin.trim_end_matches('/'),
            wh_path.trim_start_matches('/')
        );
        let target_url = Url::parse(&target_str)?;

        let mut overrides = match payload_overrides {
            Some(serde_json::Value::Object(map)) => serde_json::Value::Object(map),
            _ => serde_json::json!({}),
        };
        if let Some(eid) = event_id
            && !eid.trim().is_empty()
            && let Some(obj) = overrides.as_object_mut()
        {
            obj.insert(
                "event_id".to_owned(),
                serde_json::Value::String(eid.trim().to_owned()),
            );
        }

        let report = match prov_norm.as_str() {
            "stripe" => {
                let secret = self.resolve_app_env_or_default(
                    &rec.id,
                    &manifest,
                    "STRIPE_WEBHOOK_SECRET",
                    EnvProfile::Sandbox,
                    "jooy_sandbox_stripe_hmac",
                );
                StripeWebhookSimulator::default()
                    .trigger(&target_url, event_type, overrides, &secret)
                    .await?
            }
            "shopify" => {
                let secret = self.resolve_app_env_or_default(
                    &rec.id,
                    &manifest,
                    "SHOPIFY_WEBHOOK_SECRET",
                    EnvProfile::Sandbox,
                    "jooy_sandbox_shopify_hmac",
                );
                ShopifyWebhookSimulator::default()
                    .trigger(&target_url, event_type, overrides, &secret)
                    .await?
            }
            _ => {
                let secret = self.resolve_app_env_or_default(
                    &rec.id,
                    &manifest,
                    "WEBHOOK_SECRET",
                    EnvProfile::Sandbox,
                    "whsec_jooy_generic_secret",
                );
                GenericHmacWebhookSimulator::default()
                    .trigger(&target_url, event_type, overrides, &secret)
                    .await?
            }
        };

        let item = WebhookDeliveryLogItem {
            event_id: report.event_id,
            provider: prov_norm,
            event_type: event_type.to_owned(),
            target_url: target_str,
            status_code: report.status_code,
            duration_ms: report.duration_ms,
            response_preview: report.response_preview,
            timestamp_ms: db::now_ms(),
        };

        self.runner.logs_for_app(&rec.id).push(
            service_name,
            "webhook",
            if (200..300).contains(&item.status_code) {
                "info"
            } else {
                "error"
            },
            &format!(
                "[JOOY:WEBHOOK] {} {} ({}) -> HTTP {} ({}ms)",
                item.provider, item.event_type, item.event_id, item.status_code, item.duration_ms
            ),
        );

        let mut guard = self.webhook_logs.lock().unwrap();
        let entries = guard.entry(rec.id).or_default();
        entries.push(item.clone());
        if entries.len() > 500 {
            let drain_cnt = entries.len() - 500;
            entries.drain(0..drain_cnt);
        }
        Ok(item)
    }

    pub fn list_webhook_logs(
        &self,
        id_or_slug: &str,
        limit: usize,
    ) -> Result<(String, Vec<WebhookDeliveryLogItem>)> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        let guard = self.webhook_logs.lock().unwrap();
        let items = guard
            .get(&rec.id)
            .map(|v| {
                let take_n = limit.min(v.len());
                v[v.len() - take_n..].to_vec()
            })
            .unwrap_or_default();
        Ok((rec.id, items))
    }

    /// Runs `db_migrate` or `db_seed` (`jooy db migrate|seed <app>`) (`M6-T02`).
    pub async fn run_database_lifecycle(&self, id_or_slug: &str, action: &str) -> Result<String> {
        let (rec, manifest) = self.apps.get_app(id_or_slug)?;
        let app_dir = PathBuf::from(&rec.path);
        let currency = self.resolve_app_env_or_default(
            &rec.id,
            &manifest,
            "NEXT_PUBLIC_STORE_CURRENCY",
            EnvProfile::Sandbox,
            "USD",
        );

        match action {
            "migrate" => {
                packs::migrate_commerce_database_native(&app_dir)?;
                Ok(format!("Database schema migrated for '{}'", rec.slug))
            }
            "seed" => {
                let count = packs::seed_commerce_database_native(&app_dir, &currency)?;
                Ok(format!(
                    "Seeded {count} multi-variant SKUs ({currency}) and local product media for '{}'",
                    rec.slug
                ))
            }
            other => bail!(
                "INVALID_DB_ACTION: unsupported db action '{other}' (expected 'migrate' or 'seed')"
            ),
        }
    }

    /// Opens an temporary HTTPS sandbox tunnel (`CloudflareQuickTunnelProvider`) for a running service (`M6-T04`).
    pub async fn open_sandbox_tunnel(
        &self,
        id_or_slug: &str,
        service_name: Option<&str>,
    ) -> Result<(String, u16, String)> {
        let (rec, _) = self.apps.get_app(id_or_slug)?;
        let rt = self.runner.status(&rec.id).await;
        if !rt.running {
            bail!(
                "APP_NOT_RUNNING: application '{}' must be running before opening a public tunnel",
                rec.slug
            );
        }
        let svc = if let Some(target) = service_name {
            rt.services
                .iter()
                .find(|s| s.name == target)
                .ok_or_else(|| {
                    anyhow::anyhow!("SERVICE_NOT_FOUND: service '{target}' not running")
                })?
        } else {
            rt.services
                .iter()
                .find(|s| s.preview_role == "primary")
                .or_else(|| rt.services.first())
                .ok_or_else(|| anyhow::anyhow!("APP_NOT_RUNNING: no active service"))?
        };

        let local_port = svc
            .preview_url
            .as_deref()
            .and_then(|u| Url::parse(u).ok())
            .and_then(|u| u.port())
            .or(svc.upstream_port)
            .ok_or_else(|| {
                anyhow::anyhow!("SERVICE_NO_PORT: service '{}' has no HTTP port", svc.name)
            })?;

        let provider = CloudflareQuickTunnelProvider::default();
        let public_url = provider.open_tunnel(local_port).await?;
        Ok((svc.name.clone(), local_port, public_url.to_string()))
    }

    /// Executes the Dual-Viewport Commerce Funnel & Adversarial Smoke Test (`preview.act`) (`M6-T05` / `TS-E2E-08`).
    pub async fn run_preview_journey(&self, id_or_slug: &str) -> Result<CommerceJourneyReport> {
        let (rec, manifest) = self.apps.get_app(id_or_slug)?;
        let rt = self.runner.status(&rec.id).await;
        let sf_url = rt.primary_preview_url.clone().ok_or_else(|| {
            anyhow::anyhow!(
                "APP_NOT_RUNNING: application '{}' must be running (`jooy run {} --wait-ready`) before `preview.act`",
                rec.slug,
                rec.slug
            )
        })?;
        let adm_url = rt
            .services
            .iter()
            .find(|s| s.name == "admin" || s.preview_role == "secondary")
            .and_then(|s| s.preview_url.clone());
        let api_url = rt
            .services
            .iter()
            .find(|s| s.name == "api" || s.preview_role == "api")
            .and_then(|s| s.upstream_port)
            .map(|p| format!("http://127.0.0.1:{p}"))
            .unwrap_or_else(|| sf_url.clone());
        let wh_secret = self.resolve_app_env_or_default(
            &rec.id,
            &manifest,
            "STRIPE_WEBHOOK_SECRET",
            EnvProfile::Sandbox,
            "jooy_sandbox_stripe_hmac",
        );
        let admin_pw = self.resolve_app_env_or_default(
            &rec.id,
            &manifest,
            "ADMIN_DEMO_PASSWORD",
            EnvProfile::Sandbox,
            "jooy-merchant-demo",
        );

        execute_commerce_funnel_journey(
            &sf_url,
            adm_url.as_deref(),
            &api_url,
            &wh_secret,
            &admin_pw,
        )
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
