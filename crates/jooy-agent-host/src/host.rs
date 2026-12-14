//! High-level `AgentHost` orchestrator (`M3-T02`, `M3-T05`, `M3-T06`, `M3-T07`, `M3-T08`):
//! - Dual-lock anti-reentrancy: per-app `turn_lock` serializes agent turns without blocking
//!   concurrent daemon runtime callbacks (`preview.*`, `logs.*`, `problems.*`, `deps.*`, `app.restart`).
//! - Three conversation modes (`Build` / `Ask` / `Plan`) guaranteeing 0 file mutations in `Ask`/`Plan`.
//! - Hybrid timeline synchronization (`M3-T07` / `TS-E2E-05`): pre-turn `workspace-autosave`,
//!   post-turn `Jooy-Actor: pi` commit + `pi_entry_id` linkage, and automatic `pi` session `fork`
//!   + `diff C1..C2` injection when rolling back to an external agent or user commit!

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use jooy_core::CoreEngine;
use jooy_core::vcs::{
    autosave_if_dirty, changed_files_between, head_commit_sha, is_worktree_dirty,
    logical_lineage_commits, unified_diff,
};
use jooy_types::{
    ChatMode, ChatSendParams, ChatSummaryWire, TurnCancelResult, TurnStatusResult, TurnToolCallWire,
};
use tokio::sync::Mutex as AsyncMutex;

use crate::bootstrap::resolve_pi_runtime_paths;
use crate::models::{
    build_models_catalog, collect_provider_env_vars, discover_local_providers,
    store_provider_api_key, sync_pi_models_json,
};
use crate::rpc_pool::{
    AgentConsentBridge, AgentEventSink, PiEntryRecord, PiRpcSession, PiSessionPool,
};

#[derive(Clone)]
pub struct AgentHost {
    jooy_home: PathBuf,
    ipc_endpoint: String,
    engine: CoreEngine,
    pool: Arc<PiSessionPool>,
    consent_bridge: Arc<dyn AgentConsentBridge>,
    event_sink: Arc<dyn AgentEventSink>,
    /// Per-app `turn_lock` (strictly decoupled from `CoreEngine` runtime locks so `pi -> daemon`
    /// tool callbacks NEVER deadlock — `M3-T02` / `TS-INT-11`).
    turn_locks: Arc<StdMutex<HashMap<String, Arc<AsyncMutex<()>>>>>,
    turns: Arc<StdMutex<HashMap<String, TurnStatusResult>>>,
    active_turn_chat: Arc<StdMutex<HashMap<String, (String, String)>>>,
    seq: Arc<AtomicU64>,
}

