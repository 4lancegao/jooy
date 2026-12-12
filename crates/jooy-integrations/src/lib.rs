//! Extensible provider traits for databases, object storage, webhooks, tunnels,
//! deployments, and static/dynamic quality checks (see `docs/design/08-ecommerce-extensibility.md`).

use anyhow::Result;
use async_trait::async_trait;
use jooy_types::EnvProfile;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppContext {
    pub app_id: String,
    pub root_dir: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateSnapshotRef(pub String);

#[derive(Debug, Clone, Serialize, Deserialize)]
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
