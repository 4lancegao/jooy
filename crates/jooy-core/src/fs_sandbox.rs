//! Application workspace path sandbox & npm package argument validator
//! (`M2-T05` / `TS-UNIT-02` / `TS-UNIT-04`).
//!
//! Defends against:
//! - `../../etc/passwd` directory traversal
//! - Symlinks or Windows NTFS Junctions pointing outside the app root
//! - Windows `\\?\` / `\\.\` verbatim/device prefixes, UNC shares, drive-letter case mismatches (`c:\` vs `C:\`),
//!   reserved DOS device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`..`LPT9`), and trailing dots/spaces
//! - `deps_add` flag/shell injection (`--eval=...`, `; rm -rf /`, newlines, `file:` / arbitrary URLs)

use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntryInfo {
    pub path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeSearchMatch {
    pub file: String,
    pub line: u32,
    pub text: String,
}

/// Normalizes a canonicalized path string for cross-platform prefix comparison.
/// Strips Windows `\\?\` verbatim prefix and lowercases drive letters on Windows.
fn normalize_canonical_for_compare(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let raw = path.to_string_lossy();
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        PathBuf::from(stripped.to_ascii_lowercase())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn is_windows_reserved_device_name(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Resolves `user_rel_path` strictly inside `app_root` (`TS-UNIT-02`).
/// Any traversal, absolute/UNC/drive prefix, external symlink/Junction, or invalid Windows filename
/// returns `Err` prefixed with `PATH_OUT_OF_BOUNDS:`.
pub fn resolve_sandboxed_path(
    app_root: &Path,
    user_rel_path: &str,
    allow_nonexistent_leaf: bool,
) -> Result<PathBuf> {
    let trimmed = user_rel_path.trim();
    if trimmed.is_empty() {
        // Empty / "." maps to app_root itself when listing directories; callers deleting/writing files check `.is_file()`.
    }
    if user_rel_path.contains('\0') {
        bail!("PATH_OUT_OF_BOUNDS: path contains NUL byte");
    }
    if user_rel_path.starts_with('/')
        || user_rel_path.starts_with('\\')
        || user_rel_path.starts_with(r"\\")
    {
        bail!("PATH_OUT_OF_BOUNDS: absolute or UNC path '{user_rel_path}' is forbidden");
    }
    // Reject Windows drive-letter prefixes (`C:...`, `c:...`) even when tested on Unix!
    if user_rel_path.len() >= 2
        && user_rel_path.as_bytes()[0].is_ascii_alphabetic()
        && user_rel_path.as_bytes()[1] == b':'
    {
        bail!("PATH_OUT_OF_BOUNDS: drive-prefixed path '{user_rel_path}' is forbidden");
    }

    let canonical_root = std::fs::canonicalize(app_root).with_context(|| {
        format!(
            "PATH_OUT_OF_BOUNDS: invalid app_root {}",
            app_root.display()
        )
    })?;
    let norm_root = normalize_canonical_for_compare(&canonical_root);

    // Normalize both `/` and `\` separators uniformly across all OSes so `..\..\etc\passwd` is caught on Unix too!
    let unified = user_rel_path.replace('\\', "/");
    let candidate_rel = Path::new(&unified);

    let mut clean_segments: Vec<String> = Vec::new();
    for comp in candidate_rel.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(os_seg) => {
                let seg = os_seg
                    .to_str()
                    .ok_or_else(|| anyhow::anyhow!("PATH_OUT_OF_BOUNDS: non-UTF8 path segment"))?;
                if seg.is_empty() {
                    continue;
                }
                // Reject Windows trailing space or dot (`"evil. "` / `"evil."`) across all platforms (`TS-UNIT-02`).
                if seg.ends_with(' ') || seg.ends_with('.') {
                    bail!(
                        "PATH_OUT_OF_BOUNDS: trailing space or dot in segment '{seg}' is forbidden"
                    );
                }
                let stem = seg.split('.').next().unwrap_or(seg);
                if is_windows_reserved_device_name(stem) {
                    bail!("PATH_OUT_OF_BOUNDS: reserved device name '{seg}' is forbidden");
                }
                if seg == ".git" {
                    bail!(
                        "PATH_OUT_OF_BOUNDS: direct manipulation of '.git' internals is forbidden"
                    );
                }
                clean_segments.push(seg.to_owned());
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!(
                    "PATH_OUT_OF_BOUNDS: parent traversal or root prefix in '{user_rel_path}' is forbidden"
                );
            }
        }
    }

    // Walk component-by-component from `canonical_root`, verifying no symlink / Windows Junction escapes `canonical_root`!
    let mut cursor = canonical_root.clone();
    for (idx, seg) in clean_segments.iter().enumerate() {
        cursor.push(seg);
        let is_last = idx + 1 == clean_segments.len();

        match std::fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    let target_canon = std::fs::canonicalize(&cursor).map_err(|_| {
                        anyhow::anyhow!(
                            "PATH_OUT_OF_BOUNDS: broken or unresolvable symlink at '{}'",
                            cursor.display()
                        )
                    })?;
                    let norm_target = normalize_canonical_for_compare(&target_canon);
                    if !norm_target.starts_with(&norm_root) {
                        bail!(
                            "PATH_OUT_OF_BOUNDS: symlink '{}' escapes application root",
                            user_rel_path
                        );
                    }
                } else {
                    let step_canon = std::fs::canonicalize(&cursor).map_err(|_| {
                        anyhow::anyhow!(
                            "PATH_OUT_OF_BOUNDS: failed to canonicalize '{}'",
                            cursor.display()
                        )
                    })?;
                    let norm_step = normalize_canonical_for_compare(&step_canon);
                    if !norm_step.starts_with(&norm_root) {
                        bail!(
                            "PATH_OUT_OF_BOUNDS: resolved path '{}' escapes application root",
                            user_rel_path
                        );
                    }
                }
            }
            Err(_) if allow_nonexistent_leaf => {
                // Nonexistent intermediate directories or leaf file are safe ONLY because all existing ancestors
                // were canonicalized inside `canonical_root` and remaining segments are strictly `Component::Normal`.
                let _ = is_last;
            }
            Err(_) => {
                bail!("FILE_NOT_FOUND: '{}' does not exist", user_rel_path);
            }
        }
    }

    Ok(cursor)
}

