//! End-to-end MCP Server (`stdio` + Streamable HTTP `/mcp`), live resource subscriptions,
//! `--read-only` enforcement, and 3-way Human GUI + External MCP Agent + CLI real-time collaboration
//! tests (`TS-E2E-02`, `TS-E2E-03`, `TS-E2E-04`).

use std::future::Future;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jooy_api::{DaemonConfig, start_daemon_with_router_factory};
use jooy_client::{ClientConnectOptions, DaemonClient};
use jooy_mcp::{McpServerOptions, build_streamable_http_mcp_router, parse_toolsets_arg};
use jooy_preview::screenshot::discover_headless_browser;
use jooy_types::{
    AppDeleteResult, AppDetailResult, AppStatusResult, ClientRole, ConsentDecisionScope,
    ConsentListResult, ConsentRespondParams, ConsentRespondResult, EmptyParams,
    PreviewSelectionGetResult, PreviewSelectionSetParams, VersionCheckpointResult,
    VersionRevertResult,
};
use rmcp::ClientHandler;
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, ContentBlock, GetPromptRequestParams,
    Implementation, InitializeRequestParams, NumberOrString, ProgressNotificationParam,
    ProgressToken, ReadResourceRequestParams, RequestMetaObject, ResourceContents,
    ResourceUpdatedNotificationParam, SubscribeRequestParams, object,
};
use rmcp::service::{NotificationContext, RoleClient, serve_client};
use rmcp::transport::TokioChildProcess;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
use serde_json::{Value, json};
use tokio::sync::mpsc;

fn run_on_8mb_stack<F>(name: &str, f: impl FnOnce() -> F + Send + 'static)
where
    F: Future<Output = ()> + Send + 'static,
{
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 * 1024 * 1024)
                .build()
                .expect("build tokio runtime");
            rt.block_on(Box::pin(f()));
        })
        .expect("spawn 8MB test thread")
        .join()
        .expect("join 8MB test thread");
}

fn test_ipc_endpoint(dir: &Path, tag: &str) -> String {
    #[cfg(unix)]
    {
        dir.join(format!("{tag}.sock"))
            .to_string_lossy()
            .into_owned()
    }
    #[cfg(windows)]
    {
        let _ = dir;
        format!(r"\\.\pipe\jooy-m2-{tag}-{}", std::process::id())
    }
}

#[derive(Clone)]
struct RecordingMcpClient {
    client_name: String,
    progress_events: Arc<Mutex<Vec<f64>>>,
    resource_tx: mpsc::UnboundedSender<String>,
}

impl RecordingMcpClient {
    fn new(client_name: &str) -> (Self, mpsc::UnboundedReceiver<String>) {
        let (resource_tx, resource_rx) = mpsc::unbounded_channel();
        (
            Self {
                client_name: client_name.to_owned(),
                progress_events: Arc::new(Mutex::new(Vec::new())),
                resource_tx,
            },
            resource_rx,
        )
    }
}

impl ClientHandler for RecordingMcpClient {
    fn get_info(&self) -> InitializeRequestParams {
        let mut info = InitializeRequestParams::new(
            ClientCapabilities::default(),
            Implementation::new(self.client_name.clone(), "1.0.0"),
        );
        // Negotiate handshake protocol version `2025-11-25` matching Claude Code / Cursor / Codex.
        info.protocol_version = rmcp::model::ProtocolVersion::V_2025_11_25;
        info
    }

    fn on_progress(
        &self,
        params: ProgressNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) -> impl Future<Output = ()> + Send + '_ {
        self.progress_events
            .lock()
            .expect("progress lock")
            .push(params.progress);
        std::future::ready(())
    }

    fn on_resource_updated(
        &self,
        params: ResourceUpdatedNotificationParam,
        _context: NotificationContext<RoleClient>,
    ) -> impl Future<Output = ()> + Send + '_ {
        let _ = self.resource_tx.send(params.uri);
        std::future::ready(())
    }
}

