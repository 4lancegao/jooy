//! Shared wire contracts, capability registry metadata, JSON Schema builders,
//! and TypeScript binding generation (`specta`) for Jooy (`M0-T03` / `M1-T13`).

use std::collections::HashSet;

use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;

/// Current daemon wire protocol version (`major.minor`).
pub const CURRENT_PROTOCOL: ProtocolVersion = ProtocolVersion { major: 1, minor: 1 };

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

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct AppCreateParams {
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub template: Option<String>,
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
        .register::<VaultUnlockResult>();

    let exporter = specta_typescript::Typescript::default()
        .header("// @generated by `jooy-types` (specta). Do not edit manually.\n");
    exporter
        .export(&types, specta_serde::Format)
        .map_err(|err| format!("specta export error: {err}"))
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
}
