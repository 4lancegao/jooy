//! `jooy` CLI (`M1-T13` / `TS-E2E-01` / `TS-OOTB-01`).
//!
//! Exit code contract:
//! - `0`: Success
//! - `1`: Internal or unexpected error
//! - `2`: Check diagnostics / health failure (`jooy check` found errors, `jooy doctor` unhealthy)
//! - `3`: Invalid arguments or validation rule violation (`ENV_PREFIX_VIOLATION`, `UNKNOWN_TEMPLATE`, etc.)
//! - `4`: Resource not found or lifecycle state conflict (`APP_NOT_FOUND`, `APP_NOT_RUNNING`, `APP_ALREADY_EXISTS`)
//! - `5`: Security, policy, or locked vault denial (`VAULT_LOCKED`, `UNAUTHORIZED`)
//! - `124`: Operation timeout (`SERVICE_READY_TIMEOUT`)

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use jooy_api::{DaemonConfig, start_daemon};
use jooy_client::{ClientConnectOptions, DaemonClient, RemoteRpcError};
use jooy_runtime::{default_ipc_endpoint, jooy_home};
use jooy_types::{
    AppCreateParams, AppDeleteParams, AppDeleteResult, AppDetailResult, AppIdParams,
    AppImportParams, AppRunParams, AppStatusResult, AppStopResult, AppsListResult, ClientRole,
    DoctorParams, DoctorResult, EmptyParams, EnvProfile, EnvSchemaParams, EnvSchemaResult,
    EnvSetSecretParams, EnvSetSecretResult, LogsReadParams, LogsReadResult,
    PreviewScreenshotParams, PreviewScreenshotResult, PreviewSnapshotParams, PreviewSnapshotResult,
    ProblemsCheckResult, TemplatesListResult, VaultUnlockParams, VaultUnlockResult,
    VersionCheckpointParams, VersionCheckpointResult, VersionDiffParams, VersionDiffResult,
    VersionRevertParams, VersionRevertResult, VersionsListParams, VersionsListResult,
    command_registry,
};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ProfileArg {
    Sandbox,
    Live,
}

