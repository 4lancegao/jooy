//! Non-destructive `jooy mcp install` merger for Claude Code, Cursor, Codex, Gemini CLI, and VS Code,
//! plus `jooy skill print` `SKILL.md` generator (`M2-T06` / `TS-UNIT-09`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::ValueEnum;
use serde::Serialize;
use serde_json::{Map, Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum McpTargetClient {
    ClaudeCode,
    Cursor,
    Codex,
    Gemini,
    Vscode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum InstallScope {
    User,
    Project,
}

#[derive(Debug, Clone)]
pub struct McpInstallRequest {
    pub client: McpTargetClient,
    pub scope: InstallScope,
    pub project_dir: PathBuf,
    pub explicit_config_path: Option<PathBuf>,
    pub jooy_command: String,
    pub toolsets: Option<String>,
    pub read_only: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct McpInstallReport {
    pub client: McpTargetClient,
    pub scope: InstallScope,
    pub config_path: String,
    pub backup_path: Option<String>,
    pub changed: bool,
}

fn user_home_dir() -> Result<PathBuf> {
    #[cfg(windows)]
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.trim().is_empty()
    {
        return Ok(PathBuf::from(profile));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        return Ok(PathBuf::from(home));
    }
    bail!("unable to resolve user home directory for MCP configuration")
}

pub fn resolve_client_config_path(
    client: McpTargetClient,
    scope: InstallScope,
    project_dir: &Path,
) -> Result<PathBuf> {
    match scope {
        InstallScope::Project => Ok(match client {
            McpTargetClient::ClaudeCode => project_dir.join(".mcp.json"),
            McpTargetClient::Cursor => project_dir.join(".cursor").join("mcp.json"),
            McpTargetClient::Codex => project_dir.join(".codex").join("config.toml"),
            McpTargetClient::Gemini => project_dir.join(".gemini").join("settings.json"),
            McpTargetClient::Vscode => project_dir.join(".vscode").join("mcp.json"),
        }),
        InstallScope::User => {
            let home = user_home_dir()?;
            Ok(match client {
                McpTargetClient::ClaudeCode => home.join(".claude.json"),
                McpTargetClient::Cursor => home.join(".cursor").join("mcp.json"),
                McpTargetClient::Codex => home.join(".codex").join("config.toml"),
                McpTargetClient::Gemini => home.join(".gemini").join("settings.json"),
                McpTargetClient::Vscode => {
                    #[cfg(target_os = "macos")]
                    {
                        home.join("Library")
                            .join("Application Support")
                            .join("Code")
                            .join("User")
                            .join("mcp.json")
                    }
                    #[cfg(target_os = "windows")]
                    {
                        if let Ok(appdata) = std::env::var("APPDATA")
                            && !appdata.trim().is_empty()
                        {
                            PathBuf::from(appdata)
                                .join("Code")
                                .join("User")
                                .join("mcp.json")
                        } else {
                            home.join("AppData")
                                .join("Roaming")
                                .join("Code")
                                .join("User")
                                .join("mcp.json")
                        }
                    }
                    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                    {
                        home.join(".config")
                            .join("Code")
                            .join("User")
                            .join("mcp.json")
                    }
                }
            })
        }
    }
}

fn build_mcp_args(toolsets: Option<&str>, read_only: bool) -> Vec<String> {
    let mut args = vec!["mcp".to_owned()];
    if let Some(ts) = toolsets.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("--toolsets".to_owned());
        args.push(ts.to_owned());
    }
    if read_only {
        args.push("--read-only".to_owned());
    }
    args
}

/// Strips JSONC `//` line comments, `/* ... */` block comments, and trailing commas before `}` or `]`
/// strictly outside JSON string literals (`TS-UNIT-09` minor format flaw resilience).
pub fn sanitize_jsonc(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut no_comments = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            no_comments.push(b);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }

        if b == b'"' {
            in_str = true;
            no_comments.push(b);
            i += 1;
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }

        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }

        no_comments.push(b);
        i += 1;
    }

    // Second pass: strip trailing commas `,` when the next non-whitespace token is `}` or `]`.
    let mut clean = Vec::with_capacity(no_comments.len());
    let mut j = 0;
    in_str = false;
    escaped = false;

    while j < no_comments.len() {
        let b = no_comments[j];
        if in_str {
            clean.push(b);
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_str = false;
            }
            j += 1;
            continue;
        }

        if b == b'"' {
            in_str = true;
            clean.push(b);
            j += 1;
            continue;
        }

        if b == b',' {
            let mut k = j + 1;
            while k < no_comments.len() && no_comments[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < no_comments.len() && (no_comments[k] == b'}' || no_comments[k] == b']') {
                j += 1;
                continue;
            }
        }

        clean.push(b);
        j += 1;
    }

    String::from_utf8_lossy(&clean).into_owned()
}

