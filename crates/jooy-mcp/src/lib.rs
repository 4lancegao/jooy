//! Jooy MCP Server (`rmcp` stdio bridge + unified daemon `/mcp` Streamable HTTP mount) (`M2-T02`, `M2-T03`, `M2-T04`).
//!
//! Exposes Jooy's single authoritative `command_registry()` as MCP Tools (with `--toolsets` and
//! `--read-only` runtime enforcement), live-subscribable `jooy://apps*` Resources, workflow Prompts,
//! base64 PNG `ImageContent` screenshots, and incrementing `notifications/progress` updates.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::Router;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use jooy_api::DaemonHandle;
use jooy_client::{ClientConnectOptions, DaemonClient, RemoteRpcError};
use jooy_types::{
    AppDetailResult, AppIdParams, AppsListResult, ClientRole, CommandSpec, DaemonEventWire,
    EmptyParams, FileReadParams, FileReadResult, LogsReadParams, PreviewScreenshotResult,
    RiskLevel, RpcErrorPayload, RpcRequest, Toolset, command_registry,
};
use rmcp::ErrorData as McpError;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, GetPromptRequestParams,
    GetPromptResponse, GetPromptResult, ImageContent, Implementation, InitializeResult,
    ListPromptsResult, ListResourceTemplatesResult, ListResourcesResult, ListToolsResult,
    PaginatedRequestParams, ProgressNotificationParam, Prompt, PromptArgument, PromptMessage,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Resource,
    ResourceContents, ResourceTemplate, ResourceUpdatedNotificationParam, Role, ServerCapabilities,
    SubscribeRequestParams, SubscriptionFilter, Tool, ToolAnnotations, UnsubscribeRequestParams,
};
use rmcp::service::{Peer, RequestContext, RoleServer, SubscriptionContext};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ServerHandler, serve_server};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, broadcast};

/// Default MCP toolsets (`System`, `Apps`, `Runtime`, `Observe`, `Versions`, `Agent` — 27 tools, `< 16 KB`).
/// `Files`, `Integrations`, and `Danger` require explicit opt-in via `--toolsets`.
pub fn default_mcp_toolsets() -> HashSet<Toolset> {
    HashSet::from([
        Toolset::System,
        Toolset::Apps,
        Toolset::Runtime,
        Toolset::Observe,
        Toolset::Versions,
        Toolset::Agent,
    ])
}

pub fn all_mcp_toolsets() -> HashSet<Toolset> {
    HashSet::from([
        Toolset::System,
        Toolset::Apps,
        Toolset::Runtime,
        Toolset::Observe,
        Toolset::Versions,
        Toolset::Agent,
        Toolset::Files,
        Toolset::Integrations,
        Toolset::Danger,
    ])
}

/// Parses a comma-separated `--toolsets` flag (`default`, `all`, or individual toolset names).
pub fn parse_toolsets_arg(raw: Option<&str>) -> Result<HashSet<Toolset>> {
    let Some(raw_str) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(default_mcp_toolsets());
    };
    let mut set = HashSet::new();
    for part in raw_str.split(',') {
        match part.trim().to_ascii_lowercase().as_str() {
            "" => {}
            "default" => set.extend(default_mcp_toolsets()),
            "all" => set.extend(all_mcp_toolsets()),
            "system" => {
                set.insert(Toolset::System);
            }
            "apps" => {
                set.insert(Toolset::Apps);
            }
            "runtime" => {
                set.insert(Toolset::Runtime);
            }
            "observe" => {
                set.insert(Toolset::Observe);
            }
            "versions" => {
                set.insert(Toolset::Versions);
            }
            "agent" => {
                set.insert(Toolset::Agent);
            }
            "files" => {
                set.insert(Toolset::Files);
            }
            "integrations" => {
                set.insert(Toolset::Integrations);
            }
            "danger" => {
                set.insert(Toolset::Danger);
            }
            unknown => bail!(
                "unknown toolset '{unknown}' (valid: default, all, system, apps, runtime, observe, versions, agent, files, integrations, danger)"
            ),
        }
    }
    if set.is_empty() {
        return Ok(default_mcp_toolsets());
    }
    Ok(set)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpToolManifestEntry {
    pub name: String,
    pub rpc_method: String,
    pub description: String,
    pub input_schema: Value,
    pub toolset: Toolset,
    pub risk: RiskLevel,
}

/// Compacts a `schemars` JSON Schema object to stay well below the `< 16 KB` `tools/list` token budget.
fn compact_input_schema(mut schema: Value) -> serde_json::Map<String, Value> {
    if let Value::Object(ref mut map) = schema {
        map.remove("$schema");
        map.remove("title");
        if !map.contains_key("type") {
            map.insert("type".to_owned(), Value::String("object".to_owned()));
        }
        return std::mem::take(map);
    }
    let mut fallback = serde_json::Map::new();
    fallback.insert("type".to_owned(), Value::String("object".to_owned()));
    fallback
}