#[test]
fn ts_e2e_02_mcp_full_toolchain_over_stdio_and_streamable_http() {
    run_on_8mb_stack("ts-e2e-02", || async {
        let exe = env!("CARGO_BIN_EXE_jooy");
        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path().join("home");
        let workspace = temp.path().join("workspace");
        let ipc = test_ipc_endpoint(temp.path(), "e2e02");

        // ====================================================================
        // Part A: Real `rmcp` client over `stdio` (`jooy mcp`)
        // ====================================================================
        let mut cmd = tokio::process::Command::new(exe);
        cmd.arg("mcp")
            .env("JOOY_HOME", &home)
            .env("JOOY_WORKSPACE", &workspace)
            .env("JOOY_IPC_ENDPOINT", &ipc);
        let (stdio_transport, _) = TokioChildProcess::builder(cmd)
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn jooy mcp stdio child");

        let (handler, _rx) = RecordingMcpClient::new("claude-code");
        let progress_log = Arc::clone(&handler.progress_events);
        let client = serve_client(handler, stdio_transport)
            .await
            .expect("MCP stdio handshake");

        // 1. `tools/list` default toolset count & payload size budget
        let tools = client.peer().list_all_tools().await.expect("list_tools");
        assert!(
            tools.len() >= 25 && tools.len() <= 30,
            "expected ~27 default MCP tools, got {}",
            tools.len()
        );
        let tools_json = serde_json::to_vec(&tools).unwrap();
        assert!(
            tools_json.len() < 16 * 1024,
            "tools/list exceeded 16 KB budget: {} B",
            tools_json.len()
        );

        // 2. `prompts/list` + `prompts/get`
        let prompts = client
            .peer()
            .list_all_prompts()
            .await
            .expect("list_prompts");
        assert!(prompts.iter().any(|p| p.name == "new-app"));
        assert!(prompts.iter().any(|p| p.name == "fix-errors"));
        assert!(prompts.iter().any(|p| p.name == "polish-ui"));
        let prompt_res = client
            .peer()
            .get_prompt(
                GetPromptRequestParams::new("new-app").with_arguments(object(json!({
                    "goal": "a sneaker shop",
                    "template": "minimal-node"
                }))),
            )
            .await
            .expect("get_prompt");
        assert!(!prompt_res.messages.is_empty());

        // 3. `app_create`
        let create_res = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("app_create").with_arguments(object(json!({
                    "name": "Mcp Shop",
                    "template": "minimal-node"
                }))),
            )
            .await
            .expect("call app_create");
        assert_eq!(create_res.is_error, Some(false));
        let created: AppDetailResult =
            serde_json::from_value(create_res.structured_content.expect("structured")).unwrap();
        assert_eq!(created.slug, "mcp-shop");
        let initial_sha = created.head_commit.expect("initial commit");

        // 4. `app_run` with `_meta.progressToken` -> must stream incrementing `notifications/progress`!
        let mut run_params = CallToolRequestParams::new("app_run").with_arguments(object(json!({
            "app_id": "mcp-shop",
            "wait_ready": true
        })));
        let mut run_meta = RequestMetaObject::new();
        run_meta.set_progress_token(ProgressToken(NumberOrString::String(
            "prog-run-1".to_owned().into(),
        )));
        run_params.meta = Some(run_meta);

        let run_res = client
            .peer()
            .call_tool(run_params)
            .await
            .expect("call app_run");
        assert_eq!(
            run_res.is_error,
            Some(false),
            "app_run returned error: {run_res:?}"
        );
        let run_status: AppStatusResult =
            serde_json::from_value(run_res.structured_content.unwrap()).unwrap();
        assert!(run_status.running);
        assert!(run_status.primary_preview_url.is_some());

        // Allow brief delivery of async progress frames before inspecting
        tokio::time::sleep(Duration::from_millis(50)).await;
        {
            let recorded = progress_log.lock().unwrap().clone();
            assert!(
                recorded.len() >= 2 && recorded.contains(&100.0),
                "expected incrementing progress notifications ending at 100.0, got {recorded:?}"
            );
        }

        // 5. `preview_snapshot` & `preview_screenshot` (base64 PNG `ImageContent`)
        let snap_res = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("preview_snapshot").with_arguments(object(json!({
                    "app_id": "mcp-shop"
                }))),
            )
            .await
            .expect("preview_snapshot");
        assert_eq!(snap_res.is_error, Some(false));

        if discover_headless_browser().is_some() {
            let shot_res = client
                .peer()
                .call_tool(
                    CallToolRequestParams::new("preview_screenshot").with_arguments(object(
                        json!({
                            "app_id": "mcp-shop",
                            "width": 800,
                            "height": 600
                        }),
                    )),
                )
                .await
                .expect("preview_screenshot");
            assert_eq!(shot_res.is_error, Some(false));
            let has_valid_png_image = shot_res.content.iter().any(|block| {
                if let ContentBlock::Image(img) = block {
                    use base64::Engine as _;
                    let raw = base64::engine::general_purpose::STANDARD
                        .decode(&img.data)
                        .unwrap_or_default();
                    img.mime_type == "image/png" && raw.starts_with(b"\x89PNG\r\n\x1a\n")
                } else {
                    false
                }
            });
            assert!(
                has_valid_png_image,
                "preview_screenshot must return base64 PNG ImageContent"
            );
        }

        // 6. Modify disk file -> `version_checkpoint` -> `version_revert`
        let server_mjs = Path::new(&created.path).join("server.mjs");
        let orig_code = std::fs::read_to_string(&server_mjs).unwrap();
        std::fs::write(&server_mjs, format!("{orig_code}\n// mcp edit v2\n")).unwrap();

        let cp_res = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("version_checkpoint").with_arguments(object(json!({
                    "app_id": "mcp-shop",
                    "message": "feat: mcp edit v2"
                }))),
            )
            .await
            .expect("version_checkpoint");
        let cp: VersionCheckpointResult =
            serde_json::from_value(cp_res.structured_content.unwrap()).unwrap();
        assert!(cp.commit_sha.is_some());

        // Grant `claude-code` headless permission for `version.revert` (Destructive defaults to `Ask` for MCP!)
        let grant_out = Command::new(exe)
            .args([
                "--json",
                "policy",
                "set",
                "claude-code",
                "version.revert",
                "allow",
                "--role",
                "mcp",
            ])
            .env("JOOY_HOME", &home)
            .env("JOOY_WORKSPACE", &workspace)
            .env("JOOY_IPC_ENDPOINT", &ipc)
            .output()
            .expect("jooy policy set");
        assert_eq!(grant_out.status.code(), Some(0));

        let rev_res = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("version_revert").with_arguments(object(json!({
                    "app_id": "mcp-shop",
                    "target_rev": initial_sha
                }))),
            )
            .await
            .expect("version_revert");
        assert_eq!(rev_res.is_error, Some(false));
        let rev: VersionRevertResult =
            serde_json::from_value(rev_res.structured_content.unwrap()).unwrap();
        assert_eq!(rev.target_commit, initial_sha);
        assert!(
            !std::fs::read_to_string(&server_mjs)
                .unwrap()
                .contains("mcp edit v2")
        );

        let _ = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("app_stop").with_arguments(object(json!({
                    "app_id": "mcp-shop"
                }))),
            )
            .await;
        let _ = client.cancel().await;

        // Stop auto-spawned background daemon before launching HTTP daemon in Part B
        let _ = Command::new(exe)
            .args(["daemon", "stop"])
            .env("JOOY_HOME", &home)
            .env("JOOY_WORKSPACE", &workspace)
            .env("JOOY_IPC_ENDPOINT", &ipc)
            .output();

        // ====================================================================
        // Part B: Real `rmcp` client over Streamable HTTP (`/mcp`)
        // ====================================================================
        let ipc_http = test_ipc_endpoint(temp.path(), "e2e02h");
        let daemon = start_daemon_with_router_factory(
            DaemonConfig {
                jooy_home: home.clone(),
                ipc_endpoint: ipc_http,
                workspace_root: workspace.clone(),
                idle_timeout: None,
                privileged_gui_token: None,
                http_bind_addr: Some("127.0.0.1:0".parse().unwrap()),
                extra_http_router: None,
            },
            |handle| {
                Some(build_streamable_http_mcp_router(
                    handle,
                    McpServerOptions::default(),
                ))
            },
        )
        .await
        .expect("start HTTP daemon with /mcp");

        let http_addr = daemon.discovery.http_addr.clone().unwrap();
        let mcp_url = format!("http://{http_addr}/mcp");
        let token = daemon.discovery.client_token.clone();

        // Verify `/mcp` inherits anti-rebinding & Bearer-token guard!
        let raw_http = reqwest::Client::new();
        let unauth = raw_http.post(&mcp_url).body("{}").send().await.unwrap();
        assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);
        let rebind = raw_http
            .post(&mcp_url)
            .header("Host", "evil.com")
            .bearer_auth(&token)
            .body("{}")
            .send()
            .await
            .unwrap();
        assert_eq!(rebind.status(), reqwest::StatusCode::FORBIDDEN);

        let http_transport = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(mcp_url).auth_header(token),
        );
        let (http_handler, _) = RecordingMcpClient::new("cursor-http");
        let http_client = serve_client(http_handler, http_transport)
            .await
            .expect("MCP Streamable HTTP handshake");

        let http_tools = http_client
            .peer()
            .list_all_tools()
            .await
            .expect("HTTP list_tools");
        assert_eq!(http_tools.len(), tools.len());

        let apps_res = http_client
            .peer()
            .read_resource(ReadResourceRequestParams::new("jooy://apps"))
            .await
            .expect("read jooy://apps");
        let ResourceContents::TextResourceContents { text, .. } = &apps_res.contents[0] else {
            panic!("expected text resource");
        };
        assert!(text.contains("mcp-shop"));

        let rules_res = http_client
            .peer()
            .read_resource(ReadResourceRequestParams::new("jooy://apps/mcp-shop/rules"))
            .await
            .expect("read AGENTS.md rules");
        let ResourceContents::TextResourceContents { text: rules_md, .. } = &rules_res.contents[0]
        else {
            panic!("expected markdown text");
        };
        assert!(rules_md.contains("AGENTS.md") || rules_md.contains("Jooy"));

        let _ = http_client.cancel().await;
        daemon.request_shutdown();
        daemon.wait().await.unwrap();
    });
}