fn merge_json_client_config(
    existing_raw: Option<&str>,
    client: McpTargetClient,
    command: &str,
    args: &[String],
) -> Result<(String, bool)> {
    let root_servers_key = match client {
        McpTargetClient::Vscode => "servers",
        _ => "mcpServers",
    };

    let jooy_entry = match client {
        McpTargetClient::ClaudeCode | McpTargetClient::Vscode => json!({
            "type": "stdio",
            "command": command,
            "args": args,
        }),
        McpTargetClient::Cursor | McpTargetClient::Gemini => json!({
            "command": command,
            "args": args,
        }),
        McpTargetClient::Codex => unreachable!("Codex uses TOML merger"),
    };

    let mut root_obj: Map<String, Value> = match existing_raw.map(str::trim) {
        None | Some("") => Map::new(),
        Some(non_empty) => {
            let sanitized = sanitize_jsonc(non_empty);
            let parsed: Value = serde_json::from_str(&sanitized)
                .context("existing MCP JSON configuration is malformed")?;
            match parsed {
                Value::Object(map) => map,
                _ => bail!("existing MCP JSON configuration root must be an object"),
            }
        }
    };

    let servers_val = root_obj
        .entry(root_servers_key.to_owned())
        .or_insert_with(|| Value::Object(Map::new()));
    let Some(servers_map) = servers_val.as_object_mut() else {
        bail!("existing '{root_servers_key}' field in MCP configuration is not a JSON object");
    };

    if servers_map.get("jooy") == Some(&jooy_entry)
        && let Some(raw) = existing_raw
        && serde_json::from_str::<Value>(raw).is_ok()
    {
        return Ok((raw.to_owned(), false));
    }

    servers_map.insert("jooy".to_owned(), jooy_entry);
    let mut rendered = serde_json::to_string_pretty(&Value::Object(root_obj))?;
    rendered.push('\n');
    let changed = existing_raw.is_none_or(|old| old != rendered);
    Ok((rendered, changed))
}

fn merge_codex_toml_config(
    existing_raw: Option<&str>,
    command: &str,
    args: &[String],
) -> Result<(String, bool)> {
    let mut root_table: toml::Table = match existing_raw.map(str::trim) {
        None | Some("") => toml::Table::new(),
        Some(non_empty) => {
            toml::from_str(non_empty).context("existing Codex config.toml is malformed")?
        }
    };

    let mut jooy_tbl = toml::Table::new();
    jooy_tbl.insert(
        "command".to_owned(),
        toml::Value::String(command.to_owned()),
    );
    jooy_tbl.insert(
        "args".to_owned(),
        toml::Value::Array(args.iter().cloned().map(toml::Value::String).collect()),
    );
    let desired_val = toml::Value::Table(jooy_tbl);

    let mcp_servers_entry = root_table
        .entry("mcp_servers")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    let Some(mcp_servers_tbl) = mcp_servers_entry.as_table_mut() else {
        bail!("existing `mcp_servers` key in Codex config.toml is not a TOML table");
    };

    if mcp_servers_tbl.get("jooy") == Some(&desired_val)
        && let Some(raw) = existing_raw
    {
        return Ok((raw.to_owned(), false));
    }

    mcp_servers_tbl.insert("jooy".to_owned(), desired_val);
    let rendered = toml::to_string_pretty(&root_table)?;
    let changed = existing_raw.is_none_or(|old| old != rendered);
    Ok((rendered, changed))
}