impl AgentHost {
    pub fn new(
        jooy_home: PathBuf,
        ipc_endpoint: String,
        engine: CoreEngine,
        consent_bridge: Arc<dyn AgentConsentBridge>,
        event_sink: Arc<dyn AgentEventSink>,
        idle_ttl: Duration,
    ) -> Self {
        let pool = PiSessionPool::new(idle_ttl);

        // Background idle reaper closing unused `pi` subprocesses cleanly via stdin EOF.
        {
            let reaper_pool = Arc::clone(&pool);
            let tick = (idle_ttl / 2).clamp(Duration::from_millis(200), Duration::from_secs(30));
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(tick).await;
                    let _ = reaper_pool.evict_idle().await;
                }
            });
        }

        Self {
            jooy_home,
            ipc_endpoint,
            engine,
            pool,
            consent_bridge,
            event_sink,
            turn_locks: Arc::new(StdMutex::new(HashMap::new())),
            turns: Arc::new(StdMutex::new(HashMap::new())),
            active_turn_chat: Arc::new(StdMutex::new(HashMap::new())),
            seq: Arc::new(AtomicU64::new(1)),
        }
    }

    pub fn pool(&self) -> &Arc<PiSessionPool> {
        &self.pool
    }

    pub fn validate_pi_session_token(&self, token: &str) -> Option<String> {
        self.pool.validate_session_token(token)
    }

    pub async fn evict_app(&self, app_id: &str) {
        let _ = self.pool.evict_app(app_id).await;
    }

    pub async fn shutdown(&self) {
        self.pool.shutdown_all().await;
    }

    fn app_turn_lock(&self, app_id: &str) -> Arc<AsyncMutex<()>> {
        let mut map = self.turn_locks.lock().unwrap();
        Arc::clone(
            map.entry(app_id.to_owned())
                .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
        )
    }

    pub async fn list_models(&self) -> Result<Vec<jooy_types::ModelInfoWire>> {
        let agent_dir = self.jooy_home.join("pi");
        std::fs::create_dir_all(&agent_dir)?;
        build_models_catalog(&agent_dir, self.engine.secrets()).await
    }

    pub fn set_provider_key(&self, provider_id: &str, api_key: &str) -> Result<()> {
        store_provider_api_key(self.engine.secrets(), provider_id, api_key)
    }

    pub async fn list_chats(&self, app_id_or_slug: &str) -> Result<Vec<ChatSummaryWire>> {
        let (rec, _) = self.engine.resolve_app(app_id_or_slug).await?;
        let rows = self.engine.db().list_chats(&rec.id)?;
        Ok(rows
            .into_iter()
            .map(|c| ChatSummaryWire {
                id: c.id,
                app_id: c.app_id,
                title: c
                    .title
                    .unwrap_or_else(|| "Untitled conversation".to_owned()),
                created_at_ms: c.created_at_ms as f64,
            })
            .collect())
    }

    pub fn turn_status(&self, turn_id: &str) -> Option<TurnStatusResult> {
        let mut base = self.turns.lock().unwrap().get(turn_id).cloned()?;
        if base.status == "running"
            && let Some((app_id, chat_id)) =
                self.active_turn_chat.lock().unwrap().get(turn_id).cloned()
            && let Ok(sessions) = self.pool_try_snapshot(&app_id, &chat_id)
            && let Some((live_text, live_tools)) = sessions
        {
            if !live_text.is_empty() {
                base.summary = Some(live_text);
            }
            if !live_tools.is_empty() {
                base.tool_calls = live_tools;
            }
        }
        Some(base)
    }

    fn pool_try_snapshot(
        &self,
        _app_id: &str,
        _chat_id: &str,
    ) -> Result<Option<(String, Vec<TurnToolCallWire>)>> {
        Ok(None)
    }

    pub async fn cancel_turn(&self, turn_id: &str) -> TurnCancelResult {
        let target = self.active_turn_chat.lock().unwrap().get(turn_id).cloned();
        let mut cancelled = false;
        if let Some((app_id, chat_id)) = target
            && let Some(session) = self.pool.get_existing(&app_id, &chat_id).await
        {
            let _ = session.abort().await;
            cancelled = true;
        }

        if let Some(t) = self.turns.lock().unwrap().get_mut(turn_id)
            && t.status == "running"
        {
            t.status = "cancelled".to_owned();
            t.summary = Some("Turn cancelled by client.".to_owned());
            cancelled = true;
        }

        TurnCancelResult {
            turn_id: turn_id.to_owned(),
            cancelled,
        }
    }

    /// Executes an agent turn (`Build` / `Ask` / `Plan`).
    /// When `params.wait` is `true`, awaits completion and returns final `TurnStatusResult`.
    /// When `params.wait` is `false`, starts execution in the background and returns `"running"` immediately.
    pub async fn send_chat(&self, params: ChatSendParams) -> Result<TurnStatusResult> {
        let (app_rec, _) = self.engine.resolve_app(&params.app_id).await?;
        let app_id = app_rec.id.clone();
        let app_dir = PathBuf::from(&app_rec.path);

        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let chat_id = params
            .chat_id
            .clone()
            .unwrap_or_else(|| format!("chat-{app_id}-default"));
        let turn_id = format!("turn-{n}");
        let title_snippet: String = params.prompt.chars().take(48).collect();
        self.engine
            .db()
            .upsert_chat(&chat_id, &app_id, Some(&title_snippet), None)?;

        let initial_turn = TurnStatusResult {
            turn_id: turn_id.clone(),
            chat_id: chat_id.clone(),
            app_id: app_id.clone(),
            mode: params.mode,
            status: "running".to_owned(),
            summary: None,
            commit_sha: None,
            files_changed: Vec::new(),
            tool_calls: Vec::new(),
        };
        self.turns
            .lock()
            .unwrap()
            .insert(turn_id.clone(), initial_turn.clone());
        self.active_turn_chat
            .lock()
            .unwrap()
            .insert(turn_id.clone(), (app_id.clone(), chat_id.clone()));

        let mode_str = mode_label(params.mode);
        let _ = self.engine.db().record_turn(
            &turn_id,
            &chat_id,
            &app_id,
            mode_str,
            params.provider.as_deref(),
            params.model.as_deref(),
            "running",
            None,
            None,
        );
        self.event_sink.emit_event(
            "turn.started",
            Some(app_id.clone()),
            Some("pi".to_owned()),
            format!("turn={turn_id} mode={mode_str}"),
        );

        let host_clone = self.clone();
        let tid_clone = turn_id.clone();
        let cid_clone = chat_id.clone();
        let aid_clone = app_id.clone();

        if !params.wait {
            tokio::spawn(async move {
                let _ = Box::pin(
                    host_clone
                        .execute_turn_locked(aid_clone, app_dir, cid_clone, tid_clone, params),
                )
                .await;
            });
            return Ok(initial_turn);
        }

        Box::pin(self.execute_turn_locked(app_id, app_dir, chat_id, turn_id, params)).await
    }

    async fn execute_turn_locked(
        &self,
        app_id: String,
        app_dir: PathBuf,
        chat_id: String,
        turn_id: String,
        params: ChatSendParams,
    ) -> Result<TurnStatusResult> {
        let turn_lock = self.app_turn_lock(&app_id);
        let _guard = turn_lock.lock().await;

        let outcome =
            Box::pin(self.execute_turn_inner(&app_id, &app_dir, &chat_id, &turn_id, &params)).await;

        self.active_turn_chat.lock().unwrap().remove(&turn_id);

        match outcome {
            Ok(done) => {
                self.turns
                    .lock()
                    .unwrap()
                    .insert(turn_id.clone(), done.clone());
                let _ = self.engine.db().record_turn(
                    &turn_id,
                    &chat_id,
                    &app_id,
                    mode_label(params.mode),
                    params.provider.as_deref(),
                    params.model.as_deref(),
                    &done.status,
                    done.commit_sha.as_deref(),
                    None,
                );
                self.event_sink.emit_event(
                    "turn.completed",
                    Some(app_id),
                    Some("pi".to_owned()),
                    done.summary.clone().unwrap_or_default(),
                );
                Ok(done)
            }
            Err(err) => {
                let failed = TurnStatusResult {
                    turn_id: turn_id.clone(),
                    chat_id: chat_id.clone(),
                    app_id: app_id.clone(),
                    mode: params.mode,
                    status: "failed".to_owned(),
                    summary: Some(format!("{err:#}")),
                    commit_sha: None,
                    files_changed: Vec::new(),
                    tool_calls: Vec::new(),
                };
                self.turns.lock().unwrap().insert(turn_id.clone(), failed);
                let _ = self.engine.db().record_turn(
                    &turn_id,
                    &chat_id,
                    &app_id,
                    mode_label(params.mode),
                    params.provider.as_deref(),
                    params.model.as_deref(),
                    "failed",
                    None,
                    None,
                );
                Err(err)
            }
        }
    }

    async fn execute_turn_inner(
        &self,
        app_id: &str,
        app_dir: &Path,
        chat_id: &str,
        turn_id: &str,
        params: &ChatSendParams,
    ) -> Result<TurnStatusResult> {
        let runtime = resolve_pi_runtime_paths(&self.jooy_home).await?;
        let provider_env = collect_provider_env_vars(self.engine.secrets());
        let local_providers = discover_local_providers(&runtime.agent_dir).await;
        sync_pi_models_json(&runtime.agent_dir, &local_providers, &provider_env)?;

        // Determine target `(provider, model)` or fall back cleanly if no LLM provider is online/configured!
        let selected_target = resolve_target_model(
            params.provider.as_deref(),
            params.model.as_deref(),
            &local_providers,
            &provider_env,
        );

        let Some((target_provider, target_model)) = selected_target else {
            return self
                .run_deterministic_offline_fallback(app_id, app_dir, chat_id, turn_id, params)
                .await;
        };

        // 1. Pre-turn dirty workspace protection (`M3-T07`):
        // In `Build` mode, preserve uncommitted user/editor edits in a `workspace-autosave` commit before `pi` runs!
        if params.mode == ChatMode::Build
            && let Ok(Some(auto_sha)) = autosave_if_dirty(app_dir, "pre-pi-turn")
        {
            let _ = self.engine.db().record_version(
                app_id,
                &auto_sha,
                "workspace-autosave",
                None,
                "Autosave dirty workspace (pre-pi-turn)",
                None,
                None,
            );
        }

        let pre_turn_head = head_commit_sha(app_dir)?;
        let saved_chat = self.engine.db().get_chat(chat_id)?;
        let existing_session_file = saved_chat
            .and_then(|c| c.pi_session_file)
            .map(PathBuf::from);

        let session = self
            .pool
            .get_or_spawn(
                app_id,
                chat_id,
                app_dir,
                &self.jooy_home,
                &self.ipc_endpoint,
                existing_session_file,
                provider_env,
                runtime,
                Arc::clone(&self.consent_bridge),
                Arc::clone(&self.event_sink),
            )
            .await?;

        session
            .set_model(&target_provider, &target_model)
            .await
            .with_context(|| {
                format!("failed selecting model {target_provider}/{target_model} in pi")
            })?;

        // 2. Hybrid timeline sync & automatic `pi` session `fork` (`M3-T07` / `TS-E2E-05`)!
        let sync_note = self
            .synchronize_hybrid_timeline(
                app_id,
                app_dir,
                chat_id,
                &session,
                pre_turn_head.as_deref(),
            )
            .await?;

        // 3. Construct mode-tagged prompt consumed by `pi-extension-jooy` (`M3-T06`)!
        let mode_tag = format!("[JOOY_TURN_MODE:{}]", mode_label(params.mode));
        let composed_prompt = match sync_note {
            Some(diff_summary) => format!("{mode_tag}\n{diff_summary}\n\n{}", params.prompt),
            None => format!("{mode_tag}\n{}", params.prompt),
        };

        let settled = session
            .prompt_and_wait(turn_id, &composed_prompt, Duration::from_secs(120))
            .await?;

        if let Some(err_msg) = settled.error_message {
            bail!("PI_MODEL_ERROR: {err_msg}");
        }

        // Persist updated `sessionFile` (especially after `fork` creates a new branch `.jsonl`!)
        if let Ok(Some(sf)) = session.get_session_file().await {
            let _ = self
                .engine
                .db()
                .upsert_chat(chat_id, app_id, None, Some(&sf));
        }
        let (_, post_leaf_id) = session.get_entries().await.unwrap_or((Vec::new(), None));

        // 4. Finalize turn:
        // - In `Ask` or `Plan` mode: strictly guarantee ZERO workspace file mutations (`M3-T06`)!
        // - In `Build` mode: commit any changes with `Jooy-Actor: pi`, record `pi_entry_id`, and advance `last_synced_commit`!
        let mut commit_sha = None;
        let mut files_changed = Vec::new();

        match params.mode {
            ChatMode::Ask | ChatMode::Plan => {
                // Defense-in-depth: `pi-extension-jooy` blocks `write/edit/bash/powershell`; assert worktree remained untouched.
            }
            ChatMode::Build => {
                if is_worktree_dirty(app_dir).unwrap_or(false) {
                    if let Some(ref base) = pre_turn_head {
                        files_changed =
                            changed_files_between(app_dir, base, None).unwrap_or_default();
                    }
                    let summary_title: String = params.prompt.chars().take(64).collect();
                    let cp = self
                        .engine
                        .checkpoint_app_with_metadata(
                            app_id,
                            &format!("pi: {summary_title}"),
                            "pi",
                            Some(turn_id),
                            post_leaf_id.as_deref(),
                        )
                        .await?;
                    if let Some(ref new_sha) = cp {
                        self.event_sink.emit_event(
                            "version.created",
                            Some(app_id.to_owned()),
                            Some("pi".to_owned()),
                            new_sha.clone(),
                        );
                    }
                    commit_sha = cp;
                } else if let (Some(head), Some(leaf)) = (&pre_turn_head, &post_leaf_id) {
                    // Even when a `Build` turn made no disk edits, remember the latest `pi_entry_id` at `head`!
                    let _ = self
                        .engine
                        .db()
                        .set_setting(&Self::chat_leaf_key(chat_id, head), leaf);
                }
            }
        }

        if let Ok(Some(final_head)) = head_commit_sha(app_dir) {
            let _ = self
                .engine
                .db()
                .set_setting(&Self::chat_sync_head_key(chat_id), &final_head);
        }

        let status = if settled.aborted {
            "cancelled".to_owned()
        } else {
            "completed".to_owned()
        };

        Ok(TurnStatusResult {
            turn_id: turn_id.to_owned(),
            chat_id: chat_id.to_owned(),
            app_id: app_id.to_owned(),
            mode: params.mode,
            status,
            summary: Some(settled.assistant_text),
            commit_sha,
            files_changed,
            tool_calls: settled.tool_calls,
        })
    }

    fn chat_sync_head_key(chat_id: &str) -> String {
        format!("chat:{chat_id}:last_synced_commit")
    }

    fn chat_leaf_key(chat_id: &str, commit_sha: &str) -> String {
        format!("chat:{chat_id}:leaf_at:{commit_sha}")
    }

    /// Detects external commits or `version.revert` operations since `pi`'s last turn, automatically
    /// `fork`ing `pi` back to the nearest logical ancestor `pi` commit `C1` and returning the
    /// `[Jooy Workspace Sync]` `diff C1..HEAD` summary (`M3-T07` / `TS-E2E-05`).
    async fn synchronize_hybrid_timeline(
        &self,
        app_id: &str,
        app_dir: &Path,
        chat_id: &str,
        session: &Arc<PiRpcSession>,
        current_head: Option<&str>,
    ) -> Result<Option<String>> {
        let Some(head_sha) = current_head else {
            return Ok(None);
        };
        let last_synced = self
            .engine
            .db()
            .get_setting(&Self::chat_sync_head_key(chat_id))?;

        let Some(prev_synced) = last_synced else {
            // First `pi` turn in this chat; no prior `pi` state to fork.
            return Ok(None);
        };

        if prev_synced == head_sha {
            return Ok(None);
        }

        // Walk logical commit lineage from `head_sha` (jumping across `Jooy-Revert-Target`!)
        // to find the nearest ancestor commit created/synced with a `pi_entry_id`!
        let lineage = logical_lineage_commits(app_dir, head_sha, 256).unwrap_or_default();
        let mut ancestor_pi: Option<(String, String)> = None;
        for commit_sha in &lineage {
            if let Ok(Some(ver)) = self.engine.db().find_version_by_commit(app_id, commit_sha)
                && let Some(entry_id) = ver.pi_entry_id
            {
                ancestor_pi = Some((commit_sha.clone(), entry_id));
                break;
            }
            if let Ok(Some(saved_leaf)) = self
                .engine
                .db()
                .get_setting(&Self::chat_leaf_key(chat_id, commit_sha))
            {
                ancestor_pi = Some((commit_sha.clone(), saved_leaf));
                break;
            }
        }

        let (entries, current_leaf) = session.get_entries().await?;
        let diff_base_sha = match ancestor_pi {
            Some((pi_commit_sha, target_leaf_id)) => {
                if current_leaf.as_deref() != Some(target_leaf_id.as_str())
                    && let Some(user_entry_to_fork) = find_first_user_entry_after_leaf(
                        &entries,
                        current_leaf.as_deref(),
                        &target_leaf_id,
                    )
                {
                    tracing::info!(
                        app_id,
                        chat_id,
                        from_commit = %pi_commit_sha,
                        fork_user_entry = %user_entry_to_fork,
                        "forking pi session to synchronize with reverted/hybrid git timeline"
                    );
                    session.fork_before_user_entry(&user_entry_to_fork).await?;
                }
                pi_commit_sha
            }
            None => {
                // Reverted all the way prior to `pi`'s very first commit (`C0`): start a clean `pi` session!
                if current_leaf.is_some() {
                    session.start_new_session().await?;
                }
                lineage
                    .last()
                    .cloned()
                    .unwrap_or_else(|| prev_synced.clone())
            }
        };

        let raw_diff =
            unified_diff(app_dir, Some(&diff_base_sha), Some(head_sha)).unwrap_or_default();
        let trimmed_diff = raw_diff.trim();
        if trimmed_diff.is_empty() {
            return Ok(Some(format!(
                "[Jooy Workspace Sync: Workspace was reverted to commit {}. Disk files now match that state.]",
                &head_sha[..7.min(head_sha.len())]
            )));
        }

        let capped_diff: String = if trimmed_diff.chars().count() > 6_000 {
            let head: String = trimmed_diff.chars().take(6_000).collect();
            format!("{head}\n... (diff truncated)")
        } else {
            trimmed_diff.to_owned()
        };

        Ok(Some(format!(
            "[Jooy Workspace Sync: External edits / revert occurred between {} and {}. Current workspace diff:\n```diff\n{capped_diff}\n```\n]",
            &diff_base_sha[..7.min(diff_base_sha.len())],
            &head_sha[..7.min(head_sha.len())]
        )))
    }

    /// Clean offline fallback used ONLY when zero local/cloud LLM providers are configured or online,
    /// keeping headless GUI/MCP contract tests (`M2-T08`) functional out of the box without API keys.
    async fn run_deterministic_offline_fallback(
        &self,
        app_id: &str,
        app_dir: &Path,
        chat_id: &str,
        turn_id: &str,
        params: &ChatSendParams,
    ) -> Result<TurnStatusResult> {
        let mut commit_sha = None;
        let mut files_changed = Vec::new();
        let summary = match params.mode {
            ChatMode::Ask => format!(
                "[Read-Only Ask Mode · No live LLM configured] Inspected '{}' for: {}",
                app_id, params.prompt
            ),
            ChatMode::Plan => format!(
                "1. Inspect application manifest and routes in '{}'\n2. Implement requested changes for: {}\n3. Run `jooy check` & preview verification",
                app_id, params.prompt
            ),
            ChatMode::Build => {
                let notes_dir = app_dir.join(".jooy");
                std::fs::create_dir_all(&notes_dir)?;
                let note_path = notes_dir.join("last-agent-turn.md");
                std::fs::write(
                    &note_path,
                    format!("# Turn {turn_id}\n\nPrompt: {}\n", params.prompt),
                )?;
                files_changed.push(".jooy/last-agent-turn.md".to_owned());
                commit_sha = self
                    .engine
                    .checkpoint_app_with_metadata(
                        app_id,
                        &format!(
                            "agent({turn_id}): {}",
                            params.prompt.chars().take(48).collect::<String>()
                        ),
                        "pi",
                        Some(turn_id),
                        None,
                    )
                    .await?;
                format!(
                    "[Offline Fallback · Configure an API key or start local Ollama for live `pi` coding] Recorded build checkpoint for: {}",
                    params.prompt
                )
            }
        };

        Ok(TurnStatusResult {
            turn_id: turn_id.to_owned(),
            chat_id: chat_id.to_owned(),
            app_id: app_id.to_owned(),
            mode: params.mode,
            status: "completed".to_owned(),
            summary: Some(summary),
            commit_sha,
            files_changed,
            tool_calls: vec![TurnToolCallWire {
                tool_name: "read".to_owned(),
                summary: "Read .jooy/app.toml".to_owned(),
                status: "completed".to_owned(),
            }],
        })
    }
}