impl From<ProfileArg> for EnvProfile {
    fn from(val: ProfileArg) -> Self {
        match val {
            ProfileArg::Sandbox => EnvProfile::Sandbox,
            ProfileArg::Live => EnvProfile::Live,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "jooy",
    version,
    about = "Open-source, local-first, agent-native AI App Builder"
)]
struct Cli {
    /// Emit machine-readable JSON / NDJSON output.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Manage the user-level background daemon.
    Daemon {
        #[arg(long)]
        foreground: bool,
        #[arg(long, default_value_t = 900)]
        idle_timeout_secs: u64,
        #[command(subcommand)]
        action: Option<DaemonAction>,
    },
    /// Ping the daemon (auto-spawning it if needed) and verify IPC health.
    Ping {
        #[arg(long)]
        echo: Option<String>,
    },
    /// Show daemon & runtime status.
    Status,
    /// Diagnose Node runtime, embedded git2, pnpm-store, browser, and secret store health.
    Doctor {
        /// Attempt automatic remediation if supported.
        #[arg(long)]
        fix: bool,
    },
    /// Manage built-in starter & fullstack templates.
    Template {
        #[command(subcommand)]
        action: TemplateAction,
    },
    /// Create, list, inspect, import, or delete managed applications.
    App {
        #[command(subcommand)]
        action: AppAction,
    },
    /// Start all services of an application in topological dependency order.
    Run {
        app: String,
        #[arg(long)]
        wait_ready: bool,
        #[arg(long, value_enum, default_value_t = ProfileArg::Sandbox)]
        profile: ProfileArg,
        #[arg(long)]
        timeout_secs: Option<u32>,
    },
    /// Stop all running services and preview proxies for an application.
    Stop { app: String },
    /// Restart all services of an application cleanly.
    Restart {
        app: String,
        #[arg(long)]
        wait_ready: bool,
        #[arg(long, value_enum, default_value_t = ProfileArg::Sandbox)]
        profile: ProfileArg,
        #[arg(long)]
        timeout_secs: Option<u32>,
    },
    /// Read redacted dev-server, browser console, mail, and webhook logs.
    Logs {
        app: String,
        #[arg(long, default_value_t = 0)]
        since: u64,
        #[arg(long, default_value_t = 200)]
        limit: u32,
        #[arg(long)]
        service: Option<String>,
        #[arg(long)]
        source: Option<String>,
        #[arg(long)]
        level: Option<String>,
        /// Continuously follow new log entries (`NDJSON` when `--json` is passed).
        #[arg(short = 'f', long)]
        follow: bool,
    },
    /// Run static TypeScript/syntax diagnostics and client bundle secret scans (exits 2 if errors found).
    Check { app: String },
    /// Capture a compact semantic DOM / Accessibility tree of the running preview.
    Snapshot {
        app: String,
        #[arg(long)]
        path: Option<String>,
    },
    /// Capture a real headless browser PNG screenshot of the running preview.
    Screenshot {
        app: String,
        #[arg(long)]
        path: Option<String>,
        #[arg(long)]
        out: Option<String>,
        #[arg(long, default_value_t = 1280)]
        width: u32,
        #[arg(long, default_value_t = 720)]
        height: u32,
    },
    /// List version commits, actors, and linked database snapshots.
    Versions {
        app: String,
        #[arg(long, default_value_t = 30)]
        limit: u32,
    },
    /// Create a local git2 commit and coordinated database snapshot.
    Checkpoint {
        app: String,
        #[arg(short = 'm', long)]
        message: String,
    },
    /// Show unified diff between two commits or working directory.
    Diff {
        app: String,
        #[arg(long)]
        from: Option<String>,
        #[arg(long)]
        to: Option<String>,
    },
    /// Non-destructively revert code and linked database snapshot to a target commit.
    Revert { app: String, rev: String },
    /// Inspect environment variable schemas or store application secrets safely.
    Env {
        #[command(subcommand)]
        action: EnvAction,
    },
    /// Manage the headless encrypted secret vault.
    Vault {
        #[command(subcommand)]
        action: VaultAction,
    },
    /// Inspect or export the authoritative JSON-RPC / MCP command schema.
    Api {
        #[command(subcommand)]
        action: ApiAction,
    },
}

#[derive(Debug, Subcommand)]
enum DaemonAction {
    Stop,
}

#[derive(Debug, Subcommand)]
enum TemplateAction {
    Ls,
}

#[derive(Debug, Subcommand)]
enum AppAction {
    /// List managed applications.
    Ls,
    /// Create a new application from a built-in template.
    Create {
        name: String,
        #[arg(short = 't', long)]
        template: Option<String>,
        #[arg(long)]
        slug: Option<String>,
    },
    /// Inspect one application.
    Get { app: String },
    /// Show live multi-service status for an application.
    Status { app: String },
    /// Import an existing project directory.
    Import {
        path: String,
        #[arg(long)]
        name: Option<String>,
    },
    /// Remove an application (`--purge --yes` also deletes its files on disk).
    Rm {
        app: String,
        #[arg(long)]
        purge: bool,
        #[arg(short = 'y', long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
enum EnvAction {
    /// List declared environment variables and configuration status (values never printed).
    Ls {
        app: String,
        #[arg(long, value_enum, default_value_t = ProfileArg::Sandbox)]
        profile: ProfileArg,
    },
    /// Store a secret value in the active SecretStore (enforces `sandbox` vs `live` prefix guards).
    Set {
        app: String,
        key: String,
        value: String,
        #[arg(long, value_enum, default_value_t = ProfileArg::Sandbox)]
        profile: ProfileArg,
    },
}

#[derive(Debug, Subcommand)]
enum VaultAction {
    /// Unlock the Argon2id + ChaCha20-Poly1305 encrypted vault in daemon memory.
    Unlock {
        #[arg(long, env = "JOOY_VAULT_PASSPHRASE")]
        passphrase: String,
    },
}

#[derive(Debug, Subcommand)]
enum ApiAction {
    Schema,
}

fn main() -> ExitCode {
    // Windows defaults the main thread stack to 1 MiB (vs 8 MiB on macOS/Linux), which unoptimized
    // debug async futures + JSON schema builders exceed (`0xc00000fd` STATUS_STACK_OVERFLOW).
    // Running on an explicit 8 MiB thread + 8 MiB Tokio workers guarantees parity on all 3 OSes.
    std::thread::Builder::new()
        .name("jooy-main".to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(run_with_runtime)
        .expect("spawn jooy-main thread")
        .join()
        .expect("join jooy-main thread")
}

fn run_with_runtime() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_stack_size(8 * 1024 * 1024)
        .build()
        .expect("build tokio runtime");

    let cli = Cli::parse();
    let json_mode = cli.json;

    match rt.block_on(Box::pin(execute_cli(cli))) {
        Ok(code) => ExitCode::from(code),
        Err(err) => {
            let code = classify_exit_code(&err);
            if json_mode {
                let (error_key, msg) = if let Some(rpc_err) = err.downcast_ref::<RemoteRpcError>() {
                    (rpc_err.error_key.as_str(), rpc_err.message.clone())
                } else {
                    ("CLI_ERROR", format!("{err:#}"))
                };
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": false,
                        "error_key": error_key,
                        "message": msg,
                        "exit_code": code,
                    })
                );
            } else {
                eprintln!("Error: {err:#}");
            }
            ExitCode::from(code)
        }
    }
}

