//! Embedded `pi --mode rpc` subprocess supervisor & session pool (`M3-T02` / `TS-INT-11` / `TS-INT-12`).
//!
//! Capabilities:
//! - Strict byte-level LF (`\n`) JSONL framing via `JsonlFrameDecoder` (`U+2028` / `U+2029` safe).
//! - Out-of-order response correlation by string `id` (`HashMap<String, oneshot::Sender<Value>>`).
//! - Live `extension_ui_request` (`method == "confirm"`) forwarding to `AgentConsentBridge` (`ConsentBroker`),
//!   automatically inheriting the 5-second no-approver / GUI-disconnect circuit breaker (`TS-INT-12`).
//! - Live streaming reconstruction (`text_delta`, `tool_execution_start/end`, `agent_settled`).
//! - Graceful stdin-EOF orderly shutdown (`rpc.md` Shutdown contract) + `ManagedProcessTree` cleanup.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use jooy_runtime::ManagedProcessTree;
use jooy_types::TurnToolCallWire;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{Mutex as AsyncMutex, oneshot};

use crate::JsonlFrameDecoder;
use crate::bootstrap::PiRuntimePaths;
use crate::sandbox::{DefaultProcessSandbox, ProcessSandbox, SandboxPolicy};

#[async_trait]
pub trait AgentConsentBridge: Send + Sync {
    async fn confirm_extension_action(&self, app_id: &str, title: &str, message: &str) -> bool;
}

pub trait AgentEventSink: Send + Sync {
    fn emit_event(
        &self,
        event_type: &str,
        app_id: Option<String>,
        client_name: Option<String>,
        detail: String,
    );
}

#[derive(Default)]
pub struct NoopConsentDenyBridge;

#[async_trait]
impl AgentConsentBridge for NoopConsentDenyBridge {
    async fn confirm_extension_action(&self, _app_id: &str, _title: &str, _message: &str) -> bool {
        false
    }
}

#[derive(Default)]
pub struct NoopEventSink;

impl AgentEventSink for NoopEventSink {
    fn emit_event(
        &self,
        _event_type: &str,
        _app_id: Option<String>,
        _client_name: Option<String>,
        _detail: String,
    ) {
    }
}

#[derive(Debug, Clone)]
pub struct RunSettledSummary {
    pub assistant_text: String,
    pub tool_calls: Vec<TurnToolCallWire>,
    pub aborted: bool,
    pub error_message: Option<String>,
}

struct PendingRunObserver {
    turn_id: String,
    text_buf: String,
    tool_calls: Vec<(String, TurnToolCallWire)>,
    error_message: Option<String>,
    settled_tx: Option<oneshot::Sender<RunSettledSummary>>,
}

impl PendingRunObserver {
    fn new(turn_id: String, settled_tx: oneshot::Sender<RunSettledSummary>) -> Self {
        Self {
            turn_id,
            text_buf: String::new(),
            tool_calls: Vec::new(),
            error_message: None,
            settled_tx: Some(settled_tx),
        }
    }