/// Non-destructively installs or updates the `"jooy"` MCP server entry for the target AI client.
pub fn install_mcp_client_config(req: &McpInstallRequest) -> Result<McpInstallReport> {
    if let Some(ref ts) = req.toolsets {
        let _ = jooy_mcp::parse_toolsets_arg(Some(ts))?;
    }

    let target_path = match &req.explicit_config_path {
        Some(p) => p.clone(),
        None => resolve_client_config_path(req.client, req.scope, &req.project_dir)?,
    };

    let existing_raw = if target_path.exists() {
        Some(
            std::fs::read_to_string(&target_path)
                .with_context(|| format!("read existing config {}", target_path.display()))?,
        )
    } else {
        None
    };

    let args = build_mcp_args(req.toolsets.as_deref(), req.read_only);
    let (new_content, changed) = match req.client {
        McpTargetClient::Codex => {
            merge_codex_toml_config(existing_raw.as_deref(), &req.jooy_command, &args)?
        }
        other => {
            merge_json_client_config(existing_raw.as_deref(), other, &req.jooy_command, &args)?
        }
    };

    let mut backup_path = None;
    if changed {
        if let Some(parent) = target_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create parent dir {}", parent.display()))?;
        }

        if let Some(ref old) = existing_raw
            && !old.trim().is_empty()
        {
            let bak = PathBuf::from(format!("{}.bak", target_path.display()));
            std::fs::write(&bak, old).with_context(|| format!("write backup {}", bak.display()))?;
            backup_path = Some(bak.to_string_lossy().into_owned());
        }

        let tmp = target_path.with_extension(format!("tmp.{}", std::process::id()));
        std::fs::write(&tmp, &new_content)
            .with_context(|| format!("write temp config {}", tmp.display()))?;
        std::fs::rename(&tmp, &target_path)
            .with_context(|| format!("replace config {}", target_path.display()))?;
    }

    Ok(McpInstallReport {
        client: req.client,
        scope: req.scope,
        config_path: target_path.to_string_lossy().into_owned(),
        backup_path,
        changed,
    })
}

/// Renders a high-signal `SKILL.md` for shell-preferring coding agents (`jooy skill print`).
pub fn render_cli_skill_markdown() -> &'static str {
    r#"---
name: jooy
description: Build, run, preview, screenshot, inspect logs/diagnostics, and version-control local web & full-stack apps via Jooy CLI.
---

# Jooy Agent CLI Skill

Use `jooy --json <command>` for deterministic JSON responses and machine-actionable exit codes.

## Core Closed-Loop Workflow

1. **Create or inspect an app**:
   - `jooy --json template ls`
   - `jooy --json app create <name> --template react-vite`
   - `jooy --json app ls`
2. **Edit files & install packages safely**:
   - Edit files directly inside the app's `path` (or via `jooy --json file write|edit <app> ...`).
   - Add npm packages without shell injection: `jooy --json deps add <app> lucide-react zod`
3. **Boot preview & self-verify**:
   - `jooy --json run <app> --wait-ready`
   - `jooy --json check <app>` (TypeScript/syntax + client bundle secret leak scan; exits `0` when clean, `2` if errors exist)
   - `jooy --json logs <app> --level error` (reads dev-server & forwarded browser `console.error` / `unhandledrejection`)
   - `jooy --json snapshot <app>` (compact semantic DOM tree with `data-jooy-loc` source coordinates)
   - `jooy --json screenshot <app> --width 1280 --height 720` (captures real headless PNG screenshot)
   - `jooy --json selection get <app>` (reads UI component currently highlighted by the user in Jooy GUI)
4. **Checkpoint or non-destructively revert**:
   - `jooy --json checkpoint <app> -m "feat: responsive cart drawer"`
   - `jooy --json versions <app>`
   - `jooy --json revert <app> <commit_sha>` (auto-saves dirty worktree and restores linked SQLite snapshot)

## Exit Code Contract