/// Validates an npm package specifier for `deps_add`, preventing flag injection (`--eval=...`),
/// shell metacharacter injection (`; rm -rf /`), and arbitrary protocol URLs (`file:`, `git+ssh:`) (`TS-UNIT-04`).
pub fn validate_npm_package_spec(raw: &str) -> Result<String> {
    if raw.is_empty() || raw.len() > 214 {
        bail!("INVALID_PACKAGE_SPEC: package specifier length out of bounds");
    }
    if raw != raw.trim()
        || raw.starts_with('-')
        || raw.contains([
            '\n', '\r', '\0', ' ', '\t', ';', '&', '|', '$', '`', '(', ')', '<', '>', '\\', '"',
            '\'',
        ])
    {
        bail!(
            "INVALID_PACKAGE_SPEC: illegal flag or shell metacharacter in package specifier '{raw}'"
        );
    }
    if raw.contains("://")
        || raw.starts_with("file:")
        || raw.starts_with("git+")
        || raw.starts_with("link:")
    {
        bail!(
            "INVALID_PACKAGE_SPEC: remote URL and local link specifiers are forbidden in deps_add ('{raw}')"
        );
    }

    // Standard npm name (`pkg` or `@scope/pkg`) with optional semver/tag `@version`
    let pkg_re = Regex::new(
        r"^(?:@[a-z0-9~][a-z0-9._~-]*/)?[a-z0-9~][a-z0-9._~-]*(?:@[A-Za-z0-9.+^~*xX_-]+)?$",
    )
    .expect("compile npm package regex");

    if !pkg_re.is_match(raw) {
        bail!("INVALID_PACKAGE_SPEC: '{raw}' is not a valid npm package specifier");
    }
    Ok(raw.to_owned())
}

