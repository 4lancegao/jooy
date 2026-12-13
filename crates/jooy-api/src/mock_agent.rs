//! Deterministic `FakeAgentHost` protocol stub (`M2-T08`).
//!
//! Unblocks M4 Tauri Desktop GUI and M2 MCP `chat_send` / `turn_*` / `models_list`
//! integration testing with zero external LLM API calls, before M3 replaces this stub
//! with the live `@earendil-works/pi-coding-agent` RPC process pool.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use jooy_core::CoreEngine;
use jooy_types::{
    ChatMode, ChatSendParams, ChatSummaryWire, ModelInfoWire, TurnStatusResult, TurnToolCallWire,
};

use crate::policy::DaemonEventBus;

#[derive(Clone)]
pub struct FakeAgentHost {
    next_seq: Arc<AtomicU64>,
    chats: Arc<Mutex<Vec<ChatSummaryWire>>>,
    turns: Arc<Mutex<HashMap<String, TurnStatusResult>>>,
}

impl Default for FakeAgentHost {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeAgentHost {
    pub fn new() -> Self {
        Self {
            next_seq: Arc::new(AtomicU64::new(1)),
            chats: Arc::new(Mutex::new(Vec::new())),
            turns: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn list_models(&self) -> Vec<ModelInfoWire> {
        vec![
            ModelInfoWire {
                id: "ollama/qwen2.5-coder:32b".to_owned(),
                provider: "ollama".to_owned(),
                display_name: "Qwen 2.5 Coder 32B (Local Ollama)".to_owned(),
                source: "local_discovery".to_owned(),
                available: true,
            },
            ModelInfoWire {
                id: "anthropic/claude-sonnet-4-5".to_owned(),
                provider: "anthropic".to_owned(),
                display_name: "Claude Sonnet 4.5 (BYOK / pi)".to_owned(),
                source: "byok".to_owned(),
                available: true,
            },
            ModelInfoWire {
                id: "openai/gpt-5-codex".to_owned(),
                provider: "openai".to_owned(),
                display_name: "GPT-5 Codex (BYOK / pi)".to_owned(),
                source: "byok".to_owned(),
                available: true,
            },
        ]
    }

    pub fn list_chats(&self, app_id: &str) -> Vec<ChatSummaryWire> {
        self.chats
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.app_id == app_id)
            .cloned()
            .collect()
    }

    pub async fn send_chat(
        &self,
        engine: &CoreEngine,
        events: &DaemonEventBus,
        params: ChatSendParams,
    ) -> Result<TurnStatusResult> {
        let (rec, _) = engine.resolve_app(&params.app_id).await?;
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let chat_id = params
            .chat_id
            .clone()
            .unwrap_or_else(|| format!("chat_{seq}"));
        let turn_id = format!("turn_{seq}");

        {
            let mut chats_guard = self.chats.lock().unwrap();
            if !chats_guard.iter().any(|c| c.id == chat_id) {
                chats_guard.push(ChatSummaryWire {
                    id: chat_id.clone(),
                    app_id: rec.id.clone(),
                    title: params.prompt.chars().take(48).collect(),
                    created_at_ms: now_ms_f64(),
                });
            }
        }

        events.emit(
            "turn.started",
            Some(rec.id.clone()),
            Some("pi-stub".to_owned()),
            format!("{turn_id}: {}", params.prompt),
        );

        let mut files_changed = Vec::new();
        let mut commit_sha = None;
        let tool_calls = match params.mode {
            ChatMode::Ask | ChatMode::Plan => {
                // Contract invariant (`M3-T06`): `ask` and `plan` modes NEVER mutate workspace files!
                vec![TurnToolCallWire {
                    tool_name: "preview_snapshot".to_owned(),
                    summary: "Inspected semantic DOM snapshot (read-only)".to_owned(),
                    status: "ok".to_owned(),
                }]
            }
            ChatMode::Build => {
                // Pre-turn dirty workspace protection (`P0-4`): auto-save any uncommitted manual edits first!
                let app_dir = Path::new(&rec.path);
                let _ = jooy_core::vcs::autosave_if_dirty(app_dir, "pre-agent-turn");

                let note_rel = ".jooy/last-agent-turn.md";
                let note_abs = app_dir.join(note_rel);
                if let Some(parent) = note_abs.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(
                    &note_abs,
                    format!("# Agent Turn {turn_id}\n\nPrompt: {}\n", params.prompt),
                )?;
                files_changed.push(note_rel.to_owned());

                commit_sha = engine
                    .checkpoint_app(
                        &rec.id,
                        &format!("pi: {}", params.prompt.chars().take(60).collect::<String>()),
                        "pi",
                    )
                    .await?;
                if let Some(ref sha) = commit_sha {
                    events.emit(
                        "version.created",
                        Some(rec.id.clone()),
                        Some("pi".to_owned()),
                        sha.clone(),
                    );
                }
                vec![
                    TurnToolCallWire {
                        tool_name: "file_write".to_owned(),
                        summary: format!("Updated {note_rel}"),
                        status: "ok".to_owned(),
                    },
                    TurnToolCallWire {
                        tool_name: "problems_check".to_owned(),
                        summary: "Verified 0 compile/secret errors".to_owned(),
                        status: "ok".to_owned(),
                    },
                ]
            }
        };

        let result = TurnStatusResult {
            turn_id: turn_id.clone(),
            chat_id,
            app_id: rec.id.clone(),
            mode: params.mode,
            status: "completed".to_owned(),
            summary: Some(format!(
                "[FakeAgentHost {:?}] Processed: {}",
                params.mode, params.prompt
            )),
            commit_sha,
            files_changed,
            tool_calls,
        };

        self.turns
            .lock()
            .unwrap()
            .insert(turn_id.clone(), result.clone());
        events.emit(
            "turn.completed",
            Some(rec.id),
            Some("pi-stub".to_owned()),
            turn_id,
        );
        Ok(result)
    }

    pub fn turn_status(&self, turn_id: &str) -> Result<TurnStatusResult> {
        self.turns
            .lock()
            .unwrap()
            .get(turn_id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("TURN_NOT_FOUND: turn '{turn_id}' not found"))
    }

    pub fn cancel_turn(&self, turn_id: &str) -> Result<bool> {
        let mut guard = self.turns.lock().unwrap();
        let Some(turn) = guard.get_mut(turn_id) else {
            bail!("TURN_NOT_FOUND: turn '{turn_id}' not found");
        };
        turn.status = "cancelled".to_owned();
        Ok(true)
    }
}

fn now_ms_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}