/// Builds the filtered MCP tool manifest from the single authoritative command registry.
/// When `enabled_toolsets` is `None`, `default_mcp_toolsets()` is applied.
pub fn build_mcp_tool_manifest(
    enabled_toolsets: Option<&HashSet<Toolset>>,
    read_only: bool,
) -> Vec<McpToolManifestEntry> {
    let default_sets = default_mcp_toolsets();
    let allowed = enabled_toolsets.unwrap_or(&default_sets);
    command_registry()
        .into_iter()
        .filter_map(|spec: CommandSpec| {
            let mcp_name = spec.mcp_tool?;
            if read_only && spec.risk != RiskLevel::Read {
                return None;
            }
            if !allowed.contains(&spec.toolset) {
                return None;
            }
            let compact_map = compact_input_schema(spec.input_schema);
            Some(McpToolManifestEntry {
                name: mcp_name,
                rpc_method: spec.name,
                description: spec.summary,
                input_schema: Value::Object(compact_map),
                toolset: spec.toolset,
                risk: spec.risk,
            })
        })
        .collect()
}

fn manifest_entry_to_rmcp_tool(entry: &McpToolManifestEntry) -> Tool {
    let schema_obj = match &entry.input_schema {
        Value::Object(m) => m.clone(),
        _ => {
            let mut m = serde_json::Map::new();
            m.insert("type".to_owned(), Value::String("object".to_owned()));
            m
        }
    };
    let is_ro = entry.risk == RiskLevel::Read;
    let is_destructive = matches!(entry.risk, RiskLevel::Destructive | RiskLevel::ExternalLive);
    let annotations = ToolAnnotations::new()
        .read_only(is_ro)
        .destructive(is_destructive)
        .idempotent(is_ro)
        .open_world(entry.risk == RiskLevel::ExternalLive);

    Tool::new(
        entry.name.clone(),
        entry.description.clone(),
        Arc::new(schema_obj),
    )
    .with_annotations(annotations)
}

#[derive(Debug, Clone)]
pub struct McpServerOptions {
    pub fallback_client_name: String,
    pub enabled_toolsets: HashSet<Toolset>,
    pub read_only: bool,
}

impl Default for McpServerOptions {
    fn default() -> Self {
        Self {
            fallback_client_name: "mcp-client".to_owned(),
            enabled_toolsets: default_mcp_toolsets(),
            read_only: false,
        }
    }
}

struct IpcConnectionPool {
    base_opts: ClientConnectOptions,
    active: AsyncMutex<Option<(String, DaemonClient)>>,
}

enum McpBackend {
    Ipc(Arc<IpcConnectionPool>),
    InProcess {
        handle: DaemonHandle,
        req_seq: AtomicU64,
    },
}

impl McpBackend {
    async fn invoke_rpc(
        &self,
        client_name: &str,
        method: &str,
        params: Value,
    ) -> std::result::Result<Value, RpcErrorPayload> {
        match self {
            Self::InProcess { handle, req_seq } => {
                let id = format!("mcp-{}", req_seq.fetch_add(1, Ordering::Relaxed));
                let resp = handle
                    .execute_in_process(
                        ClientRole::Mcp,
                        client_name,
                        RpcRequest::new(id, method, params),
                    )
                    .await;
                if let Some(err) = resp.error {
                    Err(err)
                } else {
                    Ok(resp.result.unwrap_or(Value::Null))
                }
            }
            Self::Ipc(pool) => {
                let mut guard = pool.active.lock().await;
                let needs_reconnect = guard
                    .as_ref()
                    .is_none_or(|(bound_name, _)| bound_name != client_name);
                if needs_reconnect {
                    let mut opts = pool.base_opts.clone();
                    opts.role = ClientRole::Mcp;
                    opts.client_name = client_name.to_owned();
                    let client = DaemonClient::connect_or_spawn(&opts).await.map_err(|err| {
                        RpcErrorPayload {
                            code: -32010,
                            error_key: "DAEMON_UNAVAILABLE".to_owned(),
                            message: format!("Failed to connect to Jooy daemon: {err}"),
                            hint: Some("Check `jooy doctor` or `jooy daemon` logs.".to_owned()),
                        }
                    })?;
                    *guard = Some((client_name.to_owned(), client));
                }

                let (_, client) = guard.as_mut().expect("initialized above");
                match client.call::<Value, Value>(method, &params).await {
                    Ok(val) => Ok(val),
                    Err(err) => {
                        if let Some(rpc_err) = err.downcast_ref::<RemoteRpcError>() {
                            return Err(RpcErrorPayload {
                                code: rpc_err.code,
                                error_key: rpc_err.error_key.clone(),
                                message: rpc_err.message.clone(),
                                hint: rpc_err.hint.clone(),
                            });
                        }
                        // Transport broke; drop cached connection so next call reconnects cleanly.
                        *guard = None;
                        Err(RpcErrorPayload {
                            code: -32011,
                            error_key: "IPC_TRANSPORT_ERROR".to_owned(),
                            message: err.to_string(),
                            hint: Some(
                                "Retry the tool call to reconnect automatically.".to_owned(),
                            ),
                        })
                    }
                }
            }
        }
    }
}

#[derive(Clone)]
enum HubSignal {
    ResourceUpdated(String),
    ResourceListChanged,
}

