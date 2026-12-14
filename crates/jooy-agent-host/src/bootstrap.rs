//! Locked `pi-runtime` locator, isolated `PI_CODING_AGENT_DIR` (`~/.jooy/pi`) initializer,
//! `~/.jooy/pi/mcp.json` external MCP client manager, and bare-metal Windows POSIX shell /
//! PowerShell fallback configurator (`M3-T01`, `M3-T06`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use jooy_runtime::bootstrap::detect_node_runtime;
use jooy_runtime::ensure_private_dir;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct PiRuntimePaths {
    pub node_bin: PathBuf,
    pub pi_cli_js: PathBuf,
    pub extension_entry: PathBuf,
    pub agent_dir: PathBuf,
    pub posix_bash_bin: Option<PathBuf>,
}

/// Resolves the locked `@earendil-works/pi-coding-agent` entrypoint, `pi-extension-jooy`,
/// Node >= 22.19 runtime, and optional Windows portable POSIX `bash.exe` (`M3-T01`).
pub async fn resolve_pi_runtime_paths(jooy_home: &Path) -> Result<PiRuntimePaths> {
    let agent_dir = jooy_home.join("pi");
    ensure_private_dir(&agent_dir)?;
    ensure_private_dir(&agent_dir.join("sessions"))?;

    let offline_res = discover_bundle_resources_dir();
    let node_rt = detect_node_runtime(jooy_home, offline_res.as_deref())
        .await
        .ok_or_else(|| {
            anyhow::anyhow!(
                "PI_NODE_MISSING: Node.js >= 22.19.0 was not found in offline bundle, ~/.jooy/runtimes/node, or PATH"
            )
        })?;

    let pi_cli_js = locate_pi_cli_js(jooy_home, offline_res.as_deref())?;
    let extension_entry = locate_jooy_pi_extension(jooy_home, offline_res.as_deref())?;
    let posix_bash_bin = locate_posix_bash(jooy_home, offline_res.as_deref());

    configure_pi_settings_json(&agent_dir, posix_bash_bin.as_deref())?;
    ensure_pi_mcp_config(&agent_dir)?;

    Ok(PiRuntimePaths {
        node_bin: node_rt.node_bin,
        pi_cli_js,
        extension_entry,
        agent_dir,
        posix_bash_bin,
    })
}

fn discover_bundle_resources_dir() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("JOOY_OFFLINE_RESOURCES_DIR")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    [
        parent.join("resources"),
        parent.join("..").join("Resources"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_dir())
}

fn normalize_host_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\")
            && !stripped.starts_with(r"UNC\")
        {
            return PathBuf::from(stripped);
        }
    }
    path
}

fn workspace_repo_root() -> PathBuf {
    // Compile-time anchor for development / cargo test execution inside the monorepo.
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn resolve_pi_cli_inside_pkg_dir(pkg_dir: &Path) -> Option<PathBuf> {
    let pkg_json_path = pkg_dir.join("package.json");
    if !pkg_json_path.is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(&pkg_json_path).ok()?;
    let parsed: Value = serde_json::from_str(&raw).ok()?;
    let rel_bin = parsed
        .get("bin")
        .and_then(|b| b.get("pi").or(Some(b)))
        .and_then(Value::as_str)?;
    let cli = pkg_dir.join(rel_bin);
    cli.is_file().then_some(cli)
}

fn locate_pi_cli_js(jooy_home: &Path, offline_res: Option<&Path>) -> Result<PathBuf> {
    if let Ok(explicit) = std::env::var("JOOY_PI_CLI_ENTRY")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Ok(p);
        }
    }

    let mut pkg_roots = Vec::new();
    if let Some(res) = offline_res {
        pkg_roots.push(
            res.join("runtimes")
                .join("pi")
                .join("node_modules")
                .join("@earendil-works")
                .join("pi-coding-agent"),
        );
    }
    pkg_roots.push(
        jooy_home
            .join("runtimes")
            .join("pi")
            .join("node_modules")
            .join("@earendil-works")
            .join("pi-coding-agent"),
    );
    pkg_roots.push(
        workspace_repo_root()
            .join("packages")
            .join("pi-runtime")
            .join("node_modules")
            .join("@earendil-works")
            .join("pi-coding-agent"),
    );

    for pkg_dir in pkg_roots {
        let canonical = normalize_host_path(std::fs::canonicalize(&pkg_dir).unwrap_or(pkg_dir));
        if let Some(cli) = resolve_pi_cli_inside_pkg_dir(&canonical) {
            return Ok(normalize_host_path(cli));
        }
    }

    bail!("PI_RUNTIME_MISSING: unable to locate @earendil-works/pi-coding-agent cli.js")
}

