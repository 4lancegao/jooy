use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand};
use jooy_api::{DaemonConfig, start_daemon};
use jooy_client::{ClientConnectOptions, DaemonClient};
use jooy_runtime::{default_ipc_endpoint, jooy_home};
use jooy_types::{ClientRole, command_registry};

#[derive(Debug, Parser)]
#[command(
    name = "jooy",
    version,
    about = "Open-source, local-first, agent-native AI App Builder"
)]
struct Cli {
    /// Emit machine-readable JSON output.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Manage the user-level background daemon.
    Daemon {
        /// Run in the foreground (used by detached auto-spawn and supervisors).
        #[arg(long)]
        foreground: bool,

        /// Optional idle timeout in seconds (0 disables idle exit).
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
    /// Inspect or export the authoritative JSON-RPC / MCP command schema.
    Api {
        #[command(subcommand)]
        action: ApiAction,
    },
}

#[derive(Debug, Subcommand)]
enum DaemonAction {
    /// Stop the running daemon gracefully.
    Stop,
}

#[derive(Debug, Subcommand)]
enum ApiAction {
    /// Print the authoritative JSON Schema registry for all commands.
    Schema,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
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
                return Ok(());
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
                return Ok(());
            }

            let ipc_endpoint = default_ipc_endpoint()?;
            let workspace_root = default_workspace_root()?;
            let idle_timeout = if idle_timeout_secs == 0 {
                None
            } else {
                Some(Duration::from_secs(idle_timeout_secs))
            };
            let privileged_gui_token = std::env::var("JOOY_PRIVILEGED_GUI_TOKEN").ok();

            let running = start_daemon(DaemonConfig {
                jooy_home: home,
                ipc_endpoint,
                workspace_root,
                idle_timeout,
                privileged_gui_token,
            })
            .await?;

            // Handle Ctrl+C / SIGTERM cleanly alongside RPC shutdown/idle timeout.
            let shutdown_handle = running;
            tokio::select! {
                res = shutdown_handle.wait() => {
                    res?;
                }
                _ = tokio::signal::ctrl_c() => {}
            }
            Ok(())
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
            Ok(())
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
            Ok(())
        }
        Commands::Api {
            action: ApiAction::Schema,
        } => {
            let specs = command_registry();
            println!("{}", serde_json::to_string_pretty(&specs)?);
            Ok(())
        }
    }
}

fn default_client_opts(home: &std::path::Path) -> ClientConnectOptions {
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