    fn snapshot_tool_calls(&self) -> Vec<TurnToolCallWire> {
        self.tool_calls.iter().map(|(_, tc)| tc.clone()).collect()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PiEntryRecord {
    pub id: String,
    #[serde(rename = "parentId")]
    pub parent_id: Option<String>,
    #[serde(rename = "type")]
    pub entry_type: String,
    pub role: Option<String>,
}

pub struct PiSpawnOptions {
    pub app_id: String,
    pub app_dir: PathBuf,
    pub jooy_home: PathBuf,
    pub ipc_endpoint: String,
    pub session_token: String,
    pub session_file: Option<PathBuf>,
    pub provider_env: HashMap<String, String>,
    pub runtime: PiRuntimePaths,
    pub consent_bridge: Arc<dyn AgentConsentBridge>,
    pub event_sink: Arc<dyn AgentEventSink>,
}

pub struct PiRpcSession {
    pub app_id: String,
    pub session_token: String,
    stdin_writer: Arc<AsyncMutex<Option<tokio::process::ChildStdin>>>,
    tree: AsyncMutex<ManagedProcessTree>,
    pending_requests: Arc<StdMutex<HashMap<String, oneshot::Sender<Value>>>>,
    run_observer: Arc<StdMutex<Option<PendingRunObserver>>>,
    stderr_tail: Arc<StdMutex<String>>,
    next_req_seq: AtomicU64,
    last_used: StdMutex<Instant>,
    reader_task: tokio::task::JoinHandle<()>,
    stderr_task: tokio::task::JoinHandle<()>,
}

impl PiRpcSession {
    pub async fn spawn(opts: PiSpawnOptions) -> Result<Arc<Self>> {
        let session_dir = opts.runtime.agent_dir.join("sessions").join(&opts.app_id);
        std::fs::create_dir_all(&session_dir)?;

        let mut cmd = Command::new(&opts.runtime.node_bin);
        cmd.arg(&opts.runtime.pi_cli_js)
            .arg("--mode")
            .arg("rpc")
            .arg("--offline")
            .arg("--no-mcp")
            .arg("--no-extensions")
            .arg("--no-skills")
            .arg("--no-prompt-templates")
            .arg("--no-themes")
            .arg("--agent-dir")
            .arg(&opts.runtime.agent_dir)
            .arg("--session-dir")
            .arg(&session_dir)
            .arg("--extension")
            .arg(&opts.runtime.extension_entry);

        if let Some(ref existing_session) = opts.session_file
            && existing_session.is_file()
        {
            cmd.arg("--session").arg(existing_session);
        }

        // Select cross-platform toolset including `jooy_*` dynamic extension tools (`M3-T01` / `M3-T03`).
        #[cfg(windows)]
        {
            if opts.runtime.posix_bash_bin.is_some() {
                cmd.arg("--tools")
                    .arg("read,powershell,bash,edit,write,grep,find,ls,jooy_*");
            } else {
                cmd.arg("--tools")
                    .arg("read,powershell,edit,write,grep,find,ls,jooy_*");
            }
        }
        #[cfg(not(windows))]
        {
            cmd.arg("--tools")
                .arg("read,bash,edit,write,grep,find,ls,jooy_*");
        }

        cmd.current_dir(&opts.app_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut extra_env = opts.provider_env;
        extra_env.insert(
            "PI_CODING_AGENT_DIR".to_owned(),
            opts.runtime.agent_dir.to_string_lossy().into_owned(),
        );
        extra_env.insert("PI_OFFLINE".to_owned(), "1".to_owned());
        extra_env.insert("PI_SKIP_VERSION_CHECK".to_owned(), "1".to_owned());
        extra_env.insert("JOOY_IPC_ENDPOINT".to_owned(), opts.ipc_endpoint);
        extra_env.insert(
            "JOOY_PI_SESSION_TOKEN".to_owned(),
            opts.session_token.clone(),
        );
        extra_env.insert("JOOY_APP_ID".to_owned(), opts.app_id.clone());
        if crate::models::load_local_endpoints_config(&opts.runtime.agent_dir).enable_test_probe {
            extra_env.insert("JOOY_PI_TEST_PROBE".to_owned(), "1".to_owned());
        }

        if let Some(ref bash_bin) = opts.runtime.posix_bash_bin {
            extra_env.insert("SHELL".to_owned(), bash_bin.to_string_lossy().into_owned());
            if let Some(bash_dir) = bash_bin.parent() {
                let mut paths = vec![bash_dir.to_path_buf()];
                if let Some(node_dir) = opts.runtime.node_bin.parent() {
                    paths.push(node_dir.to_path_buf());
                }
                if let Some(existing_path) = std::env::var_os("PATH") {
                    paths.extend(std::env::split_paths(&existing_path));
                }
                if let Ok(joined) = std::env::join_paths(paths) {
                    extra_env.insert("PATH".to_owned(), joined.to_string_lossy().into_owned());
                }
            }
        }

        let sandbox_policy = SandboxPolicy::for_app(&opts.app_dir, &opts.jooy_home);
        DefaultProcessSandbox.apply_to_command(&mut cmd, &sandbox_policy, &extra_env);

        let mut tree = ManagedProcessTree::spawn_piped_stdin(cmd)
            .context("failed to spawn `pi --mode rpc` managed process tree")?;
        let stdin = tree.take_stdin().context("take pi stdin")?;
        let mut stdout = tree.take_stdout().context("take pi stdout")?;
        let mut stderr = tree.take_stderr().context("take pi stderr")?;

        let stdin_writer = Arc::new(AsyncMutex::new(Some(stdin)));
        let pending_requests: Arc<StdMutex<HashMap<String, oneshot::Sender<Value>>>> =
            Arc::new(StdMutex::new(HashMap::new()));
        let run_observer: Arc<StdMutex<Option<PendingRunObserver>>> = Arc::new(StdMutex::new(None));
        let stderr_tail = Arc::new(StdMutex::new(String::new()));

        let stderr_tail_clone = Arc::clone(&stderr_tail);
        let stderr_task = tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let chunk = String::from_utf8_lossy(&buf[..n]);
                let mut guard = stderr_tail_clone.lock().unwrap();
                guard.push_str(&chunk);
                if guard.len() > 16_384 {
                    let drain_to = guard.len() - 8_192;
                    let safe_idx = guard
                        .char_indices()
                        .map(|(idx, _)| idx)
                        .find(|&idx| idx >= drain_to)
                        .unwrap_or(guard.len());
                    guard.drain(..safe_idx);
                }
            }
        });

        let pending_for_reader = Arc::clone(&pending_requests);
        let observer_for_reader = Arc::clone(&run_observer);
        let stdin_for_reader = Arc::clone(&stdin_writer);
        let consent_bridge = opts.consent_bridge;
        let event_sink = opts.event_sink;
        let app_id_for_reader = opts.app_id.clone();

        let reader_task = tokio::spawn(async move {
            let mut decoder = JsonlFrameDecoder::new();
            let mut buf = [0u8; 8192];

            while let Ok(n) = stdout.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let frames: Vec<Value> = match decoder.push_bytes(&buf[..n]) {
                    Ok(v) => v,
                    Err(err) => {
                        tracing::warn!(error = %err, "malformed JSONL frame from pi stdout");
                        continue;
                    }
                };

                for frame in frames {
                    handle_pi_stdout_frame(
                        frame,
                        &app_id_for_reader,
                        &pending_for_reader,
                        &observer_for_reader,
                        &stdin_for_reader,
                        &consent_bridge,
                        &event_sink,
                    );
                }
            }

            // Process exited: unblock any waiting RPC calls or active prompt turn cleanly!
            pending_for_reader.lock().unwrap().clear();
            if let Some(mut obs) = observer_for_reader.lock().unwrap().take()
                && let Some(tx) = obs.settled_tx.take()
            {
                let _ = tx.send(RunSettledSummary {
                    assistant_text: obs.text_buf.clone(),
                    tool_calls: obs.snapshot_tool_calls(),
                    aborted: true,
                    error_message: Some(
                        obs.error_message
                            .unwrap_or_else(|| "pi subprocess exited unexpectedly".to_owned()),
                    ),
                });
            }
        });

