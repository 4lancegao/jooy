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

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use jooy_api::{DaemonConfig, start_daemon_with_router_factory};
use jooy_client::{ClientConnectOptions, DaemonClient, RemoteRpcError};
use jooy_mcp::{
    McpServerOptions, build_streamable_http_mcp_router, parse_toolsets_arg, run_stdio_mcp_server,
};
use jooy_runtime::{default_ipc_endpoint, jooy_home};
use jooy_types::{
    AppCreateParams, AppDeleteParams, AppDeleteResult, AppDetailResult, AppIdParams,
    AppImportParams, AppRunParams, AppStatusResult, AppStopResult, AppsListResult, ChatMode,
    ChatSendParams, ChatsListResult, ClientRole, CodeSearchParams, CodeSearchResult,
    ConsentDecisionScope, ConsentListResult, ConsentRespondParams, ConsentRespondResult,
    DbActionResult, DeployParams, DeployResult, DeployTarget, DepsAddParams, DepsAddResult,
    DoctorParams, DoctorResult, EmptyParams, EnvProfile, EnvSchemaParams, EnvSchemaResult,
    EnvSetSecretParams, EnvSetSecretResult, FileDeleteParams, FileDeleteResult, FileEditParams,
    FileEditResult, FileReadParams, FileReadResult, FileRenameParams, FileRenameResult,
    FileWriteParams, FileWriteResult, FilesListParams, FilesListResult, GitBranchParams,
    GitBranchResult, GitRemoteConnectParams, GitRemoteConnectResult, GitSyncAction, GitSyncParams,
    GitSyncResult, LogsReadParams, LogsReadResult, ModelsListResult, ModuleAddParams,
    ModuleAddResult, PackInstallParams, PackInstallResult, PacksListResult, PolicyDecision,
    PolicyListResult, PolicyResetResult, PolicySetParams, PolicySetResult, PreviewActParams,
    PreviewActResult, PreviewScreenshotParams, PreviewScreenshotResult, PreviewSelectionGetResult,
    PreviewSelectionSetParams, PreviewSnapshotParams, PreviewSnapshotResult, ProblemsCheckResult,
    ScopedTokenCreateParams, ScopedTokenCreateResult, ScopedTokenRevokeParams,
    ScopedTokenRevokeResult, ScopedTokensListResult, TemplatesListResult, Toolset,
    TunnelOpenParams, TunnelOpenResult, TurnCancelResult, TurnIdParams, TurnStatusResult,
    VaultUnlockParams, VaultUnlockResult, VersionCheckpointParams, VersionCheckpointResult,
    VersionDiffParams, VersionDiffResult, VersionRevertParams, VersionRevertResult,
    VersionsListParams, VersionsListResult, WebhookDeliveryWire, WebhookLogsParams,
    WebhookLogsResult, WebhookTriggerParams, command_registry, export_openrpc_json,
    export_reference_markdown,
};

