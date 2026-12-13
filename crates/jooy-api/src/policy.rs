//! Tiered authorization policy matrix, `ConsentBroker` with disconnect/timeout circuit-breakers,
//! and real-time `DaemonEventBus` (`M2-T01` / `TS-UNIT-08` / `TS-INT-01`).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use jooy_core::db::CoreDb;
use jooy_types::{
    ClientRole, ConsentDecisionScope, DaemonEventWire, EnvProfile, PendingConsentWire,
    PolicyDecision, PolicyRuleWire, RiskLevel,
};
use tokio::sync::{broadcast, oneshot, watch};

/// Real-time in-process broadcast bus feeding GUI activity streams, HTTP `/events` SSE,
/// and `jooy-mcp` resource subscriptions (`TS-E2E-03` / `TS-E2E-04`).
#[derive(Clone)]
pub struct DaemonEventBus {
    tx: broadcast::Sender<DaemonEventWire>,
}

impl Default for DaemonEventBus {
    fn default() -> Self {
        Self::new()
    }
}

impl DaemonEventBus {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { tx }
    }

    pub fn emit(
        &self,
        event_type: impl Into<String>,
        app_id: Option<String>,
        client_name: Option<String>,
        detail: impl Into<String>,
    ) {
        let _ = self.tx.send(DaemonEventWire {
            event_type: event_type.into(),
            app_id,
            client_name,
            detail: detail.into(),
            timestamp_ms: now_ms_f64(),
        });
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DaemonEventWire> {
        self.tx.subscribe()
    }
}

/// Evaluates `(verified_role, client_name, command_name, risk, env_profile) -> PolicyDecision` (`TS-UNIT-08`).
#[derive(Clone)]
pub struct PolicyEngine {
    db: CoreDb,
    /// Ephemeral session-scoped `AllowSession` grants `(client_name, command_name, profile_str)`.
    session_allows: Arc<Mutex<HashSet<(String, String, String)>>>,
}

impl PolicyEngine {
    pub fn new(db: CoreDb) -> Self {
        Self {
            db,
            session_allows: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    pub fn evaluate(
        &self,
        role: ClientRole,
        client_name: &str,
        command_name: &str,
        risk: RiskLevel,
        profile: EnvProfile,
    ) -> PolicyDecision {
        // Hard anti-recursion rule (`05-security-model.md` §1 / `M3-T02`):
        // Built-in `pi` session tokens MUST NEVER recursively invoke `chat.send` or `app.delete`!
        if role == ClientRole::PiSession && matches!(command_name, "chat.send" | "app.delete") {
            return PolicyDecision::Deny;
        }

        let role_key = role_str(role);
        let profile_key = profile_str(profile);

        // 1. Check persisted rules in SQLite `policy_rules` first (allows explicit `deny` overrides too)
        let raw_decision = if let Ok(Some(saved)) =
            self.db
                .find_policy_decision(role_key, client_name, command_name, profile_key)
        {
            parse_decision(&saved).unwrap_or_else(|| default_matrix(role, risk))
        } else if self.session_allows.lock().unwrap().contains(&(
            client_name.to_owned(),
            command_name.to_owned(),
            profile_key.to_owned(),
        )) {
            PolicyDecision::Allow
        } else {
            default_matrix(role, risk)
        };

        // HARD SAFETY CEILING (`05-security-model.md` §2 / `TS-UNIT-08`):
        // `X-live` operations (production deploy, live payment/DB mutations) MUST NEVER be auto-allowed
        // even if a wildcard `*` rule or persisted config set `allow`!
        if risk == RiskLevel::ExternalLive && raw_decision == PolicyDecision::Allow {
            PolicyDecision::Ask
        } else {
            raw_decision
        }
    }

    pub fn grant_session_allow(&self, client_name: &str, command_name: &str, profile: EnvProfile) {
        self.session_allows.lock().unwrap().insert((
            client_name.to_owned(),
            command_name.to_owned(),
            profile_str(profile).to_owned(),
        ));
    }

    pub fn set_rule(
        &self,
        role: Option<&str>,
        client_name: &str,
        command_name: &str,
        profile: EnvProfile,
        decision: PolicyDecision,
        risk_hint: Option<RiskLevel>,
    ) -> Result<PolicyDecision> {
        let r_str = role.unwrap_or("*");
        let p_str = profile_str(profile);
        let d_str = decision_str(decision);
        self.db
            .upsert_policy_rule(r_str, client_name, command_name, p_str, d_str)?;

        let effective =
            if risk_hint == Some(RiskLevel::ExternalLive) && decision == PolicyDecision::Allow {
                PolicyDecision::Ask
            } else {
                decision
            };
        Ok(effective)
    }

    pub fn list_rules(&self) -> Result<Vec<PolicyRuleWire>> {
        let rows = self.db.list_policy_rules()?;
        Ok(rows
            .into_iter()
            .map(|r| PolicyRuleWire {
                role: r.role,
                client_name: r.client_name,
                tool_name: r.tool_name,
                env_profile: r.env_profile,
                decision: parse_decision(&r.decision).unwrap_or(PolicyDecision::Ask),
                updated_at_ms: r.updated_at_ms as f64,
            })
            .collect())
    }

    pub fn reset_rules(&self) -> Result<u32> {
        self.session_allows.lock().unwrap().clear();
        Ok(self.db.reset_policy_rules()? as u32)
    }
}

fn default_matrix(role: ClientRole, risk: RiskLevel) -> PolicyDecision {
    match role {
        ClientRole::Gui => match risk {
            RiskLevel::ExternalLive => PolicyDecision::Ask,
            _ => PolicyDecision::Allow,
        },
        ClientRole::Cli => match risk {
            RiskLevel::ExternalLive => PolicyDecision::Ask,
            _ => PolicyDecision::Allow,
        },
        ClientRole::Mcp | ClientRole::PiSession | ClientRole::HttpScoped => match risk {
            RiskLevel::Read | RiskLevel::Write => PolicyDecision::Allow,
            RiskLevel::Destructive | RiskLevel::ExternalSandbox | RiskLevel::ExternalLive => {
                PolicyDecision::Ask
            }
        },
    }
}

pub fn role_str(role: ClientRole) -> &'static str {
    match role {
        ClientRole::Gui => "gui",
        ClientRole::Cli => "cli",
        ClientRole::Mcp => "mcp",
        ClientRole::PiSession => "pi_session",
        ClientRole::HttpScoped => "http_scoped",
    }
}

pub fn profile_str(profile: EnvProfile) -> &'static str {
    match profile {
        EnvProfile::Sandbox => "sandbox",
        EnvProfile::Live => "live",
    }
}

