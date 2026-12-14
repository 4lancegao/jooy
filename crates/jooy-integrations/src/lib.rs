//! Extensible provider traits and local/sandbox default implementations for databases,
//! object storage, webhooks, tunnels, deployments, and quality checks (`M1-T12` / `TS-INT-10`).
//!
//! See `docs/design/08-ecommerce-extensibility.md` for full contract rules.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use hmac::{Hmac, Mac};
use jooy_types::EnvProfile;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::Sha256;
use url::Url;

pub mod deploy;
pub mod github;
pub mod tunnel;

pub use deploy::{
    ComposeExportReport, ComposeServiceInput, DockerComposeExporter, VercelDeploymentProvider,
};
pub use tunnel::CloudflareQuickTunnelProvider;

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppContext {
    pub app_id: String,
    pub root_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateSnapshotRef(pub String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticProblem {
    pub suite: String,
    pub severity: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookDeliveryReport {
    pub event_id: String,
    pub status_code: u16,
    pub duration_ms: u64,
    pub response_preview: String,
}

#[async_trait]
pub trait DatabaseProvider: Send + Sync {
    fn kind(&self) -> &'static str;
    async fn snapshot(&self, app: &AppContext) -> Result<Option<StateSnapshotRef>>;
    async fn restore(&self, app: &AppContext, snapshot: &StateSnapshotRef) -> Result<()>;
}

#[async_trait]
pub trait ObjectStorageProvider: Send + Sync {
    fn kind(&self) -> &'static str;
    async fn local_or_remote_endpoint(
        &self,
        app: &AppContext,
        profile: EnvProfile,
    ) -> Result<String>;
}

#[async_trait]
pub trait WebhookSimulator: Send + Sync {
    fn provider(&self) -> &'static str;
    async fn trigger(
        &self,
        target_url: &Url,
        event_name: &str,
        overrides: Value,
        secret: &str,
    ) -> Result<WebhookDeliveryReport>;
}

#[async_trait]
pub trait DeploymentProvider: Send + Sync {
    fn target(&self) -> &'static str;
    async fn deploy(&self, app: &AppContext, profile: EnvProfile) -> Result<String>;
}

#[async_trait]
pub trait TunnelProvider: Send + Sync {
    fn kind(&self) -> &'static str;
    async fn open_tunnel(&self, local_port: u16) -> Result<Url>;
}

#[async_trait]
pub trait CheckProvider: Send + Sync {
    fn suite_name(&self) -> &'static str;
    async fn run(&self, app: &AppContext) -> Result<Vec<DiagnosticProblem>>;
}

/// Local SQLite WAL-safe database snapshot/restore provider (`M1-T12` / `TS-INT-10`).
pub struct SqliteLocalDatabaseProvider {
    pub db_rel_path: String,
}

impl Default for SqliteLocalDatabaseProvider {
    fn default() -> Self {
        Self {
            db_rel_path: "data.sqlite".to_owned(),
        }
    }
}

#[async_trait]
impl DatabaseProvider for SqliteLocalDatabaseProvider {
    fn kind(&self) -> &'static str {
        "sqlite-local"
    }

    async fn snapshot(&self, app: &AppContext) -> Result<Option<StateSnapshotRef>> {
        let root = PathBuf::from(&app.root_dir);
        let db_path = root.join(&self.db_rel_path);
        if !db_path.is_file() {
            return Ok(None);
        }
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let snap_rel = format!(".jooy/snapshots/sqlite-{ts_ms}.db");
        let snap_abs = root.join(&snap_rel);
        tokio::task::spawn_blocking(move || online_sqlite_backup(&db_path, &snap_abs)).await??;
        Ok(Some(StateSnapshotRef(snap_rel)))
    }

    async fn restore(&self, app: &AppContext, snapshot: &StateSnapshotRef) -> Result<()> {
        let root = PathBuf::from(&app.root_dir);
        let snap_abs = root.join(&snapshot.0);
        if !snap_abs.is_file() {
            bail!("database snapshot missing at {}", snap_abs.display());
        }
        let db_path = root.join(&self.db_rel_path);
        tokio::task::spawn_blocking(move || online_sqlite_backup(&snap_abs, &db_path)).await??;
        Ok(())
    }
}

fn online_sqlite_backup(src_path: &Path, dst_path: &Path) -> Result<()> {
    if let Some(parent) = dst_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let src = Connection::open(src_path)?;
    src.busy_timeout(Duration::from_secs(5))?;
    let mut dst = Connection::open(dst_path)?;
    let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
    backup.run_to_completion(100, Duration::from_millis(5), None)?;
    Ok(())
}

/// Zero-config local filesystem object storage mounted same-origin under `/__jooy/storage` (`M1-T12`).
#[derive(Default)]
pub struct LocalFsObjectStorageProvider;

#[async_trait]
impl ObjectStorageProvider for LocalFsObjectStorageProvider {
    fn kind(&self) -> &'static str {
        "local-fs"
    }

    async fn local_or_remote_endpoint(
        &self,
        app: &AppContext,
        profile: EnvProfile,
    ) -> Result<String> {
        let storage_dir = Path::new(&app.root_dir).join(".jooy").join("storage");
        tokio::fs::create_dir_all(&storage_dir)
            .await
            .with_context(|| format!("create local storage dir {}", storage_dir.display()))?;
        match profile {
            EnvProfile::Sandbox => Ok("/__jooy/storage".to_owned()),
            EnvProfile::Live => bail!(
                "LIVE_STORAGE_NOT_CONFIGURED: bind an S3-compatible provider (R2 / S3 / Supabase) before running in Live profile"
            ),
        }
    }
}

/// Stripe-compatible HMAC-SHA256 webhook simulator (`Stripe-Signature: t=<ts>,v1=<hmac>`) (`M1-T12` / `TS-INT-10`).
#[derive(Default)]
pub struct StripeWebhookSimulator {
    client: reqwest::Client,
}

impl StripeWebhookSimulator {
    pub fn compute_signature_header(
        timestamp_secs: u64,
        body: &str,
        secret: &str,
    ) -> Result<String> {
        let signed_payload = format!("{timestamp_secs}.{body}");
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| anyhow::anyhow!("HMAC key error: {e}"))?;
        mac.update(signed_payload.as_bytes());
        let digest = hex::encode(mac.finalize().into_bytes());
        Ok(format!("t={timestamp_secs},v1={digest}"))
    }

    /// Verifies a `Stripe-Signature` header using official Stripe `t=<ts>,v1=<hex>` rules (`TS-INT-10`).
    pub fn verify_signature_header(
        header_val: &str,
        body: &str,
        secret: &str,
        max_skew_secs: u64,
    ) -> Result<()> {
        let mut ts_opt: Option<u64> = None;
        let mut v1_opt: Option<&str> = None;
        for part in header_val.split(',') {
            let trimmed = part.trim();
            if let Some(t) = trimmed.strip_prefix("t=") {
                ts_opt = t.parse::<u64>().ok();
            } else if let Some(v) = trimmed.strip_prefix("v1=") {
                v1_opt = Some(v);
            }
        }
        let ts = ts_opt.context("missing timestamp t= in Stripe-Signature")?;
        let received_hex = v1_opt.context("missing v1= signature in Stripe-Signature")?;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        if now.abs_diff(ts) > max_skew_secs {
            bail!("webhook timestamp outside tolerance window");
        }

        let signed_payload = format!("{ts}.{body}");
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| anyhow::anyhow!("HMAC key error: {e}"))?;
        mac.update(signed_payload.as_bytes());
        let received_bytes = hex::decode(received_hex).context("invalid hex in v1 signature")?;
        mac.verify_slice(&received_bytes)
            .map_err(|_| anyhow::anyhow!("Stripe HMAC-SHA256 signature mismatch"))?;
        Ok(())
    }
}