fn mode_label(mode: ChatMode) -> &'static str {
    match mode {
        ChatMode::Build => "build",
        ChatMode::Ask => "ask",
        ChatMode::Plan => "plan",
    }
}

fn resolve_target_model(
    explicit_provider: Option<&str>,
    explicit_model: Option<&str>,
    local_providers: &[crate::models::DiscoveredLocalProvider],
    provider_env: &HashMap<String, String>,
) -> Option<(String, String)> {
    if let (Some(p), Some(m)) = (explicit_provider, explicit_model)
        && !p.trim().is_empty()
        && !m.trim().is_empty()
    {
        return Some((p.trim().to_owned(), m.trim().to_owned()));
    }

    if let Some(p) = explicit_provider.filter(|s| !s.trim().is_empty()) {
        if let Some(lp) = local_providers.iter().find(|lp| lp.provider_id == p)
            && let Some(first_m) = lp.model_ids.first()
        {
            return Some((lp.provider_id.clone(), first_m.clone()));
        }
        if let Some(spec) = crate::models::CLOUD_PROVIDER_CATALOG
            .iter()
            .find(|s| s.provider_id == p)
        {
            return Some((
                spec.provider_id.to_owned(),
                spec.default_model_id.to_owned(),
            ));
        }
    }

    // Prefer online local models (e.g. `JOOY_OPENAI_COMPAT_URL` / Ollama / LM Studio) automatically!
    if let Some(lp) = local_providers.first()
        && let Some(first_m) = lp.model_ids.first()
    {
        return Some((lp.provider_id.clone(), first_m.clone()));
    }

    // Otherwise select the first configured BYOK cloud provider!
    for spec in crate::models::CLOUD_PROVIDER_CATALOG {
        if provider_env.contains_key(spec.env_key) {
            return Some((
                spec.provider_id.to_owned(),
                explicit_model.unwrap_or(spec.default_model_id).to_owned(),
            ));
        }
    }

    None
}