struct SubscriptionHub {
    /// Legacy (`<= 2025-11-25`) `resources/subscribe` peer map (`URI -> Vec<Peer<RoleServer>>`).
    legacy_subscribers: StdMutex<HashMap<String, Vec<Peer<RoleServer>>>>,
    ///Legacy peers tracking `notifications/resources/list_changed`.
    legacy_peers: StdMutex<Vec<Peer<RoleServer>>>,
    /// Broadcast bus feeding MCP `2026-07-28` `subscriptions/listen` sinks.
    modern_tx: broadcast::Sender<HubSignal>,
    /// Bi-directional cache `app_id -> slug` so resource notifications fire for both `id` and `slug` URIs.
    id_to_slug: StdMutex<HashMap<String, String>>,
}

impl SubscriptionHub {
    fn new() -> Arc<Self> {
        let (modern_tx, _) = broadcast::channel(512);
        Arc::new(Self {
            legacy_subscribers: StdMutex::new(HashMap::new()),
            legacy_peers: StdMutex::new(Vec::new()),
            modern_tx,
            id_to_slug: StdMutex::new(HashMap::new()),
        })
    }

    fn remember_app_slug(&self, app_id: &str, slug: &str) {
        self.id_to_slug
            .lock()
            .expect("slug cache lock")
            .insert(app_id.to_owned(), slug.to_owned());
    }

    fn known_slug(&self, app_id: &str) -> Option<String> {
        self.id_to_slug
            .lock()
            .expect("slug cache lock")
            .get(app_id)
            .cloned()
    }

    fn register_legacy_subscription(&self, uri: String, peer: Peer<RoleServer>) {
        {
            let mut peers = self.legacy_peers.lock().expect("legacy_peers lock");
            peers.retain(|p| !p.is_transport_closed());
            peers.push(peer.clone());
        }
        let mut map = self
            .legacy_subscribers
            .lock()
            .expect("legacy_subscribers lock");
        let list = map.entry(uri).or_default();
        list.retain(|p| !p.is_transport_closed());
        list.push(peer);
    }

    fn remove_legacy_subscription(&self, uri: &str) {
        let mut map = self
            .legacy_subscribers
            .lock()
            .expect("legacy_subscribers lock");
        map.remove(uri);
    }

    async fn emit_resource_updated(&self, uri: String) {
        let _ = self.modern_tx.send(HubSignal::ResourceUpdated(uri.clone()));
        let peers = {
            let mut map = self
                .legacy_subscribers
                .lock()
                .expect("legacy_subscribers lock");
            let Some(list) = map.get_mut(&uri) else {
                return;
            };
            list.retain(|p| !p.is_transport_closed());
            list.clone()
        };
        for peer in peers {
            let _ = peer
                .notify_resource_updated(ResourceUpdatedNotificationParam::new(uri.clone()))
                .await;
        }
    }

    async fn emit_list_changed(&self) {
        let _ = self.modern_tx.send(HubSignal::ResourceListChanged);
        let peers = {
            let mut list = self.legacy_peers.lock().expect("legacy_peers lock");
            list.retain(|p| !p.is_transport_closed());
            list.clone()
        };
        for peer in peers {
            let _ = peer.notify_resource_list_changed().await;
        }
    }
}

async fn refresh_slug_cache(hub: &SubscriptionHub, backend: &McpBackend) {
    if let Ok(val) = backend
        .invoke_rpc("jooy-mcp-watcher", "apps.list", json!({}))
        .await
        && let Ok(parsed) = serde_json::from_value::<AppsListResult>(val)
    {
        for app in parsed.apps {
            hub.remember_app_slug(&app.id, &app.slug);
        }
    }
}

async fn forward_daemon_event_to_hub(
    hub: &SubscriptionHub,
    backend: &McpBackend,
    ev: DaemonEventWire,
) {
    let mut uris = Vec::new();
    let mut list_changed = false;

    match ev.event_type.as_str() {
        "app.created" | "app.imported" | "app.deleted" => {
            refresh_slug_cache(hub, backend).await;
            uris.push("jooy://apps".to_owned());
            list_changed = true;
        }
        "app.started" | "app.stopped" | "version.created" | "version.reverted" => {
            uris.push("jooy://apps".to_owned());
            if let Some(app_id) = ev.app_id.as_deref() {
                if hub.known_slug(app_id).is_none() {
                    refresh_slug_cache(hub, backend).await;
                }
                uris.push(format!("jooy://apps/{app_id}"));
                if let Some(slug) = hub.known_slug(app_id)
                    && slug != app_id
                {
                    uris.push(format!("jooy://apps/{slug}"));
                }
            }
        }
        "log.error" | "log.appended" => {
            if let Some(app_id) = ev.app_id.as_deref() {
                if hub.known_slug(app_id).is_none() {
                    refresh_slug_cache(hub, backend).await;
                }
                uris.push(format!("jooy://apps/{app_id}/logs"));
                if let Some(slug) = hub.known_slug(app_id)
                    && slug != app_id
                {
                    uris.push(format!("jooy://apps/{slug}/logs"));
                }
            }
        }
        "selection.changed" => {
            if let Some(app_id) = ev.app_id.as_deref() {
                if hub.known_slug(app_id).is_none() {
                    refresh_slug_cache(hub, backend).await;
                }
                uris.push(format!("jooy://apps/{app_id}/selection"));
                if let Some(slug) = hub.known_slug(app_id)
                    && slug != app_id
                {
                    uris.push(format!("jooy://apps/{slug}/selection"));
                }
            }
        }
        _ => {}
    }

    if list_changed {
        hub.emit_list_changed().await;
    }
    for uri in uris {
        hub.emit_resource_updated(uri).await;
    }
}

