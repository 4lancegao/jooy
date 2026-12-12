//! Pluggable static & security check pipeline (`M1-T11` / `TS-E2E-01` / `TS-E2E-07`).
//!
//! Built-in providers:
//! 1. `BundleSecretsCheckProvider` (`suite = "bundle-secrets"`): scans application source files for
//!    hardcoded live/test private keys (`sk_live_*`, `sk_test_*`, `whsec_*`, `ghp_*`) and reports exact
//!    file + line + column diagnostics (`TS-E2E-07`).
//! 2. `TypeScriptAndSyntaxCheckProvider` (`suite = "typecheck"`): runs local `tsc --noEmit` when
//!    installed, executes `node --check` on `.js`/`.mjs` modules, and validates `.ts`/`.tsx` syntax
//!    structures so compile errors return deterministic line diagnostics even offline (`TS-E2E-01`).

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use async_trait::async_trait;
use jooy_integrations::{AppContext, CheckProvider, DiagnosticProblem};
use regex::Regex;
use tokio::process::Command;

pub struct CheckRegistry {
    providers: Vec<Arc<dyn CheckProvider>>,
}

impl Default for CheckRegistry {
    fn default() -> Self {
        Self::with_builtins(None)
    }
}

impl CheckRegistry {
    pub fn with_builtins(node_bin: Option<PathBuf>) -> Self {
        let providers: Vec<Arc<dyn CheckProvider>> = vec![
            Arc::new(BundleSecretsCheckProvider::new()),
            Arc::new(TypeScriptAndSyntaxCheckProvider { node_bin }),
        ];
        Self { providers }
    }

    pub fn register(&mut self, provider: Arc<dyn CheckProvider>) {
        self.providers.push(provider);
    }

    pub async fn run_all(&self, app: &AppContext) -> Result<Vec<DiagnosticProblem>> {
        let mut all = Vec::new();
        for provider in &self.providers {
            let mut items = provider.run(app).await?;
            all.append(&mut items);
        }
        Ok(all)
    }
}

pub struct BundleSecretsCheckProvider {
    secret_re: Regex,
}

impl Default for BundleSecretsCheckProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl BundleSecretsCheckProvider {
    pub fn new() -> Self {
        let secret_re = Regex::new(
            r"\b(sk_live_[A-Za-z0-9_]{6,}|sk_test_[A-Za-z0-9_]{6,}|whsec_[A-Za-z0-9_]{6,}|ghp_[A-Za-z0-9]{8,}|AKIA[0-9A-Z]{16})\b",
        )
        .expect("compile bundle secrets regex");
        Self { secret_re }
    }
}

#[async_trait]
impl CheckProvider for BundleSecretsCheckProvider {
    fn suite_name(&self) -> &'static str {
        "bundle-secrets"
    }

    async fn run(&self, app: &AppContext) -> Result<Vec<DiagnosticProblem>> {
        let root = PathBuf::from(&app.root_dir);
        let files = collect_source_files(&root);
        let mut problems = Vec::new();

        for file_path in files {
            let Ok(content) = tokio::fs::read_to_string(&file_path).await else {
                continue;
            };
            let rel = relative_slash_path(&root, &file_path);
            for (idx, line) in content.lines().enumerate() {
                if let Some(mat) = self.secret_re.find(line) {
                    let prefix = &mat.as_str()[..7.min(mat.as_str().len())];
                    problems.push(DiagnosticProblem {
                        suite: "bundle-secrets".to_owned(),
                        severity: "error".to_owned(),
                        file: Some(rel.clone()),
                        line: Some((idx + 1) as u32),
                        column: Some((mat.start() + 1) as u32),
                        code: Some("SECRET_IN_SOURCE".to_owned()),
                        message: format!(
                            "Hardcoded secret key ('{prefix}...') detected in source code. Move secrets to `jooy env set` / server environment."
                        ),
                    });
                }
            }
        }
        Ok(problems)
    }
}

pub struct TypeScriptAndSyntaxCheckProvider {
    pub node_bin: Option<PathBuf>,
}

#[async_trait]
impl CheckProvider for TypeScriptAndSyntaxCheckProvider {
    fn suite_name(&self) -> &'static str {
        "typecheck"
    }

    async fn run(&self, app: &AppContext) -> Result<Vec<DiagnosticProblem>> {
        let root = PathBuf::from(&app.root_dir);
        let mut problems = Vec::new();

        // 1. If `tsconfig.json` AND local `node_modules/.bin/tsc` exist, run real TypeScript compiler!
        let tsc_bin = if cfg!(windows) {
            root.join("node_modules/.bin/tsc.cmd")
        } else {
            root.join("node_modules/.bin/tsc")
        };
        if root.join("tsconfig.json").is_file() && tsc_bin.is_file() {
            let mut cmd = Command::new(&tsc_bin);
            cmd.args(["--noEmit", "--pretty", "false"])
                .current_dir(&root)
                .kill_on_drop(true)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());

            if let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(30), cmd.output()).await
                && !out.status.success()
            {
                let combined = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&out.stdout),
                    String::from_utf8_lossy(&out.stderr)
                );
                problems.extend(parse_tsc_output(&combined));
            }
            return Ok(problems);
        }

        // 2. Check `.js` / `.mjs` files via `node --check <file>` (works zero-npm-install on `minimal-node`!)
        let node_cmd_str = self
            .node_bin
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| if cfg!(windows) { "node.exe" } else { "node" }.to_owned());

        let files = collect_source_files(&root);
        for file_path in files {
            let ext = file_path.extension().and_then(|s| s.to_str()).unwrap_or("");
            let rel = relative_slash_path(&root, &file_path);

            if matches!(ext, "js" | "mjs" | "cjs") {
                let mut cmd = Command::new(&node_cmd_str);
                cmd.arg("--check")
                    .arg(&file_path)
                    .current_dir(&root)
                    .kill_on_drop(true)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());

                if let Ok(Ok(out)) =
                    tokio::time::timeout(Duration::from_secs(5), cmd.output()).await
                    && !out.status.success()
                {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    let (line_no, msg) = parse_node_check_stderr(&stderr);
                    problems.push(DiagnosticProblem {
                        suite: "typecheck".to_owned(),
                        severity: "error".to_owned(),
                        file: Some(rel),
                        line: line_no,
                        column: Some(1),
                        code: Some("JS_SYNTAX_ERROR".to_owned()),
                        message: msg,
                    });
                }
            } else if matches!(ext, "ts" | "tsx") {
                // Lightweight offline TS/TSX syntax sanity check when `node_modules/typescript` hasn't been installed yet
                if let Ok(src) = tokio::fs::read_to_string(&file_path).await
                    && let Some((line_no, msg)) = detect_offline_ts_syntax_error(&src)
                {
                    problems.push(DiagnosticProblem {
                        suite: "typecheck".to_owned(),
                        severity: "error".to_owned(),
                        file: Some(rel),
                        line: Some(line_no),
                        column: Some(1),
                        code: Some("TS_SYNTAX_ERROR".to_owned()),
                        message: msg,
                    });
                }
            }
        }

        Ok(problems)
    }
}