fn locate_jooy_pi_extension(jooy_home: &Path, offline_res: Option<&Path>) -> Result<PathBuf> {
    if let Ok(explicit) = std::env::var("JOOY_PI_EXTENSION_ENTRY")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Ok(p);
        }
    }

    let mut candidates = Vec::new();
    if let Some(res) = offline_res {
        candidates.push(
            res.join("runtimes")
                .join("pi-extension-jooy")
                .join("src")
                .join("index.ts"),
        );
    }
    candidates.push(
        jooy_home
            .join("runtimes")
            .join("pi-extension-jooy")
            .join("src")
            .join("index.ts"),
    );
    candidates.push(
        workspace_repo_root()
            .join("packages")
            .join("pi-extension-jooy")
            .join("src")
            .join("index.ts"),
    );

    for cand in candidates {
        if cand.is_file() {
            return Ok(normalize_host_path(
                std::fs::canonicalize(&cand).unwrap_or(cand),
            ));
        }
    }

    bail!("PI_EXTENSION_MISSING: unable to locate packages/pi-extension-jooy/src/index.ts")
}

/// Discovers a POSIX `bash` binary. On bare-metal Windows without Git for Windows, returns `None`
/// unless Jooy's managed portable POSIX shell (`runtimes/posix-shell/bin/bash.exe`) is present,
/// allowing `pi` to seamlessly use its native `powershell` tool without failing (`M3-T01` / `windows.md`).
pub fn locate_posix_bash(jooy_home: &Path, offline_res: Option<&Path>) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        let _ = (jooy_home, offline_res);
        for p in ["/bin/bash", "/usr/bin/bash", "/bin/sh"] {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
        None
    }

    #[cfg(windows)]
    {
        if let Ok(explicit) = std::env::var("JOOY_WINDOWS_BASH_PATH")
            && !explicit.trim().is_empty()
        {
            let p = PathBuf::from(explicit);
            if p.is_file() {
                return Some(p);
            }
        }
        let mut candidates = Vec::new();
        if let Some(res) = offline_res {
            candidates.push(
                res.join("runtimes")
                    .join("posix-shell")
                    .join("bin")
                    .join("bash.exe"),
            );
        }
        candidates.push(
            jooy_home
                .join("runtimes")
                .join("posix-shell")
                .join("bin")
                .join("bash.exe"),
        );
        if std::env::var("JOOY_DISABLE_SYSTEM_GIT_BASH").as_deref() != Ok("1") {
            if let Ok(pf) = std::env::var("ProgramFiles") {
                candidates.push(PathBuf::from(pf).join("Git").join("bin").join("bash.exe"));
            }
            if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
                candidates.push(PathBuf::from(pf86).join("Git").join("bin").join("bash.exe"));
            }
            if let Ok(path_var) = std::env::var("PATH") {
                for dir in std::env::split_paths(&path_var) {
                    let b = dir.join("bash.exe");
                    // Skip legacy `System32\bash.exe` WSL shim when no WSL distro is installed!
                    let lower = b.to_string_lossy().to_ascii_lowercase();
                    if !lower.contains("system32") {
                        candidates.push(b);
                    }
                }
            }
        }
        candidates.into_iter().find(|p| p.is_file())
    }
}

fn configure_pi_settings_json(agent_dir: &Path, posix_bash_bin: Option<&Path>) -> Result<()> {
    let settings_path = agent_dir.join("settings.json");
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut obj = if settings_path.is_file() {
        let raw = std::fs::read_to_string(&settings_path).unwrap_or_default();
        serde_json::from_str::<serde_json::Map<String, Value>>(&raw).unwrap_or_default()
    } else {
        serde_json::Map::new()
    };

    #[cfg(windows)]
    {
        use serde_json::json;
        if let Some(bash_exe) = posix_bash_bin {
            obj.insert(
                "shellPath".to_owned(),
                Value::String(bash_exe.to_string_lossy().into_owned()),
            );
            obj.insert(
                "defaultTools".to_owned(),
                json!(["read", "powershell", "bash", "edit", "write"]),
            );
        } else {
            obj.remove("shellPath");
            // Bare Windows without Git Bash: default directly to `powershell` so tool execution works OOTB!
            obj.insert(
                "defaultTools".to_owned(),
                json!(["read", "powershell", "edit", "write"]),
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = posix_bash_bin;
    }

    let payload = serde_json::to_vec_pretty(&Value::Object(obj))?;
    std::fs::write(&settings_path, payload)
        .with_context(|| format!("write {}", settings_path.display()))?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PiExternalMcpConfig {
    #[serde(rename = "mcpServers", default)]
    pub mcp_servers: std::collections::BTreeMap<String, Value>,
}

/// Ensures `~/.jooy/pi/mcp.json` exists for managing third-party MCP servers connected to built-in `pi` (`M3-T06`).
pub fn ensure_pi_mcp_config(agent_dir: &Path) -> Result<PathBuf> {
    let mcp_path = agent_dir.join("mcp.json");
    if !mcp_path.is_file() {
        let initial = serde_json::to_vec_pretty(&PiExternalMcpConfig::default())?;
        std::fs::write(&mcp_path, initial)?;
    }
    Ok(mcp_path)
}