#[derive(Clone)]
pub struct JooyMcpServer {
    backend: Arc<McpBackend>,
    opts: McpServerOptions,
    enabled_entries: Arc<Vec<McpToolManifestEntry>>,
    enabled_by_name: Arc<HashMap<String, McpToolManifestEntry>>,
    all_registry_mcp_tools: Arc<HashMap<String, CommandSpec>>,
    rmcp_tools: Arc<Vec<Tool>>,
    hub: Arc<SubscriptionHub>,
}

impl JooyMcpServer {
    fn build(backend: Arc<McpBackend>, opts: McpServerOptions, hub: Arc<SubscriptionHub>) -> Self {
        let entries = build_mcp_tool_manifest(Some(&opts.enabled_toolsets), opts.read_only);
        let rmcp_tools: Vec<Tool> = entries.iter().map(manifest_entry_to_rmcp_tool).collect();
        let enabled_by_name: HashMap<String, McpToolManifestEntry> = entries
            .iter()
            .map(|e| (e.name.clone(), e.clone()))
            .collect();
        let all_registry_mcp_tools: HashMap<String, CommandSpec> = command_registry()
            .into_iter()
            .filter_map(|spec| {
                let name = spec.mcp_tool.clone()?;
                Some((name, spec))
            })
            .collect();

        Self {
            backend,
            opts,
            enabled_entries: Arc::new(entries),
            enabled_by_name: Arc::new(enabled_by_name),
            all_registry_mcp_tools: Arc::new(all_registry_mcp_tools),
            rmcp_tools: Arc::new(rmcp_tools),
            hub,
        }
    }

    pub fn enabled_manifest(&self) -> &[McpToolManifestEntry] {
        &self.enabled_entries
    }

    fn effective_client_name(&self, context: &RequestContext<RoleServer>) -> String {
        context
            .peer
            .peer_info()
            .map(|info| info.client_info.name.trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.opts.fallback_client_name.clone())
    }

    async fn emit_progress_if_requested(
        context: &RequestContext<RoleServer>,
        progress: f64,
        total: f64,
        message: impl Into<String>,
    ) {
        if let Some(token) = context.meta.get_progress_token() {
            let mut param = ProgressNotificationParam::new(token, progress);
            param.total = Some(total);
            param.message = Some(message.into());
            let _ = context.peer.notify_progress(param).await;
        }
    }

    fn format_rpc_error(err: RpcErrorPayload) -> CallToolResult {
        CallToolResult::structured_error(json!({
            "code": err.error_key,
            "numeric_code": err.code,
            "message": err.message,
            "hint": err.hint,
        }))
    }
}

fn should_stream_tool_progress(tool_name: &str) -> bool {
    matches!(
        tool_name,
        "app_run"
            | "app_restart"
            | "chat_send"
            | "deps_add"
            | "preview_screenshot"
            | "problems_check"
            | "git_sync"
            | "deploy_preview"
            | "deploy_production"
            | "pack_install"
            | "module_add"
            | "webhook_trigger"
            | "preview_act"
    )
}