#[async_trait]
impl WebhookSimulator for StripeWebhookSimulator {
    fn provider(&self) -> &'static str {
        "stripe"
    }

    async fn trigger(
        &self,
        target_url: &Url,
        event_name: &str,
        overrides: Value,
        secret: &str,
    ) -> Result<WebhookDeliveryReport> {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let event_id = overrides
            .get("event_id")
            .or_else(|| overrides.get("id"))
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("evt_sim_{ts}"));

        let payload = serde_json::json!({
            "id": event_id,
            "object": "event",
            "type": event_name,
            "created": ts,
            "livemode": false,
            "data": {
                "object": overrides
            }
        });
        let body = serde_json::to_string(&payload)?;
        let sig_header = Self::compute_signature_header(ts, &body, secret)?;

        let started = Instant::now();
        let resp = self
            .client
            .post(target_url.clone())
            .header("content-type", "application/json")
            .header("stripe-signature", sig_header)
            .body(body)
            .send()
            .await
            .with_context(|| format!("deliver simulated webhook to {target_url}"))?;

        let status_code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        let preview = if text.len() > 256 {
            format!("{}...", &text[..256])
        } else {
            text
        };

        Ok(WebhookDeliveryReport {
            event_id,
            status_code,
            duration_ms: started.elapsed().as_millis() as u64,
            response_preview: preview,
        })
    }
}