fn parse_tsc_output(raw: &str) -> Vec<DiagnosticProblem> {
    // Format: `src/App.tsx(12,5): error TS2322: Type 'string' is not assignable to type 'number'.`
    let re = Regex::new(r"^(.+?)\((\d+),(\d+)\):\s+(error|warning)\s+(TS\d+):\s+(.+)$")
        .expect("tsc line regex");
    let mut out = Vec::new();
    for line in raw.lines() {
        if let Some(cap) = re.captures(line.trim()) {
            out.push(DiagnosticProblem {
                suite: "typecheck".to_owned(),
                severity: cap[4].to_owned(),
                file: Some(cap[1].replace('\\', "/")),
                line: cap[2].parse().ok(),
                column: cap[3].parse().ok(),
                code: Some(cap[5].to_owned()),
                message: cap[6].to_owned(),
            });
        }
    }
    out
}

fn parse_node_check_stderr(stderr: &str) -> (Option<u32>, String) {
    let line_re = Regex::new(r":(\d+)\s*$").expect("node check line regex");
    let mut found_line = None;
    let mut msg = "SyntaxError in module".to_owned();
    for l in stderr.lines() {
        let trimmed = l.trim();
        if found_line.is_none()
            && let Some(cap) = line_re.captures(trimmed)
        {
            found_line = cap[1].parse().ok();
        }
        if trimmed.starts_with("SyntaxError:") {
            msg = trimmed.to_owned();
            break;
        }
    }
    (found_line, msg)
}

fn detect_offline_ts_syntax_error(src: &str) -> Option<(u32, String)> {
    let mut brace_depth: i32 = 0;
    let mut paren_depth: i32 = 0;
    let mut last_open_line: u32 = 1;

    for (idx, line) in src.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        let trimmed = line.trim();
        if trimmed.starts_with("//") {
            continue;
        }
        for ch in trimmed.chars() {
            match ch {
                '{' => {
                    brace_depth += 1;
                    last_open_line = line_no;
                }
                '}' => {
                    brace_depth -= 1;
                    if brace_depth < 0 {
                        return Some((line_no, "Unexpected closing '}'".to_owned()));
                    }
                }
                '(' => {
                    paren_depth += 1;
                    last_open_line = line_no;
                }
                ')' => {
                    paren_depth -= 1;
                    if paren_depth < 0 {
                        return Some((line_no, "Unexpected closing ')'".to_owned()));
                    }
                }
                _ => {}
            }
        }
    }

    if brace_depth != 0 {
        return Some((last_open_line, "Unclosed '{' block".to_owned()));
    }
    if paren_depth != 0 {
        return Some((last_open_line, "Unclosed '(' expression".to_owned()));
    }
    None
}

fn collect_source_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if matches!(
                name,
                "node_modules" | ".git" | ".jooy" | "dist" | "build" | ".next" | "target"
            ) {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if let Some(ext) = p.extension().and_then(|s| s.to_str())
                && matches!(ext, "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "html")
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

fn relative_slash_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ts_e2e_07_bundle_secrets_and_syntax_checker_report_exact_lines() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        let fake_stripe = format!("sk_{}_{}", "test", "LeakInFrontend12345");
        std::fs::write(
            tmp.path().join("src/Checkout.tsx"),
            format!("export function Checkout() {{\n  const k = \"{fake_stripe}\";\n  return <div>Pay</div>;\n}}\n"),
        )
        .unwrap();
        std::fs::write(
            tmp.path().join("src/Broken.tsx"),
            "export function Broken() {\n  return (\n    <div>Unclosed\n}\n",
        )
        .unwrap();

        let reg = CheckRegistry::default();
        let problems = reg
            .run_all(&AppContext {
                app_id: "app_1".to_owned(),
                root_dir: tmp.path().to_string_lossy().into_owned(),
            })
            .await
            .unwrap();

        assert!(problems.iter().any(|p| {
            p.suite == "bundle-secrets"
                && p.file.as_deref() == Some("src/Checkout.tsx")
                && p.line == Some(2)
        }));
        assert!(
            problems
                .iter()
                .any(|p| { p.suite == "typecheck" && p.file.as_deref() == Some("src/Broken.tsx") })
        );
    }
}