fn classify_exit_code(err: &anyhow::Error) -> u8 {
    if let Some(rpc_err) = err.downcast_ref::<RemoteRpcError>() {
        return match rpc_err.error_key.as_str() {
            "SERVICE_READY_TIMEOUT" => 124,
            "ENV_PREFIX_VIOLATION"
            | "INVALID_PARAMS"
            | "INVALID_APP_NAME"
            | "INVALID_ENV_KEY"
            | "UNKNOWN_TEMPLATE" => 3,
            "APP_NOT_FOUND"
            | "APP_DIR_NOT_FOUND"
            | "APP_NOT_RUNNING"
            | "APP_ALREADY_EXISTS"
            | "TARGET_DIR_NOT_EMPTY" => 4,
            "VAULT_LOCKED" | "VAULT_DECRYPT_FAILED" | "UNAUTHORIZED" | "ROLE_ESCALATION_DENIED" => {
                5
            }
            _ => 1,
        };
    }
    let text = format!("{err:#}");
    if text.contains("CONFIRMATION_REQUIRED") {
        3
    } else {
        1
    }
}

async fn execute_cli(cli: Cli) -> Result<u8> {
    let home = jooy_home()?;

    match cli.command {
        Commands::Daemon {
            foreground,
            idle_timeout_secs,
            action,
        } => {
            if let Some(DaemonAction::Stop) = action {
                if let Ok(mut client) =
                    DaemonClient::connect_existing(&default_client_opts(&home)).await
                {
                    let _ = client.shutdown_daemon().await;
                    if cli.json {
                        println!("{}", serde_json::json!({ "stopped": true }));
                    } else {
                        println!("Jooy daemon stopped.");
                    }
                } else if cli.json {
                    println!(
                        "{}",
                        serde_json::json!({ "stopped": false, "reason": "not_running" })
                    );
                } else {
                    println!("Jooy daemon is not running.");
                }
                return Ok(0);
            }

            if !foreground {
                let mut client =
                    DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
                let info = client.system_info().await?;
                if cli.json {
                    println!("{}", serde_json::to_string(&info)?);
                } else {
                    println!(
                        "Jooy daemon ready (pid={}, endpoint={})",
                        client.handshake.daemon_pid, info.ipc_endpoint
                    );
                }
                return Ok(0);
            }

            let ipc_endpoint = default_ipc_endpoint()?;
            let workspace_root = default_workspace_root()?;
            let idle_timeout = if idle_timeout_secs == 0 {
                None
            } else {
                Some(Duration::from_secs(idle_timeout_secs))
            };
            let privileged_gui_token = std::env::var("JOOY_PRIVILEGED_GUI_TOKEN").ok();

            let running = Box::pin(start_daemon(DaemonConfig {
                jooy_home: home,
                ipc_endpoint,
                workspace_root,
                idle_timeout,
                privileged_gui_token,
            }))
            .await?;

            tokio::select! {
                res = running.wait() => {
                    res?;
                }
                _ = tokio::signal::ctrl_c() => {}
            }
            Ok(0)
        }
        Commands::Ping { echo } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let pong = client.ping(echo).await?;
            if cli.json {
                println!("{}", serde_json::to_string(&pong)?);
            } else {
                println!(
                    "pong (pid={}, protocol={}.{})",
                    pong.daemon_pid, pong.protocol.major, pong.protocol.minor
                );
            }
            Ok(0)
        }
        Commands::Status => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let info = client.system_info().await?;
            if cli.json {
                println!("{}", serde_json::to_string(&info)?);
            } else {
                println!(
                    "Jooy v{} ({}/{})\n  home: {}\n  ipc:  {}\n  cmds: {}",
                    info.version,
                    info.os,
                    info.arch,
                    info.jooy_home,
                    info.ipc_endpoint,
                    info.registered_commands
                );
            }
            Ok(0)
        }
        Commands::Doctor { fix } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let rep: DoctorResult = client.call("system.doctor", &DoctorParams { fix }).await?;
            if cli.json {
                println!("{}", serde_json::to_string(&rep)?);
            } else {
                for c in &rep.checks {
                    println!("[{}] {}: {}", c.status, c.name, c.detail);
                }
                for w in &rep.warnings {
                    println!("  ! {w}");
                }
            }
            Ok(if rep.healthy { 0 } else { 2 })
        }
        Commands::Template {
            action: TemplateAction::Ls,
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: TemplatesListResult = client
                .call("templates.list", &EmptyParams::default())
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                for t in res.templates {
                    println!("{:<16} [{}] {}", t.id, t.domain, t.description);
                }
            }
            Ok(0)
        }
        Commands::App { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            match action {
                AppAction::Ls => {
                    let res: AppsListResult =
                        client.call("apps.list", &EmptyParams::default()).await?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else if res.apps.is_empty() {
                        println!("No managed applications.");
                    } else {
                        for a in res.apps {
                            println!(
                                "{:<16} {:<10} {} ({})",
                                a.slug,
                                a.status,
                                a.primary_preview_url.as_deref().unwrap_or("-"),
                                a.path
                            );
                        }
                    }
                    Ok(0)
                }
                AppAction::Create {
                    name,
                    template,
                    slug,
                } => {
                    let res: AppDetailResult = client
                        .call(
                            "app.create",
                            &AppCreateParams {
                                name,
                                slug,
                                template,
                            },
                        )
                        .await?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!(
                            "Created app '{}' ({}) at {}",
                            res.slug, res.template, res.path
                        );
                    }
                    Ok(0)
                }
                AppAction::Get { app } => {
                    let res: AppDetailResult =
                        client.call("app.get", &AppIdParams { app_id: app }).await?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!(
                            "{} ({})\n  id:       {}\n  template: {}\n  status:   {}\n  preview:  {}\n  path:     {}",
                            res.name,
                            res.slug,
                            res.id,
                            res.template,
                            res.status,
                            res.primary_preview_url.as_deref().unwrap_or("-"),
                            res.path
                        );
                    }
                    Ok(0)
                }
                AppAction::Status { app } => {
                    let res: AppStatusResult = client
                        .call("app.status", &AppIdParams { app_id: app })
                        .await?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!(
                            "app={} running={} preview={}",
                            res.app_id,
                            res.running,
                            res.primary_preview_url.as_deref().unwrap_or("-")
                        );
                        for s in res.services {
                            println!(
                                "  - {} ({}) pid={:?} port={:?} preview={}",
                                s.name,
                                s.kind,
                                s.pid,
                                s.upstream_port,
                                s.preview_url.as_deref().unwrap_or("-")
                            );
                        }
                    }
                    Ok(0)
                }
                AppAction::Import { path, name } => {
                    let res: AppDetailResult = client
                        .call("app.import", &AppImportParams { path, name })
                        .await?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Imported '{}' as slug '{}'", res.path, res.slug);
                    }
                    Ok(0)
                }
                AppAction::Rm { app, purge, yes } => {
                    if purge && !yes {
                        anyhow::bail!(
                            "CONFIRMATION_REQUIRED: refusing `--purge` deletion without `--yes`"
                        );
                    }
                    let res: AppDeleteResult = client
                        .call("app.delete", &AppDeleteParams { app_id: app, purge })
                        .await?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Removed app '{}' (purged={})", res.slug, res.purged);
                    }
                    Ok(0)
                }
            }
        }
        Commands::Run {
            app,
            wait_ready,
            profile,
            timeout_secs,
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: AppStatusResult = client
                .call(
                    "app.run",
                    &AppRunParams {
                        app_id: app,
                        wait_ready,
                        profile: profile.into(),
                        timeout_secs,
                    },
                )
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Running ({} service(s)) — preview: {}",
                    res.services.len(),
                    res.primary_preview_url.as_deref().unwrap_or("-")
                );
            }
            Ok(0)
        }
        Commands::Stop { app } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: AppStopResult = client
                .call("app.stop", &AppIdParams { app_id: app })
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!("Stopped {} (was_running={})", res.app_id, res.stopped);
            }
            Ok(0)
        }
        Commands::Restart {
            app,
            wait_ready,
            profile,
            timeout_secs,
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: AppStatusResult = client
                .call(
                    "app.restart",
                    &AppRunParams {
                        app_id: app,
                        wait_ready,
                        profile: profile.into(),
                        timeout_secs,
                    },
                )
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Restarted — preview: {}",
                    res.primary_preview_url.as_deref().unwrap_or("-")
                );
            }
            Ok(0)
        }
        Commands::Logs {
            app,
            since,
            limit,
            service,
            source,
            level,
            follow,
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let mut cursor = since as f64;
            loop {
                let res: LogsReadResult = client
                    .call(
                        "logs.read",
                        &LogsReadParams {
                            app_id: app.clone(),
                            since_cursor: cursor,
                            limit: Some(limit),
                            service: service.clone(),
                            source: source.clone(),
                            level: level.clone(),
                        },
                    )
                    .await?;
                if !follow {
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        for e in res.entries {
                            println!(
                                "[#{} {}:{} {}] {}",
                                e.cursor as u64, e.service, e.source, e.level, e.message
                            );
                        }
                    }
                    return Ok(0);
                }
                for e in res.entries {
                    if cli.json {
                        println!("{}", serde_json::to_string(&e)?);
                    } else {
                        println!(
                            "[#{} {}:{} {}] {}",
                            e.cursor as u64, e.service, e.source, e.level, e.message
                        );
                    }
                }
                cursor = res.next_cursor;
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_millis(250)) => {}
                    _ = tokio::signal::ctrl_c() => return Ok(0),
                }
            }
        }
        Commands::Check { app } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: ProblemsCheckResult = client
                .call("problems.check", &AppIdParams { app_id: app })
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else if res.problems.is_empty() {
                println!("No problems detected.");
            } else {
                for p in &res.problems {
                    println!(
                        "[{} {}] {}:{}:{} — {}",
                        p.suite,
                        p.severity,
                        p.file.as_deref().unwrap_or("<app>"),
                        p.line.unwrap_or(0),
                        p.column.unwrap_or(0),
                        p.message
                    );
                }
            }
            Ok(if res.error_count == 0 { 0 } else { 2 })
        }
        Commands::Snapshot { app, path } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: PreviewSnapshotResult = client
                .call(
                    "preview.snapshot",
                    &PreviewSnapshotParams {
                        app_id: app,
                        route_path: path,
                    },
                )
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Snapshot {} (title={}):",
                    res.url,
                    res.title.as_deref().unwrap_or("")
                );
                for n in res.nodes {
                    println!(
                        "  <{}> [{}] {:?} loc={}",
                        n.tag,
                        n.role,
                        n.text,
                        n.source_loc.as_deref().unwrap_or("-")
                    );
                }
            }
            Ok(0)
        }
        Commands::Screenshot {
            app,
            path,
            out,
            width,
            height,
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: PreviewScreenshotResult = client
                .call(
                    "preview.screenshot",
                    &PreviewScreenshotParams {
                        app_id: app,
                        route_path: path,
                        width: Some(width),
                        height: Some(height),
                        output_path: out,
                    },
                )
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Saved screenshot ({}x{}, {} bytes) -> {}",
                    res.width, res.height, res.bytes as u64, res.path
                );
            }
            Ok(0)
        }
        Commands::Versions { app, limit } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: VersionsListResult = client
                .call(
                    "versions.list",
                    &VersionsListParams {
                        app_id: app,
                        limit: Some(limit),
                    },
                )
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                for c in res.commits {
                    println!(
                        "{} [{}] {}",
                        c.short_sha,
                        c.actor.as_deref().unwrap_or("unknown"),
                        c.summary
                    );
                }
            }
            Ok(0)
        }
        Commands::Checkpoint { app, message } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: VersionCheckpointResult = client
                .call(
                    "version.checkpoint",
                    &VersionCheckpointParams {
                        app_id: app,
                        message,
                    },
                )
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else if let Some(sha) = res.commit_sha {
                println!("Created checkpoint {sha}");
            } else {
                println!("Working tree clean; no checkpoint needed.");
            }
            Ok(0)
        }
        Commands::Diff { app, from, to } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: VersionDiffResult = client
                .call(
                    "version.diff",
                    &VersionDiffParams {
                        app_id: app,
                        from_rev: from,
                        to_rev: to,
                    },
                )
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                print!("{}", res.diff);
            }
            Ok(0)
        }
        Commands::Revert { app, rev } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: VersionRevertResult = client
                .call(
                    "version.revert",
                    &VersionRevertParams {
                        app_id: app,
                        target_rev: rev,
                    },
                )
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Reverted to {} -> new HEAD {} (db_restored={})",
                    res.target_commit, res.revert_commit, res.db_restored
                );
            }
            Ok(0)
        }
        Commands::Env { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            match action {
                EnvAction::Ls { app, profile } => {
                    let res: EnvSchemaResult = client
                        .call(
                            "env.schema",
                            &EnvSchemaParams {
                                app_id: app,
                                profile: profile.into(),
                            },
                        )
                        .await?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        for v in res.variables {
                            println!(
                                "{:<24} configured={} required={} secret={}",
                                v.key, v.is_configured, v.required, v.secret
                            );
                        }
                    }
                    Ok(0)
                }
                EnvAction::Set {
                    app,
                    key,
                    value,
                    profile,
                } => {
                    let res: EnvSetSecretResult = client
                        .call(
                            "env.set_secret",
                            &EnvSetSecretParams {
                                app_id: app,
                                key,
                                value,
                                profile: profile.into(),
                            },
                        )
                        .await?;
                    if cli.json {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Secret stored (saved={}).", res.saved);
                    }
                    Ok(0)
                }
            }
        }
        Commands::Vault {
            action: VaultAction::Unlock { passphrase },
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(&home)).await?;
            let res: VaultUnlockResult = client
                .call("vault.unlock", &VaultUnlockParams { passphrase })
                .await?;
            if cli.json {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!("Vault unlocked={}", res.unlocked);
            }
            Ok(0)
        }
        Commands::Api {
            action: ApiAction::Schema,
        } => {
            let specs = command_registry();
            println!("{}", serde_json::to_string_pretty(&specs)?);
            Ok(0)
        }
    }
}

fn default_client_opts(home: &Path) -> ClientConnectOptions {
    ClientConnectOptions {
        jooy_home: home.to_path_buf(),
        role: ClientRole::Cli,
        client_name: "jooy-cli".to_owned(),
        explicit_token: None,
        daemon_executable: std::env::current_exe().ok(),
    }
}

fn default_workspace_root() -> Result<PathBuf> {
    if let Ok(ws) = std::env::var("JOOY_WORKSPACE")
        && !ws.trim().is_empty()
    {
        return Ok(PathBuf::from(ws));
    }
    #[cfg(windows)]
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return Ok(PathBuf::from(profile).join("jooy-apps"));
    }
    if let Ok(home) = std::env::var("HOME") {
        return Ok(PathBuf::from(home).join("jooy-apps"));
    }
    Ok(std::env::temp_dir().join("jooy-apps"))
}