        let session = Arc::new(Self {
            app_id: opts.app_id,
            session_token: opts.session_token,
            stdin_writer,
            tree: AsyncMutex::new(tree),
            pending_requests,
            run_observer,
            stderr_tail,
            next_req_seq: AtomicU64::new(1),
            last_used: StdMutex::new(Instant::now()),
            reader_task,
            stderr_task,
        });

        // Perform initial `get_state` probe to verify `pi` + `pi-extension-jooy` initialized cleanly.
        let state = session.send_command("get_state", json!({})).await?;
        if state.get("success").and_then(Value::as_bool) != Some(true) {
            bail!("pi initial get_state failed: {state}");
        }

        Ok(session)
    }

    pub fn touch(&self) {
        *self.last_used.lock().unwrap() = Instant::now();
    }

    pub fn idle_duration(&self) -> Duration {
        self.last_used.lock().unwrap().elapsed()
    }

    pub fn live_turn_snapshot(&self) -> Option<(String, Vec<TurnToolCallWire>)> {
        let guard = self.run_observer.lock().unwrap();
        let obs = guard.as_ref()?;
        Some((obs.text_buf.clone(), obs.snapshot_tool_calls()))
    }

    /// Sends an arbitrary `pi` RPC command with a unique correlation `id` and awaits its matching
    /// response (safe even when responses arrive out of order — `TS-INT-11`).
    pub async fn send_command(&self, cmd_type: &str, mut fields: Value) -> Result<Value> {
        self.touch();
        let req_id = format!(
            "jooy-pi-{}",
            self.next_req_seq.fetch_add(1, Ordering::Relaxed)
        );

        let obj = fields
            .as_object_mut()
            .context("pi RPC command payload must be a JSON object")?;
        obj.insert("id".to_owned(), Value::String(req_id.clone()));
        obj.insert("type".to_owned(), Value::String(cmd_type.to_owned()));

        let (tx, rx) = oneshot::channel();
        self.pending_requests
            .lock()
            .unwrap()
            .insert(req_id.clone(), tx);

        let encoded = JsonlFrameDecoder::encode_record(&fields)?;
        {
            let mut guard = self.stdin_writer.lock().await;
            let Some(stdin) = guard.as_mut() else {
                self.pending_requests.lock().unwrap().remove(&req_id);
                bail!("pi stdin is closed");
            };
            if let Err(err) = stdin.write_all(&encoded).await {
                self.pending_requests.lock().unwrap().remove(&req_id);
                bail!("failed writing to pi stdin: {err}");
            }
            let _ = stdin.flush().await;
        }

        match tokio::time::timeout(Duration::from_secs(60), rx).await {
            Ok(Ok(resp)) => Ok(resp),
            Ok(Err(_)) => {
                let stderr = self.stderr_tail.lock().unwrap().clone();
                bail!("pi closed stdout before responding to '{cmd_type}' (stderr: {stderr})")
            }
            Err(_) => {
                self.pending_requests.lock().unwrap().remove(&req_id);
                bail!("timed out waiting for pi RPC response to '{cmd_type}'")
            }
        }
    }

    /// Submits a `prompt` and waits for `agent_settled` (`rpc.md` Run lifecycle contract).
    pub async fn prompt_and_wait(
        &self,
        turn_id: &str,
        message: &str,
        timeout: Duration,
    ) -> Result<RunSettledSummary> {
        self.touch();
        let (settled_tx, settled_rx) = oneshot::channel();
        {
            let mut obs_guard = self.run_observer.lock().unwrap();
            if obs_guard.is_some() {
                bail!(
                    "TURN_BUSY: a pi agent turn is already running for app '{}'",
                    self.app_id
                );
            }
            *obs_guard = Some(PendingRunObserver::new(turn_id.to_owned(), settled_tx));
        }

        let accept = match self
            .send_command("prompt", json!({ "message": message }))
            .await
        {
            Ok(v) => v,
            Err(err) => {
                *self.run_observer.lock().unwrap() = None;
                return Err(err);
            }
        };

        if accept.get("success").and_then(Value::as_bool) != Some(true) {
            *self.run_observer.lock().unwrap() = None;
            let err_msg = accept
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("prompt rejected by pi");
            bail!("PI_PROMPT_REJECTED: {err_msg}");
        }

        let disposition = accept
            .get("data")
            .and_then(|d| d.get("disposition"))
            .and_then(Value::as_str)
            .unwrap_or("started");

        // Per `rpc.md`: if `disposition == "handled"`, no agent run started so don't wait for `agent_settled`.
        if disposition == "handled" {
            *self.run_observer.lock().unwrap() = None;
            return Ok(RunSettledSummary {
                assistant_text: String::new(),
                tool_calls: Vec::new(),
                aborted: false,
                error_message: None,
            });
        }

        let mut summary = match tokio::time::timeout(timeout, settled_rx).await {
            Ok(Ok(done)) => done,
            Ok(Err(_)) => {
                let stderr = self.stderr_tail.lock().unwrap().clone();
                bail!("pi process terminated mid-turn (stderr: {stderr})")
            }
            Err(_) => {
                let _ = self.abort().await;
                *self.run_observer.lock().unwrap() = None;
                bail!(
                    "PI_TURN_TIMEOUT: agent turn exceeded {}s",
                    timeout.as_secs()
                )
            }
        };

        // Fetch authoritative `get_last_assistant_text` if streaming deltas were empty
        if summary.assistant_text.trim().is_empty()
            && let Ok(last) = self.get_last_assistant_text().await
            && let Some(txt) = last
        {
            summary.assistant_text = txt;
        }

        Ok(summary)
    }

    pub async fn abort(&self) -> Result<()> {
        let _ = self.send_command("clear_queue", json!({})).await;
        let _ = self.send_command("abort", json!({})).await;
        Ok(())
    }

    pub async fn set_model(&self, provider: &str, model_id: &str) -> Result<()> {
        let resp = self
            .send_command(
                "set_model",
                json!({
                    "provider": provider,
                    "modelId": model_id,
                }),
            )
            .await?;
        if resp.get("success").and_then(Value::as_bool) != Some(true) {
            let msg = resp
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown set_model error");
            bail!("MODEL_NOT_FOUND: {msg}");
        }
        Ok(())
    }

    pub async fn get_session_file(&self) -> Result<Option<String>> {
        let resp = self.send_command("get_state", json!({})).await?;
        Ok(resp
            .get("data")
            .and_then(|d| d.get("sessionFile"))
            .and_then(Value::as_str)
            .map(str::to_owned))
    }

    pub async fn get_last_assistant_text(&self) -> Result<Option<String>> {
        let resp = self
            .send_command("get_last_assistant_text", json!({}))
            .await?;
        Ok(resp
            .get("data")
            .and_then(|d| d.get("text"))
            .and_then(Value::as_str)
            .map(str::to_owned))
    }

    /// Queries `get_entries` returning `(entries_in_append_order, current_leaf_id)` (`M3-T07`).
    pub async fn get_entries(&self) -> Result<(Vec<PiEntryRecord>, Option<String>)> {
        let resp = self.send_command("get_entries", json!({})).await?;
        if resp.get("success").and_then(Value::as_bool) != Some(true) {
            bail!("pi get_entries failed: {resp}");
        }
        let data = resp.get("data").cloned().unwrap_or(Value::Null);
        let leaf_id = data
            .get("leafId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let mut out = Vec::new();
        if let Some(arr) = data.get("entries").and_then(Value::as_array) {
            for item in arr {
                let Some(id) = item.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let parent_id = item
                    .get("parentId")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let entry_type = item
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned();
                let role = item
                    .get("message")
                    .and_then(|m| m.get("role"))
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                out.push(PiEntryRecord {
                    id: id.to_owned(),
                    parent_id,
                    entry_type,
                    role,
                });
            }
        }
        Ok((out, leaf_id))
    }

    /// Forks the active `pi` session right BEFORE user message `user_entry_id` (`M3-T07` / `TS-E2E-05`).
    pub async fn fork_before_user_entry(&self, user_entry_id: &str) -> Result<()> {
        let resp = self
            .send_command("fork", json!({ "entryId": user_entry_id }))
            .await?;
        if resp.get("success").and_then(Value::as_bool) != Some(true) {
            let err = resp
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("fork failed");
            bail!("PI_FORK_FAILED: {err}");
        }
        Ok(())
    }

    pub async fn start_new_session(&self) -> Result<()> {
        let resp = self.send_command("new_session", json!({})).await?;
        if resp.get("success").and_then(Value::as_bool) != Some(true) {
            bail!("PI_NEW_SESSION_FAILED: {resp}");
        }
        Ok(())
    }

    /// Orderly shutdown per `rpc.md` Shutdown contract: close stdin, wait up to 3s for exit, then terminate tree.
    pub async fn shutdown(&self) {
        {
            let mut stdin_guard = self.stdin_writer.lock().await;
            let _ = stdin_guard.take();
        }
        let mut tree = self.tree.lock().await;
        if tokio::time::timeout(Duration::from_secs(3), tree.wait())
            .await
            .is_err()
        {
            let _ = tree.terminate_tree(Duration::from_secs(2)).await;
        }
        self.reader_task.abort();
        self.stderr_task.abort();
    }
}