/// Shopify-compatible base64 HMAC-SHA256 webhook simulator (`X-Shopify-Hmac-Sha256`) (`M6-T03` / `TS-INT-10`).
#[derive(Default)]
pub struct ShopifyWebhookSimulator {
    client: reqwest::Client,
}

impl ShopifyWebhookSimulator {
    pub fn compute_hmac_base64(body: &str, secret: &str) -> Result<String> {
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| anyhow::anyhow!("HMAC key error: {e}"))?;
        mac.update(body.as_bytes());
        Ok(BASE64_STANDARD.encode(mac.finalize().into_bytes()))
    }

    pub fn verify_hmac_base64(header_val: &str, body: &str, secret: &str) -> Result<()> {
        let received = BASE64_STANDARD
            .decode(header_val.trim())
            .context("invalid base64 in X-Shopify-Hmac-Sha256")?;
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| anyhow::anyhow!("HMAC key error: {e}"))?;
        mac.update(body.as_bytes());
        mac.verify_slice(&received)
            .map_err(|_| anyhow::anyhow!("Shopify HMAC-SHA256 signature mismatch"))?;
        Ok(())
    }
}

#[async_trait]
impl WebhookSimulator for ShopifyWebhookSimulator {
    fn provider(&self) -> &'static str {
        "shopify"
    }

    async fn trigger(
        &self,
        target_url: &Url,
        event_name: &str,
        overrides: Value,
        secret: &str,
    ) -> Result<WebhookDeliveryReport> {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let event_id = overrides
            .get("event_id")
            .or_else(|| overrides.get("id"))
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("shp_evt_{ts}"));
        let body = serde_json::to_string(&overrides)?;
        let hmac_b64 = Self::compute_hmac_base64(&body, secret)?;

        let started = Instant::now();
        let resp = self
            .client
            .post(target_url.clone())
            .header("content-type", "application/json")
            .header("x-shopify-hmac-sha256", hmac_b64)
            .header("x-shopify-topic", event_name)
            .header("x-shopify-webhook-id", &event_id)
            .body(body)
            .send()
            .await
            .with_context(|| format!("deliver simulated Shopify webhook to {target_url}"))?;

        let status_code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        let preview = if text.len() > 256 {
            format!("{}...", &text[..256])
        } else {
            text
        };

        Ok(WebhookDeliveryReport {
            event_id,
            status_code,
            duration_ms: started.elapsed().as_millis() as u64,
            response_preview: preview,
        })
    }
}

