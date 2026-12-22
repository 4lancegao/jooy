//! Shared wire contracts, capability registry metadata, JSON Schema builders,
//! and TypeScript binding generation (`specta`) for Jooy (`M0-T03` / `M1-T13`).

use std::collections::{BTreeMap, HashSet};

use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;

/// Current daemon wire protocol version (`major.minor`).
pub const CURRENT_PROTOCOL: ProtocolVersion = ProtocolVersion { major: 1, minor: 2 };

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Type)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum VersionCompatibility {
    Compatible,
    DaemonUpgradeRecommended,
    IncompatibleMajor,
}

impl ProtocolVersion {
    pub fn check_client(self, client: ProtocolVersion) -> VersionCompatibility {
        if self.major != client.major {
            VersionCompatibility::IncompatibleMajor
        } else if self.minor < client.minor {
            VersionCompatibility::DaemonUpgradeRecommended
        } else {
            VersionCompatibility::Compatible
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum ClientRole {
    Gui,
    Cli,
    Mcp,
    PiSession,
    HttpScoped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Type)]
pub enum RiskLevel {
    #[serde(rename = "R")]
    Read,
    #[serde(rename = "W")]
    Write,
    #[serde(rename = "D")]
    Destructive,
    #[serde(rename = "X-sandbox")]
    ExternalSandbox,
    #[serde(rename = "X-live")]
    ExternalLive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum EnvProfile {
    #[default]
    Sandbox,
    Live,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum Toolset {
    System,
    Apps,
    Runtime,
    Observe,
    Versions,
    Agent,
    Files,
    Integrations,
    Danger,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DaemonDiscovery {
    pub pid: u32,
    pub protocol: ProtocolVersion,
    pub ipc_endpoint: String,
    pub http_addr: Option<String>,
    pub client_token: String,
    pub started_at_unix_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct HandshakeParams {
    pub client_protocol: ProtocolVersion,
    pub requested_role: ClientRole,
    pub client_name: String,
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct HandshakeResult {
    pub daemon_pid: u32,
    pub daemon_protocol: ProtocolVersion,
    pub compatibility: VersionCompatibility,
    pub granted_role: ClientRole,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RpcRequest {
    pub jsonrpc: String,
    pub id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

impl RpcRequest {
    pub fn new(id: impl Into<String>, method: impl Into<String>, params: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_owned(),
            id: id.into(),
            method: method.into(),
            params,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct RpcErrorPayload {
    pub code: i32,
    pub error_key: String,
    pub message: String,
    pub hint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RpcResponse {
    pub jsonrpc: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcErrorPayload>,
}

impl RpcResponse {
    pub fn ok(id: impl Into<String>, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_owned(),
            id: id.into(),
            result: Some(result),
            error: None,
        }
    }

    pub fn err(
        id: impl Into<String>,
        code: i32,
        error_key: impl Into<String>,
        message: impl Into<String>,
        hint: Option<String>,
    ) -> Self {
        Self {
            jsonrpc: "2.0".to_owned(),
            id: id.into(),
            result: None,
            error: Some(RpcErrorPayload {
                code,
                error_key: error_key.into(),
                message: message.into(),
                hint,
            }),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, Type)]
pub struct EmptyParams {}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, Type)]
pub struct PingParams {
    pub echo: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PingResult {
    pub pong: bool,
    pub echo: Option<String>,
    pub daemon_pid: u32,
    pub protocol: ProtocolVersion,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct SystemInfoResult {
    pub version: String,
    pub protocol: ProtocolVersion,
    pub os: String,
    pub arch: String,
    pub jooy_home: String,
    pub ipc_endpoint: String,
    pub registered_commands: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, Type)]
pub struct DoctorParams {
    #[serde(default)]
    pub fix: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DoctorCheckWire {
    pub name: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DoctorResult {
    pub healthy: bool,
    pub checks: Vec<DoctorCheckWire>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ShutdownResult {
    pub stopping: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct TemplateSummary {
    pub id: String,
    pub name: String,
    pub domain: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct TemplatesListResult {
    pub templates: Vec<TemplateSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppSummary {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub path: String,
    pub status: String,
    pub primary_preview_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppsListResult {
    pub apps: Vec<AppSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppIdParams {
    pub app_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppCreateParams {
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub pack: Option<String>,
    #[serde(default)]
    pub pack_params: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppImportParams {
    pub path: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppDetailResult {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub path: String,
    pub template: String,
    pub pack: Option<String>,
    pub status: String,
    pub primary_preview_url: Option<String>,
    pub head_commit: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppDeleteParams {
    pub app_id: String,
    #[serde(default)]
    pub purge: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppDeleteResult {
    pub id: String,
    pub slug: String,
    pub purged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppRunParams {
    pub app_id: String,
    #[serde(default)]
    pub wait_ready: bool,
    #[serde(default)]
    pub profile: EnvProfile,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ServiceRuntimeWire {
    pub name: String,
    pub kind: String,
    pub pid: Option<u32>,
    pub upstream_port: Option<u16>,
    pub preview_url: Option<String>,
    pub preview_role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppStatusResult {
    pub app_id: String,
    pub running: bool,
    pub profile: Option<EnvProfile>,
    pub primary_preview_url: Option<String>,
    pub services: Vec<ServiceRuntimeWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppStopResult {
    pub app_id: String,
    pub stopped: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct LogsReadParams {
    pub app_id: String,
    #[serde(default)]
    pub since_cursor: f64,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub level: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct LogEntryWire {
    pub cursor: f64,
    pub timestamp_ms: f64,
    pub service: String,
    pub source: String,
    pub level: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct LogsReadResult {
    pub entries: Vec<LogEntryWire>,
    pub next_cursor: f64,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DiagnosticProblemWire {
    pub suite: String,
    pub severity: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub code: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ProblemsCheckResult {
    pub app_id: String,
    pub error_count: u32,
    pub problems: Vec<DiagnosticProblemWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PreviewSnapshotParams {
    pub app_id: String,
    #[serde(default)]
    pub route_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DomNodeWire {
    pub tag: String,
    pub role: String,
    pub text: String,
    pub source_loc: Option<String>,
    pub href: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PreviewSnapshotResult {
    pub url: String,
    pub title: Option<String>,
    pub nodes: Vec<DomNodeWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PreviewScreenshotParams {
    pub app_id: String,
    #[serde(default)]
    pub route_path: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub output_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PreviewScreenshotResult {
    pub path: String,
    pub bytes: f64,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VersionsListParams {
    pub app_id: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct CommitInfoWire {
    pub sha: String,
    pub short_sha: String,
    pub summary: String,
    pub actor: Option<String>,
    pub turn_id: Option<String>,
    pub snapshot_ref: Option<String>,
    pub timestamp_secs: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VersionsListResult {
    pub commits: Vec<CommitInfoWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VersionCheckpointParams {
    pub app_id: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VersionCheckpointResult {
    pub created: bool,
    pub commit_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VersionDiffParams {
    pub app_id: String,
    #[serde(default)]
    pub from_rev: Option<String>,
    #[serde(default)]
    pub to_rev: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VersionDiffResult {
    pub diff: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VersionRevertParams {
    pub app_id: String,
    pub target_rev: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VersionRevertResult {
    pub autosave_commit: Option<String>,
    pub revert_commit: String,
    pub target_commit: String,
    pub db_restored: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct EnvVarSchemaItem {
    pub key: String,
    pub required: bool,
    pub secret: bool,
    pub is_configured: bool,
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct EnvSchemaParams {
    pub app_id: String,
    #[serde(default)]
    pub profile: EnvProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct EnvSchemaResult {
    pub app_id: String,
    pub profile: EnvProfile,
    pub variables: Vec<EnvVarSchemaItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct EnvSetSecretParams {
    pub app_id: String,
    pub key: String,
    pub value: String,
    #[serde(default)]
    pub profile: EnvProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct EnvSetSecretResult {
    pub saved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VaultUnlockParams {
    pub passphrase: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct VaultUnlockResult {
    pub unlocked: bool,
}

// ============================================================================
// M2: Component Selection, Sandboxed Files, Policy & Consent, and Frozen Agent Contracts (`M2-T01`..`M2-T08`)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ComponentSelectionWire {
    pub app_id: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub tag: Option<String>,
    pub snippet: Option<String>,
    pub updated_at_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PreviewSelectionGetResult {
    pub app_id: String,
    pub selection: Option<ComponentSelectionWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PreviewSelectionSetParams {
    pub app_id: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default)]
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FilesListParams {
    pub app_id: String,
    #[serde(default)]
    pub sub_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileEntryWire {
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FilesListResult {
    pub files: Vec<FileEntryWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileReadParams {
    pub app_id: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileReadResult {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct CodeSearchParams {
    pub app_id: String,
    pub query: String,
    #[serde(default)]
    pub max_results: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct CodeSearchMatchWire {
    pub file: String,
    pub line: u32,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct CodeSearchResult {
    pub matches: Vec<CodeSearchMatchWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileWriteParams {
    pub app_id: String,
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileWriteResult {
    pub path: String,
    pub written: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileEditParams {
    pub app_id: String,
    pub path: String,
    pub target: String,
    pub replacement: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileEditResult {
    pub path: String,
    pub replacements: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileRenameParams {
    pub app_id: String,
    pub from_path: String,
    pub to_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileRenameResult {
    pub renamed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileDeleteParams {
    pub app_id: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct FileDeleteResult {
    pub deleted: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DepsAddParams {
    pub app_id: String,
    pub packages: Vec<String>,
    #[serde(default)]
    pub dev: bool,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DepsAddResult {
    pub installed: bool,
    pub argv: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum ConsentDecisionScope {
    AllowOnce,
    AllowSession,
    AllowAlways,
    Deny,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PolicyRuleWire {
    pub role: String,
    pub client_name: String,
    pub tool_name: String,
    pub env_profile: String,
    pub decision: PolicyDecision,
    pub updated_at_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PolicyListResult {
    pub rules: Vec<PolicyRuleWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PolicySetParams {
    #[serde(default)]
    pub role: Option<String>,
    pub client_name: String,
    pub tool_name: String,
    #[serde(default)]
    pub profile: EnvProfile,
    pub decision: PolicyDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PolicySetResult {
    pub saved: bool,
    pub effective_decision: PolicyDecision,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PolicyResetResult {
    pub removed_rules: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PendingConsentWire {
    pub request_id: String,
    pub client_role: ClientRole,
    pub client_name: String,
    pub tool_name: String,
    pub risk: RiskLevel,
    pub profile: EnvProfile,
    pub summary: String,
    pub created_at_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ConsentListResult {
    pub pending: Vec<PendingConsentWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ConsentRespondParams {
    pub request_id: String,
    pub scope: ConsentDecisionScope,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ConsentRespondResult {
    pub resolved: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatMode {
    #[default]
    Build,
    Ask,
    Plan,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ModelInfoWire {
    pub id: String,
    pub provider: String,
    pub display_name: String,
    pub source: String,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ModelsListResult {
    pub models: Vec<ModelInfoWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ModelSetKeyParams {
    pub provider: String,
    pub api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ModelSetKeyResult {
    pub provider: String,
    pub saved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ChatSummaryWire {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub created_at_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ChatsListResult {
    pub chats: Vec<ChatSummaryWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ChatSendParams {
    pub app_id: String,
    pub prompt: String,
    #[serde(default)]
    pub mode: ChatMode,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub chat_id: Option<String>,
    #[serde(default)]
    pub wait: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct TurnToolCallWire {
    pub tool_name: String,
    pub summary: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct TurnStatusResult {
    pub turn_id: String,
    pub chat_id: String,
    pub app_id: String,
    pub mode: ChatMode,
    pub status: String,
    pub summary: Option<String>,
    pub commit_sha: Option<String>,
    pub files_changed: Vec<String>,
    pub tool_calls: Vec<TurnToolCallWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct TurnIdParams {
    pub turn_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct TurnCancelResult {
    pub turn_id: String,
    pub cancelled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DaemonEventWire {
    pub event_type: String,
    pub app_id: Option<String>,
    pub client_name: Option<String>,
    pub detail: String,
    pub timestamp_ms: f64,
}

// ============================================================================
// M5: GitHub Remote Sync (`M5-T01`) & Pluggable Deployers (`M5-T02`)
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct GitRemoteConnectParams {
    pub app_id: String,
    #[serde(default)]
    pub remote_name: Option<String>,
    #[serde(default)]
    pub remote_url: Option<String>,
    #[serde(default)]
    pub create_github_repo: Option<String>,
    #[serde(default)]
    pub private: bool,
    #[serde(default)]
    pub github_api_base: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct GitRemoteConnectResult {
    pub remote_name: String,
    pub remote_url: String,
    pub github_html_url: Option<String>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct GitBranchParams {
    pub app_id: String,
    pub branch: String,
    #[serde(default = "default_true")]
    pub checkout: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct GitBranchResult {
    pub branch: String,
    pub checked_out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum GitSyncAction {
    #[default]
    Status,
    Push,
    Pull,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct GitSyncParams {
    pub app_id: String,
    #[serde(default)]
    pub action: GitSyncAction,
    #[serde(default)]
    pub remote_name: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default = "default_true")]
    pub prefer_system_git: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct GitSyncResult {
    pub action: String,
    pub transport_used: String,
    pub remote_name: String,
    pub remote_url: Option<String>,
    pub branch: String,
    pub dirty: bool,
    pub has_conflicts: bool,
    pub conflict_files: Vec<String>,
    pub ahead: u32,
    pub behind: u32,
    pub local_head: Option<String>,
    pub remote_head: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "kebab-case")]
pub enum DeployTarget {
    #[default]
    Vercel,
    DockerCompose,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DeployParams {
    pub app_id: String,
    #[serde(default)]
    pub target: DeployTarget,
    #[serde(default)]
    pub project_name: Option<String>,
    #[serde(default)]
    pub api_base: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DeployResult {
    pub app_id: String,
    pub target: String,
    pub profile: EnvProfile,
    pub url_or_path: String,
    pub services_exported: Option<u32>,
}

// ============================================================================
// M6: Domain Packs, Webhooks, DB Lifecycle, Tunnels, Journey Smoke & Scoped HTTP Tokens
// ============================================================================

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PackSummaryWire {
    pub id: String,
    pub name: String,
    pub version: String,
    pub domain: String,
    pub description: String,
    pub source: String,
    pub modules: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PacksListResult {
    pub packs: Vec<PackSummaryWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PackInstallParams {
    pub source: String,
    #[serde(default)]
    pub register_source_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PackInstallResult {
    pub pack: PackSummaryWire,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ModuleAddParams {
    pub app_id: String,
    pub module_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ModuleAddResult {
    pub app_id: String,
    pub module_id: String,
    pub modules: Vec<String>,
    pub commit_sha: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DbActionResult {
    pub app_id: String,
    pub action: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct WebhookTriggerParams {
    pub app_id: String,
    pub provider: String,
    pub event_type: String,
    #[serde(default)]
    pub event_id: Option<String>,
    #[serde(default)]
    pub payload_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct WebhookDeliveryWire {
    pub event_id: String,
    pub provider: String,
    pub event_type: String,
    pub target_url: String,
    pub status_code: u16,
    pub duration_ms: f64,
    pub response_preview: String,
    pub timestamp_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct WebhookLogsParams {
    pub app_id: String,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct WebhookLogsResult {
    pub app_id: String,
    pub deliveries: Vec<WebhookDeliveryWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct TunnelOpenParams {
    pub app_id: String,
    #[serde(default)]
    pub service: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct TunnelOpenResult {
    pub app_id: String,
    pub service: String,
    pub local_port: u16,
    pub public_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PreviewActParams {
    pub app_id: String,
    #[serde(default)]
    pub journey: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct JourneyStepWire {
    pub step: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct PreviewActResult {
    pub app_id: String,
    pub passed: bool,
    pub desktop_viewport: String,
    pub mobile_viewport: String,
    pub order_id: Option<String>,
    pub order_status: Option<String>,
    pub stock_before: f64,
    pub stock_after_double_webhook: f64,
    pub mail_outbox_count: u32,
    pub seo_errors: u32,
    pub steps: Vec<JourneyStepWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ScopedTokenCreateParams {
    pub label: String,
    pub workspace_root: String,
    #[serde(default)]
    pub allowed_toolsets: Option<Vec<Toolset>>,
    #[serde(default)]
    pub profile: EnvProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ScopedTokenCreateResult {
    pub token_id: String,
    pub token: String,
    pub label: String,
    pub workspace_root: String,
    pub allowed_toolsets: Option<Vec<Toolset>>,
    pub profile: EnvProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ScopedTokenInfoWire {
    pub token_id: String,
    pub label: String,
    pub workspace_root: String,
    pub allowed_toolsets: Option<Vec<Toolset>>,
    pub profile: EnvProfile,
    pub created_at_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ScopedTokensListResult {
    pub tokens: Vec<ScopedTokenInfoWire>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ScopedTokenRevokeParams {
    pub token_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct ScopedTokenRevokeResult {
    pub revoked: bool,
}

/// Single-source-of-truth command registration entry.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CommandSpec {
    pub name: String,
    pub summary: String,
    pub toolset: Toolset,
    pub risk: RiskLevel,
    pub mcp_tool: Option<String>,
    pub mcp_exemption_reason: Option<String>,
    pub cli_subcommand: String,
    pub input_schema: Value,
    pub output_schema: Value,
}

fn schema_value<T: JsonSchema>() -> Value {
    serde_json::to_value(schema_for!(T)).expect("JsonSchema serialization cannot fail")
}

/// Returns the authoritative M0+M1 command registry checked by `TS-UNIT-03`.
pub fn command_registry() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            name: "system.ping".to_owned(),
            summary: "Check daemon liveness and round-trip IPC latency.".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Read,
            mcp_tool: None,
            mcp_exemption_reason: Some("Internal transport health probe; CLI/GUI diagnostic only.".to_owned()),
            cli_subcommand: "ping".to_owned(),
            input_schema: schema_value::<PingParams>(),
            output_schema: schema_value::<PingResult>(),
        },
        CommandSpec {
            name: "system.info".to_owned(),
            summary: "Inspect daemon runtime environment, version, and paths.".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Read,
            mcp_tool: Some("system_info".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "status".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<SystemInfoResult>(),
        },
        CommandSpec {
            name: "system.doctor".to_owned(),
            summary: "Run environment health checks across Node runtime, git2, pnpm-store, browser, and secret store.".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Read,
            mcp_tool: Some("system_doctor".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "doctor".to_owned(),
            input_schema: schema_value::<DoctorParams>(),
            output_schema: schema_value::<DoctorResult>(),
        },
        CommandSpec {
            name: "system.shutdown".to_owned(),
            summary: "Gracefully stop the user daemon and managed dev servers.".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Lifecycle control restricted to CLI/GUI host.".to_owned()),
            cli_subcommand: "daemon stop".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<ShutdownResult>(),
        },
        CommandSpec {
            name: "templates.list".to_owned(),
            summary: "List built-in starter and fullstack templates.".to_owned(),
            toolset: Toolset::Apps,
            risk: RiskLevel::Read,
            mcp_tool: Some("templates_list".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "template ls".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<TemplatesListResult>(),
        },
        CommandSpec {
            name: "apps.list".to_owned(),
            summary: "List managed applications in the current workspace.".to_owned(),
            toolset: Toolset::Apps,
            risk: RiskLevel::Read,
            mcp_tool: Some("apps_list".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "app ls".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<AppsListResult>(),
        },
        CommandSpec {
            name: "app.create".to_owned(),
            summary: "Scaffold a new application from a built-in template with embedded git2 history.".to_owned(),
            toolset: Toolset::Apps,
            risk: RiskLevel::Write,
            mcp_tool: Some("app_create".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "app create".to_owned(),
            input_schema: schema_value::<AppCreateParams>(),
            output_schema: schema_value::<AppDetailResult>(),
        },
        CommandSpec {
            name: "app.get".to_owned(),
            summary: "Inspect details and live preview status for one application.".to_owned(),
            toolset: Toolset::Apps,
            risk: RiskLevel::Read,
            mcp_tool: Some("app_get".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "app get".to_owned(),
            input_schema: schema_value::<AppIdParams>(),
            output_schema: schema_value::<AppDetailResult>(),
        },
        CommandSpec {
            name: "app.import".to_owned(),
            summary: "Import an existing project directory into Jooy management.".to_owned(),
            toolset: Toolset::Apps,
            risk: RiskLevel::Write,
            mcp_tool: Some("app_import".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "app import".to_owned(),
            input_schema: schema_value::<AppImportParams>(),
            output_schema: schema_value::<AppDetailResult>(),
        },
        CommandSpec {
            name: "app.delete".to_owned(),
            summary: "Remove an application from Jooy (optionally purging files on disk).".to_owned(),
            toolset: Toolset::Danger,
            risk: RiskLevel::Destructive,
            mcp_tool: Some("app_delete".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "app rm".to_owned(),
            input_schema: schema_value::<AppDeleteParams>(),
            output_schema: schema_value::<AppDeleteResult>(),
        },
        CommandSpec {
            name: "app.run".to_owned(),
            summary: "Start all services of an application in topological dependency order.".to_owned(),
            toolset: Toolset::Runtime,
            risk: RiskLevel::Write,
            mcp_tool: Some("app_run".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "run".to_owned(),
            input_schema: schema_value::<AppRunParams>(),
            output_schema: schema_value::<AppStatusResult>(),
        },
        CommandSpec {
            name: "app.stop".to_owned(),
            summary: "Stop all running services and preview proxies for an application.".to_owned(),
            toolset: Toolset::Runtime,
            risk: RiskLevel::Write,
            mcp_tool: Some("app_stop".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "stop".to_owned(),
            input_schema: schema_value::<AppIdParams>(),
            output_schema: schema_value::<AppStopResult>(),
        },
        CommandSpec {
            name: "app.restart".to_owned(),
            summary: "Restart all services of an application cleanly.".to_owned(),
            toolset: Toolset::Runtime,
            risk: RiskLevel::Write,
            mcp_tool: Some("app_restart".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "restart".to_owned(),
            input_schema: schema_value::<AppRunParams>(),
            output_schema: schema_value::<AppStatusResult>(),
        },
        CommandSpec {
            name: "app.status".to_owned(),
            summary: "Query live multi-service PIDs, upstream ports, and preview proxy URLs.".to_owned(),
            toolset: Toolset::Runtime,
            risk: RiskLevel::Read,
            mcp_tool: Some("app_status".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "app status".to_owned(),
            input_schema: schema_value::<AppIdParams>(),
            output_schema: schema_value::<AppStatusResult>(),
        },
        CommandSpec {
            name: "logs.read".to_owned(),
            summary: "Read redacted dev-server, browser console, mail, and webhook logs incrementally by cursor.".to_owned(),
            toolset: Toolset::Observe,
            risk: RiskLevel::Read,
            mcp_tool: Some("logs_read".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "logs".to_owned(),
            input_schema: schema_value::<LogsReadParams>(),
            output_schema: schema_value::<LogsReadResult>(),
        },
        CommandSpec {
            name: "problems.check".to_owned(),
            summary: "Run static TypeScript/syntax diagnostics and client bundle secret leak scans.".to_owned(),
            toolset: Toolset::Observe,
            risk: RiskLevel::Read,
            mcp_tool: Some("problems_check".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "check".to_owned(),
            input_schema: schema_value::<AppIdParams>(),
            output_schema: schema_value::<ProblemsCheckResult>(),
        },
        CommandSpec {
            name: "preview.snapshot".to_owned(),
            summary: "Capture a compact semantic DOM / Accessibility tree with data-jooy-loc source coordinates.".to_owned(),
            toolset: Toolset::Observe,
            risk: RiskLevel::Read,
            mcp_tool: Some("preview_snapshot".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "snapshot".to_owned(),
            input_schema: schema_value::<PreviewSnapshotParams>(),
            output_schema: schema_value::<PreviewSnapshotResult>(),
        },
        CommandSpec {
            name: "preview.screenshot".to_owned(),
            summary: "Capture a real headless browser PNG screenshot of the running preview.".to_owned(),
            toolset: Toolset::Observe,
            risk: RiskLevel::Read,
            mcp_tool: Some("preview_screenshot".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "screenshot".to_owned(),
            input_schema: schema_value::<PreviewScreenshotParams>(),
            output_schema: schema_value::<PreviewScreenshotResult>(),
        },
        CommandSpec {
            name: "versions.list".to_owned(),
            summary: "List local version commits, actors, and linked database snapshots.".to_owned(),
            toolset: Toolset::Versions,
            risk: RiskLevel::Read,
            mcp_tool: Some("versions_list".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "versions".to_owned(),
            input_schema: schema_value::<VersionsListParams>(),
            output_schema: schema_value::<VersionsListResult>(),
        },
        CommandSpec {
            name: "version.checkpoint".to_owned(),
            summary: "Create a local git2 commit and coordinated database snapshot.".to_owned(),
            toolset: Toolset::Versions,
            risk: RiskLevel::Write,
            mcp_tool: Some("version_checkpoint".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "checkpoint".to_owned(),
            input_schema: schema_value::<VersionCheckpointParams>(),
            output_schema: schema_value::<VersionCheckpointResult>(),
        },
        CommandSpec {
            name: "version.diff".to_owned(),
            summary: "Inspect unified diff between two commits or working directory.".to_owned(),
            toolset: Toolset::Versions,
            risk: RiskLevel::Read,
            mcp_tool: Some("version_diff".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "diff".to_owned(),
            input_schema: schema_value::<VersionDiffParams>(),
            output_schema: schema_value::<VersionDiffResult>(),
        },
        CommandSpec {
            name: "version.revert".to_owned(),
            summary: "Non-destructively revert code and linked database snapshot to a target commit (auto-saving dirty files first).".to_owned(),
            toolset: Toolset::Versions,
            risk: RiskLevel::Destructive,
            mcp_tool: Some("version_revert".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "revert".to_owned(),
            input_schema: schema_value::<VersionRevertParams>(),
            output_schema: schema_value::<VersionRevertResult>(),
        },
        CommandSpec {
            name: "env.schema".to_owned(),
            summary: "Inspect required environment variable names and binding status without exposing secret values.".to_owned(),
            toolset: Toolset::Apps,
            risk: RiskLevel::Read,
            mcp_tool: Some("env_schema".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "env ls".to_owned(),
            input_schema: schema_value::<EnvSchemaParams>(),
            output_schema: schema_value::<EnvSchemaResult>(),
        },
        CommandSpec {
            name: "env.set_secret".to_owned(),
            summary: "Store an application secret in the OS Keychain / encrypted vault.".to_owned(),
            toolset: Toolset::Danger,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: raw secret entry is restricted to CLI and privileged GUI.".to_owned()),
            cli_subcommand: "env set".to_owned(),
            input_schema: schema_value::<EnvSetSecretParams>(),
            output_schema: schema_value::<EnvSetSecretResult>(),
        },
        CommandSpec {
            name: "vault.unlock".to_owned(),
            summary: "Unlock the Argon2id + ChaCha20-Poly1305 headless secret vault in daemon memory.".to_owned(),
            toolset: Toolset::Danger,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: vault passphrases must never pass through LLM tool arguments.".to_owned()),
            cli_subcommand: "vault unlock".to_owned(),
            input_schema: schema_value::<VaultUnlockParams>(),
            output_schema: schema_value::<VaultUnlockResult>(),
        },
        CommandSpec {
            name: "preview.selection_get".to_owned(),
            summary: "Read the UI component currently selected by the user in Jooy Preview (`data-jooy-loc`).".to_owned(),
            toolset: Toolset::Observe,
            risk: RiskLevel::Read,
            mcp_tool: Some("preview_selection_get".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "selection get".to_owned(),
            input_schema: schema_value::<AppIdParams>(),
            output_schema: schema_value::<PreviewSelectionGetResult>(),
        },
        CommandSpec {
            name: "preview.selection_set".to_owned(),
            summary: "Update the active UI component selection from the preview inspector.".to_owned(),
            toolset: Toolset::Observe,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("GUI inspector event producer; external agents read via preview_selection_get.".to_owned()),
            cli_subcommand: "selection set".to_owned(),
            input_schema: schema_value::<PreviewSelectionSetParams>(),
            output_schema: schema_value::<PreviewSelectionGetResult>(),
        },
        CommandSpec {
            name: "files.list".to_owned(),
            summary: "List files inside an application's sandboxed root directory.".to_owned(),
            toolset: Toolset::Files,
            risk: RiskLevel::Read,
            mcp_tool: Some("files_list".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "file ls".to_owned(),
            input_schema: schema_value::<FilesListParams>(),
            output_schema: schema_value::<FilesListResult>(),
        },
        CommandSpec {
            name: "file.read".to_owned(),
            summary: "Read a UTF-8 file strictly inside an application's sandboxed root directory.".to_owned(),
            toolset: Toolset::Files,
            risk: RiskLevel::Read,
            mcp_tool: Some("file_read".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "file read".to_owned(),
            input_schema: schema_value::<FileReadParams>(),
            output_schema: schema_value::<FileReadResult>(),
        },
        CommandSpec {
            name: "code.search".to_owned(),
            summary: "Search source files inside an application's sandboxed root directory.".to_owned(),
            toolset: Toolset::Files,
            risk: RiskLevel::Read,
            mcp_tool: Some("code_search".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "file search".to_owned(),
            input_schema: schema_value::<CodeSearchParams>(),
            output_schema: schema_value::<CodeSearchResult>(),
        },
        CommandSpec {
            name: "file.write".to_owned(),
            summary: "Create or overwrite a file strictly inside an application's sandboxed root directory.".to_owned(),
            toolset: Toolset::Files,
            risk: RiskLevel::Write,
            mcp_tool: Some("file_write".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "file write".to_owned(),
            input_schema: schema_value::<FileWriteParams>(),
            output_schema: schema_value::<FileWriteResult>(),
        },
        CommandSpec {
            name: "file.edit".to_owned(),
            summary: "Replace an exact string occurrence inside a sandboxed application file.".to_owned(),
            toolset: Toolset::Files,
            risk: RiskLevel::Write,
            mcp_tool: Some("file_edit".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "file edit".to_owned(),
            input_schema: schema_value::<FileEditParams>(),
            output_schema: schema_value::<FileEditResult>(),
        },
        CommandSpec {
            name: "file.rename".to_owned(),
            summary: "Move or rename a file strictly inside an application's sandboxed root directory.".to_owned(),
            toolset: Toolset::Files,
            risk: RiskLevel::Write,
            mcp_tool: Some("file_rename".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "file mv".to_owned(),
            input_schema: schema_value::<FileRenameParams>(),
            output_schema: schema_value::<FileRenameResult>(),
        },
        CommandSpec {
            name: "file.delete".to_owned(),
            summary: "Delete a file or subdirectory inside an application's sandboxed root directory.".to_owned(),
            toolset: Toolset::Files,
            risk: RiskLevel::Destructive,
            mcp_tool: Some("file_delete".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "file rm".to_owned(),
            input_schema: schema_value::<FileDeleteParams>(),
            output_schema: schema_value::<FileDeleteResult>(),
        },
        CommandSpec {
            name: "deps.add".to_owned(),
            summary: "Install validated npm packages into an application without shell execution.".to_owned(),
            toolset: Toolset::Files,
            risk: RiskLevel::Write,
            mcp_tool: Some("deps_add".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "deps add".to_owned(),
            input_schema: schema_value::<DepsAddParams>(),
            output_schema: schema_value::<DepsAddResult>(),
        },
        CommandSpec {
            name: "models.list".to_owned(),
            summary: "List configured cloud BYOK, subscription, and local (Ollama / LM Studio / vLLM) models.".to_owned(),
            toolset: Toolset::Agent,
            risk: RiskLevel::Read,
            mcp_tool: Some("models_list".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "models ls".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<ModelsListResult>(),
        },
        CommandSpec {
            name: "chats.list".to_owned(),
            summary: "List agent conversation threads for an application.".to_owned(),
            toolset: Toolset::Agent,
            risk: RiskLevel::Read,
            mcp_tool: Some("chats_list".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "chats".to_owned(),
            input_schema: schema_value::<AppIdParams>(),
            output_schema: schema_value::<ChatsListResult>(),
        },
        CommandSpec {
            name: "chat.send".to_owned(),
            summary: "Delegate an application task (`build` / `ask` / `plan`) to Jooy's built-in `pi` coding agent.".to_owned(),
            toolset: Toolset::Agent,
            risk: RiskLevel::Write,
            mcp_tool: Some("chat_send".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "chat".to_owned(),
            input_schema: schema_value::<ChatSendParams>(),
            output_schema: schema_value::<TurnStatusResult>(),
        },
        CommandSpec {
            name: "turn.status".to_owned(),
            summary: "Poll progress, tool calls, modified files, and resulting commit for an agent turn.".to_owned(),
            toolset: Toolset::Agent,
            risk: RiskLevel::Read,
            mcp_tool: Some("turn_status".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "turn status".to_owned(),
            input_schema: schema_value::<TurnIdParams>(),
            output_schema: schema_value::<TurnStatusResult>(),
        },
        CommandSpec {
            name: "turn.cancel".to_owned(),
            summary: "Abort an in-progress built-in `pi` agent turn.".to_owned(),
            toolset: Toolset::Agent,
            risk: RiskLevel::Write,
            mcp_tool: Some("turn_cancel".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "turn cancel".to_owned(),
            input_schema: schema_value::<TurnIdParams>(),
            output_schema: schema_value::<TurnCancelResult>(),
        },
        CommandSpec {
            name: "policy.list".to_owned(),
            summary: "List configured client authorization policy rules.".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Read,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: authorization policies are managed by user CLI or privileged GUI.".to_owned()),
            cli_subcommand: "policy ls".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<PolicyListResult>(),
        },
        CommandSpec {
            name: "policy.set".to_owned(),
            summary: "Grant or deny a tool permission rule for a client (`X-live` remains capped at `ask`).".to_owned(),
            toolset: Toolset::Danger,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: Agents must never modify their own authorization rules.".to_owned()),
            cli_subcommand: "policy set".to_owned(),
            input_schema: schema_value::<PolicySetParams>(),
            output_schema: schema_value::<PolicySetResult>(),
        },
        CommandSpec {
            name: "policy.reset".to_owned(),
            summary: "Reset custom authorization rules back to Jooy's default risk matrix.".to_owned(),
            toolset: Toolset::Danger,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: Agents must never reset authorization rules.".to_owned()),
            cli_subcommand: "policy reset".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<PolicyResetResult>(),
        },
        CommandSpec {
            name: "consent.list".to_owned(),
            summary: "List pending interactive consent requests awaiting privileged GUI approval.".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Read,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: consent approval queue belongs strictly to privileged GUI.".to_owned()),
            cli_subcommand: "consent ls".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<ConsentListResult>(),
        },
        CommandSpec {
            name: "consent.respond".to_owned(),
            summary: "Approve or deny a pending consent prompt from the privileged GUI.".to_owned(),
            toolset: Toolset::Danger,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: Agents must never self-approve consent prompts.".to_owned()),
            cli_subcommand: "consent respond".to_owned(),
            input_schema: schema_value::<ConsentRespondParams>(),
            output_schema: schema_value::<ConsentRespondResult>(),
        },
        CommandSpec {
            name: "models.set_key".to_owned(),
            summary: "Store a BYOK provider API key in Jooy's local SecretStore.".to_owned(),
            toolset: Toolset::Agent,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: global BYOK provider keys are configured by the user via GUI or CLI.".to_owned()),
            cli_subcommand: "models set-key".to_owned(),
            input_schema: schema_value::<ModelSetKeyParams>(),
            output_schema: schema_value::<ModelSetKeyResult>(),
        },
        CommandSpec {
            name: "git.remote.connect".to_owned(),
            summary: "Connect a Git remote URL or create a new GitHub repository (`git` + `git2` fallback).".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::ExternalSandbox,
            mcp_tool: Some("git_remote_connect".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "git remote".to_owned(),
            input_schema: schema_value::<GitRemoteConnectParams>(),
            output_schema: schema_value::<GitRemoteConnectResult>(),
        },
        CommandSpec {
            name: "git.branch".to_owned(),
            summary: "Create or switch a local Git branch inside an application repository via `git2`.".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::Write,
            mcp_tool: Some("git_branch".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "git branch".to_owned(),
            input_schema: schema_value::<GitBranchParams>(),
            output_schema: schema_value::<GitBranchResult>(),
        },
        CommandSpec {
            name: "git.sync".to_owned(),
            summary: "Inspect Git sync/conflict status or push/pull commits (`system git` first + vendored `git2` fallback).".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::ExternalSandbox,
            mcp_tool: Some("git_sync".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "git sync".to_owned(),
            input_schema: schema_value::<GitSyncParams>(),
            output_schema: schema_value::<GitSyncResult>(),
        },
        CommandSpec {
            name: "deploy.preview".to_owned(),
            summary: "Run mandatory `bundle-secrets` scan and deploy a Sandbox Preview (Vercel Preview or Docker Compose export).".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::ExternalSandbox,
            mcp_tool: Some("deploy_preview".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "deploy".to_owned(),
            input_schema: schema_value::<DeployParams>(),
            output_schema: schema_value::<DeployResult>(),
        },
        CommandSpec {
            name: "deploy.production".to_owned(),
            summary: "Run mandatory `bundle-secrets` scan and deploy to Production (`X-live`, always requires human approval).".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::ExternalLive,
            mcp_tool: Some("deploy_production".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "deploy --prod".to_owned(),
            input_schema: schema_value::<DeployParams>(),
            output_schema: schema_value::<DeployResult>(),
        },
        CommandSpec {
            name: "packs.list".to_owned(),
            summary: "List built-in, installed, and private-registry Domain Packs (`jooy.pack.toml`).".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::Read,
            mcp_tool: Some("packs_list".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "pack ls".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<PacksListResult>(),
        },
        CommandSpec {
            name: "pack.install".to_owned(),
            summary: "Install an external Domain Pack from a local directory or Git URL into `~/.jooy/packs`.".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::ExternalSandbox,
            mcp_tool: Some("pack_install".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "pack install".to_owned(),
            input_schema: schema_value::<PackInstallParams>(),
            output_schema: schema_value::<PackInstallResult>(),
        },
        CommandSpec {
            name: "module.add".to_owned(),
            summary: "Assemble a Feature Module (`payments/stripe`, `catalog/shopify-headless`, etc.) into an application.".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::Write,
            mcp_tool: Some("module_add".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "module add".to_owned(),
            input_schema: schema_value::<ModuleAddParams>(),
            output_schema: schema_value::<ModuleAddResult>(),
        },
        CommandSpec {
            name: "db.migrate".to_owned(),
            summary: "Run database schema migrations for an application (`M6-T02`).".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::Write,
            mcp_tool: Some("db_migrate".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "db migrate".to_owned(),
            input_schema: schema_value::<AppIdParams>(),
            output_schema: schema_value::<DbActionResult>(),
        },
        CommandSpec {
            name: "db.seed".to_owned(),
            summary: "Seed sample domain data (e.g. 20 multi-variant SKUs & local media) into the application database.".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::Write,
            mcp_tool: Some("db_seed".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "db seed".to_owned(),
            input_schema: schema_value::<AppIdParams>(),
            output_schema: schema_value::<DbActionResult>(),
        },
        CommandSpec {
            name: "webhook.trigger".to_owned(),
            summary: "Deliver a cryptographically-signed simulated webhook (`Stripe`, `Shopify`, or `Generic HMAC`) to a running service.".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::Write,
            mcp_tool: Some("webhook_trigger".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "webhook trigger".to_owned(),
            input_schema: schema_value::<WebhookTriggerParams>(),
            output_schema: schema_value::<WebhookDeliveryWire>(),
        },
        CommandSpec {
            name: "webhook.logs".to_owned(),
            summary: "Read recorded local webhook deliveries and HTTP status codes for an application.".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::Read,
            mcp_tool: Some("webhook_logs".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "webhook logs".to_owned(),
            input_schema: schema_value::<WebhookLogsParams>(),
            output_schema: schema_value::<WebhookLogsResult>(),
        },
        CommandSpec {
            name: "tunnel.open".to_owned(),
            summary: "Open an on-demand temporary HTTPS public callback tunnel (`CloudflareQuickTunnelProvider`) for a running sandbox service.".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::ExternalSandbox,
            mcp_tool: Some("tunnel_open".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "tunnel open".to_owned(),
            input_schema: schema_value::<TunnelOpenParams>(),
            output_schema: schema_value::<TunnelOpenResult>(),
        },
        CommandSpec {
            name: "preview.act".to_owned(),
            summary: "Run dual-viewport (`1440x900` + `390x844`) transaction funnel & black-box adversarial verification against the live preview.".to_owned(),
            toolset: Toolset::Integrations,
            risk: RiskLevel::Write,
            mcp_tool: Some("preview_act".to_owned()),
            mcp_exemption_reason: None,
            cli_subcommand: "preview act".to_owned(),
            input_schema: schema_value::<PreviewActParams>(),
            output_schema: schema_value::<PreviewActResult>(),
        },
        CommandSpec {
            name: "token.create".to_owned(),
            summary: "Mint a workspace-scoped HTTP Bearer token bound to `workspace_root`, `allowed_toolsets`, and `env_profile` (`M6-T06`).".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Destructive,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: Scoped HTTP tokens are minted exclusively by administrators via CLI or GUI.".to_owned()),
            cli_subcommand: "token create".to_owned(),
            input_schema: schema_value::<ScopedTokenCreateParams>(),
            output_schema: schema_value::<ScopedTokenCreateResult>(),
        },
        CommandSpec {
            name: "token.list".to_owned(),
            summary: "List active workspace-scoped HTTP tokens (secret token values are never returned).".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Read,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: Scoped HTTP token inventory is restricted to CLI or GUI administrators.".to_owned()),
            cli_subcommand: "token ls".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::<ScopedTokensListResult>(),
        },
        CommandSpec {
            name: "token.revoke".to_owned(),
            summary: "Revoke a workspace-scoped HTTP token by `token_id`.".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Security exemption: Scoped HTTP tokens are managed exclusively via CLI or GUI.".to_owned()),
            cli_subcommand: "token revoke".to_owned(),
            input_schema: schema_value::<ScopedTokenRevokeParams>(),
            output_schema: schema_value::<ScopedTokenRevokeResult>(),
        },
    ]
}

/// Validates all registry invariants (`TS-UNIT-03`).
pub fn validate_registry(specs: &[CommandSpec]) -> Result<(), String> {
    let mut names = HashSet::new();
    let mut mcp_names = HashSet::new();
    for spec in specs {
        if !names.insert(spec.name.as_str()) {
            return Err(format!("duplicate command name: {}", spec.name));
        }
        if spec.cli_subcommand.trim().is_empty() {
            return Err(format!("command {} missing cli_subcommand", spec.name));
        }
        match (&spec.mcp_tool, &spec.mcp_exemption_reason) {
            (Some(tool), None) => {
                if !mcp_names.insert(tool.as_str()) {
                    return Err(format!("duplicate mcp_tool name: {tool}"));
                }
            }
            (None, Some(reason)) if !reason.trim().is_empty() => {}
            _ => {
                return Err(format!(
                    "command {} must define either mcp_tool OR non-empty mcp_exemption_reason",
                    spec.name
                ));
            }
        }
        if !spec.input_schema.is_object() || !spec.output_schema.is_object() {
            return Err(format!("command {} has non-object JSON schema", spec.name));
        }
    }
    Ok(())
}

/// Exports deterministic TypeScript definitions via `specta` for the Tauri frontend.
pub fn export_typescript_bindings() -> Result<String, String> {
    let types = specta::Types::default()
        .register::<ProtocolVersion>()
        .register::<VersionCompatibility>()
        .register::<ClientRole>()
        .register::<RiskLevel>()
        .register::<EnvProfile>()
        .register::<Toolset>()
        .register::<DaemonDiscovery>()
        .register::<HandshakeParams>()
        .register::<HandshakeResult>()
        .register::<RpcErrorPayload>()
        .register::<EmptyParams>()
        .register::<PingParams>()
        .register::<PingResult>()
        .register::<SystemInfoResult>()
        .register::<DoctorParams>()
        .register::<DoctorCheckWire>()
        .register::<DoctorResult>()
        .register::<ShutdownResult>()
        .register::<TemplateSummary>()
        .register::<TemplatesListResult>()
        .register::<AppSummary>()
        .register::<AppsListResult>()
        .register::<AppIdParams>()
        .register::<AppCreateParams>()
        .register::<AppImportParams>()
        .register::<AppDetailResult>()
        .register::<AppDeleteParams>()
        .register::<AppDeleteResult>()
        .register::<AppRunParams>()
        .register::<ServiceRuntimeWire>()
        .register::<AppStatusResult>()
        .register::<AppStopResult>()
        .register::<LogsReadParams>()
        .register::<LogEntryWire>()
        .register::<LogsReadResult>()
        .register::<DiagnosticProblemWire>()
        .register::<ProblemsCheckResult>()
        .register::<PreviewSnapshotParams>()
        .register::<DomNodeWire>()
        .register::<PreviewSnapshotResult>()
        .register::<PreviewScreenshotParams>()
        .register::<PreviewScreenshotResult>()
        .register::<VersionsListParams>()
        .register::<CommitInfoWire>()
        .register::<VersionsListResult>()
        .register::<VersionCheckpointParams>()
        .register::<VersionCheckpointResult>()
        .register::<VersionDiffParams>()
        .register::<VersionDiffResult>()
        .register::<VersionRevertParams>()
        .register::<VersionRevertResult>()
        .register::<EnvVarSchemaItem>()
        .register::<EnvSchemaParams>()
        .register::<EnvSchemaResult>()
        .register::<EnvSetSecretParams>()
        .register::<EnvSetSecretResult>()
        .register::<VaultUnlockParams>()
        .register::<VaultUnlockResult>()
        .register::<ComponentSelectionWire>()
        .register::<PreviewSelectionGetResult>()
        .register::<PreviewSelectionSetParams>()
        .register::<FilesListParams>()
        .register::<FileEntryWire>()
        .register::<FilesListResult>()
        .register::<FileReadParams>()
        .register::<FileReadResult>()
        .register::<CodeSearchParams>()
        .register::<CodeSearchMatchWire>()
        .register::<CodeSearchResult>()
        .register::<FileWriteParams>()
        .register::<FileWriteResult>()
        .register::<FileEditParams>()
        .register::<FileEditResult>()
        .register::<FileRenameParams>()
        .register::<FileRenameResult>()
        .register::<FileDeleteParams>()
        .register::<FileDeleteResult>()
        .register::<DepsAddParams>()
        .register::<DepsAddResult>()
        .register::<PolicyDecision>()
        .register::<ConsentDecisionScope>()
        .register::<PolicyRuleWire>()
        .register::<PolicyListResult>()
        .register::<PolicySetParams>()
        .register::<PolicySetResult>()
        .register::<PolicyResetResult>()
        .register::<PendingConsentWire>()
        .register::<ConsentListResult>()
        .register::<ConsentRespondParams>()
        .register::<ConsentRespondResult>()
        .register::<ChatMode>()
        .register::<ModelInfoWire>()
        .register::<ModelsListResult>()
        .register::<ModelSetKeyParams>()
        .register::<ModelSetKeyResult>()
        .register::<ChatSummaryWire>()
        .register::<ChatsListResult>()
        .register::<ChatSendParams>()
        .register::<TurnToolCallWire>()
        .register::<TurnStatusResult>()
        .register::<TurnIdParams>()
        .register::<TurnCancelResult>()
        .register::<DaemonEventWire>()
        .register::<GitRemoteConnectParams>()
        .register::<GitRemoteConnectResult>()
        .register::<GitBranchParams>()
        .register::<GitBranchResult>()
        .register::<GitSyncAction>()
        .register::<GitSyncParams>()
        .register::<GitSyncResult>()
        .register::<DeployTarget>()
        .register::<DeployParams>()
        .register::<DeployResult>()
        .register::<PackSummaryWire>()
        .register::<PacksListResult>()
        .register::<PackInstallParams>()
        .register::<PackInstallResult>()
        .register::<ModuleAddParams>()
        .register::<ModuleAddResult>()
        .register::<DbActionResult>()
        .register::<WebhookTriggerParams>()
        .register::<WebhookDeliveryWire>()
        .register::<WebhookLogsParams>()
        .register::<WebhookLogsResult>()
        .register::<TunnelOpenParams>()
        .register::<TunnelOpenResult>()
        .register::<PreviewActParams>()
        .register::<JourneyStepWire>()
        .register::<PreviewActResult>()
        .register::<ScopedTokenCreateParams>()
        .register::<ScopedTokenCreateResult>()
        .register::<ScopedTokenInfoWire>()
        .register::<ScopedTokensListResult>()
        .register::<ScopedTokenRevokeParams>()
        .register::<ScopedTokenRevokeResult>();

    let exporter = specta_typescript::Typescript::default()
        .header("// @generated by `jooy-types` (specta). Do not edit manually.\n");
    exporter
        .export(&types, specta_serde::Format)
        .map_err(|err| format!("specta export error: {err}"))
}

/// Generates deterministic CLI & MCP reference documentation directly from the single
/// authoritative `command_registry()` (`M5-T05` zero-drift CI gate).
pub fn export_reference_markdown() -> String {
    use std::fmt::Write as _;

    let specs = command_registry();
    let mcp_count = specs.iter().filter(|s| s.mcp_tool.is_some()).count();
    let mut md = String::new();

    let _ = writeln!(
        md,
        "<!-- @generated by `jooy-types::export_reference_markdown`. Do not edit manually. -->"
    );
    let _ = writeln!(md, "# Jooy CLI & MCP Command Reference\n");
    let _ = writeln!(
        md,
        "- **Protocol Version**: `{}.{}`",
        CURRENT_PROTOCOL.major, CURRENT_PROTOCOL.minor
    );
    let _ = writeln!(md, "- **Registered RPC Commands**: `{}`", specs.len());
    let _ = writeln!(md, "- **Exposed MCP Tools**: `{}`\n", mcp_count);

    let _ = writeln!(md, "## Command Matrix\n");
    let _ = writeln!(
        md,
        "| RPC Method | Toolset | Risk | CLI Subcommand | MCP Tool / Exemption | Summary |"
    );
    let _ = writeln!(md, "|---|---|---|---|---|---|");

    for spec in &specs {
        let risk_label = match spec.risk {
            RiskLevel::Read => "`R`",
            RiskLevel::Write => "`W`",
            RiskLevel::Destructive => "`D`",
            RiskLevel::ExternalSandbox => "`X-sandbox`",
            RiskLevel::ExternalLive => "`X-live`",
        };
        let toolset_label = format!("{:?}", spec.toolset).to_ascii_lowercase();
        let mcp_col = match (&spec.mcp_tool, &spec.mcp_exemption_reason) {
            (Some(tool), _) => format!("`{tool}`"),
            (None, Some(reason)) => format!("*Exempt*: {}", reason.replace('|', "\\|")),
            _ => "-".to_owned(),
        };
        let _ = writeln!(
            md,
            "| `{}` | `{}` | {} | `jooy {}` | {} | {} |",
            spec.name,
            toolset_label,
            risk_label,
            spec.cli_subcommand,
            mcp_col,
            spec.summary.replace('|', "\\|")
        );
    }

    md
}

/// Exports deterministic OpenRPC 1.3 JSON specification from `command_registry()` (`M6-T06`).
pub fn export_openrpc_json() -> String {
    let specs = command_registry();
    let methods: Vec<serde_json::Value> = specs
        .into_iter()
        .map(|s| {
            serde_json::json!({
                "name": s.name,
                "summary": s.summary,
                "tags": [{ "name": format!("{:?}", s.toolset).to_ascii_lowercase() }],
                "params": [{
                    "name": "params",
                    "required": true,
                    "schema": s.input_schema,
                }],
                "result": {
                    "name": "result",
                    "schema": s.output_schema,
                }
            })
        })
        .collect();

    let doc = serde_json::json!({
        "openrpc": "1.3.2",
        "info": {
            "title": "Jooy Headless Engine OpenRPC API",
            "version": format!("{}.{}", CURRENT_PROTOCOL.major, CURRENT_PROTOCOL.minor),
            "license": { "name": "LicenseRef-MITNC-1.0" }
        },
        "methods": methods,
    });
    serde_json::to_string_pretty(&doc).expect("serialize OpenRPC document") + "\n"
}

/// Generates zero-drift TypeScript SDK method types & bindings for `@jooy/sdk` (`M6-T06`).
pub fn export_sdk_typescript() -> Result<String, String> {
    let base_types = export_typescript_bindings()?;
    let mut out = String::with_capacity(base_types.len() + 2048);
    out.push_str(&base_types);
    out.push_str("\nexport const JOOY_OPENRPC_METHODS = [\n");
    for spec in command_registry() {
        out.push_str(&format!("  \"{}\",\n", spec.name));
    }
    out.push_str(
        "] as const;\n\nexport type JooyRpcMethod = (typeof JOOY_OPENRPC_METHODS)[number];\n",
    );
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn ts_unit_03_registry_invariants_and_json_schemas() {
        let specs = command_registry();
        assert!(specs.len() >= 25);
        validate_registry(&specs).expect("command registry invariants must hold");
    }

    #[test]
    fn ts_int_02_protocol_version_anti_ping_pong_rules() {
        let daemon = ProtocolVersion { major: 1, minor: 2 };
        assert_eq!(
            daemon.check_client(ProtocolVersion { major: 1, minor: 0 }),
            VersionCompatibility::Compatible
        );
        assert_eq!(
            daemon.check_client(ProtocolVersion { major: 1, minor: 3 }),
            VersionCompatibility::DaemonUpgradeRecommended
        );
        assert_eq!(
            daemon.check_client(ProtocolVersion { major: 2, minor: 0 }),
            VersionCompatibility::IncompatibleMajor
        );
    }

    #[test]
    fn ts_unit_03_typescript_bindings_up_to_date() {
        let generated = export_typescript_bindings().expect("specta TS generation must succeed");
        let bindings_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/desktop/src/generated/bindings.ts");

        if std::env::var("JOOY_UPDATE_BINDINGS").as_deref() == Ok("1") || !bindings_path.exists() {
            if let Some(parent) = bindings_path.parent() {
                std::fs::create_dir_all(parent).expect("create generated dir");
            }
            std::fs::write(&bindings_path, &generated).expect("write bindings.ts");
        }

        let on_disk = std::fs::read_to_string(&bindings_path)
            .expect("apps/desktop/src/generated/bindings.ts must exist")
            .replace("\r\n", "\n");
        assert_eq!(
            on_disk,
            generated.replace("\r\n", "\n"),
            "TypeScript bindings drifted! Re-run with JOOY_UPDATE_BINDINGS=1 cargo test -p jooy-types"
        );
    }

    #[test]
    fn ts_unit_03_reference_docs_up_to_date() {
        let generated = export_reference_markdown();
        let docs_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/cli-and-mcp.md");

        if std::env::var("JOOY_UPDATE_BINDINGS").as_deref() == Ok("1") || !docs_path.exists() {
            if let Some(parent) = docs_path.parent() {
                std::fs::create_dir_all(parent).expect("create docs/reference dir");
            }
            std::fs::write(&docs_path, &generated).expect("write docs/reference/cli-and-mcp.md");
        }

        let on_disk = std::fs::read_to_string(&docs_path)
            .expect("docs/reference/cli-and-mcp.md must exist")
            .replace("\r\n", "\n");
        assert_eq!(
            on_disk,
            generated.replace("\r\n", "\n"),
            "CLI/MCP reference docs drifted! Re-run with JOOY_UPDATE_BINDINGS=1 cargo test -p jooy-types"
        );
    }

    #[test]
    fn ts_unit_03_openrpc_and_sdk_bindings_up_to_date() {
        let openrpc = export_openrpc_json();
        let openrpc_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/reference/openrpc.json");
        let sdk_ts = export_sdk_typescript().expect("export SDK TS");
        let sdk_path =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../packages/sdk/src/generated.ts");

        if std::env::var("JOOY_UPDATE_BINDINGS").as_deref() == Ok("1") || !openrpc_path.exists() {
            if let Some(parent) = openrpc_path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&openrpc_path, &openrpc).unwrap();
        }
        if std::env::var("JOOY_UPDATE_BINDINGS").as_deref() == Ok("1") || !sdk_path.exists() {
            if let Some(parent) = sdk_path.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&sdk_path, &sdk_ts).unwrap();
        }

        assert_eq!(
            std::fs::read_to_string(&openrpc_path)
                .unwrap()
                .replace("\r\n", "\n"),
            openrpc.replace("\r\n", "\n"),
            "OpenRPC spec drifted! Re-run with JOOY_UPDATE_BINDINGS=1 cargo test -p jooy-types"
        );
        assert_eq!(
            std::fs::read_to_string(&sdk_path)
                .unwrap()
                .replace("\r\n", "\n"),
            sdk_ts.replace("\r\n", "\n"),
            "SDK TypeScript bindings drifted! Re-run with JOOY_UPDATE_BINDINGS=1 cargo test -p jooy-types"
        );
    }
}