fn handle_pi_stdout_frame(
    frame: Value,
    app_id: &str,
    pending_requests: &Arc<StdMutex<HashMap<String, oneshot::Sender<Value>>>>,
    run_observer: &Arc<StdMutex<Option<PendingRunObserver>>>,
    stdin_writer: &Arc<AsyncMutex<Option<tokio::process::ChildStdin>>>,
    consent_bridge: &Arc<dyn AgentConsentBridge>,
    event_sink: &Arc<dyn AgentEventSink>,
) {
    let Some(record_type) = frame.get("type").and_then(Value::as_str) else {
        return;
    };

    match record_type {
        "response" => {
            if let Some(id) = frame.get("id").and_then(Value::as_str)
                && let Some(tx) = pending_requests.lock().unwrap().remove(id)
            {
                let _ = tx.send(frame);
            }
        }
        "extension_ui_request" => {
            let method = frame.get("method").and_then(Value::as_str).unwrap_or("");
            if method == "confirm" {
                let Some(ui_id) = frame.get("id").and_then(Value::as_str).map(str::to_owned) else {
                    return;
                };
                let title = frame
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Jooy Agent Confirmation")
                    .to_owned();
                let message = frame
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Approve requested action?")
                    .to_owned();

                let bridge = Arc::clone(consent_bridge);
                let stdin_arc = Arc::clone(stdin_writer);
                let app_id_owned = app_id.to_owned();

                // Spawn detached so stdout reading never stalls while awaiting human/circuit-breaker approval!
                tokio::spawn(async move {
                    let confirmed = bridge
                        .confirm_extension_action(&app_id_owned, &title, &message)
                        .await;
                    let reply = json!({
                        "type": "extension_ui_response",
                        "id": ui_id,
                        "confirmed": confirmed,
                    });
                    if let Ok(encoded) = JsonlFrameDecoder::encode_record(&reply) {
                        let mut guard = stdin_arc.lock().await;
                        if let Some(stdin) = guard.as_mut() {
                            let _ = stdin.write_all(&encoded).await;
                            let _ = stdin.flush().await;
                        }
                    }
                });
            }
        }
        "message_update" => {
            if let Some(ev) = frame.get("assistantMessageEvent")
                && ev.get("type").and_then(Value::as_str) == Some("text_delta")
                && let Some(delta) = ev.get("delta").and_then(Value::as_str)
            {
                let mut guard = run_observer.lock().unwrap();
                if let Some(obs) = guard.as_mut() {
                    obs.text_buf.push_str(delta);
                    let _ = &obs.turn_id;
                }
                event_sink.emit_event(
                    "turn.delta",
                    Some(app_id.to_owned()),
                    Some("pi".to_owned()),
                    delta.to_owned(),
                );
            }
        }
        "tool_execution_start" => {
            let call_id = frame
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let tool_name = frame
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_owned();
            let args_summary = frame
                .get("args")
                .map(ToString::to_string)
                .unwrap_or_default();
            {
                let mut guard = run_observer.lock().unwrap();
                if let Some(obs) = guard.as_mut() {
                    obs.tool_calls.push((
                        call_id,
                        TurnToolCallWire {
                            tool_name: tool_name.clone(),
                            summary: truncate_str(&args_summary, 160),
                            status: "running".to_owned(),
                        },
                    ));
                }
            }
            event_sink.emit_event(
                "turn.tool_call",
                Some(app_id.to_owned()),
                Some("pi".to_owned()),
                format!("start:{tool_name}"),
            );
        }
        "tool_execution_end" => {
            let call_id = frame
                .get("toolCallId")
                .and_then(Value::as_str)
                .unwrap_or("");
            let is_err = frame
                .get("isError")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let tool_name = frame
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("tool");
            {
                let mut guard = run_observer.lock().unwrap();
                if let Some(obs) = guard.as_mut()
                    && let Some((_, tc)) = obs.tool_calls.iter_mut().find(|(id, _)| id == call_id)
                {
                    tc.status = if is_err {
                        "error".to_owned()
                    } else {
                        "completed".to_owned()
                    };
                }
            }
            event_sink.emit_event(
                "turn.tool_call",
                Some(app_id.to_owned()),
                Some("pi".to_owned()),
                format!("end:{tool_name}:error={is_err}"),
            );
        }
        "message_end" => {
            if let Some(msg) = frame.get("message")
                && let Some(err_str) = msg.get("errorMessage").and_then(Value::as_str)
                && !err_str.is_empty()
            {
                let mut guard = run_observer.lock().unwrap();
                if let Some(obs) = guard.as_mut() {
                    obs.error_message = Some(err_str.to_owned());
                }
            }
        }
        "agent_settled" => {
            let aborted = frame
                .get("aborted")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let maybe_obs = run_observer.lock().unwrap().take();
            if let Some(mut obs) = maybe_obs
                && let Some(tx) = obs.settled_tx.take()
            {
                let _ = tx.send(RunSettledSummary {
                    assistant_text: obs.text_buf.clone(),
                    tool_calls: obs.snapshot_tool_calls(),
                    aborted,
                    error_message: obs.error_message.take(),
                });
            }
        }
        _ => {}
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let head: String = s.chars().take(max_chars).collect();
        format!("{head}...")
    }
}