#[test]
fn ts_e2e_03_mcp_live_resource_subscriptions_and_read_only_gate() {
    run_on_8mb_stack("ts-e2e-03", || async {
        let exe = env!("CARGO_BIN_EXE_jooy");
        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path().join("home");
        let workspace = temp.path().join("workspace");
        let ipc = test_ipc_endpoint(temp.path(), "e2e03");

        let daemon = start_daemon_with_router_factory(
            DaemonConfig {
                jooy_home: home.clone(),
                ipc_endpoint: ipc.clone(),
                workspace_root: workspace.clone(),
                idle_timeout: None,
                privileged_gui_token: None,
                http_bind_addr: Some("127.0.0.1:0".parse().unwrap()),
                extra_http_router: None,
            },
            |handle| {
                Some(build_streamable_http_mcp_router(
                    handle,
                    McpServerOptions::default(),
                ))
            },
        )
        .await
        .expect("start daemon");

        let http_addr = daemon.discovery.http_addr.clone().unwrap();
        let token = daemon.discovery.client_token.clone();

        let http_transport = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(format!("http://{http_addr}/mcp"))
                .auth_header(token),
        );
        let (handler, mut resource_rx) = RecordingMcpClient::new("sub-watcher");
        let client = serve_client(handler, http_transport)
            .await
            .expect("connect MCP");

        // Create and start `sub-app`
        let _ = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("app_create").with_arguments(object(json!({
                    "name": "Sub App",
                    "template": "minimal-node"
                }))),
            )
            .await
            .unwrap();
        let run_res = client
            .peer()
            .call_tool(
                CallToolRequestParams::new("app_run").with_arguments(object(json!({
                    "app_id": "sub-app",
                    "wait_ready": true
                }))),
            )
            .await
            .unwrap();
        let status: AppStatusResult =
            serde_json::from_value(run_res.structured_content.unwrap()).unwrap();
        let preview_url = status.primary_preview_url.expect("preview url");

        // Subscribe to both `logs` and `selection` by slug!
        #[allow(deprecated)]
        {
            client
                .peer()
                .subscribe(SubscribeRequestParams::new("jooy://apps/sub-app/logs"))
                .await
                .expect("subscribe logs");
            client
                .peer()
                .subscribe(SubscribeRequestParams::new("jooy://apps/sub-app/selection"))
                .await
                .expect("subscribe selection");
        }

        // Drain any startup log events before timing the live browser error notification
        while resource_rx.try_recv().is_ok() {}

        // 1. Simulate frontend error via `/__jooy/log` -> must notify `jooy://apps/sub-app/logs` in < 500ms!
        let t0 = Instant::now();
        let log_post = reqwest::Client::new()
            .post(format!("{preview_url}/__jooy/log"))
            .json(&json!({
                "level": "error",
                "message": "TypeError: Cannot read properties of undefined (reading 'price')"
            }))
            .send()
            .await
            .expect("post /__jooy/log");
        assert!(log_post.status().is_success());

        let mut got_logs_update = false;
        while t0.elapsed() < Duration::from_millis(500) {
            if let Ok(Some(uri)) =
                tokio::time::timeout(Duration::from_millis(250), resource_rx.recv()).await
                && uri == "jooy://apps/sub-app/logs"
            {
                got_logs_update = true;
                break;
            }
        }
        assert!(
            got_logs_update,
            "expected `notifications/resources/updated` for `jooy://apps/sub-app/logs` within 500ms"
        );

        // 2. Simulate GUI component click -> must notify `jooy://apps/sub-app/selection` in < 500ms!
        let mut ipc_cli = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Cli,
            client_name: "inspector-sim".to_owned(),
            explicit_token: None,
            daemon_executable: None,
        })
        .await
        .unwrap();

        let t1 = Instant::now();
        let _: PreviewSelectionGetResult = ipc_cli
            .call(
                "preview.selection_set",
                &PreviewSelectionSetParams {
                    app_id: "sub-app".to_owned(),
                    file: "src/CartDrawer.tsx".to_owned(),
                    line: 42,
                    column: 9,
                    tag: Some("button".to_owned()),
                    snippet: Some("<button>Checkout</button>".to_owned()),
                },
            )
            .await
            .unwrap();

        let mut got_sel_update = false;
        while t1.elapsed() < Duration::from_millis(500) {
            if let Ok(Some(uri)) =
                tokio::time::timeout(Duration::from_millis(250), resource_rx.recv()).await
                && uri == "jooy://apps/sub-app/selection"
            {
                got_sel_update = true;
                break;
            }
        }
        assert!(
            got_sel_update,
            "expected `notifications/resources/updated` for `jooy://apps/sub-app/selection` within 500ms"
        );

        // 3. `--read-only` gate verification over `jooy mcp --read-only`!
        let mut ro_cmd = tokio::process::Command::new(exe);
        ro_cmd
            .args(["mcp", "--read-only"])
            .env("JOOY_HOME", &home)
            .env("JOOY_WORKSPACE", &workspace)
            .env("JOOY_IPC_ENDPOINT", &ipc);
        let (ro_transport, _) = TokioChildProcess::builder(ro_cmd)
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn read-only mcp");
        let (ro_handler, _) = RecordingMcpClient::new("ro-auditor");
        let ro_client = serve_client(ro_handler, ro_transport).await.unwrap();

        let ro_tools = ro_client.peer().list_all_tools().await.unwrap();
        assert!(!ro_tools.is_empty());
        for tool in &ro_tools {
            assert_eq!(
                tool.annotations.as_ref().and_then(|a| a.read_only_hint),
                Some(true),
                "non-read-only tool {} leaked in --read-only mode!",
                tool.name
            );
        }
        assert!(!ro_tools.iter().any(|t| t.name == "app_create"));
        assert!(!ro_tools.iter().any(|t| t.name == "version_revert"));

        // Direct invocation of unlisted `app_create` MUST be rejected with `is_error == Some(true)`!
        let forced = ro_client
            .peer()
            .call_tool(
                CallToolRequestParams::new("app_create").with_arguments(object(json!({
                    "name": "Forbidden Write"
                }))),
            )
            .await
            .expect("forced call_tool returns tool error");
        assert_eq!(forced.is_error, Some(true));
        let err_obj: Value = forced.structured_content.expect("structured error");
        assert_eq!(err_obj["code"], "READ_ONLY_MODE");

        let _ = ro_client.cancel().await;
        let _ = client.cancel().await;
        daemon.request_shutdown();
        daemon.wait().await.unwrap();
    });
}