mod mcp_install;
use mcp_install::{
    InstallScope, McpInstallRequest, McpTargetClient, install_mcp_client_config,
    render_cli_skill_markdown,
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

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ChatModeArg {
    Build,
    Ask,
    Plan,
}

impl From<ChatModeArg> for ChatMode {
    fn from(val: ChatModeArg) -> Self {
        match val {
            ChatModeArg::Build => ChatMode::Build,
            ChatModeArg::Ask => ChatMode::Ask,
            ChatModeArg::Plan => ChatMode::Plan,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum PolicyDecisionArg {
    Allow,
    Ask,
    Deny,
}

impl From<PolicyDecisionArg> for PolicyDecision {
    fn from(val: PolicyDecisionArg) -> Self {
        match val {
            PolicyDecisionArg::Allow => PolicyDecision::Allow,
            PolicyDecisionArg::Ask => PolicyDecision::Ask,
            PolicyDecisionArg::Deny => PolicyDecision::Deny,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum ConsentScopeArg {
    AllowOnce,
    AllowAlways,
    Deny,
}

impl From<ConsentScopeArg> for ConsentDecisionScope {
    fn from(val: ConsentScopeArg) -> Self {
        match val {
            ConsentScopeArg::AllowOnce => ConsentDecisionScope::AllowOnce,
            ConsentScopeArg::AllowAlways => ConsentDecisionScope::AllowAlways,
            ConsentScopeArg::Deny => ConsentDecisionScope::Deny,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum GitSyncActionArg {
    Status,
    Push,
    Pull,
}

impl From<GitSyncActionArg> for GitSyncAction {
    fn from(val: GitSyncActionArg) -> Self {
        match val {
            GitSyncActionArg::Status => GitSyncAction::Status,
            GitSyncActionArg::Push => GitSyncAction::Push,
            GitSyncActionArg::Pull => GitSyncAction::Pull,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum DeployTargetArg {
    Vercel,
    DockerCompose,
}

impl From<DeployTargetArg> for DeployTarget {
    fn from(val: DeployTargetArg) -> Self {
        match val {
            DeployTargetArg::Vercel => DeployTarget::Vercel,
            DeployTargetArg::DockerCompose => DeployTarget::DockerCompose,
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
        /// Optional loopback HTTP address (`127.0.0.1:<port>`) serving `/rpc`, `/events` SSE, and `/mcp`.
        #[arg(long)]
        http: Option<SocketAddr>,
        /// Comma-separated MCP toolsets for `/mcp` when `--http` is enabled.
        #[arg(long)]
        toolsets: Option<String>,
        /// Enforce read-only mode on `/mcp` when `--http` is enabled.
        #[arg(long)]
        read_only: bool,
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
    /// Run the Jooy MCP Server over stdio, or install MCP config into external AI coding clients.
    Mcp {
        /// Comma-separated toolsets (`default`, `all`, or `system,apps,runtime,observe,versions,agent,files,integrations,danger`).
        #[arg(long)]
        toolsets: Option<String>,
        /// Restrict exposed and executable MCP tools strictly to `RiskLevel::Read`.
        #[arg(long)]
        read_only: bool,
        /// Fallback MCP client name before `initialize` completes.
        #[arg(long, default_value = "mcp-stdio")]
        client_name: String,
        #[command(subcommand)]
        action: Option<McpAction>,
    },
    /// Print the Jooy CLI `SKILL.md` guide for shell-based AI coding agents.
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
    /// Inspect or update the active UI component selection (`data-jooy-loc`).
    Selection {
        #[command(subcommand)]
        action: SelectionAction,
    },
    /// Sandboxed file operations inside a managed application's root directory.
    File {
        #[command(subcommand)]
        action: FileAction,
    },
    /// Safely install validated npm packages without shell command injection.
    Deps {
        #[command(subcommand)]
        action: DepsAction,
    },
    /// List available cloud BYOK, subscription, and local models.
    Models {
        #[command(subcommand)]
        action: ModelsAction,
    },
    /// List agent chat threads for an application.
    Chats { app: String },
    /// Delegate a prompt (`build` / `ask` / `plan`) to Jooy's built-in agent host.
    Chat {
        app: String,
        prompt: String,
        #[arg(long, value_enum, default_value_t = ChatModeArg::Build)]
        mode: ChatModeArg,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        chat_id: Option<String>,
        #[arg(long, default_value_t = true)]
        wait: bool,
        /// Stream live NDJSON turn delta & tool-call events before printing the final TurnStatusResult.
        #[arg(long)]
        stream: bool,
    },
    /// Manage built-in `pi` coding agent OAuth / subscription logins (`jooy agent login`).
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },
    /// Inspect or cancel an agent turn.
    Turn {
        #[command(subcommand)]
        action: TurnAction,
    },
    /// Inspect or configure client authorization policy rules (`X-live` remains capped at `ask`).
    Policy {
        #[command(subcommand)]
        action: PolicyAction,
    },
    /// Inspect or respond to pending interactive consent prompts (requires privileged GUI token).
    Consent {
        #[command(subcommand)]
        action: ConsentAction,
    },
    /// Connect GitHub remotes, manage branches, or push/pull commits (`system git` + `git2` fallback).
    Git {
        #[command(subcommand)]
        action: GitAction,
    },
    /// Run mandatory `bundle-secrets` scan and deploy an application (Vercel or Docker Compose export).
    Deploy {
        app: String,
        #[arg(long, value_enum, default_value_t = DeployTargetArg::Vercel)]
        target: DeployTargetArg,
        /// Deploy to Production (`X-live`, always requires interactive user approval).
        #[arg(long)]
        prod: bool,
        #[arg(long)]
        project_name: Option<String>,
        #[arg(long)]
        api_base: Option<String>,
    },
    /// List or install Domain Packs (official `ecommerce-starter` and external registries) (`M6-T01`).
    Pack {
        #[command(subcommand)]
        action: PackAction,
    },
    /// Assemble pluggable feature modules (`payments/stripe`, `catalog/shopify-headless`, etc.) (`M6-T01`).
    Module {
        #[command(subcommand)]
        action: ModuleAction,
    },
    /// Run database schema migrations or deterministic 20-SKU commerce seeders (`M6-T02`).
    Db {
        #[command(subcommand)]
        action: DbAction,
    },
    /// Trigger cryptographically signed sandbox webhooks (Stripe / Shopify) or inspect delivery history (`M6-T03`).
    Webhook {
        #[command(subcommand)]
        action: WebhookAction,
    },
    /// Open an outbound sandbox Quick Tunnel for third-party webhook verification (`M6-T04`).
    Tunnel {
        #[command(subcommand)]
        action: TunnelAction,
    },
    /// Execute dual-viewport e-commerce funnel journeys (`preview.act`) (`M6-T05`).
    Preview {
        #[command(subcommand)]
        action: PreviewAction,
    },
    /// Mint, list, or revoke multi-workspace Scoped HTTP Bearer Tokens (`M6-T06`).
    Token {
        #[command(subcommand)]
        action: TokenAction,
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
    /// Create a new application from a built-in template or Domain Pack (`--pack ecommerce-starter`).
    Create {
        name: String,
        #[arg(short = 't', long)]
        template: Option<String>,
        #[arg(long)]
        slug: Option<String>,
        /// Optional Domain Pack ID (e.g. `ecommerce-starter`).
        #[arg(long)]
        pack: Option<String>,
        /// Optional `KEY=VALUE` parameters validated against `jooy.pack.toml` (repeatable).
        #[arg(long = "param")]
        params: Vec<String>,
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
    /// Output JSON Schema definitions for all registered RPC/MCP commands.
    Schema,
    /// Output deterministic Markdown CLI & MCP command reference documentation (`M5-T05`).
    Docs,
    /// Output the OpenRPC 1.3.2 specification JSON (`M6-T06`).
    Openrpc,
}

#[derive(Debug, Subcommand)]
enum McpAction {
    /// Non-destructively merge Jooy MCP configuration into Claude Code, Cursor, Codex, Gemini, or VS Code.
    Install {
        #[arg(long, value_enum)]
        client: McpTargetClient,
        #[arg(long, value_enum, default_value_t = InstallScope::User)]
        scope: InstallScope,
        #[arg(long)]
        config_path: Option<PathBuf>,
        #[arg(long)]
        command: Option<String>,
        #[arg(long)]
        toolsets: Option<String>,
        #[arg(long)]
        read_only: bool,
    },
}

#[derive(Debug, Subcommand)]
enum SkillAction {
    /// Output concise `SKILL.md` documentation to stdout.
    Print,
}

#[derive(Debug, Subcommand)]
enum SelectionAction {
    Get {
        app: String,
    },
    Set {
        app: String,
        #[arg(long)]
        file: String,
        #[arg(long)]
        line: u32,
        #[arg(long, default_value_t = 1)]
        column: u32,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long)]
        snippet: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum FileAction {
    Ls {
        app: String,
        #[arg(long)]
        dir: Option<String>,
    },
    Read {
        app: String,
        path: String,
    },
    Write {
        app: String,
        path: String,
        content: String,
    },
    Edit {
        app: String,
        path: String,
        #[arg(long)]
        old: String,
        #[arg(long)]
        new: String,
    },
    Mv {
        app: String,
        from: String,
        to: String,
    },
    Rm {
        app: String,
        path: String,
    },
    Search {
        app: String,
        query: String,
        #[arg(long)]
        max_results: Option<u32>,
    },
}

#[derive(Debug, Subcommand)]
enum DepsAction {
    Add {
        app: String,
        #[arg(required = true)]
        packages: Vec<String>,
        #[arg(long)]
        dev: bool,
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
enum ModelsAction {
    Ls,
    /// Store a BYOK cloud provider API key in Jooy's SecretStore (`anthropic`, `openai`, `openrouter`, `deepseek`, etc.).
    SetKey {
        provider: String,
        api_key: String,
    },
}

#[derive(Debug, Subcommand)]
enum AgentAction {
    /// Launch interactive `pi` OAuth / subscription login bound to `~/.jooy/pi` (`M3-T05`).
    Login {
        provider: Option<String>,
        /// Print resolved `pi` login command without opening an interactive TUI.
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Debug, Subcommand)]
enum TurnAction {
    Status { turn_id: String },
    Cancel { turn_id: String },
}

#[derive(Debug, Subcommand)]
enum PolicyAction {
    Ls,
    Set {
        client_name: String,
        tool_name: String,
        #[arg(value_enum)]
        decision: PolicyDecisionArg,
        #[arg(long)]
        role: Option<String>,
        #[arg(long, value_enum)]
        profile: Option<ProfileArg>,
    },
    Reset,
}

#[derive(Debug, Subcommand)]
enum ConsentAction {
    Ls {
        #[arg(long, env = "JOOY_PRIVILEGED_GUI_TOKEN")]
        gui_token: String,
    },
    Respond {
        request_id: String,
        #[arg(value_enum)]
        scope: ConsentScopeArg,
        #[arg(long, env = "JOOY_PRIVILEGED_GUI_TOKEN")]
        gui_token: String,
    },
}

#[derive(Debug, Subcommand)]
enum GitAction {
    /// Connect an existing Git remote URL or create a new GitHub repository.
    Remote {
        app: String,
        #[arg(long)]
        url: Option<String>,
        #[arg(long, default_value = "origin")]
        name: String,
        /// Create a new GitHub repository with this name via GitHub REST API (`/user/repos`).
        #[arg(long)]
        create_github: Option<String>,
        #[arg(long)]
        private: bool,
        #[arg(long)]
        github_api_base: Option<String>,
    },
    /// Create or switch a local Git branch.
    Branch {
        app: String,
        branch: String,
        #[arg(long)]
        no_checkout: bool,
    },
    /// Inspect sync/conflict status or push/pull commits.
    Sync {
        app: String,
        #[arg(long, value_enum, default_value_t = GitSyncActionArg::Status)]
        action: GitSyncActionArg,
        #[arg(long, default_value = "origin")]
        remote: String,
        #[arg(long)]
        branch: Option<String>,
        /// Force pure vendored `git2` transport without invoking system `git`.
        #[arg(long)]
        no_system_git: bool,
    },
    /// Shorthand for `jooy git sync <app> --action status`.
    Status {
        app: String,
        #[arg(long, default_value = "origin")]
        remote: String,
    },
    /// Shorthand for `jooy git sync <app> --action push`.
    Push {
        app: String,
        #[arg(long, default_value = "origin")]
        remote: String,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        no_system_git: bool,
    },
    /// Shorthand for `jooy git sync <app> --action pull`.
    Pull {
        app: String,
        #[arg(long, default_value = "origin")]
        remote: String,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        no_system_git: bool,
    },
}

#[derive(Debug, Subcommand)]
enum PackAction {
    /// List available official and user-installed Domain Packs.
    Ls,
    /// Install a Domain Pack from a local directory and optionally register a private registry source.
    Install {
        source: String,
        #[arg(long)]
        registry_name: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum ModuleAction {
    /// Assemble a feature module (`payments/stripe`, `catalog/shopify-headless`, `i18n/multi-currency`) into an app.
    Add { app: String, module: String },
}

#[derive(Debug, Subcommand)]
enum DbAction {
    /// Apply database schema migrations (`migrations/*.sql` or `scripts.db_migrate`).
    Migrate { app: String },
    /// Seed deterministic catalog/order fixtures (`scripts.db_seed` / 20 integer-cent SKUs).
    Seed { app: String },
}

#[derive(Debug, Subcommand)]
enum WebhookAction {
    /// Deliver a signed sandbox webhook event (`stripe`, `shopify`, or `generic-hmac`).
    Trigger {
        app: String,
        event: String,
        #[arg(long, default_value = "stripe")]
        provider: String,
        #[arg(long)]
        event_id: Option<String>,
        #[arg(long)]
        payload: Option<String>,
    },
    /// List recorded webhook deliveries and HTTP status codes for an application.
    Logs {
        app: String,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
}

#[derive(Debug, Subcommand)]
enum TunnelAction {
    /// Open an outbound sandbox Quick Tunnel to expose a running service for webhook verification.
    Open {
        app: String,
        #[arg(long)]
        service: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum PreviewAction {
    /// Run dual-viewport e-commerce funnel journey smoke (`1280x800` + `390x844`, exits 2 on failure).
    Act {
        app: String,
        #[arg(long)]
        journey: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
enum TokenAction {
    /// Mint a workspace-scoped HTTP Bearer token for multi-tenant SaaS / SDK access.
    Create {
        #[arg(long)]
        label: String,
        #[arg(long)]
        workspace: String,
        #[arg(long)]
        toolsets: Option<String>,
        #[arg(long, value_enum, default_value_t = ProfileArg::Sandbox)]
        profile: ProfileArg,
    },
    /// List active workspace-scoped HTTP tokens (secret token material is never returned).
    Ls,
    /// Revoke an active workspace-scoped HTTP token by `token_id`.
    Revoke { token_id: String },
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
        if rpc_err.code == -32022 || rpc_err.error_key == "BUNDLE_SECRETS_DETECTED" {
            return 2;
        }
        return match rpc_err.error_key.as_str() {
            "SERVICE_READY_TIMEOUT" => 124,
            "ENV_PREFIX_VIOLATION"
            | "INVALID_PARAMS"
            | "INVALID_APP_NAME"
            | "INVALID_ENV_KEY"
            | "INVALID_PACKAGE_SPEC"
            | "INVALID_REPO_NAME"
            | "INVALID_REMOTE_URL"
            | "INVALID_BRANCH_NAME"
            | "UNKNOWN_TEMPLATE"
            | "UNKNOWN_PACK"
            | "UNKNOWN_MODULE"
            | "INVALID_PACK_PARAM"
            | "INVALID_PACK_SOURCE"
            | "INVALID_DB_ACTION" => 3,
            "APP_NOT_FOUND"
            | "APP_DIR_NOT_FOUND"
            | "APP_NOT_RUNNING"
            | "APP_ALREADY_EXISTS"
            | "TARGET_DIR_NOT_EMPTY" => 4,
            "VAULT_LOCKED"
            | "VAULT_DECRYPT_FAILED"
            | "UNAUTHORIZED"
            | "ROLE_ESCALATION_DENIED"
            | "GUI_PRIVILEGE_REQUIRED"
            | "ADMIN_PRIVILEGE_REQUIRED"
            | "WORKSPACE_SCOPE_FORBIDDEN"
            | "TOOLSET_SCOPE_FORBIDDEN"
            | "PROFILE_SCOPE_FORBIDDEN"
            | "PERMISSION_DENIED"
            | "PERMISSION_REQUIRED"
            | "POLICY_DENIED"
            | "CONSENT_DENIED"
            | "CONSENT_NO_APPROVER"
            | "CONSENT_TIMEOUT"
            | "AGENT_RECURSION_FORBIDDEN"
            | "PATH_OUT_OF_BOUNDS"
            | "PATH_ESCAPE_BLOCKED"
            | "SYMLINK_ESCAPE_BLOCKED" => 5,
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
            http,
            toolsets,
            read_only,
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

            if !foreground && http.is_none() {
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
            let privileged_gui_token =
                Some(jooy_runtime::ensure_or_load_privileged_gui_token(&home)?);
            let parsed_toolsets = parse_toolsets_arg(toolsets.as_deref())?;
            let enable_http_mcp = http.is_some();

            let running = Box::pin(start_daemon_with_router_factory(
                DaemonConfig {
                    jooy_home: home,
                    ipc_endpoint,
                    workspace_root,
                    idle_timeout,
                    privileged_gui_token,
                    http_bind_addr: http,
                    extra_http_router: None,
                },
                move |handle| {
                    if enable_http_mcp {
                        Some(build_streamable_http_mcp_router(
                            handle,
                            McpServerOptions {
                                fallback_client_name: "mcp-http".to_owned(),
                                enabled_toolsets: parsed_toolsets,
                                read_only,
                            },
                        ))
                    } else {
                        None
                    }
                },
            ))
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
                    pack,
                    params,
                } => {
                    let pack_params = if params.is_empty() {
                        None
                    } else {
                        let mut map = BTreeMap::new();
                        for kv in params {
                            let Some((k, v)) = kv.split_once('=') else {
                                anyhow::bail!(
                                    "INVALID_PACK_PARAM: expected `--param KEY=VALUE`, got '{kv}'"
                                );
                            };
                            map.insert(k.trim().to_owned(), v.trim().to_owned());
                        }
                        Some(map)
                    };
                    let res: AppDetailResult = client
                        .call(
                            "app.create",
                            &AppCreateParams {
                                name,
                                slug,
                                template,
                                pack,
                                pack_params,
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
        Commands::Api { action } => match action {
            ApiAction::Schema => {
                let specs = command_registry();
                println!("{}", serde_json::to_string_pretty(&specs)?);
                Ok(0)
            }
            ApiAction::Docs => {
                print!("{}", export_reference_markdown());
                Ok(0)
            }
            ApiAction::Openrpc => {
                print!("{}", export_openrpc_json());
                Ok(0)
            }
        },
        other => Box::pin(execute_m2_command(&home, cli.json, other)).await,
    }
}

async fn execute_m2_command(home: &Path, json_mode: bool, command: Commands) -> Result<u8> {
    match command {
        Commands::Mcp {
            toolsets,
            read_only,
            client_name,
            action,
        } => {
            if let Some(McpAction::Install {
                client,
                scope,
                config_path,
                command: custom_cmd,
                toolsets: sub_toolsets,
                read_only: sub_ro,
            }) = action
            {
                let jooy_command = custom_cmd.unwrap_or_else(|| "jooy".to_owned());
                let project_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let report = install_mcp_client_config(&McpInstallRequest {
                    client,
                    scope,
                    project_dir,
                    explicit_config_path: config_path,
                    jooy_command,
                    toolsets: sub_toolsets.or(toolsets),
                    read_only: sub_ro || read_only,
                })?;
                if json_mode {
                    println!("{}", serde_json::to_string(&report)?);
                } else {
                    println!(
                        "Configured Jooy MCP for {:?} ({:?}) -> {} (changed={})",
                        report.client, report.scope, report.config_path, report.changed
                    );
                }
                return Ok(0);
            }

            let parsed_toolsets = parse_toolsets_arg(toolsets.as_deref())?;
            let mut connect_opts = default_client_opts(home);
            connect_opts.role = ClientRole::Mcp;
            connect_opts.client_name = client_name.clone();
            run_stdio_mcp_server(
                connect_opts,
                McpServerOptions {
                    fallback_client_name: client_name,
                    enabled_toolsets: parsed_toolsets,
                    read_only,
                },
            )
            .await?;
            Ok(0)
        }
        Commands::Skill {
            action: SkillAction::Print,
        } => {
            if json_mode {
                println!(
                    "{}",
                    serde_json::json!({
                        "name": "jooy",
                        "markdown": render_cli_skill_markdown(),
                    })
                );
            } else {
                print!("{}", render_cli_skill_markdown());
            }
            Ok(0)
        }
        Commands::Selection { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            match action {
                SelectionAction::Get { app } => {
                    let res: PreviewSelectionGetResult = client
                        .call("preview.selection_get", &AppIdParams { app_id: app })
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else if let Some(s) = res.selection {
                        println!("{}:{}:{}", s.file, s.line, s.column);
                    } else {
                        println!("No active selection.");
                    }
                    Ok(0)
                }
                SelectionAction::Set {
                    app,
                    file,
                    line,
                    column,
                    tag,
                    snippet,
                } => {
                    let res: PreviewSelectionGetResult = client
                        .call(
                            "preview.selection_set",
                            &PreviewSelectionSetParams {
                                app_id: app,
                                file,
                                line,
                                column,
                                tag,
                                snippet,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else if let Some(s) = res.selection {
                        println!("Selection updated -> {}:{}:{}", s.file, s.line, s.column);
                    }
                    Ok(0)
                }
            }
        }
        Commands::File { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            match action {
                FileAction::Ls { app, dir } => {
                    let res: FilesListResult = client
                        .call(
                            "files.list",
                            &FilesListParams {
                                app_id: app,
                                sub_dir: dir,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        for f in res.files {
                            println!(
                                "{} {} ({}B)",
                                if f.is_dir { "d" } else { "-" },
                                f.path,
                                f.size_bytes as u64
                            );
                        }
                    }
                    Ok(0)
                }
                FileAction::Read { app, path } => {
                    let res: FileReadResult = client
                        .call("file.read", &FileReadParams { app_id: app, path })
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        print!("{}", res.content);
                    }
                    Ok(0)
                }
                FileAction::Write { app, path, content } => {
                    let res: FileWriteResult = client
                        .call(
                            "file.write",
                            &FileWriteParams {
                                app_id: app,
                                path,
                                content,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Wrote {} (written={})", res.path, res.written);
                    }
                    Ok(0)
                }
                FileAction::Edit {
                    app,
                    path,
                    old,
                    new,
                } => {
                    let res: FileEditResult = client
                        .call(
                            "file.edit",
                            &FileEditParams {
                                app_id: app,
                                path,
                                target: old,
                                replacement: new,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Edited {} ({} replacement(s))", res.path, res.replacements);
                    }
                    Ok(0)
                }
                FileAction::Mv { app, from, to } => {
                    let res: FileRenameResult = client
                        .call(
                            "file.rename",
                            &FileRenameParams {
                                app_id: app,
                                from_path: from.clone(),
                                to_path: to.clone(),
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Renamed {} -> {} (renamed={})", from, to, res.renamed);
                    }
                    Ok(0)
                }
                FileAction::Rm { app, path } => {
                    let res: FileDeleteResult = client
                        .call(
                            "file.delete",
                            &FileDeleteParams {
                                app_id: app,
                                path: path.clone(),
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Deleted {} (deleted={})", path, res.deleted);
                    }
                    Ok(0)
                }
                FileAction::Search {
                    app,
                    query,
                    max_results,
                } => {
                    let res: CodeSearchResult = client
                        .call(
                            "code.search",
                            &CodeSearchParams {
                                app_id: app,
                                query,
                                max_results,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        for m in res.matches {
                            println!("{}:{}: {}", m.file, m.line, m.text);
                        }
                    }
                    Ok(0)
                }
            }
        }
        Commands::Deps {
            action:
                DepsAction::Add {
                    app,
                    packages,
                    dev,
                    dry_run,
                },
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            let res: DepsAddResult = client
                .call(
                    "deps.add",
                    &DepsAddParams {
                        app_id: app,
                        packages,
                        dev,
                        dry_run,
                    },
                )
                .await?;
            if json_mode {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!("installed={} argv={}", res.installed, res.argv.join(" "));
            }
            Ok(0)
        }
        Commands::Models { action } => match action {
            ModelsAction::Ls => {
                let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
                let res: ModelsListResult =
                    client.call("models.list", &EmptyParams::default()).await?;
                if json_mode {
                    println!("{}", serde_json::to_string(&res)?);
                } else {
                    for m in res.models {
                        println!(
                            "{:<16} {:<30} source={} available={}",
                            m.provider, m.id, m.source, m.available
                        );
                    }
                }
                Ok(0)
            }
            ModelsAction::SetKey { provider, api_key } => {
                let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
                let res: serde_json::Value = client
                    .call(
                        "models.set_key",
                        &serde_json::json!({
                            "provider": provider,
                            "api_key": api_key,
                        }),
                    )
                    .await?;
                if json_mode {
                    println!("{}", serde_json::to_string(&res)?);
                } else {
                    println!("Stored API key for provider '{provider}'.");
                }
                Ok(0)
            }
        },
        Commands::Agent {
            action: AgentAction::Login { provider, dry_run },
        } => {
            let paths = jooy_agent_host::bootstrap::resolve_pi_runtime_paths(home).await?;
            let login_cmd = match provider.as_deref() {
                Some(p) => format!("/login {p}"),
                None => "/login".to_owned(),
            };
            if dry_run {
                if json_mode {
                    println!(
                        "{}",
                        serde_json::json!({
                            "node_bin": paths.node_bin,
                            "pi_cli_js": paths.pi_cli_js,
                            "agent_dir": paths.agent_dir,
                            "command": login_cmd,
                        })
                    );
                } else {
                    println!(
                        "{} {} --agent-dir {} {}",
                        paths.node_bin.display(),
                        paths.pi_cli_js.display(),
                        paths.agent_dir.display(),
                        login_cmd
                    );
                }
                return Ok(0);
            }
            let status = std::process::Command::new(&paths.node_bin)
                .arg(&paths.pi_cli_js)
                .arg("--agent-dir")
                .arg(&paths.agent_dir)
                .arg(&login_cmd)
                .env("PI_CODING_AGENT_DIR", &paths.agent_dir)
                .status()?;
            Ok(if status.success() { 0 } else { 1 })
        }
        Commands::Chats { app } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            let res: ChatsListResult = client
                .call("chats.list", &AppIdParams { app_id: app })
                .await?;
            if json_mode {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                for c in res.chats {
                    println!("{} — {}", c.id, c.title);
                }
            }
            Ok(0)
        }
        Commands::Chat {
            app,
            prompt,
            mode,
            provider,
            model,
            chat_id,
            wait,
            stream,
        } => {
            let opts = default_client_opts(home);
            let mut client = DaemonClient::connect_or_spawn(&opts).await?;
            let stream_watcher = if stream && wait {
                let ev_client = DaemonClient::connect_existing(&opts).await?;
                let mut ev_stream = ev_client.into_event_stream().await?;
                Some(tokio::spawn(async move {
                    while let Ok(Some(ev)) = ev_stream.next_event().await {
                        if ev.event_type.starts_with("turn.") {
                            if json_mode {
                                if let Ok(s) = serde_json::to_string(&ev) {
                                    println!("{s}");
                                }
                            } else if ev.event_type == "turn.delta" {
                                print!("{}", ev.detail);
                            }
                        }
                    }
                }))
            } else {
                None
            };

            let res: TurnStatusResult = client
                .call(
                    "chat.send",
                    &ChatSendParams {
                        app_id: app,
                        prompt,
                        mode: mode.into(),
                        provider,
                        model,
                        chat_id,
                        wait,
                    },
                )
                .await?;

            if let Some(watcher) = stream_watcher {
                tokio::time::sleep(Duration::from_millis(20)).await;
                watcher.abort();
            }

            if json_mode {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "[turn={} status={}]\n{}",
                    res.turn_id,
                    res.status,
                    res.summary.as_deref().unwrap_or("")
                );
            }
            Ok(0)
        }
        Commands::Turn { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            match action {
                TurnAction::Status { turn_id } => {
                    let res: TurnStatusResult = client
                        .call("turn.status", &TurnIdParams { turn_id })
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("turn={} status={}", res.turn_id, res.status);
                    }
                    Ok(0)
                }
                TurnAction::Cancel { turn_id } => {
                    let res: TurnCancelResult = client
                        .call("turn.cancel", &TurnIdParams { turn_id })
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("turn={} cancelled={}", res.turn_id, res.cancelled);
                    }
                    Ok(0)
                }
            }
        }
        Commands::Policy { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            match action {
                PolicyAction::Ls => {
                    let res: PolicyListResult =
                        client.call("policy.list", &EmptyParams::default()).await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        for r in res.rules {
                            println!(
                                "{} {} {} {} -> {:?}",
                                r.role, r.client_name, r.tool_name, r.env_profile, r.decision
                            );
                        }
                    }
                    Ok(0)
                }
                PolicyAction::Set {
                    client_name,
                    tool_name,
                    decision,
                    role,
                    profile,
                } => {
                    let res: PolicySetResult = client
                        .call(
                            "policy.set",
                            &PolicySetParams {
                                role,
                                client_name,
                                tool_name,
                                profile: profile.map(Into::into).unwrap_or(EnvProfile::Sandbox),
                                decision: decision.into(),
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Policy saved (effective={:?})", res.effective_decision);
                    }
                    Ok(0)
                }
                PolicyAction::Reset => {
                    let res: PolicyResetResult =
                        client.call("policy.reset", &EmptyParams::default()).await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Reset {} policy rule(s).", res.removed_rules);
                    }
                    Ok(0)
                }
            }
        }
        Commands::Consent { action } => match action {
            ConsentAction::Ls { gui_token } => {
                let mut opts = default_client_opts(home);
                opts.role = ClientRole::Gui;
                opts.client_name = "jooy-gui-cli".to_owned();
                opts.explicit_token = Some(gui_token);
                let mut client = DaemonClient::connect_existing(&opts).await?;
                let res: ConsentListResult =
                    client.call("consent.list", &EmptyParams::default()).await?;
                if json_mode {
                    println!("{}", serde_json::to_string(&res)?);
                } else {
                    for p in res.pending {
                        println!(
                            "{} [{}] {} -> {}",
                            p.request_id, p.client_name, p.tool_name, p.summary
                        );
                    }
                }
                Ok(0)
            }
            ConsentAction::Respond {
                request_id,
                scope,
                gui_token,
            } => {
                let mut opts = default_client_opts(home);
                opts.role = ClientRole::Gui;
                opts.client_name = "jooy-gui-cli".to_owned();
                opts.explicit_token = Some(gui_token);
                let mut client = DaemonClient::connect_existing(&opts).await?;
                let res: ConsentRespondResult = client
                    .call(
                        "consent.respond",
                        &ConsentRespondParams {
                            request_id,
                            scope: scope.into(),
                        },
                    )
                    .await?;
                if json_mode {
                    println!("{}", serde_json::to_string(&res)?);
                } else {
                    println!("Consent resolved={}", res.resolved);
                }
                Ok(0)
            }
        },
        Commands::Git { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            match action {
                GitAction::Remote {
                    app,
                    url,
                    name,
                    create_github,
                    private,
                    github_api_base,
                } => {
                    let res: GitRemoteConnectResult = client
                        .call(
                            "git.remote.connect",
                            &GitRemoteConnectParams {
                                app_id: app,
                                remote_name: Some(name),
                                remote_url: url,
                                create_github_repo: create_github,
                                private,
                                github_api_base,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Connected {} -> {}", res.remote_name, res.remote_url);
                    }
                    Ok(0)
                }
                GitAction::Branch {
                    app,
                    branch,
                    no_checkout,
                } => {
                    let res: GitBranchResult = client
                        .call(
                            "git.branch",
                            &GitBranchParams {
                                app_id: app,
                                branch,
                                checkout: !no_checkout,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!(
                            "Branch '{}' ready (checked_out={})",
                            res.branch, res.checked_out
                        );
                    }
                    Ok(0)
                }
                GitAction::Sync {
                    app,
                    action,
                    remote,
                    branch,
                    no_system_git,
                } => {
                    run_cli_git_sync(
                        &mut client,
                        json_mode,
                        app,
                        action.into(),
                        remote,
                        branch,
                        !no_system_git,
                    )
                    .await
                }
                GitAction::Status { app, remote } => {
                    run_cli_git_sync(
                        &mut client,
                        json_mode,
                        app,
                        GitSyncAction::Status,
                        remote,
                        None,
                        true,
                    )
                    .await
                }
                GitAction::Push {
                    app,
                    remote,
                    branch,
                    no_system_git,
                } => {
                    run_cli_git_sync(
                        &mut client,
                        json_mode,
                        app,
                        GitSyncAction::Push,
                        remote,
                        branch,
                        !no_system_git,
                    )
                    .await
                }
                GitAction::Pull {
                    app,
                    remote,
                    branch,
                    no_system_git,
                } => {
                    run_cli_git_sync(
                        &mut client,
                        json_mode,
                        app,
                        GitSyncAction::Pull,
                        remote,
                        branch,
                        !no_system_git,
                    )
                    .await
                }
            }
        }
        Commands::Deploy {
            app,
            target,
            prod,
            project_name,
            api_base,
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            let method = if prod {
                "deploy.production"
            } else {
                "deploy.preview"
            };
            let res: DeployResult = client
                .call(
                    method,
                    &DeployParams {
                        app_id: app,
                        target: target.into(),
                        project_name,
                        api_base,
                    },
                )
                .await?;
            if json_mode {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Deployed [{}] ({:?}) -> {}",
                    res.target, res.profile, res.url_or_path
                );
            }
            Ok(0)
        }
        Commands::Pack { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            match action {
                PackAction::Ls => {
                    let res: PacksListResult =
                        client.call("packs.list", &EmptyParams::default()).await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        for p in res.packs {
                            println!(
                                "{:<22} v{:<8} [{}] {} (modules: {})",
                                p.id,
                                p.version,
                                p.source,
                                p.description,
                                p.modules.join(", ")
                            );
                        }
                    }
                    Ok(0)
                }
                PackAction::Install {
                    source,
                    registry_name,
                } => {
                    let res: PackInstallResult = client
                        .call(
                            "pack.install",
                            &PackInstallParams {
                                source,
                                register_source_name: registry_name,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!(
                            "Installed Domain Pack '{}' (v{})",
                            res.pack.id, res.pack.version
                        );
                    }
                    Ok(0)
                }
            }
        }
        Commands::Module {
            action: ModuleAction::Add { app, module },
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            let res: ModuleAddResult = client
                .call(
                    "module.add",
                    &ModuleAddParams {
                        app_id: app,
                        module_id: module,
                    },
                )
                .await?;
            if json_mode {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Assembled module '{}' into {} (modules: {})",
                    res.module_id,
                    res.app_id,
                    res.modules.join(", ")
                );
            }
            Ok(0)
        }
        Commands::Db { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            let (method, app) = match action {
                DbAction::Migrate { app } => ("db.migrate", app),
                DbAction::Seed { app } => ("db.seed", app),
            };
            let res: DbActionResult = client.call(method, &AppIdParams { app_id: app }).await?;
            if json_mode {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!("[db {}] {}: {}", res.action, res.app_id, res.message);
            }
            Ok(0)
        }
        Commands::Webhook { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            match action {
                WebhookAction::Trigger {
                    app,
                    event,
                    provider,
                    event_id,
                    payload,
                } => {
                    let res: WebhookDeliveryWire = client
                        .call(
                            "webhook.trigger",
                            &WebhookTriggerParams {
                                app_id: app,
                                provider,
                                event_type: event,
                                event_id,
                                payload_json: payload,
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!(
                            "Webhook [{}] {} ({}) -> HTTP {} in {:.1}ms",
                            res.provider,
                            res.event_type,
                            res.event_id,
                            res.status_code,
                            res.duration_ms
                        );
                    }
                    Ok(if (200..300).contains(&res.status_code) {
                        0
                    } else {
                        2
                    })
                }
                WebhookAction::Logs { app, limit } => {
                    let res: WebhookLogsResult = client
                        .call(
                            "webhook.logs",
                            &WebhookLogsParams {
                                app_id: app,
                                limit: Some(limit),
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        for d in res.deliveries {
                            println!(
                                "{} [{}] {} -> HTTP {} ({})",
                                d.event_id, d.provider, d.event_type, d.status_code, d.target_url
                            );
                        }
                    }
                    Ok(0)
                }
            }
        }
        Commands::Tunnel {
            action: TunnelAction::Open { app, service },
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            let res: TunnelOpenResult = client
                .call(
                    "tunnel.open",
                    &TunnelOpenParams {
                        app_id: app,
                        service,
                    },
                )
                .await?;
            if json_mode {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Sandbox tunnel ready ({}:{}) -> {}",
                    res.service, res.local_port, res.public_url
                );
            }
            Ok(0)
        }
        Commands::Preview {
            action: PreviewAction::Act { app, journey },
        } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            let res: PreviewActResult = client
                .call(
                    "preview.act",
                    &PreviewActParams {
                        app_id: app,
                        journey,
                    },
                )
                .await?;
            if json_mode {
                println!("{}", serde_json::to_string(&res)?);
            } else {
                println!(
                    "Preview journey passed={} order={:?} status={:?} stock={}->{} mail={}",
                    res.passed,
                    res.order_id,
                    res.order_status,
                    res.stock_before,
                    res.stock_after_double_webhook,
                    res.mail_outbox_count
                );
                for s in &res.steps {
                    println!(
                        "  [{}] {}: {}",
                        if s.passed { "ok" } else { "FAIL" },
                        s.step,
                        s.detail
                    );
                }
            }
            Ok(if res.passed { 0 } else { 2 })
        }
        Commands::Token { action } => {
            let mut client = DaemonClient::connect_or_spawn(&default_client_opts(home)).await?;
            match action {
                TokenAction::Create {
                    label,
                    workspace,
                    toolsets,
                    profile,
                } => {
                    let allowed_toolsets: Option<Vec<Toolset>> = match toolsets {
                        Some(ref raw) => {
                            let set = parse_toolsets_arg(Some(raw))?;
                            Some(set.into_iter().collect())
                        }
                        None => None,
                    };
                    let res: ScopedTokenCreateResult = client
                        .call(
                            "token.create",
                            &ScopedTokenCreateParams {
                                label,
                                workspace_root: workspace,
                                allowed_toolsets,
                                profile: profile.into(),
                            },
                        )
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!(
                            "Created scoped token {} ({}) for workspace {}\n  token: {}",
                            res.token_id, res.label, res.workspace_root, res.token
                        );
                    }
                    Ok(0)
                }
                TokenAction::Ls => {
                    let res: ScopedTokensListResult =
                        client.call("token.list", &EmptyParams::default()).await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        for t in res.tokens {
                            println!(
                                "{} [{}] {:?} -> {}",
                                t.token_id, t.label, t.profile, t.workspace_root
                            );
                        }
                    }
                    Ok(0)
                }
                TokenAction::Revoke { token_id } => {
                    let res: ScopedTokenRevokeResult = client
                        .call("token.revoke", &ScopedTokenRevokeParams { token_id })
                        .await?;
                    if json_mode {
                        println!("{}", serde_json::to_string(&res)?);
                    } else {
                        println!("Revoked={}", res.revoked);
                    }
                    Ok(0)
                }
            }
        }
        _ => unreachable!("handled in execute_cli"),
    }
}

async fn run_cli_git_sync(
    client: &mut DaemonClient,
    json_mode: bool,
    app_id: String,
    action: GitSyncAction,
    remote_name: String,
    branch: Option<String>,
    prefer_system_git: bool,
) -> Result<u8> {
    let res: GitSyncResult = client
        .call(
            "git.sync",
            &GitSyncParams {
                app_id,
                action,
                remote_name: Some(remote_name),
                branch,
                prefer_system_git,
            },
        )
        .await?;
    if json_mode {
        println!("{}", serde_json::to_string(&res)?);
    } else {
        println!(
            "git {} [{}] branch={} ahead={} behind={} dirty={} conflicts={}",
            res.action,
            res.transport_used,
            res.branch,
            res.ahead,
            res.behind,
            res.dirty,
            res.conflict_files.len()
        );
    }
    Ok(if res.has_conflicts { 2 } else { 0 })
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
