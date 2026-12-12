//! Shared wire contracts, capability registry metadata, JSON Schema builders,
//! and TypeScript binding generation (`specta`) for Jooy.

use std::collections::HashSet;

use schemars::{JsonSchema, schema_for};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta::Type;

/// Current daemon wire protocol version (`major.minor`).
pub const CURRENT_PROTOCOL: ProtocolVersion = ProtocolVersion { major: 1, minor: 0 };

/// Wire protocol version using `major.minor` compatibility rules:
/// - `major` mismatch: incompatible.
/// - `daemon.minor >= client.minor`: compatible (older CLI will NOT downgrade-restart a newer GUI daemon).
/// - `daemon.minor < client.minor`: client is newer and may recommend a smooth daemon upgrade.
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

/// Verified caller role enforced by three-tier credential separation (ADR / 05-security-model).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum ClientRole {
    /// Privileged Tauri desktop shell authenticated via out-of-band GUI token.
    Gui,
    /// Local CLI authenticated via `daemon.json` client token.
    Cli,
    /// External MCP client bridging via `daemon.json` client token.
    Mcp,
    /// Built-in `pi` subprocess authenticated via per-app/per-turn session token.
    PiSession,
    /// Scoped HTTP bearer token bound to a specific workspace.
    HttpScoped,
}

/// Operation risk classification governing policy & `ConsentBroker` checks.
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

/// Environment profile separating sandbox testing from real money / production mutations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(rename_all = "snake_case")]
pub enum EnvProfile {
    Sandbox,
    Live,
}

/// Logical MCP / policy toolset grouping.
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

/// Runtime metadata written atomically to `JOOY_HOME/daemon.json` (permissions `0600`).
/// Note: The privileged `gui_token` is NEVER written to `daemon.json`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct DaemonDiscovery {
    pub pid: u32,
    pub protocol: ProtocolVersion,
    pub ipc_endpoint: String,
    pub http_addr: Option<String>,
    pub client_token: String,
    pub started_at_unix_ms: f64,
}

/// First record sent on a new IPC connection to authenticate and verify protocol compatibility.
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

/// Standard JSON-RPC 2.0 request envelope over LF-delimited JSONL IPC or HTTP `/rpc`.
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

/// Structured error payload with Agent-readable `hint`.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct RpcErrorPayload {
    pub code: i32,
    pub error_key: String,
    pub message: String,
    pub hint: Option<String>,
}

/// Standard JSON-RPC 2.0 response envelope.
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
    pub profile: EnvProfile,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, Type)]
pub struct EnvSetSecretResult {
    pub saved: bool,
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

/// Returns the canonical M0 command registry (expanded across M1-M6, checked by `TS-UNIT-03`).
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
            name: "system.shutdown".to_owned(),
            summary: "Gracefully stop the user daemon.".to_owned(),
            toolset: Toolset::System,
            risk: RiskLevel::Write,
            mcp_tool: None,
            mcp_exemption_reason: Some("Lifecycle control restricted to CLI/GUI host.".to_owned()),
            cli_subcommand: "daemon stop".to_owned(),
            input_schema: schema_value::<EmptyParams>(),
            output_schema: schema_value::< serde_json::Map<String, Value> >(),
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
        .register::<AppSummary>()
        .register::<AppsListResult>()
        .register::<EnvVarSchemaItem>()
        .register::<EnvSchemaParams>()
        .register::<EnvSchemaResult>();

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
        assert!(!specs.is_empty());
        validate_registry(&specs).expect("command registry invariants must hold");
    }

    #[test]
    fn ts_int_02_protocol_version_anti_ping_pong_rules() {
        let daemon = ProtocolVersion { major: 1, minor: 2 };
        // Older client (1.0) talking to newer daemon (1.2) -> Compatible (no downgrade restart!)
        assert_eq!(
            daemon.check_client(ProtocolVersion { major: 1, minor: 0 }),
            VersionCompatibility::Compatible
        );
        // Newer client (1.3) talking to older daemon (1.2) -> DaemonUpgradeRecommended
        assert_eq!(
            daemon.check_client(ProtocolVersion { major: 1, minor: 3 }),
            VersionCompatibility::DaemonUpgradeRecommended
        );
        // Major mismatch -> IncompatibleMajor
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
