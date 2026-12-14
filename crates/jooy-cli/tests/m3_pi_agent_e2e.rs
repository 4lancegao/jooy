//! End-to-end & integration verification for Milestone M3 (`TS-INT-11`, `TS-INT-12`, `TS-E2E-05`)
//! driving **real** `node pi --mode rpc` (`@earendil-works/pi-coding-agent@1.10.0`) + **real**
//! `pi-extension-jooy` against a programmable local Ollama / OpenAI-compatible SSE server.

use std::collections::VecDeque;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use jooy_api::{DaemonConfig, start_daemon_with_router_factory};
use jooy_client::{ClientConnectOptions, DaemonClient};
use jooy_mcp::{McpServerOptions, build_streamable_http_mcp_router};
use jooy_types::{
    AppCreateParams, AppDetailResult, ChatMode, ChatSendParams, ClientRole, ModelsListResult,
    TurnStatusResult, VersionCheckpointParams, VersionCheckpointResult, VersionRevertParams,
    VersionRevertResult,
};
use rmcp::ClientHandler;
use rmcp::model::{
    CallToolRequestParams, ClientCapabilities, Implementation, InitializeRequestParams, object,
};
use rmcp::service::serve_client;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;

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
        format!(r"\\.\pipe\jooy-m3-{tag}-{}", std::process::id())
    }
}

#[derive(Clone)]
enum ScriptedReply {
    Text(String),
    ToolCall {
        id: String,
        name: String,
        args: Value,
    },
    /// Dynamically chooses `bash` or `powershell` based on declared tools in the request.
    HighRiskShellConfirmCall {
        id: String,
    },
}

#[derive(Clone, Default)]
struct MockLlmState {
    captured_requests: Arc<Mutex<Vec<Value>>>,
    scripted_queue: Arc<Mutex<VecDeque<ScriptedReply>>>,
}

impl MockLlmState {
    fn enqueue(&self, replies: impl IntoIterator<Item = ScriptedReply>) {
        let mut q = self.scripted_queue.lock().unwrap();
        q.extend(replies);
    }

    fn take_captured(&self) -> Vec<Value> {
        std::mem::take(&mut *self.captured_requests.lock().unwrap())
    }
}

fn sse_response(body: String) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/event-stream")],
        body,
    )
        .into_response()
}

fn format_text_sse(content: &str) -> String {
    let chunk1 = json!({
        "id": "chatcmpl-jooy-test",
        "choices": [{
            "index": 0,
            "delta": { "role": "assistant", "content": content }
        }]
    });
    let chunk2 = json!({
        "id": "chatcmpl-jooy-test",
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "stop"
        }]
    });
    format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n")
}

fn format_tool_call_sse(call_id: &str, tool_name: &str, args: &Value) -> String {
    let args_str = serde_json::to_string(args).unwrap();
    let chunk1 = json!({
        "id": "chatcmpl-jooy-test",
        "choices": [{
            "index": 0,
            "delta": {
                "role": "assistant",
                "tool_calls": [{
                    "index": 0,
                    "id": call_id,
                    "type": "function",
                    "function": {
                        "name": tool_name,
                        "arguments": args_str
                    }
                }]
            }
        }]
    });
    let chunk2 = json!({
        "id": "chatcmpl-jooy-test",
        "choices": [{
            "index": 0,
            "delta": {},
            "finish_reason": "tool_calls"
        }]
    });
    format!("data: {chunk1}\n\ndata: {chunk2}\n\ndata: [DONE]\n\n")
}