#[test]
fn ts_e2e_04_three_way_gui_mcp_and_cli_realtime_collaboration_and_consent() {
    run_on_8mb_stack("ts-e2e-04", || async {
        let exe = env!("CARGO_BIN_EXE_jooy");
        let temp = tempfile::tempdir().expect("tempdir");
        let home = temp.path().join("home");
        let workspace = temp.path().join("workspace");
        let ipc = test_ipc_endpoint(temp.path(), "e2e04");
        let gui_secret = "privileged-gui-secret-token-44".to_owned();

        let all_sets = parse_toolsets_arg(Some("default,files,danger")).unwrap();
        let daemon = start_daemon_with_router_factory(
            DaemonConfig {
                jooy_home: home.clone(),
                ipc_endpoint: ipc.clone(),
                workspace_root: workspace.clone(),
                idle_timeout: None,
                privileged_gui_token: Some(gui_secret.clone()),
                http_bind_addr: Some("127.0.0.1:0".parse().unwrap()),
                extra_http_router: None,
            },
            move |handle| {
                Some(build_streamable_http_mcp_router(
                    handle,
                    McpServerOptions {
                        fallback_client_name: "mcp-http".to_owned(),
                        enabled_toolsets: all_sets,
                        read_only: false,
                    },
                ))
            },
        )
        .await
        .expect("start daemon");

        // 1. Connect Privileged GUI (`ClientRole::Gui`) control channel + live NDJSON event stream!
        let gui_opts = ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Gui,
            client_name: "jooy-desktop".to_owned(),
            explicit_token: Some(gui_secret.clone()),
            daemon_executable: None,
        };
        let mut gui_rpc = DaemonClient::connect_existing(&gui_opts)
            .await
            .expect("GUI control connect");
        let mut gui_events = DaemonClient::connect_existing(&gui_opts)
            .await
            .expect("GUI stream connect")
            .into_event_stream()
            .await
            .expect("upgrade GUI events.stream");

        // 2. Connect External MCP Agent (`claude-code`)
        let http_addr = daemon.discovery.http_addr.clone().unwrap();
        let token = daemon.discovery.client_token.clone();
        let mcp_transport = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(format!("http://{http_addr}/mcp"))
                .auth_header(token),
        );
        let (mcp_handler, _) = RecordingMcpClient::new("claude-code");
        let mcp_client = serve_client(mcp_handler, mcp_transport)
            .await
            .expect("connect claude-code MCP");

        // 3. CLI creates `"Collab Store"`
        let cli_create = Command::new(exe)
            .args([
                "--json",
                "app",
                "create",
                "Collab Store",
                "--template",
                "minimal-node",
            ])
            .env("JOOY_HOME", &home)
            .env("JOOY_WORKSPACE", &workspace)
            .env("JOOY_IPC_ENDPOINT", &ipc)
            .output()
            .expect("CLI app create");
        assert_eq!(cli_create.status.code(), Some(0));

        // 4. External MCP Agent (`claude-code`) edits `server.mjs` via sandboxed `file_edit` and checkpoints!
        let edit_res = mcp_client
            .peer()
            .call_tool(
                CallToolRequestParams::new("file_edit").with_arguments(object(json!({
                    "app_id": "collab-store",
                    "path": "server.mjs",
                    "target": "Collab Store",
                    "replacement": "Collab Store Updated by Claude Code"
                }))),
            )
            .await
            .expect("MCP file_edit");
        assert_eq!(edit_res.is_error, Some(false));

        let t_cp = Instant::now();
        let cp_res = mcp_client
            .peer()
            .call_tool(
                CallToolRequestParams::new("version_checkpoint").with_arguments(object(json!({
                    "app_id": "collab-store",
                    "message": "feat: update title from claude-code"
                }))),
            )
            .await
            .expect("MCP version_checkpoint");
        assert_eq!(cp_res.is_error, Some(false));

        // Assert GUI event channel receives BOTH `activity.tool_called` (actor="claude-code") AND `version.created` in < 300ms!
        let mut saw_claude_activity = false;
        let mut saw_version_created = false;
        while t_cp.elapsed() < Duration::from_millis(300)
            && (!saw_claude_activity || !saw_version_created)
        {
            if let Ok(Ok(Some(ev))) =
                tokio::time::timeout(Duration::from_millis(150), gui_events.next_event()).await
            {
                if ev.event_type == "activity.tool_called"
                    && ev.client_name.as_deref() == Some("claude-code")
                {
                    saw_claude_activity = true;
                }
                if ev.event_type == "version.created" {
                    saw_version_created = true;
                }
            }
        }
        assert!(
            saw_claude_activity && saw_version_created,
            "GUI must receive real-time activity + version.created within 300ms (activity={saw_claude_activity}, version={saw_version_created})"
        );

        // 5. Privileged GUI reports component selection `Button.tsx:18` -> MCP `preview_selection_get` & CLI read it immediately!
        let _: PreviewSelectionGetResult = gui_rpc
            .call(
                "preview.selection_set",
                &PreviewSelectionSetParams {
                    app_id: "collab-store".to_owned(),
                    file: "Button.tsx".to_owned(),
                    line: 18,
                    column: 4,
                    tag: Some("button".to_owned()),
                    snippet: Some("<Button variant='primary'>Buy Now</Button>".to_owned()),
                },
            )
            .await
            .expect("GUI selection_set");

        let mcp_sel = mcp_client
            .peer()
            .call_tool(
                CallToolRequestParams::new("preview_selection_get").with_arguments(object(json!({
                    "app_id": "collab-store"
                }))),
            )
            .await
            .expect("MCP preview_selection_get");
        let sel_parsed: PreviewSelectionGetResult =
            serde_json::from_value(mcp_sel.structured_content.unwrap()).unwrap();
        let active_sel = sel_parsed.selection.expect("active selection");
        assert_eq!(active_sel.file, "Button.tsx");
        assert_eq!(active_sel.line, 18);

        // 6. External MCP Agent calls `Ask`-level destructive `app_delete` -> GUI approves via `ConsentBroker`!
        let mcp_peer = mcp_client.peer().clone();
        let delete_task = tokio::spawn(async move {
            mcp_peer
                .call_tool(
                    CallToolRequestParams::new("app_delete").with_arguments(object(json!({
                        "app_id": "collab-store",
                        "purge": true
                    }))),
                )
                .await
        });

        // Wait for `consent.requested` on GUI event stream and approve `AllowOnce`!
        let mut req_id = None;
        let wait_start = Instant::now();
        while wait_start.elapsed() < Duration::from_secs(2) {
            if let Ok(Ok(Some(ev))) =
                tokio::time::timeout(Duration::from_millis(250), gui_events.next_event()).await
                && ev.event_type == "consent.requested"
            {
                let pending: ConsentListResult = gui_rpc
                    .call("consent.list", &EmptyParams::default())
                    .await
                    .unwrap();
                if let Some(first) = pending.pending.first() {
                    req_id = Some(first.request_id.clone());
                    break;
                }
            }
        }
        let consent_id =
            req_id.expect("GUI must receive pending consent request for MCP app_delete");
        let resolved: ConsentRespondResult = gui_rpc
            .call(
                "consent.respond",
                &ConsentRespondParams {
                    request_id: consent_id,
                    scope: ConsentDecisionScope::AllowOnce,
                },
            )
            .await
            .unwrap();
        assert!(resolved.resolved);

        let delete_res = delete_task
            .await
            .unwrap()
            .expect("MCP app_delete completed");
        assert_eq!(delete_res.is_error, Some(false));
        let deleted: AppDeleteResult =
            serde_json::from_value(delete_res.structured_content.unwrap()).unwrap();
        assert!(deleted.purged);

        let _ = mcp_client.cancel().await;
        drop(gui_events);
        daemon.request_shutdown();
        daemon.wait().await.unwrap();
    });
}