| Code | Meaning |
|---|---|
| `0` | Success |
| `2` | Diagnostics or doctor check reported errors (`jooy check`, `jooy doctor`) |
| `3` | Invalid parameters or validation rule violation (e.g. `sk_live_*` in `sandbox`) |
| `4` | App/resource not found or state conflict |
| `5` | Policy, consent, path-sandbox, or vault security denial |
| `124` | Service readiness timeout |
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_unit_09_merges_all_five_clients_preserves_third_party_handles_jsonc_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();

        // 1. Claude Code: existing JSONC with comments, trailing commas, top-level prefs, and third-party MCP server!
        let claude_path = tmp.path().join("claude.json");
        std::fs::write(
            &claude_path,
            r#"{
  // User theme preference
  "theme": "dark",
  "mcpServers": {
    "github": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github",],
    },
  },
}"#,
        )
        .unwrap();

        let req_claude = McpInstallRequest {
            client: McpTargetClient::ClaudeCode,
            scope: InstallScope::User,
            project_dir: tmp.path().to_path_buf(),
            explicit_config_path: Some(claude_path.clone()),
            jooy_command: "jooy".to_owned(),
            toolsets: Some("default,files".to_owned()),
            read_only: false,
        };
        let rep1 = install_mcp_client_config(&req_claude).unwrap();
        assert!(rep1.changed);
        assert!(
            rep1.backup_path.is_some(),
            "must create .bak when modifying existing file"
        );

        let parsed_claude: Value =
            serde_json::from_str(&std::fs::read_to_string(&claude_path).unwrap()).unwrap();
        assert_eq!(parsed_claude["theme"], "dark");
        assert_eq!(parsed_claude["mcpServers"]["github"]["command"], "npx");
        assert_eq!(parsed_claude["mcpServers"]["jooy"]["type"], "stdio");
        assert_eq!(
            parsed_claude["mcpServers"]["jooy"]["args"],
            json!(["mcp", "--toolsets", "default,files"])
        );

        // Re-running identical install must be 100% idempotent (`changed == false`)!
        let rep2 = install_mcp_client_config(&req_claude).unwrap();
        assert!(!rep2.changed);

        // 2. VS Code: uses `"servers"` root key instead of `"mcpServers"`
        let vscode_path = tmp.path().join(".vscode").join("mcp.json");
        let req_vscode = McpInstallRequest {
            client: McpTargetClient::Vscode,
            scope: InstallScope::Project,
            project_dir: tmp.path().to_path_buf(),
            explicit_config_path: Some(vscode_path.clone()),
            jooy_command: "jooy".to_owned(),
            toolsets: None,
            read_only: true,
        };
        let rep_vs = install_mcp_client_config(&req_vscode).unwrap();
        assert!(rep_vs.changed);
        let parsed_vs: Value =
            serde_json::from_str(&std::fs::read_to_string(&vscode_path).unwrap()).unwrap();
        assert_eq!(parsed_vs["servers"]["jooy"]["type"], "stdio");
        assert_eq!(
            parsed_vs["servers"]["jooy"]["args"],
            json!(["mcp", "--read-only"])
        );
        assert!(!install_mcp_client_config(&req_vscode).unwrap().changed);

        // 3. Codex: TOML `[mcp_servers.jooy]` preserving existing model & third-party `[mcp_servers.postgres]`
        let codex_path = tmp.path().join("config.toml");
        std::fs::write(
            &codex_path,
            r#"model = "gpt-5"

[mcp_servers.postgres]
command = "pg-mcp"
args = ["--ro"]
"#,
        )
        .unwrap();
        let req_codex = McpInstallRequest {
            client: McpTargetClient::Codex,
            scope: InstallScope::User,
            project_dir: tmp.path().to_path_buf(),
            explicit_config_path: Some(codex_path.clone()),
            jooy_command: "jooy".to_owned(),
            toolsets: None,
            read_only: false,
        };
        let rep_codex = install_mcp_client_config(&req_codex).unwrap();
        assert!(rep_codex.changed);
        assert!(rep_codex.backup_path.is_some());
        let parsed_toml: toml::Table =
            toml::from_str(&std::fs::read_to_string(&codex_path).unwrap()).unwrap();
        assert_eq!(parsed_toml["model"].as_str(), Some("gpt-5"));
        assert_eq!(
            parsed_toml["mcp_servers"]["postgres"]["command"].as_str(),
            Some("pg-mcp")
        );
        assert_eq!(
            parsed_toml["mcp_servers"]["jooy"]["command"].as_str(),
            Some("jooy")
        );
        assert!(!install_mcp_client_config(&req_codex).unwrap().changed);

        // 4. Cursor & Gemini empty file bootstrap + idempotency
        for (client, filename) in [
            (McpTargetClient::Cursor, "cursor-mcp.json"),
            (McpTargetClient::Gemini, "gemini-settings.json"),
        ] {
            let p = tmp.path().join(filename);
            let req = McpInstallRequest {
                client,
                scope: InstallScope::Project,
                project_dir: tmp.path().to_path_buf(),
                explicit_config_path: Some(p.clone()),
                jooy_command: "jooy".to_owned(),
                toolsets: None,
                read_only: false,
            };
            assert!(install_mcp_client_config(&req).unwrap().changed);
            assert!(!install_mcp_client_config(&req).unwrap().changed);
            let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
            assert_eq!(v["mcpServers"]["jooy"]["command"], "jooy");
        }
    }
}