#[allow(deprecated)]
impl ServerHandler for JooyMcpServer {
    fn get_info(&self) -> InitializeResult {
        let caps = ServerCapabilities::builder()
            .enable_tools()
            .enable_prompts()
            .enable_resources()
            .enable_resources_subscribe()
            .enable_resources_list_changed()
            .build();
        let mut res = InitializeResult::new(caps);
        res.server_info = Implementation::new("jooy", env!("CARGO_PKG_VERSION"));
        res.instructions = Some(
            "Jooy local-first AI App Builder MCP Server. Inspect apps via `apps_list` or `jooy://apps`, \
             start preview servers with `app_run`, inspect UI via `preview_snapshot` / `preview_screenshot`, \
             check diagnostics via `problems_check` / `logs_read`, and checkpoint changes via `version_checkpoint`."
                .to_owned(),
        );
        res
    }

    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = std::result::Result<ListToolsResult, McpError>> + Send + '_
    {
        let items = (*self.rmcp_tools).clone();
        std::future::ready(Ok(ListToolsResult::with_all_items(items)))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.rmcp_tools.iter().find(|t| t.name == name).cloned()
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<CallToolResponse, McpError> {
        let tool_name = request.name.as_ref();

        let Some(entry) = self.enabled_by_name.get(tool_name) else {
            // Distinguish tools blocked by `--read-only` / `--toolsets` from nonexistent tool names (`TS-E2E-03`)!
            if let Some(known_spec) = self.all_registry_mcp_tools.get(tool_name) {
                if self.opts.read_only && known_spec.risk != RiskLevel::Read {
                    return Ok(CallToolResult::structured_error(json!({
                        "code": "READ_ONLY_MODE",
                        "message": format!("Tool '{tool_name}' (risk {:?}) is blocked because `jooy mcp` is running with `--read-only`.", known_spec.risk),
                        "hint": "Restart `jooy mcp` without `--read-only` to permit mutating operations."
                    }))
                    .into());
                }
                return Ok(CallToolResult::structured_error(json!({
                    "code": "TOOLSET_DISABLED",
                    "message": format!("Tool '{tool_name}' belongs to optional toolset '{:?}', which is not enabled.", known_spec.toolset),
                    "hint": "Pass `--toolsets default,files` (or `--toolsets all`) when launching `jooy mcp`."
                }))
                .into());
            }
            return Err(McpError::invalid_params(
                format!("unknown Jooy MCP tool: '{tool_name}'"),
                None,
            ));
        };

        let client_name = self.effective_client_name(&context);
        let args_val = request
            .arguments
            .map(Value::Object)
            .unwrap_or_else(|| json!({}));

        let track_progress = should_stream_tool_progress(tool_name);
        if track_progress {
            Self::emit_progress_if_requested(
                &context,
                0.0,
                100.0,
                format!("Starting {tool_name}..."),
            )
            .await;
            Self::emit_progress_if_requested(
                &context,
                45.0,
                100.0,
                format!("Executing {} in Jooy daemon...", entry.rpc_method),
            )
            .await;
        }

        let rpc_res = self
            .backend
            .invoke_rpc(&client_name, &entry.rpc_method, args_val)
            .await;

        match rpc_res {
            Err(err) => Ok(Self::format_rpc_error(err).into()),
            Ok(val) => {
                if track_progress {
                    Self::emit_progress_if_requested(
                        &context,
                        100.0,
                        100.0,
                        format!("Completed {tool_name}"),
                    )
                    .await;
                }

                // Cache `id -> slug` whenever app summaries/details pass through so resource subscriptions resolve slugs immediately.
                if let Ok(detail) = serde_json::from_value::<AppDetailResult>(val.clone()) {
                    self.hub.remember_app_slug(&detail.id, &detail.slug);
                }

                // Special rich-media response for `preview_screenshot`: embed base64 PNG `ImageContent` (`TS-E2E-02`)!
                if tool_name == "preview_screenshot"
                    && let Ok(shot) = serde_json::from_value::<PreviewScreenshotResult>(val.clone())
                    && let Ok(png_bytes) = tokio::fs::read(&shot.path).await
                {
                    let b64 = BASE64_STANDARD.encode(&png_bytes);
                    let mut result = CallToolResult::success(vec![
                        ContentBlock::Image(ImageContent::new(b64, "image/png")),
                        ContentBlock::text(val.to_string()),
                    ]);
                    result.structured_content = Some(val);
                    return Ok(result.into());
                }

                Ok(CallToolResult::structured(val).into())
            }
        }
    }

    async fn list_resources(
        &self,
        _request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<ListResourcesResult, McpError> {
        let client_name = self.effective_client_name(&context);
        let mut items = vec![
            Resource::new("jooy://apps", "apps")
                .with_title("Managed Jooy Applications")
                .with_description("Live catalog of all applications managed by Jooy")
                .with_mime_type("application/json"),
        ];

        if let Ok(val) = self
            .backend
            .invoke_rpc(&client_name, "apps.list", json!({}))
            .await
            && let Ok(parsed) = serde_json::from_value::<AppsListResult>(val)
        {
            for app in parsed.apps {
                self.hub.remember_app_slug(&app.id, &app.slug);
                let slug = &app.slug;
                items.push(
                    Resource::new(format!("jooy://apps/{slug}"), format!("{slug}:detail"))
                        .with_description(format!(
                            "Application metadata and runtime state for {slug}"
                        ))
                        .with_mime_type("application/json"),
                );
                items.push(
                    Resource::new(format!("jooy://apps/{slug}/rules"), format!("{slug}:rules"))
                        .with_description(format!("Project AGENTS.md instructions for {slug}"))
                        .with_mime_type("text/markdown"),
                );
                items.push(
                    Resource::new(format!("jooy://apps/{slug}/logs"), format!("{slug}:logs"))
                        .with_description(format!(
                            "Recent redacted dev-server & browser console logs for {slug}"
                        ))
                        .with_mime_type("application/json"),
                );
                items.push(
                    Resource::new(
                        format!("jooy://apps/{slug}/selection"),
                        format!("{slug}:selection"),
                    )
                    .with_description(format!(
                        "Active UI component selection (`data-jooy-loc`) for {slug}"
                    ))
                    .with_mime_type("application/json"),
                );
            }
        }

        Ok(ListResourcesResult::with_all_items(items))
    }

    fn list_resource_templates(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<
        Output = std::result::Result<ListResourceTemplatesResult, McpError>,
    > + Send
    + '_ {
        let templates = vec![
            ResourceTemplate::new("jooy://apps/{id}", "app-detail")
                .with_description("Metadata, manifest summary, and preview URLs for an app id or slug")
                .with_mime_type("application/json"),
            ResourceTemplate::new("jooy://apps/{id}/rules", "app-rules")
                .with_description("AGENTS.md engineering & safety rules for an app id or slug")
                .with_mime_type("text/markdown"),
            ResourceTemplate::new("jooy://apps/{id}/logs", "app-logs")
                .with_description("Live subscribable dev-server & browser console logs for an app id or slug")
                .with_mime_type("application/json"),
            ResourceTemplate::new("jooy://apps/{id}/selection", "app-selection")
                .with_description("Live subscribable GUI component selection (`file:line:col`) for an app id or slug")
                .with_mime_type("application/json"),
        ];
        std::future::ready(Ok(ListResourceTemplatesResult::with_all_items(templates)))
    }

    async fn read_resource(
        &self,
        request: ReadResourceRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<ReadResourceResponse, McpError> {
        let uri = request.uri.trim().to_owned();
        let client_name = self.effective_client_name(&context);

        if uri == "jooy://apps" {
            let val = self
                .backend
                .invoke_rpc(
                    &client_name,
                    "apps.list",
                    serde_json::to_value(EmptyParams::default()).unwrap(),
                )
                .await
                .map_err(|e| McpError::internal_error(e.message, None))?;
            let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned());
            return Ok(ReadResourceResult::new(vec![
                ResourceContents::text(text, uri).with_mime_type("application/json"),
            ])
            .into());
        }

        let Some(rest) = uri.strip_prefix("jooy://apps/") else {
            return Err(McpError::resource_not_found(
                format!("unsupported resource URI: {uri}"),
                None,
            ));
        };

        let (app_ref, sub_resource) = match rest.split_once('/') {
            Some((a, sub)) => (a, Some(sub)),
            None => (rest, None),
        };
        if app_ref.is_empty() {
            return Err(McpError::resource_not_found(
                format!("missing app id in URI: {uri}"),
                None,
            ));
        }

        match sub_resource {
            None => {
                let val = self
                    .backend
                    .invoke_rpc(
                        &client_name,
                        "app.get",
                        serde_json::to_value(AppIdParams {
                            app_id: app_ref.to_owned(),
                        })
                        .unwrap(),
                    )
                    .await
                    .map_err(|e| McpError::resource_not_found(e.message, None))?;
                let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned());
                Ok(ReadResourceResult::new(vec![
                    ResourceContents::text(text, uri).with_mime_type("application/json"),
                ])
                .into())
            }
            Some("rules") => {
                let val = self
                    .backend
                    .invoke_rpc(
                        &client_name,
                        "file.read",
                        serde_json::to_value(FileReadParams {
                            app_id: app_ref.to_owned(),
                            path: "AGENTS.md".to_owned(),
                        })
                        .unwrap(),
                    )
                    .await;
                let md = match val {
                    Ok(v) => serde_json::from_value::<FileReadResult>(v)
                        .map(|r| r.content)
                        .unwrap_or_default(),
                    Err(_) => {
                        "# AGENTS.md\nNo custom AGENTS.md found in application root.\n".to_owned()
                    }
                };
                Ok(ReadResourceResult::new(vec![
                    ResourceContents::text(md, uri).with_mime_type("text/markdown"),
                ])
                .into())
            }
            Some("logs") => {
                let val = self
                    .backend
                    .invoke_rpc(
                        &client_name,
                        "logs.read",
                        serde_json::to_value(LogsReadParams {
                            app_id: app_ref.to_owned(),
                            since_cursor: 0.0,
                            limit: Some(100),
                            service: None,
                            source: None,
                            level: None,
                        })
                        .unwrap(),
                    )
                    .await
                    .map_err(|e| McpError::resource_not_found(e.message, None))?;
                let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned());
                Ok(ReadResourceResult::new(vec![
                    ResourceContents::text(text, uri).with_mime_type("application/json"),
                ])
                .into())
            }
            Some("selection") => {
                let val = self
                    .backend
                    .invoke_rpc(
                        &client_name,
                        "preview.selection_get",
                        serde_json::to_value(AppIdParams {
                            app_id: app_ref.to_owned(),
                        })
                        .unwrap(),
                    )
                    .await
                    .map_err(|e| McpError::resource_not_found(e.message, None))?;
                let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| "{}".to_owned());
                Ok(ReadResourceResult::new(vec![
                    ResourceContents::text(text, uri).with_mime_type("application/json"),
                ])
                .into())
            }
            Some(other) => Err(McpError::resource_not_found(
                format!("unknown app sub-resource '{other}' in {uri}"),
                None,
            )),
        }
    }

    async fn subscribe(
        &self,
        request: SubscribeRequestParams,
        context: RequestContext<RoleServer>,
    ) -> std::result::Result<(), McpError> {
        self.hub
            .register_legacy_subscription(request.uri, context.peer);
        Ok(())
    }

    async fn unsubscribe(
        &self,
        request: UnsubscribeRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> std::result::Result<(), McpError> {
        self.hub.remove_legacy_subscription(&request.uri);
        Ok(())
    }

    fn accepted_subscription_filter(
        &self,
        requested: &SubscriptionFilter,
    ) -> Option<SubscriptionFilter> {
        Some(requested.clone())
    }

    async fn listen(&self, context: SubscriptionContext) -> std::result::Result<(), McpError> {
        let mut rx = self.hub.modern_tx.subscribe();
        loop {
            tokio::select! {
                _ = context.cancelled() => {
                    return Ok(());
                }
                sig = rx.recv() => {
                    match sig {
                        Ok(HubSignal::ResourceUpdated(uri)) => {
                            let _ = context.sink().notify_resource_updated(uri).await;
                        }
                        Ok(HubSignal::ResourceListChanged) => {
                            let _ = context.sink().notify_resource_list_changed().await;
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return Ok(()),
                    }
                }
            }
        }
    }

    fn list_prompts(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = std::result::Result<ListPromptsResult, McpError>> + Send + '_
    {
        let prompts = vec![
            Prompt::new(
                "new-app",
                Some("Create, boot, verify, and checkpoint a brand-new Jooy web application."),
                Some(vec![
                    PromptArgument::new("goal")
                        .with_description("What application or storefront to build")
                        .with_required(true),
                    PromptArgument::new("template")
                        .with_description("Template ID (`react-vite`, `nextjs`, or `minimal-node`)")
                        .with_required(false),
                ]),
            ),
            Prompt::new(
                "fix-errors",
                Some(
                    "Diagnose and fix compile, bundle-secret, or browser console errors in a Jooy app.",
                ),
                Some(vec![
                    PromptArgument::new("app_id")
                        .with_description("Application ID or slug")
                        .with_required(true),
                ]),
            ),
            Prompt::new(
                "polish-ui",
                Some(
                    "Inspect the live preview DOM/screenshot and active component selection to refine UI quality.",
                ),
                Some(vec![
                    PromptArgument::new("app_id")
                        .with_description("Application ID or slug")
                        .with_required(true),
                    PromptArgument::new("focus")
                        .with_description("Optional styling or UX focus area")
                        .with_required(false),
                ]),
            ),
        ];
        std::future::ready(Ok(ListPromptsResult::with_all_items(prompts)))
    }

    fn get_prompt(
        &self,
        request: GetPromptRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = std::result::Result<GetPromptResponse, McpError>> + Send + '_
    {
        let args = request.arguments.unwrap_or_default();
        let res = match request.name.as_str() {
            "new-app" => {
                let goal = args
                    .get("goal")
                    .and_then(Value::as_str)
                    .unwrap_or("an interactive web app");
                let template = args
                    .get("template")
                    .and_then(Value::as_str)
                    .unwrap_or("react-vite");
                Ok(GetPromptResult::new(vec![PromptMessage::new_text(
                    Role::User,
                    format!(
                        "Build {goal} in Jooy using template `{template}`.\n\
                         Workflow:\n\
                         1. Call `app_create` with template `{template}`.\n\
                         2. Read `jooy://apps/{{slug}}/rules` (`AGENTS.md`) and edit application files.\n\
                         3. Call `app_run` (`wait_ready: true`), then verify with `problems_check`, `logs_read`, `preview_snapshot`, and `preview_screenshot`.\n\
                         4. Once zero errors remain, commit a restore point via `version_checkpoint`."
                    ),
                )])
                .with_description("End-to-end Jooy new application build workflow")
                .into())
            }
            "fix-errors" => {
                let app_id = args
                    .get("app_id")
                    .and_then(Value::as_str)
                    .unwrap_or("<app_id>");
                Ok(GetPromptResult::new(vec![PromptMessage::new_text(
                    Role::User,
                    format!(
                        "Inspect and fix all errors in Jooy application `{app_id}`.\n\
                         1. Run `problems_check` (`app_id: \"{app_id}\"`) to check static TypeScript/syntax and bundle secret leaks.\n\
                         2. Run `logs_read` (`app_id: \"{app_id}\"`, `level: \"error\"`) to inspect dev-server and browser console errors.\n\
                         3. Apply targeted fixes, re-verify until `error_count == 0`, and call `version_checkpoint`."
                    ),
                )])
                .with_description("Diagnose and resolve static & runtime errors in a Jooy app")
                .into())
            }
            "polish-ui" => {
                let app_id = args
                    .get("app_id")
                    .and_then(Value::as_str)
                    .unwrap_or("<app_id>");
                let focus = args
                    .get("focus")
                    .and_then(Value::as_str)
                    .unwrap_or("layout hierarchy, responsive spacing, and interactive states");
                Ok(GetPromptResult::new(vec![PromptMessage::new_text(
                    Role::User,
                    format!(
                        "Polish the UI of Jooy application `{app_id}` focusing on: {focus}.\n\
                         1. Call `preview_selection_get` (`app_id: \"{app_id}\"`) to check if the user highlighted a specific component (`data-jooy-loc`).\n\
                         2. Capture `preview_snapshot` and `preview_screenshot` (desktop & mobile widths) to audit current visual quality.\n\
                         3. Refine components, verify zero `console.error` via `logs_read`, re-capture `preview_screenshot`, and `version_checkpoint`."
                    ),
                )])
                .with_description("Visual & UX refinement loop powered by Jooy live preview")
                .into())
            }
            other => Err(McpError::invalid_params(
                format!("unknown Jooy prompt: '{other}'"),
                None,
            )),
        };
        std::future::ready(res)
    }
}

/// Runs `jooy mcp` over `stdin` / `stdout`, bridging to the local single-instance Jooy daemon over IPC.
pub async fn run_stdio_mcp_server(
    connect_opts: ClientConnectOptions,
    mcp_opts: McpServerOptions,
) -> Result<()> {
    // Ensure the daemon is up before completing MCP stdio startup so event subscription attaches immediately.
    let mut bootstrap_opts = connect_opts.clone();
    bootstrap_opts.role = ClientRole::Mcp;
    bootstrap_opts.client_name = format!("{}-events", mcp_opts.fallback_client_name);
    let initial_event_client = DaemonClient::connect_or_spawn(&bootstrap_opts)
        .await
        .context("connect or auto-spawn Jooy daemon for `jooy mcp`")?;

    let backend = Arc::new(McpBackend::Ipc(Arc::new(IpcConnectionPool {
        base_opts: connect_opts,
        active: AsyncMutex::new(None),
    })));
    let hub = SubscriptionHub::new();
    refresh_slug_cache(&hub, &backend).await;

    // Background task forwarding live `DaemonEventWire` frames from `events.stream` into MCP resource subscribers!
    let hub_for_events = Arc::clone(&hub);
    let backend_for_events = Arc::clone(&backend);
    let event_watcher = tokio::spawn(async move {
        let mut maybe_client = Some(initial_event_client);
        loop {
            let client = match maybe_client.take() {
                Some(c) => c,
                None => match DaemonClient::connect_or_spawn(&bootstrap_opts).await {
                    Ok(c) => c,
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        continue;
                    }
                },
            };
            let Ok(mut ev_stream) = client.into_event_stream().await else {
                tokio::time::sleep(Duration::from_millis(250)).await;
                continue;
            };
            while let Ok(Some(ev)) = ev_stream.next_event().await {
                forward_daemon_event_to_hub(&hub_for_events, &backend_for_events, ev).await;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });

    let server = JooyMcpServer::build(backend, mcp_opts, hub);
    let running = serve_server(server, rmcp::transport::stdio())
        .await
        .map_err(|err| anyhow::anyhow!("MCP stdio server initialization failed: {err}"))?;
    let _ = running.waiting().await;
    event_watcher.abort();
    Ok(())
}

/// Builds an `axum::Router` mounting Streamable HTTP MCP at `/mcp` backed in-process by `DaemonHandle`.
/// Designed to be merged into `jooy-api`'s protected HTTP router so `/mcp`, `/rpc`, and `/events`
/// share one loopback port, one Bearer token, and one anti-DNS-rebinding `Host`/`Origin` guard (`M2-T02`).
pub fn build_streamable_http_mcp_router(
    handle: DaemonHandle,
    mcp_opts: McpServerOptions,
) -> Router {
    let mut ev_rx = handle.events().subscribe();
    let backend = Arc::new(McpBackend::InProcess {
        handle,
        req_seq: AtomicU64::new(1),
    });
    let hub = SubscriptionHub::new();

    let hub_for_events = Arc::clone(&hub);
    let backend_for_events = Arc::clone(&backend);
    tokio::spawn(async move {
        refresh_slug_cache(&hub_for_events, &backend_for_events).await;
        loop {
            match ev_rx.recv().await {
                Ok(ev) => {
                    forward_daemon_event_to_hub(&hub_for_events, &backend_for_events, ev).await;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let template_server = JooyMcpServer::build(backend, mcp_opts, hub);
    let mcp_service = StreamableHttpService::new(
        move || Ok(template_server.clone()),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default(),
    );

    Router::new().nest_service("/mcp", mcp_service)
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
        assert!(!tools.iter().any(|t| t.name == "app_create"));
    }

    #[test]
    fn default_toolsets_stay_within_token_budget_and_exclude_files_and_danger() {
        let tools = build_mcp_tool_manifest(None, false);
        assert!(
            tools.len() <= 30,
            "default MCP tool count must be <= 30, got {}",
            tools.len()
        );
        assert!(!tools.iter().any(|t| t.name == "file_write"));
        assert!(!tools.iter().any(|t| t.name == "app_delete"));

        let rmcp_tools: Vec<Tool> = tools.iter().map(manifest_entry_to_rmcp_tool).collect();
        let wire_json =
            serde_json::to_string(&ListToolsResult::with_all_items(rmcp_tools)).unwrap();
        assert!(
            wire_json.len() < 16 * 1024,
            "default tools/list JSON payload must stay < 16 KB, got {} bytes",
            wire_json.len()
        );
    }

    #[test]
    fn parse_toolsets_expands_default_and_optional_sets() {
        let with_files = parse_toolsets_arg(Some("default,files,danger")).unwrap();
        assert!(with_files.contains(&Toolset::Apps));
        assert!(with_files.contains(&Toolset::Files));
        assert!(with_files.contains(&Toolset::Danger));
        assert!(parse_toolsets_arg(Some("bogus")).is_err());
    }
}