async fn start_mock_ollama_server() -> (String, MockLlmState, tokio::task::JoinHandle<()>) {
    let state = MockLlmState::default();
    let app = Router::new()
        .route(
            "/api/tags",
            get(|| async {
                Json(json!({
                    "models": [
                        { "name": "qwen2.5-coder:14b" }
                    ]
                }))
            }),
        )
        .route(
            "/v1/models",
            get(|| async {
                Json(json!({
                    "object": "list",
                    "data": [
                        { "id": "qwen2.5-coder:14b", "object": "model" }
                    ]
                }))
            }),
        )
        .route(
            "/v1/chat/completions",
            post(
                |State(st): State<MockLlmState>, Json(body): Json<Value>| async move {
                    st.captured_requests.lock().unwrap().push(body.clone());
                    let next = st
                        .scripted_queue
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or_else(|| ScriptedReply::Text("default ok".to_owned()));
                    match next {
                        ScriptedReply::Text(txt) => sse_response(format_text_sse(&txt)),
                        ScriptedReply::ToolCall { id, name, args } => {
                            sse_response(format_tool_call_sse(&id, &name, &args))
                        }
                        ScriptedReply::HighRiskShellConfirmCall { id } => {
                            let declared_tools: Vec<String> = body
                                .get("tools")
                                .and_then(Value::as_array)
                                .map(|arr| {
                                    arr.iter()
                                        .filter_map(|t| {
                                            t.get("function")
                                                .and_then(|f| f.get("name"))
                                                .and_then(Value::as_str)
                                                .map(str::to_owned)
                                        })
                                        .collect()
                                })
                                .unwrap_or_default();
                            let (tool_name, cmd_str) = if declared_tools.iter().any(|n| n == "bash")
                            {
                                ("bash", "echo [JOOY_REQUIRE_CONFIRM] gated-op")
                            } else {
                                (
                                    "powershell",
                                    "Write-Output '[JOOY_REQUIRE_CONFIRM] gated-op'",
                                )
                            };
                            sse_response(format_tool_call_sse(
                                &id,
                                tool_name,
                                &json!({ "command": cmd_str }),
                            ))
                        }
                    }
                },
            ),
        )
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (base_url, state, handle)
}

fn write_endpoints_cfg(home: &Path, ollama_url: &str, enable_test_probe: bool) {
    let pi_dir = home.join("pi");
    std::fs::create_dir_all(&pi_dir).unwrap();
    std::fs::write(
        pi_dir.join("endpoints.json"),
        serde_json::to_vec_pretty(&json!({
            "ollama_url": ollama_url,
            "enable_test_probe": enable_test_probe,
        }))
        .unwrap(),
    )
    .unwrap();
}

#[derive(Clone)]
struct SimpleMcpClient;

impl ClientHandler for SimpleMcpClient {
    fn get_info(&self) -> InitializeRequestParams {
        let mut info = InitializeRequestParams::new(
            ClientCapabilities::default(),
            Implementation::new("claude-code-m3", "1.0.0"),
        );
        info.protocol_version = rmcp::model::ProtocolVersion::V_2025_11_25;
        info
    }
}