/// Manages pooled `PiRpcSession` subprocesses per `(app_id, chat_id)`, validates ephemeral
/// `pi_session_token` credentials, and evicts idle sessions cleanly (`M3-T02`).
pub struct PiSessionPool {
    sessions: AsyncMutex<HashMap<(String, String), Arc<PiRpcSession>>>,
    session_tokens: StdMutex<HashMap<String, String>>,
    idle_ttl: Duration,
}

impl PiSessionPool {
    pub fn new(idle_ttl: Duration) -> Arc<Self> {
        Arc::new(Self {
            sessions: AsyncMutex::new(HashMap::new()),
            session_tokens: StdMutex::new(HashMap::new()),
            idle_ttl,
        })
    }

    /// Validates an ephemeral `ClientRole::PiSession` token and returns its bound `app_id`.
    pub fn validate_session_token(&self, token: &str) -> Option<String> {
        self.session_tokens.lock().unwrap().get(token).cloned()
    }

    pub async fn active_session_count(&self) -> usize {
        self.sessions.lock().await.len()
    }

    pub async fn get_existing(&self, app_id: &str, chat_id: &str) -> Option<Arc<PiRpcSession>> {
        self.sessions
            .lock()
            .await
            .get(&(app_id.to_owned(), chat_id.to_owned()))
            .cloned()
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn get_or_spawn(
        &self,
        app_id: &str,
        chat_id: &str,
        app_dir: &Path,
        jooy_home: &Path,
        ipc_endpoint: &str,
        session_file: Option<PathBuf>,
        provider_env: HashMap<String, String>,
        runtime: PiRuntimePaths,
        consent_bridge: Arc<dyn AgentConsentBridge>,
        event_sink: Arc<dyn AgentEventSink>,
    ) -> Result<Arc<PiRpcSession>> {
        let key = (app_id.to_owned(), chat_id.to_owned());
        {
            let guard = self.sessions.lock().await;
            if let Some(existing) = guard.get(&key) {
                existing.touch();
                return Ok(Arc::clone(existing));
            }
        }

        let token = generate_session_token();
        self.session_tokens
            .lock()
            .unwrap()
            .insert(token.clone(), app_id.to_owned());

        let spawned = match PiRpcSession::spawn(PiSpawnOptions {
            app_id: app_id.to_owned(),
            app_dir: app_dir.to_path_buf(),
            jooy_home: jooy_home.to_path_buf(),
            ipc_endpoint: ipc_endpoint.to_owned(),
            session_token: token.clone(),
            session_file,
            provider_env,
            runtime,
            consent_bridge,
            event_sink,
        })
        .await
        {
            Ok(s) => s,
            Err(err) => {
                self.session_tokens.lock().unwrap().remove(&token);
                return Err(err);
            }
        };

        let mut guard = self.sessions.lock().await;
        guard.insert(key, Arc::clone(&spawned));
        Ok(spawned)
    }

    pub async fn evict_idle(&self) -> usize {
        self.evict_idle_older_than(self.idle_ttl).await
    }

    pub async fn evict_idle_older_than(&self, ttl: Duration) -> usize {
        let mut to_shutdown = Vec::new();
        {
            let mut guard = self.sessions.lock().await;
            guard.retain(|_, session| {
                if session.idle_duration() >= ttl && session.live_turn_snapshot().is_none() {
                    to_shutdown.push(Arc::clone(session));
                    false
                } else {
                    true
                }
            });
        }
        let evicted = to_shutdown.len();
        for s in to_shutdown {
            self.session_tokens.lock().unwrap().remove(&s.session_token);
            s.shutdown().await;
        }
        evicted
    }

    pub async fn evict_app(&self, app_id: &str) -> usize {
        let mut to_shutdown = Vec::new();
        {
            let mut guard = self.sessions.lock().await;
            guard.retain(|_, session| {
                if session.app_id == app_id {
                    to_shutdown.push(Arc::clone(session));
                    false
                } else {
                    true
                }
            });
        }
        let count = to_shutdown.len();
        for s in to_shutdown {
            self.session_tokens.lock().unwrap().remove(&s.session_token);
            s.shutdown().await;
        }
        count
    }

    pub async fn shutdown_all(&self) {
        let all: Vec<Arc<PiRpcSession>> = {
            let mut guard = self.sessions.lock().await;
            guard.drain().map(|(_, s)| s).collect()
        };
        self.session_tokens.lock().unwrap().clear();
        for s in all {
            s.shutdown().await;
        }
    }
}

fn generate_session_token() -> String {
    use rand::Rng;
    let bytes: [u8; 24] = rand::rng().random();
    let mut out = String::with_capacity(48);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