fn decision_str(d: PolicyDecision) -> &'static str {
    match d {
        PolicyDecision::Allow => "allow",
        PolicyDecision::Ask => "ask",
        PolicyDecision::Deny => "deny",
    }
}

fn parse_decision(s: &str) -> Option<PolicyDecision> {
    match s {
        "allow" => Some(PolicyDecision::Allow),
        "ask" => Some(PolicyDecision::Ask),
        "deny" => Some(PolicyDecision::Deny),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsentDenialReason {
    ExplicitlyDenied,
    NoOnlineApproverTimeout,
    HumanApprovalTimeout,
}

struct PendingEntry {
    wire: PendingConsentWire,
    tx: oneshot::Sender<ConsentDecisionScope>,
}

/// Interactive approval broker with dual circuit-breakers (`M2-T01` / `TS-UNIT-08` / `TS-INT-12`):
/// - `no_approver_timeout` (default 5s): trips immediately after grace window if 0 privileged GUI sessions
///   are connected (including when GUI closes mid-approval!).
/// - `human_timeout` (default 120s): prevents unbounded waits even when GUI is open.
#[derive(Clone)]
pub struct ConsentBroker {
    policy: PolicyEngine,
    events: DaemonEventBus,
    next_seq: Arc<AtomicU64>,
    online_gui_sessions: Arc<AtomicUsize>,
    gui_count_tx: watch::Sender<usize>,
    pending: Arc<Mutex<HashMap<String, PendingEntry>>>,
    pub no_approver_timeout: Duration,
    pub human_timeout: Duration,
}

pub struct GuiApproverGuard {
    online_gui_sessions: Arc<AtomicUsize>,
    gui_count_tx: watch::Sender<usize>,
}

impl Drop for GuiApproverGuard {
    fn drop(&mut self) {
        let prev = self.online_gui_sessions.fetch_sub(1, Ordering::SeqCst);
        let _ = self.gui_count_tx.send(prev.saturating_sub(1));
    }
}

impl ConsentBroker {
    pub fn new(policy: PolicyEngine, events: DaemonEventBus) -> Self {
        Self::with_timeouts(
            policy,
            events,
            Duration::from_secs(5),
            Duration::from_secs(120),
        )
    }

    pub fn with_timeouts(
        policy: PolicyEngine,
        events: DaemonEventBus,
        no_approver_timeout: Duration,
        human_timeout: Duration,
    ) -> Self {
        let (gui_count_tx, _) = watch::channel(0usize);
        Self {
            policy,
            events,
            next_seq: Arc::new(AtomicU64::new(1)),
            online_gui_sessions: Arc::new(AtomicUsize::new(0)),
            gui_count_tx,
            pending: Arc::new(Mutex::new(HashMap::new())),
            no_approver_timeout,
            human_timeout,
        }
    }

    /// Registers an active privileged `ClientRole::Gui` connection as an online human approver.
    /// Dropping the returned guard automatically notifies pending waits so disconnected GUIs trip within 5s!
    pub fn register_gui_approver(&self) -> GuiApproverGuard {
        let prev = self.online_gui_sessions.fetch_add(1, Ordering::SeqCst);
        let _ = self.gui_count_tx.send(prev + 1);
        GuiApproverGuard {
            online_gui_sessions: Arc::clone(&self.online_gui_sessions),
            gui_count_tx: self.gui_count_tx.clone(),
        }
    }

    pub fn list_pending(&self) -> Vec<PendingConsentWire> {
        let guard = self.pending.lock().unwrap();
        let mut list: Vec<PendingConsentWire> = guard.values().map(|e| e.wire.clone()).collect();
        list.sort_by(|a, b| a.request_id.cmp(&b.request_id));
        list
    }

    pub fn respond(&self, request_id: &str, scope: ConsentDecisionScope) -> bool {
        let entry_opt = self.pending.lock().unwrap().remove(request_id);
        let Some(entry) = entry_opt else {
            return false;
        };
        match scope {
            ConsentDecisionScope::AllowSession if entry.wire.risk != RiskLevel::ExternalLive => {
                self.policy.grant_session_allow(
                    &entry.wire.client_name,
                    &entry.wire.tool_name,
                    entry.wire.profile,
                );
            }
            ConsentDecisionScope::AllowAlways if entry.wire.risk != RiskLevel::ExternalLive => {
                let _ = self.policy.set_rule(
                    Some(role_str(entry.wire.client_role)),
                    &entry.wire.client_name,
                    &entry.wire.tool_name,
                    entry.wire.profile,
                    PolicyDecision::Allow,
                    Some(entry.wire.risk),
                );
            }
            _ => {}
        }
        let _ = entry.tx.send(scope);
        true
    }

    pub async fn request_approval(
        &self,
        client_role: ClientRole,
        client_name: &str,
        tool_name: &str,
        risk: RiskLevel,
        profile: EnvProfile,
        summary: String,
    ) -> std::result::Result<ConsentDecisionScope, ConsentDenialReason> {
        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed);
        let request_id = format!("consent_{seq}");
        let wire = PendingConsentWire {
            request_id: request_id.clone(),
            client_role,
            client_name: client_name.to_owned(),
            tool_name: tool_name.to_owned(),
            risk,
            profile,
            summary: summary.clone(),
            created_at_ms: now_ms_f64(),
        };

        let (tx, mut rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(request_id.clone(), PendingEntry { wire, tx });

        self.events.emit(
            "consent.requested",
            None,
            Some(client_name.to_owned()),
            format!("{request_id}: {tool_name} ({summary})"),
        );

        let mut gui_rx = self.gui_count_tx.subscribe();
        let human_sleep = tokio::time::sleep(self.human_timeout);
        tokio::pin!(human_sleep);

        let no_approver_dur = self.no_approver_timeout;

        let outcome = loop {
            let gui_online = *gui_rx.borrow() > 0;
            if gui_online {
                tokio::select! {
                    res = &mut rx => {
                        break match res {
                            Ok(ConsentDecisionScope::Deny) | Err(_) => Err(ConsentDenialReason::ExplicitlyDenied),
                            Ok(approved) => Ok(approved),
                        };
                    }
                    () = &mut human_sleep => {
                        break Err(ConsentDenialReason::HumanApprovalTimeout);
                    }
                    changed = gui_rx.changed() => {
                        if changed.is_err() {
                            break Err(ConsentDenialReason::NoOnlineApproverTimeout);
                        }
                    }
                }
            } else {
                // 0 privileged GUI sessions online -> arm 5-second disconnect/no-approver circuit breaker!
                tokio::select! {
                    res = &mut rx => {
                        break match res {
                            Ok(ConsentDecisionScope::Deny) | Err(_) => Err(ConsentDenialReason::ExplicitlyDenied),
                            Ok(approved) => Ok(approved),
                        };
                    }
                    () = tokio::time::sleep(no_approver_dur) => {
                        break Err(ConsentDenialReason::NoOnlineApproverTimeout);
                    }
                    () = &mut human_sleep => {
                        break Err(ConsentDenialReason::HumanApprovalTimeout);
                    }
                    changed = gui_rx.changed() => {
                        if changed.is_err() {
                            break Err(ConsentDenialReason::NoOnlineApproverTimeout);
                        }
                    }
                }
            }
        };

        self.pending.lock().unwrap().remove(&request_id);
        outcome
    }
}

fn now_ms_f64() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_unit_08_policy_matrix_clamps_x_live_even_with_wildcard_allow_and_blocks_pi_recursion() {
        let tmp = tempfile::tempdir().unwrap();
        let db = CoreDb::open(&tmp.path().join("policy.sqlite")).unwrap();
        let engine = PolicyEngine::new(db);

        // 1. Default matrix for MCP client
        assert_eq!(
            engine.evaluate(
                ClientRole::Mcp,
                "claude-code",
                "apps.list",
                RiskLevel::Read,
                EnvProfile::Sandbox
            ),
            PolicyDecision::Allow
        );
        assert_eq!(
            engine.evaluate(
                ClientRole::Mcp,
                "claude-code",
                "app.run",
                RiskLevel::Write,
                EnvProfile::Sandbox
            ),
            PolicyDecision::Allow
        );
        assert_eq!(
            engine.evaluate(
                ClientRole::Mcp,
                "claude-code",
                "app.delete",
                RiskLevel::Destructive,
                EnvProfile::Sandbox
            ),
            PolicyDecision::Ask
        );

        // 2. Wildcard `allow` works for `Destructive` (`version.revert`), EXCEPT `X-live` MUST still clamp to `Ask`!
        engine
            .set_rule(
                Some("*"),
                "*",
                "*",
                EnvProfile::Live,
                PolicyDecision::Allow,
                None,
            )
            .unwrap();
        assert_eq!(
            engine.evaluate(
                ClientRole::Mcp,
                "claude-code",
                "version.revert",
                RiskLevel::Destructive,
                EnvProfile::Live
            ),
            PolicyDecision::Allow
        );
        assert_eq!(
            engine.evaluate(
                ClientRole::Mcp,
                "claude-code",
                "deploy.run",
                RiskLevel::ExternalLive,
                EnvProfile::Live
            ),
            PolicyDecision::Ask,
            "X-live MUST enforce hard Ask ceiling even when wildcard Allow is persisted!"
        );

        // 3. `PiSession` anti-recursion guard blocks `chat.send` and `app.delete` unconditionally
        assert_eq!(
            engine.evaluate(
                ClientRole::PiSession,
                "pi",
                "chat.send",
                RiskLevel::Write,
                EnvProfile::Sandbox
            ),
            PolicyDecision::Deny
        );
    }

    #[tokio::test]
    async fn ts_unit_08_consent_broker_trips_circuit_breaker_on_missing_or_disconnected_gui_and_resolves_approval()
     {
        let tmp = tempfile::tempdir().unwrap();
        let db = CoreDb::open(&tmp.path().join("consent.sqlite")).unwrap();
        let policy = PolicyEngine::new(db);
        let events = DaemonEventBus::new();
        let broker = ConsentBroker::with_timeouts(
            policy.clone(),
            events,
            Duration::from_millis(80),
            Duration::from_secs(5),
        );

        // Case A: No GUI online -> trips circuit breaker in ~80ms (zero hang!)
        let res_no_gui = broker
            .request_approval(
                ClientRole::Mcp,
                "codex",
                "app.delete",
                RiskLevel::Destructive,
                EnvProfile::Sandbox,
                "purge shop".to_owned(),
            )
            .await;
        assert_eq!(
            res_no_gui,
            Err(ConsentDenialReason::NoOnlineApproverTimeout)
        );

        // Case B: GUI is online, then user closes GUI window mid-approval -> trips within 80ms after disconnect!
        let gui_guard = broker.register_gui_approver();
        let broker_b = broker.clone();
        let wait_task = tokio::spawn(async move {
            broker_b
                .request_approval(
                    ClientRole::PiSession,
                    "pi",
                    "version.revert",
                    RiskLevel::Destructive,
                    EnvProfile::Sandbox,
                    "revert to c1".to_owned(),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert_eq!(broker.list_pending().len(), 1);
        drop(gui_guard); // Simulate sudden GUI window close!
        let disconnected_res = wait_task.await.unwrap();
        assert_eq!(
            disconnected_res,
            Err(ConsentDenialReason::NoOnlineApproverTimeout)
        );

        // Case C: GUI online & approves `AllowSession` -> resolves immediately and caches session grant
        let _gui_guard2 = broker.register_gui_approver();
        let broker_c = broker.clone();
        let approve_task = tokio::spawn(async move {
            broker_c
                .request_approval(
                    ClientRole::Mcp,
                    "claude-code",
                    "version.revert",
                    RiskLevel::Destructive,
                    EnvProfile::Sandbox,
                    "revert to initial".to_owned(),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(25)).await;
        let pending = broker.list_pending();
        assert_eq!(pending.len(), 1);
        assert!(broker.respond(&pending[0].request_id, ConsentDecisionScope::AllowSession));
        assert_eq!(
            approve_task.await.unwrap(),
            Ok(ConsentDecisionScope::AllowSession)
        );
        assert_eq!(
            policy.evaluate(
                ClientRole::Mcp,
                "claude-code",
                "version.revert",
                RiskLevel::Destructive,
                EnvProfile::Sandbox
            ),
            PolicyDecision::Allow
        );
    }
}