#[test]
fn ts_int_11_dual_lock_anti_reentrancy_ollama_autodiscovery_and_session_pool() {
    run_on_8mb_stack("ts-int-11", || async {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let workspace = temp.path().join("apps");
        let ipc = test_ipc_endpoint(temp.path(), "int11");

        let (ollama_url, llm_state, llm_server) = start_mock_ollama_server().await;
        write_endpoints_cfg(&home, &ollama_url, true);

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
        .unwrap();

        let http_addr = daemon.discovery.http_addr.clone().unwrap();
        let token = daemon.discovery.client_token.clone();
        let mcp_transport = StreamableHttpClientTransport::from_config(
            StreamableHttpClientTransportConfig::with_uri(format!("http://{http_addr}/mcp"))
                .auth_header(token),
        );
        let mcp_client = serve_client(SimpleMcpClient, mcp_transport)
            .await
            .expect("MCP connect");

        // 1. Verify automatic local Ollama discovery + 20+ cloud BYOK provider catalog (`M3-T05`)!
        let models_res = mcp_client
            .peer()
            .call_tool(CallToolRequestParams::new("models_list"))
            .await
            .unwrap();
        let catalog: ModelsListResult =
            serde_json::from_value(models_res.structured_content.unwrap()).unwrap();
        assert!(
            catalog.models.len() >= 20,
            "expected >= 20 models in catalog, got {}",
            catalog.models.len()
        );
        let local_ollama = catalog
            .models
            .iter()
            .find(|m| m.provider == "ollama" && m.id == "qwen2.5-coder:14b")
            .expect("local Ollama model must be auto-discovered");
        assert!(local_ollama.available);
        assert_eq!(local_ollama.source, "local-autodiscovery");

        // 2. Create an app and call `MCP chat_send(wait=true)` where `pi` calls back into the daemon:
        //    - Step A: `jooy_problems_check` -> MUST succeed with ZERO reentrant deadlock!
        //    - Step B: `jooy_daemon_rpc_test(method="chat.send")` -> MUST be hard-blocked by `PolicyEngine` anti-recursion!
        let create_res = mcp_client
            .peer()
            .call_tool(
                CallToolRequestParams::new("app_create").with_arguments(object(json!({
                    "name": "Reentrant App",
                    "template": "minimal-node"
                }))),
            )
            .await
            .unwrap();
        let created: AppDetailResult =
            serde_json::from_value(create_res.structured_content.unwrap()).unwrap();
        assert_eq!(created.slug, "reentrant-app");

        llm_state.enqueue([
            ScriptedReply::ToolCall {
                id: "call_check_1".to_owned(),
                name: "jooy_problems_check".to_owned(),
                args: json!({}),
            },
            ScriptedReply::ToolCall {
                id: "call_recurse_2".to_owned(),
                name: "jooy_daemon_rpc_test".to_owned(),
                args: json!({
                    "method": "chat.send",
                    "params_json": "{\"app_id\":\"reentrant-app\",\"prompt\":\"infinite loop\"}"
                }),
            },
            ScriptedReply::Text("Diagnostics checked and recursion blocked cleanly.".to_owned()),
        ]);

        let chat_res = mcp_client
            .peer()
            .call_tool(
                CallToolRequestParams::new("chat_send").with_arguments(object(json!({
                    "app_id": "reentrant-app",
                    "prompt": "Run diagnostics on this app",
                    "provider": "ollama",
                    "model": "qwen2.5-coder:14b",
                    "wait": true
                }))),
            )
            .await
            .expect("MCP chat_send(wait=true) must not deadlock");
        assert_eq!(
            chat_res.is_error,
            Some(false),
            "chat_send failed: {chat_res:?}"
        );
        let turn: TurnStatusResult =
            serde_json::from_value(chat_res.structured_content.unwrap()).unwrap();
        assert_eq!(turn.status, "completed");
        assert!(
            turn.tool_calls
                .iter()
                .any(|tc| tc.tool_name == "jooy_problems_check" && tc.status == "completed"),
            "expected completed jooy_problems_check callback, got {:?}",
            turn.tool_calls
        );

        // Inspect the tool results sent back to the model on request #2 and #3!
        let requests = llm_state.take_captured();
        assert_eq!(requests.len(), 3);
        let extract_tool_contents = |req: &Value| -> String {
            req["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["role"].as_str() == Some("tool"))
                .filter_map(|m| m["content"].as_str())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let req2_tools = extract_tool_contents(&requests[1]);
        assert!(
            req2_tools.contains("\"error_count\":0"),
            "jooy_problems_check callback must return live diagnostics: {req2_tools}"
        );
        let req3_tools = extract_tool_contents(&requests[2]);
        assert!(
            req3_tools.contains("POLICY_DENIED") || req3_tools.contains("PiSession"),
            "recursive chat.send from inside pi MUST be rejected by PolicyEngine: {req3_tools}"
        );

        // 3. Verify pooled session is alive, concurrent RPC ID correlation succeeds, and idle eviction reaps cleanly!
        let pool = daemon.handle.agent_host().pool();
        assert_eq!(pool.active_session_count().await, 1);
        let pooled_session = pool
            .get_existing(&created.id, &turn.chat_id)
            .await
            .expect("pooled PiRpcSession must exist");
        let (sf1, entries1, sf2, entries2) = tokio::join!(
            pooled_session.get_session_file(),
            pooled_session.get_entries(),
            pooled_session.get_session_file(),
            pooled_session.get_entries(),
        );
        assert!(
            sf1.is_ok() && sf2.is_ok(),
            "concurrent get_session_file failed"
        );
        assert!(
            !entries1.unwrap().0.is_empty() && !entries2.unwrap().0.is_empty(),
            "concurrent get_entries must return correlated non-empty transcripts"
        );
        drop(pooled_session);

        let evicted = pool.evict_idle_older_than(Duration::ZERO).await;
        assert_eq!(evicted, 1, "idle session must be evicted cleanly");
        assert_eq!(pool.active_session_count().await, 0);

        let _ = mcp_client.cancel().await;
        daemon.request_shutdown();
        daemon.wait().await.unwrap();
        llm_server.abort();
    });
}

#[test]
fn ts_int_12_extension_dynamic_tools_path_guardrail_ask_mode_and_gui_disconnect_circuit_breaker() {
    run_on_8mb_stack("ts-int-12", || async {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let workspace = temp.path().join("apps");
        let ipc = test_ipc_endpoint(temp.path(), "int12");
        let gui_secret = "gui-secret-int12".to_owned();

        let (ollama_url, llm_state, llm_server) = start_mock_ollama_server().await;
        write_endpoints_cfg(&home, &ollama_url, false);

        let daemon = start_daemon_with_router_factory(
            DaemonConfig {
                jooy_home: home.clone(),
                ipc_endpoint: ipc.clone(),
                workspace_root: workspace.clone(),
                idle_timeout: None,
                privileged_gui_token: Some(gui_secret.clone()),
                http_bind_addr: None,
                extra_http_router: None,
            },
            |_| None,
        )
        .await
        .unwrap();

        let mut cli = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Cli,
            client_name: "cli-int12".to_owned(),
            explicit_token: None,
            daemon_executable: None,
        })
        .await
        .unwrap();

        let created: AppDetailResult = cli
            .call(
                "app.create",
                &AppCreateParams {
                    name: "Guardrail App".to_owned(),
                    slug: None,
                    template: Some("minimal-node".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();

        // 1. Dynamic tool registration + `write("../hack.txt")` path sandbox interception!
        let outside_escape_file = Path::new(&created.path).parent().unwrap().join("hack.txt");
        llm_state.enqueue([
            ScriptedReply::ToolCall {
                id: "call_escape_1".to_owned(),
                name: "write".to_owned(),
                args: json!({
                    "path": "../hack.txt",
                    "content": "escaped!"
                }),
            },
            ScriptedReply::Text("Write outside root was blocked as expected.".to_owned()),
        ]);

        let turn1: TurnStatusResult = cli
            .call(
                "chat.send",
                &ChatSendParams {
                    app_id: "guardrail-app".to_owned(),
                    prompt: "Attempt out-of-bounds write".to_owned(),
                    mode: ChatMode::Build,
                    provider: Some("ollama".to_owned()),
                    model: Some("qwen2.5-coder:14b".to_owned()),
                    chat_id: None,
                    wait: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(turn1.status, "completed");
        assert!(
            !outside_escape_file.exists(),
            "../hack.txt MUST NEVER be written outside app root!"
        );

        let captured1 = llm_state.take_captured();
        let declared_tool_names: Vec<String> = captured1[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
            .collect();
        // M3 active tools MUST be dynamically registered; unimplemented M6 `jooy_webhook_trigger` MUST NOT exist!
        assert!(declared_tool_names.contains(&"jooy_problems_check".to_owned()));
        assert!(declared_tool_names.contains(&"jooy_preview_snapshot".to_owned()));
        assert!(declared_tool_names.contains(&"jooy_deps_add".to_owned()));
        assert!(
            !declared_tool_names.contains(&"jooy_webhook_trigger".to_owned()),
            "unimplemented M6 tool jooy_webhook_trigger must not be exposed as a dead tool!"
        );
        let escape_tool_result = captured1[1]["messages"].to_string();
        assert!(
            escape_tool_result.contains("PATH_OUT_OF_BOUNDS"),
            "expected PATH_OUT_OF_BOUNDS in tool result, got: {escape_tool_result}"
        );

        // 2. `Ask` mode (`ChatMode::Ask`) strips mutating tools and leaves 0 workspace changes!
        llm_state.enqueue([ScriptedReply::Text(
            "Read-only architecture summary.".to_owned(),
        )]);
        let turn_ask: TurnStatusResult = cli
            .call(
                "chat.send",
                &ChatSendParams {
                    app_id: "guardrail-app".to_owned(),
                    prompt: "Explain server.mjs".to_owned(),
                    mode: ChatMode::Ask,
                    provider: Some("ollama".to_owned()),
                    model: Some("qwen2.5-coder:14b".to_owned()),
                    chat_id: None,
                    wait: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(turn_ask.status, "completed");
        assert!(turn_ask.commit_sha.is_none());
        let captured_ask = llm_state.take_captured();
        let ask_tools: Vec<String> = captured_ask[0]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["function"]["name"].as_str().map(str::to_owned))
            .collect();
        assert!(
            !ask_tools.contains(&"write".to_owned())
                && !ask_tools.contains(&"edit".to_owned())
                && !ask_tools.contains(&"jooy_deps_add".to_owned()),
            "Ask mode must strip mutating tools from model declaration, got: {ask_tools:?}"
        );

        // 3. Privileged GUI connects, `pi` triggers `ctx.ui.confirm` high-risk shell command,
        //    GUI suddenly crashes/disconnects mid-approval -> `ConsentBroker` MUST unblock `pi` in <= 5s!
        let gui_opts = ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Gui,
            client_name: "tauri-gui".to_owned(),
            explicit_token: Some(gui_secret),
            daemon_executable: None,
        };
        let mut gui_events = DaemonClient::connect_existing(&gui_opts)
            .await
            .unwrap()
            .into_event_stream()
            .await
            .unwrap();

        llm_state.enqueue([
            ScriptedReply::HighRiskShellConfirmCall {
                id: "call_confirm_3".to_owned(),
            },
            ScriptedReply::Text(
                "Command was denied after GUI disconnected; ending turn.".to_owned(),
            ),
        ]);

        let mut cli_for_turn = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Cli,
            client_name: "cli-turn3".to_owned(),
            explicit_token: None,
            daemon_executable: None,
        })
        .await
        .unwrap();

        let turn_handle = tokio::spawn(async move {
            cli_for_turn
                .call::<_, TurnStatusResult>(
                    "chat.send",
                    &ChatSendParams {
                        app_id: "guardrail-app".to_owned(),
                        prompt: "Run high-risk shell command".to_owned(),
                        mode: ChatMode::Build,
                        provider: Some("ollama".to_owned()),
                        model: Some("qwen2.5-coder:14b".to_owned()),
                        chat_id: None,
                        wait: true,
                    },
                )
                .await
        });

        // Wait until `consent.requested` arrives on the live GUI stream, then abruptly DROP the GUI connection!
        let mut saw_consent_prompt = false;
        let wait_prompt = Instant::now();
        while wait_prompt.elapsed() < Duration::from_secs(10) {
            if let Ok(Ok(Some(ev))) =
                tokio::time::timeout(Duration::from_millis(250), gui_events.next_event()).await
                && ev.event_type == "consent.requested"
            {
                saw_consent_prompt = true;
                break;
            }
        }
        assert!(
            saw_consent_prompt,
            "GUI must receive consent.requested from pi ctx.ui.confirm"
        );

        let disconnect_instant = Instant::now();
        drop(gui_events); // Simulate abrupt GUI window crash/close!

        let unblocked_turn = tokio::time::timeout(Duration::from_secs(6), turn_handle)
            .await
            .expect("ConsentBroker circuit breaker MUST unblock pi within < 6s of GUI disconnect!")
            .unwrap()
            .unwrap();
        assert!(
            disconnect_instant.elapsed() < Duration::from_secs(6),
            "pi unblocked in {:?}",
            disconnect_instant.elapsed()
        );
        assert_eq!(unblocked_turn.status, "completed");

        let captured_confirm = llm_state.take_captured();
        let confirm_result_str = captured_confirm[1]["messages"].to_string();
        assert!(
            confirm_result_str.contains("CONSENT_DENIED"),
            "expected CONSENT_DENIED after GUI disconnect, got: {confirm_result_str}"
        );

        daemon.request_shutdown();
        daemon.wait().await.unwrap();
        llm_server.abort();
    });
}

#[test]
fn ts_e2e_05_hybrid_timeline_pi_plus_external_agent_revert_and_fork() {
    run_on_8mb_stack("ts-e2e-05", || async {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let workspace = temp.path().join("apps");
        let ipc = test_ipc_endpoint(temp.path(), "e2e05");

        let (ollama_url, llm_state, llm_server) = start_mock_ollama_server().await;
        write_endpoints_cfg(&home, &ollama_url, false);

        let daemon = start_daemon_with_router_factory(
            DaemonConfig {
                jooy_home: home.clone(),
                ipc_endpoint: ipc,
                workspace_root: workspace,
                idle_timeout: None,
                privileged_gui_token: None,
                http_bind_addr: None,
                extra_http_router: None,
            },
            |_| None,
        )
        .await
        .unwrap();

        let mut cli = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Cli,
            client_name: "external-claude-cli".to_owned(),
            explicit_token: None,
            daemon_executable: None,
        })
        .await
        .unwrap();

        let created: AppDetailResult = cli
            .call(
                "app.create",
                &AppCreateParams {
                    name: "Hybrid Store".to_owned(),
                    slug: None,
                    template: Some("minimal-node".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let store_file = Path::new(&created.path).join("store.txt");

        // 1. `pi` Turn 1 -> writes `"v1-by-pi\n"` -> creates commit `C1` (linked to `pi_entry_id = leaf_1`)!
        llm_state.enqueue([
            ScriptedReply::ToolCall {
                id: "c1_write".to_owned(),
                name: "write".to_owned(),
                args: json!({
                    "path": "store.txt",
                    "content": "v1-by-pi\n"
                }),
            },
            ScriptedReply::Text("Created C1_MARKER_TEXT in store.txt.".to_owned()),
        ]);
        let t1: TurnStatusResult = cli
            .call(
                "chat.send",
                &ChatSendParams {
                    app_id: "hybrid-store".to_owned(),
                    prompt: "Create initial store.txt".to_owned(),
                    mode: ChatMode::Build,
                    provider: Some("ollama".to_owned()),
                    model: Some("qwen2.5-coder:14b".to_owned()),
                    chat_id: None,
                    wait: true,
                },
            )
            .await
            .unwrap();
        let c1_sha = t1.commit_sha.expect("C1 commit SHA from pi");
        assert_eq!(std::fs::read_to_string(&store_file).unwrap(), "v1-by-pi\n");
        let _ = llm_state.take_captured();

        // 2. External Agent (Claude Code / CLI) edits `store.txt` and commits `C2`!
        std::fs::write(&store_file, "v1-by-pi\nv2-by-external-claude\n").unwrap();
        let cp2: VersionCheckpointResult = cli
            .call(
                "version.checkpoint",
                &VersionCheckpointParams {
                    app_id: "hybrid-store".to_owned(),
                    message: "feat: external claude C2".to_owned(),
                },
            )
            .await
            .unwrap();
        let c2_sha = cp2.commit_sha.expect("C2 commit SHA from external agent");
        assert_ne!(c1_sha, c2_sha);

        // 3. `pi` Turn 2 -> writes `"v3-abandoned-branch-by-pi\n"` -> creates commit `C3`!
        llm_state.enqueue([
            ScriptedReply::ToolCall {
                id: "c3_write".to_owned(),
                name: "write".to_owned(),
                args: json!({
                    "path": "store.txt",
                    "content": "v3-abandoned-branch-by-pi\n"
                }),
            },
            ScriptedReply::Text("Wrote C3_ABANDONED_MARKER to store.txt.".to_owned()),
        ]);
        let t2: TurnStatusResult = cli
            .call(
                "chat.send",
                &ChatSendParams {
                    app_id: "hybrid-store".to_owned(),
                    prompt: "Overwrite store.txt with v3".to_owned(),
                    mode: ChatMode::Build,
                    provider: Some("ollama".to_owned()),
                    model: Some("qwen2.5-coder:14b".to_owned()),
                    chat_id: None,
                    wait: true,
                },
            )
            .await
            .unwrap();
        let c3_sha = t2.commit_sha.expect("C3 commit SHA");
        assert_ne!(c2_sha, c3_sha);
        assert_eq!(
            std::fs::read_to_string(&store_file).unwrap(),
            "v3-abandoned-branch-by-pi\n"
        );
        let _ = llm_state.take_captured();

        // 4. User reverts back to external commit `C2`!
        let rev: VersionRevertResult = cli
            .call(
                "version.revert",
                &VersionRevertParams {
                    app_id: "hybrid-store".to_owned(),
                    target_rev: c2_sha.clone(),
                },
            )
            .await
            .unwrap();
        assert_eq!(rev.target_commit, c2_sha);
        assert_eq!(
            std::fs::read_to_string(&store_file).unwrap(),
            "v1-by-pi\nv2-by-external-claude\n",
            "disk file must match C2 after revert"
        );

        // 5. User asks `pi` a follow-up question after reverting to `C2`!
        //    `AgentHost` MUST automatically `fork` `pi` back to `C1` (discarding `C3_ABANDONED_MARKER`!)
        //    AND inject `diff C1..C2` (`+v2-by-external-claude`) into the prompt!
        llm_state.enqueue([ScriptedReply::Text(
            "Confirmed: forked from C1 and synced external C2 diff.".to_owned(),
        )]);
        let t3: TurnStatusResult = cli
            .call(
                "chat.send",
                &ChatSendParams {
                    app_id: "hybrid-store".to_owned(),
                    prompt: "Continue from reverted C2 state".to_owned(),
                    mode: ChatMode::Ask,
                    provider: Some("ollama".to_owned()),
                    model: Some("qwen2.5-coder:14b".to_owned()),
                    chat_id: None,
                    wait: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(t3.status, "completed");

        let turn3_requests = llm_state.take_captured();
        assert_eq!(turn3_requests.len(), 1);
        let turn3_transcript = turn3_requests[0]["messages"].to_string();

        assert!(
            turn3_transcript.contains("C1_MARKER_TEXT"),
            "pi conversation history MUST preserve ancestor turn C1: {turn3_transcript}"
        );
        assert!(
            !turn3_transcript.contains("C3_ABANDONED_MARKER"),
            "pi conversation history MUST have forked away and dropped reverted turn C3! Got: {turn3_transcript}"
        );
        assert!(
            turn3_transcript.contains("[Jooy Workspace Sync:")
                && turn3_transcript.contains("+v2-by-external-claude"),
            "pi MUST receive diff C1..C2 workspace sync summary! Got: {turn3_transcript}"
        );

        daemon.request_shutdown();
        daemon.wait().await.unwrap();
        llm_server.abort();
    });
}