/// Generic `sha256=<hex>` HMAC-SHA256 webhook simulator (`X-Jooy-Signature-256`) (`M6-T03`).
#[derive(Default)]
pub struct GenericHmacWebhookSimulator {
    client: reqwest::Client,
}

#[async_trait]
impl WebhookSimulator for GenericHmacWebhookSimulator {
    fn provider(&self) -> &'static str {
        "generic-hmac"
    }

    async fn trigger(
        &self,
        target_url: &Url,
        event_name: &str,
        overrides: Value,
        secret: &str,
    ) -> Result<WebhookDeliveryReport> {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let event_id = overrides
            .get("event_id")
            .or_else(|| overrides.get("id"))
            .and_then(|v| v.as_str())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| format!("wh_evt_{ts}"));
        let body = serde_json::to_string(&overrides)?;
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
            .map_err(|e| anyhow::anyhow!("HMAC key error: {e}"))?;
        mac.update(body.as_bytes());
        let sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));

        let started = Instant::now();
        let resp = self
            .client
            .post(target_url.clone())
            .header("content-type", "application/json")
            .header("x-jooy-signature-256", sig)
            .header("x-jooy-event", event_name)
            .header("x-jooy-delivery-id", &event_id)
            .body(body)
            .send()
            .await
            .with_context(|| format!("deliver simulated generic HMAC webhook to {target_url}"))?;

        let status_code = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        let preview = if text.len() > 256 {
            format!("{}...", &text[..256])
        } else {
            text
        };

        Ok(WebhookDeliveryReport {
            event_id,
            status_code,
            duration_ms: started.elapsed().as_millis() as u64,
            response_preview: preview,
        })
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        Json, Router,
        body::Bytes,
        http::{HeaderMap, StatusCode},
        routing::post,
    };
    use tokio::net::TcpListener;

    use super::*;

    #[tokio::test]
    async fn ts_int_10_provider_contracts_sqlite_storage_and_stripe_hmac_webhook() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("index.html"), "<h1>Shop</h1>").unwrap();
        let app_ctx = AppContext {
            app_id: "app_shop".to_owned(),
            root_dir: tmp.path().to_string_lossy().into_owned(),
        };

        // 1. Local Object Storage contract
        let storage = LocalFsObjectStorageProvider;
        let endpoint = storage
            .local_or_remote_endpoint(&app_ctx, EnvProfile::Sandbox)
            .await
            .unwrap();
        assert_eq!(endpoint, "/__jooy/storage");
        assert!(tmp.path().join(".jooy/storage").is_dir());

        // 2. SQLite Local Database snapshot + restore contract
        let db_file = tmp.path().join("data.sqlite");
        {
            let conn = Connection::open(&db_file).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 CREATE TABLE orders (id INTEGER PRIMARY KEY, status TEXT);
                 INSERT INTO orders (status) VALUES ('pending');",
            )
            .unwrap();
        }
        let db_provider = SqliteLocalDatabaseProvider::default();
        let snap = db_provider.snapshot(&app_ctx).await.unwrap().unwrap();
        {
            let conn = Connection::open(&db_file).unwrap();
            conn.execute_batch("UPDATE orders SET status = 'corrupted';")
                .unwrap();
        }
        db_provider.restore(&app_ctx, &snap).await.unwrap();
        {
            let conn = Connection::open(&db_file).unwrap();
            let status: String = conn
                .query_row("SELECT status FROM orders WHERE id = 1", [], |r| r.get(0))
                .unwrap();
            assert_eq!(status, "pending");
        }

        // 3. Stripe Webhook Simulator + Mock Vercel API server
        let wh_secret = "whsec_test_local_commerce_secret";
        let app = Router::new()
            .route(
                "/webhooks/stripe",
                post({
                    let sec = wh_secret.to_owned();
                    move |headers: HeaderMap, body: Bytes| {
                        let sec = sec.clone();
                        async move {
                            let sig = headers
                                .get("stripe-signature")
                                .and_then(|v| v.to_str().ok())
                                .unwrap_or("");
                            let body_str = String::from_utf8_lossy(&body);
                            match StripeWebhookSimulator::verify_signature_header(
                                sig, &body_str, &sec, 300,
                            ) {
                                Ok(()) => (StatusCode::OK, "verified"),
                                Err(_) => (StatusCode::UNAUTHORIZED, "bad signature"),
                            }
                        }
                    }
                }),
            )
            .route(
                "/v13/deployments",
                post(|Json(payload): Json<Value>| async move {
                    let is_prod = payload["target"].as_str() == Some("production");
                    let url = if is_prod {
                        "aurora-shop.vercel.app"
                    } else {
                        "aurora-shop-preview-123.vercel.app"
                    };
                    Json(serde_json::json!({ "id": "dpl_123", "url": url }))
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let sim = StripeWebhookSimulator::default();
        let url = Url::parse(&format!("http://{addr}/webhooks/stripe")).unwrap();
        let report = sim
            .trigger(
                &url,
                "checkout.session.completed",
                serde_json::json!({ "id": "evt_001", "amount_total": 4900 }),
                wh_secret,
            )
            .await
            .unwrap();
        assert_eq!(report.status_code, 200);
        assert_eq!(report.response_preview, "verified");

        let bad_report = sim
            .trigger(
                &url,
                "checkout.session.completed",
                serde_json::json!({ "id": "evt_002" }),
                "whsec_wrong_secret",
            )
            .await
            .unwrap();
        assert_eq!(bad_report.status_code, 401);

        // 4. Multi-service Docker Compose Exporter contract (`M5-T02`)
        let exporter = DockerComposeExporter {
            services: vec![
                ComposeServiceInput {
                    name: "api".to_owned(),
                    kind: "http".to_owned(),
                    command: "node api.mjs".to_owned(),
                    cwd: None,
                    port: Some(3001),
                    health_path: Some("/health".to_owned()),
                    depends_on: Vec::new(),
                    env_keys: vec!["STRIPE_SECRET_KEY".to_owned()],
                },
                ComposeServiceInput {
                    name: "storefront".to_owned(),
                    kind: "http".to_owned(),
                    command: "node storefront.mjs".to_owned(),
                    cwd: None,
                    port: Some(3000),
                    health_path: Some("/".to_owned()),
                    depends_on: vec!["api".to_owned()],
                    env_keys: Vec::new(),
                },
                ComposeServiceInput {
                    name: "worker".to_owned(),
                    kind: "worker".to_owned(),
                    command: "node worker.mjs".to_owned(),
                    cwd: None,
                    port: None,
                    health_path: None,
                    depends_on: vec!["api".to_owned()],
                    env_keys: Vec::new(),
                },
            ],
        };
        let out_yml = exporter
            .deploy(&app_ctx, EnvProfile::Sandbox)
            .await
            .unwrap();
        let compose_text = std::fs::read_to_string(&out_yml).unwrap();
        assert!(compose_text.contains("storefront:"));
        assert!(compose_text.contains("worker:"));
        assert!(compose_text.contains("condition: service_healthy"));
        assert!(tmp.path().join("Dockerfile").is_file());

        // 5. Vercel Preview (`Sandbox`) & Production (`Live`) DeploymentProvider contract (`M5-T02`)
        let vercel = VercelDeploymentProvider::new("vercel_test_tok")
            .with_api_base(format!("http://{addr}"));
        let preview_url = vercel.deploy(&app_ctx, EnvProfile::Sandbox).await.unwrap();
        assert_eq!(preview_url, "https://aurora-shop-preview-123.vercel.app");
        let prod_url = vercel.deploy(&app_ctx, EnvProfile::Live).await.unwrap();
        assert_eq!(prod_url, "https://aurora-shop.vercel.app");

        srv.abort();
    }
}