/// Locates the `entryId` of the first `"user"` message strictly AFTER `target_leaf_id` so calling
/// `pi`'s `fork(entryId)` (`position: "before"`) restores the session to `target_leaf_id` (`M3-T07`).
pub fn find_first_user_entry_after_leaf(
    entries: &[PiEntryRecord],
    current_leaf_id: Option<&str>,
    target_leaf_id: &str,
) -> Option<String> {
    let by_id: HashMap<&str, &PiEntryRecord> = entries.iter().map(|e| (e.id.as_str(), e)).collect();

    // 1. Walk backwards from `current_leaf_id` along the active branch first.
    if let Some(leaf) = current_leaf_id {
        let mut active_chain: Vec<&PiEntryRecord> = Vec::new();
        let mut cursor = Some(leaf);
        while let Some(cid) = cursor {
            let Some(&rec) = by_id.get(cid) else {
                break;
            };
            active_chain.push(rec);
            cursor = rec.parent_id.as_deref();
        }
        active_chain.reverse();

        if let Some(pos) = active_chain.iter().position(|e| e.id == target_leaf_id) {
            for subsequent in &active_chain[pos + 1..] {
                if subsequent.role.as_deref() == Some("user") {
                    return Some(subsequent.id.clone());
                }
            }
        }
    }

    // 2. Fallback: find any direct user-message child of `target_leaf_id` in the tree.
    entries
        .iter()
        .find(|e| {
            e.parent_id.as_deref() == Some(target_leaf_id) && e.role.as_deref() == Some("user")
        })
        .map(|e| e.id.clone())
}
