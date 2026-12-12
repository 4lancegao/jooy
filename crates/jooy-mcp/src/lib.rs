//! Jooy MCP Server bridge (`rmcp`, expanded in M2).
//! Maps non-exempt `CommandSpec` entries from `jooy-types` into MCP tool definitions.

use std::collections::HashSet;

use jooy_types::{CommandSpec, RiskLevel, Toolset, command_registry};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolManifestEntry {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub toolset: Toolset,
    pub risk: RiskLevel,
}

/// Builds the filtered MCP tool manifest from the single authoritative command registry.
pub fn build_mcp_tool_manifest(
    enabled_toolsets: Option<&HashSet<Toolset>>,
    read_only: bool,
) -> Vec<McpToolManifestEntry> {
    command_registry()
        .into_iter()
        .filter_map(|spec: CommandSpec| {
            let mcp_name = spec.mcp_tool?;
            if read_only && spec.risk != RiskLevel::Read {
                return None;
            }
            if let Some(allowed) = enabled_toolsets
                && !allowed.contains(&spec.toolset)
            {
                return None;
            }
            // Touch `rmcp` protocol version constant to keep SDK version pinned in M0 compilation.
            let _ = rmcp::model::ProtocolVersion::LATEST;
            Some(McpToolManifestEntry {
                name: mcp_name,
                description: spec.summary,
                input_schema: spec.input_schema,
                toolset: spec.toolset,
                risk: spec.risk,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_filter_excludes_mutating_and_exempt_commands() {
        let tools = build_mcp_tool_manifest(None, true);
        assert!(!tools.is_empty());
        assert!(tools.iter().all(|t| t.risk == RiskLevel::Read));
        assert!(!tools.iter().any(|t| t.name == "env_set_secret"));
    }
}