pub fn list_sandboxed_files(app_root: &Path, sub_dir: Option<&str>) -> Result<Vec<FileEntryInfo>> {
    let base = resolve_sandboxed_path(app_root, sub_dir.unwrap_or(""), false)?;
    let canonical_root = std::fs::canonicalize(app_root)?;
    let mut out = Vec::new();
    let mut stack = vec![base];

    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in rd.flatten() {
            let p = ent.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if matches!(name, "node_modules" | ".git" | "target" | ".next" | "dist") {
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let rel = p
                .strip_prefix(&canonical_root)
                .unwrap_or(&p)
                .to_string_lossy()
                .replace('\\', "/");
            let is_dir = meta.is_dir();
            out.push(FileEntryInfo {
                path: rel,
                is_dir,
                size_bytes: if is_dir { 0 } else { meta.len() },
            });
            if is_dir && out.len() < 2_000 {
                stack.push(p);
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(out)
}

pub fn read_sandboxed_file(app_root: &Path, rel_path: &str) -> Result<String> {
    let target = resolve_sandboxed_path(app_root, rel_path, false)?;
    if !target.is_file() {
        bail!("NOT_A_FILE: '{rel_path}' is not a regular file");
    }
    std::fs::read_to_string(&target).with_context(|| format!("read file '{rel_path}'"))
}

pub fn write_sandboxed_file(app_root: &Path, rel_path: &str, content: &str) -> Result<()> {
    if rel_path.trim().is_empty() {
        bail!("PATH_OUT_OF_BOUNDS: file path cannot be empty");
    }
    let target = resolve_sandboxed_path(app_root, rel_path, true)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&target, content)?;
    Ok(())
}

pub fn edit_sandboxed_file(
    app_root: &Path,
    rel_path: &str,
    search: &str,
    replace: &str,
) -> Result<u32> {
    if search.is_empty() {
        bail!("INVALID_EDIT_TARGET: search target cannot be empty");
    }
    let target = resolve_sandboxed_path(app_root, rel_path, false)?;
    let existing = std::fs::read_to_string(&target)?;
    let count = existing.matches(search).count() as u32;
    if count == 0 {
        bail!("EDIT_TARGET_NOT_FOUND: search string not found in '{rel_path}'");
    }
    let updated = existing.replacen(search, replace, 1);
    std::fs::write(&target, updated)?;
    Ok(1)
}

pub fn rename_sandboxed_file(app_root: &Path, from_rel: &str, to_rel: &str) -> Result<()> {
    let src = resolve_sandboxed_path(app_root, from_rel, false)?;
    let dst = resolve_sandboxed_path(app_root, to_rel, true)?;
    if src == std::fs::canonicalize(app_root)? {
        bail!("PATH_OUT_OF_BOUNDS: cannot rename application root");
    }
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(&src, &dst)?;
    Ok(())
}

pub fn delete_sandboxed_file(app_root: &Path, rel_path: &str) -> Result<()> {
    if rel_path.trim().is_empty() {
        bail!("PATH_OUT_OF_BOUNDS: refusing to delete application root");
    }
    let target = resolve_sandboxed_path(app_root, rel_path, false)?;
    if target == std::fs::canonicalize(app_root)? {
        bail!("PATH_OUT_OF_BOUNDS: refusing to delete application root");
    }
    if target.is_dir() {
        std::fs::remove_dir_all(&target)?;
    } else {
        std::fs::remove_file(&target)?;
    }
    Ok(())
}

pub fn search_sandboxed_code(
    app_root: &Path,
    query: &str,
    max_results: usize,
) -> Result<Vec<CodeSearchMatch>> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let entries = list_sandboxed_files(app_root, None)?;
    let cap = max_results.clamp(1, 500);
    let mut matches = Vec::new();

    for entry in entries {
        if entry.is_dir || entry.size_bytes > 512 * 1024 {
            continue;
        }
        let Ok(content) = read_sandboxed_file(app_root, &entry.path) else {
            continue;
        };
        for (idx, line) in content.lines().enumerate() {
            if line.contains(query) {
                matches.push(CodeSearchMatch {
                    file: entry.path.clone(),
                    line: (idx + 1) as u32,
                    text: line.chars().take(240).collect(),
                });
                if matches.len() >= cap {
                    return Ok(matches);
                }
            }
        }
    }
    Ok(matches)
}

/// Executes `pnpm add` (falling back to `npm install`) using a pure argument vector (NEVER a shell!)
/// after validating every package specifier (`TS-UNIT-04`).
pub async fn add_dependencies_safely(
    app_root: &Path,
    packages: &[String],
    dev: bool,
    dry_run: bool,
) -> Result<Vec<String>> {
    if packages.is_empty() {
        bail!("INVALID_PACKAGE_SPEC: package list cannot be empty");
    }
    let mut validated = Vec::with_capacity(packages.len());
    for pkg in packages {
        validated.push(validate_npm_package_spec(pkg)?);
    }

    let mut argv = vec!["add".to_owned()];
    if dev {
        argv.push("--save-dev".to_owned());
    }
    argv.push("--".to_owned());
    argv.extend(validated.clone());

    if dry_run {
        return Ok(argv);
    }

    let pnpm_bin = if cfg!(windows) { "pnpm.cmd" } else { "pnpm" };
    let mut cmd = Command::new(pnpm_bin);
    cmd.args(&argv)
        .current_dir(app_root)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let out = tokio::time::timeout(Duration::from_secs(180), cmd.output())
        .await
        .context("DEPS_ADD_TIMEOUT: package installation timed out")?
        .context("DEPS_ADD_FAILED: failed to execute pnpm")?;
    if !out.status.success() {
        bail!(
            "DEPS_ADD_FAILED: pnpm exited with {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(argv)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn ts_unit_02_path_sandbox_blocks_traversal_symlinks_win_prefixes_and_trailing_dots() {
        let tmp = tempfile::tempdir().unwrap();
        let app_root = tmp.path().join("app");
        let outside = tmp.path().join("outside-secrets");
        std::fs::create_dir_all(app_root.join("src")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("id_rsa"), "PRIVATE_KEY").unwrap();
        std::fs::write(app_root.join("src/App.tsx"), "export default 1;\n").unwrap();

        // Valid relative paths succeed
        let ok_path = resolve_sandboxed_path(&app_root, "src/App.tsx", false).unwrap();
        assert!(ok_path.ends_with("App.tsx"));
        let new_leaf = resolve_sandboxed_path(&app_root, "src/components/Cart.tsx", true).unwrap();
        assert!(new_leaf.ends_with("Cart.tsx"));

        // Malicious traversal / Windows prefixes / trailing dots / `.git` internals MUST all return PATH_OUT_OF_BOUNDS!
        let attacks = [
            "../../etc/passwd",
            r"..\..\Windows\System32\cmd.exe",
            "src/../../outside-secrets/id_rsa",
            "/etc/passwd",
            r"\Windows\win.ini",
            r"\\?\C:\Windows\System32",
            r"\\server\share\secret.txt",
            r"C:\Users\admin\.ssh\id_rsa",
            r"c:/Users/admin/.ssh/id_rsa",
            "src/evil. ",
            "src/evil.",
            "CON.txt",
            "src/NUL",
            ".git/config",
        ];
        for attack in attacks {
            let err = resolve_sandboxed_path(&app_root, attack, true).unwrap_err();
            assert!(
                err.to_string().contains("PATH_OUT_OF_BOUNDS"),
                "attack '{attack}' must trigger PATH_OUT_OF_BOUNDS, got: {err}"
            );
        }

        // Symlink pointing outside `app_root` MUST be blocked (`TS-UNIT-02`)!
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, app_root.join("src/escape_link")).unwrap();
            let sym_err =
                resolve_sandboxed_path(&app_root, "src/escape_link/id_rsa", false).unwrap_err();
            assert!(sym_err.to_string().contains("PATH_OUT_OF_BOUNDS"));
        }
    }

    #[test]
    fn ts_unit_04_npm_package_validator_blocks_flag_and_command_injection() {
        // Legitimate npm package specs
        for valid in [
            "zod",
            "lucide-react@^0.475.0",
            "@stripe/stripe-js@5.6.0",
            "@radix-ui/react-dialog@~1.1.4",
            "next@15.2.0-canary.1",
        ] {
            assert!(
                validate_npm_package_spec(valid).is_ok(),
                "expected '{valid}' to pass"
            );
        }

        // Malicious flag / command / URL injections MUST 100% fail
        for bad in [
            "--eval=require('child_process').exec('calc')",
            "-g",
            "react; rm -rf /",
            "react && curl evil.com",
            "react\nmalicious",
            "$(whoami)",
            "`id`",
            "file:../../outside",
            "git+ssh://git@github.com/evil/pkg.git",
            "https://evil.com/tarball.tgz",
            "@UPPERCASE/pkg",
            "",
        ] {
            assert!(
                validate_npm_package_spec(bad).is_err(),
                "injection '{bad}' MUST be rejected"
            );
        }
    }

    proptest! {
        #[test]
        fn ts_unit_04_proptest_package_validator_never_allows_flags_or_whitespace(s in "\\PC{0,80}") {
            if let Ok(accepted) = validate_npm_package_spec(&s) {
                prop_assert!(!accepted.starts_with('-'));
                prop_assert!(!accepted.chars().any(char::is_whitespace));
                prop_assert!(!accepted.contains([';', '&', '|', '$', '`', '\\', '"', '\'']));
            }
        }
    }
}
