//! SQLite storage engine (`M1-T03` / `TS-INT-04`) backed by vendored `rusqlite` in WAL mode.
//! Includes schema reservations for multi-service state, `state_snapshot_ref`, and `pi_entry_id`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

const MIGRATION_V1_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY NOT NULL,
    applied_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS apps (
    id TEXT PRIMARY KEY NOT NULL,
    slug TEXT UNIQUE NOT NULL,
    name TEXT NOT NULL,
    path TEXT UNIQUE NOT NULL,
    template TEXT NOT NULL,
    pack TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS versions (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    app_id TEXT NOT NULL,
    commit_hash TEXT NOT NULL,
    actor TEXT NOT NULL,
    turn_id TEXT,
    message TEXT NOT NULL,
    state_snapshot_ref TEXT,
    pi_entry_id TEXT,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY(app_id) REFERENCES apps(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_versions_app_id ON versions(app_id, id DESC);

CREATE TABLE IF NOT EXISTS chats (
    id TEXT PRIMARY KEY NOT NULL,
    app_id TEXT NOT NULL,
    title TEXT,
    pi_session_file TEXT,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY(app_id) REFERENCES apps(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS turns (
    id TEXT PRIMARY KEY NOT NULL,
    chat_id TEXT NOT NULL,
    app_id TEXT NOT NULL,
    mode TEXT NOT NULL,
    provider TEXT,
    model TEXT,
    status TEXT NOT NULL,
    commit_hash TEXT,
    tokens_used INTEGER,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY(app_id) REFERENCES apps(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS policy_rules (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    role TEXT NOT NULL,
    client_name TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    env_profile TEXT NOT NULL,
    decision TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE(role, client_name, tool_name, env_profile)
);

CREATE TABLE IF NOT EXISTS audit_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    client_role TEXT NOT NULL,
    client_name TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    env_profile TEXT NOT NULL,
    params_redacted TEXT NOT NULL,
    outcome TEXT NOT NULL,
    commit_hash TEXT,
    created_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS settings (
    key TEXT PRIMARY KEY NOT NULL,
    value_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);
"#;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppRecord {
    pub id: String,
    pub slug: String,
    pub name: String,
    pub path: String,
    pub template: String,
    pub pack: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VersionRecord {
    pub id: i64,
    pub app_id: String,
    pub commit_hash: String,
    pub actor: String,
    pub turn_id: Option<String>,
    pub message: String,
    pub state_snapshot_ref: Option<String>,
    pub pi_entry_id: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyRuleRecord {
    pub role: String,
    pub client_name: String,
    pub tool_name: String,
    pub env_profile: String,
    pub decision: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatRecord {
    pub id: String,
    pub app_id: String,
    pub title: Option<String>,
    pub pi_session_file: Option<String>,
    pub created_at_ms: i64,
}

#[derive(Clone)]
pub struct CoreDb {
    db_path: PathBuf,
    conn: Arc<Mutex<Connection>>,
}

impl CoreDb {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create SQLite dir {}", parent.display()))?;
        }
        let conn = Connection::open(db_path)
            .with_context(|| format!("open SQLite database {}", db_path.display()))?;
        configure_connection(&conn)?;
        apply_migrations(&conn)?;

        Ok(Self {
            db_path: db_path.to_path_buf(),
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    pub fn path(&self) -> &Path {
        &self.db_path
    }

    /// Opens a fresh independent WAL connection to the same SQLite file (used in concurrent tests).
    pub fn open_additional_handle(&self) -> Result<Self> {
        Self::open(&self.db_path)
    }

    pub fn insert_app(&self, rec: &AppRecord) -> Result<()> {
        let guard = self.conn.lock().unwrap();
        guard.execute(
            "INSERT INTO apps (id, slug, name, path, template, pack, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                rec.id,
                rec.slug,
                rec.name,
                rec.path,
                rec.template,
                rec.pack,
                rec.created_at_ms,
                rec.updated_at_ms,
            ],
        )?;
        Ok(())
    }

    pub fn list_apps(&self) -> Result<Vec<AppRecord>> {
        let guard = self.conn.lock().unwrap();
        let mut stmt = guard.prepare(
            "SELECT id, slug, name, path, template, pack, created_at_ms, updated_at_ms
             FROM apps ORDER BY updated_at_ms DESC, slug ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(AppRecord {
                id: row.get(0)?,
                slug: row.get(1)?,
                name: row.get(2)?,
                path: row.get(3)?,
                template: row.get(4)?,
                pack: row.get(5)?,
                created_at_ms: row.get(6)?,
                updated_at_ms: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn find_app(&self, id_or_slug: &str) -> Result<Option<AppRecord>> {
        let guard = self.conn.lock().unwrap();
        guard
            .query_row(
                "SELECT id, slug, name, path, template, pack, created_at_ms, updated_at_ms
                 FROM apps WHERE id = ?1 OR slug = ?1 LIMIT 1",
                params![id_or_slug],
                |row| {
                    Ok(AppRecord {
                        id: row.get(0)?,
                        slug: row.get(1)?,
                        name: row.get(2)?,
                        path: row.get(3)?,
                        template: row.get(4)?,
                        pack: row.get(5)?,
                        created_at_ms: row.get(6)?,
                        updated_at_ms: row.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn remove_app(&self, id: &str) -> Result<bool> {
        let guard = self.conn.lock().unwrap();
        let changed = guard.execute("DELETE FROM apps WHERE id = ?1", params![id])?;
        Ok(changed > 0)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_version(
        &self,
        app_id: &str,
        commit_hash: &str,
        actor: &str,
        turn_id: Option<&str>,
        message: &str,
        state_snapshot_ref: Option<&str>,
        pi_entry_id: Option<&str>,
    ) -> Result<i64> {
        let now = now_ms();
        let guard = self.conn.lock().unwrap();
        guard.execute(
            "INSERT INTO versions (app_id, commit_hash, actor, turn_id, message, state_snapshot_ref, pi_entry_id, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                app_id,
                commit_hash,
                actor,
                turn_id,
                message,
                state_snapshot_ref,
                pi_entry_id,
                now
            ],
        )?;
        Ok(guard.last_insert_rowid())
    }

    pub fn list_versions(&self, app_id: &str) -> Result<Vec<VersionRecord>> {
        let guard = self.conn.lock().unwrap();
        let mut stmt = guard.prepare(
            "SELECT id, app_id, commit_hash, actor, turn_id, message, state_snapshot_ref, pi_entry_id, created_at_ms
             FROM versions WHERE app_id = ?1 ORDER BY id DESC",
        )?;
        let rows = stmt.query_map(params![app_id], |row| {
            Ok(VersionRecord {
                id: row.get(0)?,
                app_id: row.get(1)?,
                commit_hash: row.get(2)?,
                actor: row.get(3)?,
                turn_id: row.get(4)?,
                message: row.get(5)?,
                state_snapshot_ref: row.get(6)?,
                pi_entry_id: row.get(7)?,
                created_at_ms: row.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn find_snapshot_for_commit(
        &self,
        app_id: &str,
        commit_hash: &str,
    ) -> Result<Option<String>> {
        let guard = self.conn.lock().unwrap();
        guard
            .query_row(
                "SELECT state_snapshot_ref FROM versions
                 WHERE app_id = ?1 AND commit_hash LIKE (?2 || '%')
                 ORDER BY id DESC LIMIT 1",
                params![app_id, commit_hash],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map(|opt| opt.flatten())
            .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_audit_log(
        &self,
        client_role: &str,
        client_name: &str,
        tool_name: &str,
        env_profile: &str,
        params_redacted: &str,
        outcome: &str,
        commit_hash: Option<&str>,
    ) -> Result<()> {
        let guard = self.conn.lock().unwrap();
        guard.execute(
            "INSERT INTO audit_logs (client_role, client_name, tool_name, env_profile, params_redacted, outcome, commit_hash, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                client_role,
                client_name,
                tool_name,
                env_profile,
                params_redacted,
                outcome,
                commit_hash,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn upsert_policy_rule(
        &self,
        role: &str,
        client_name: &str,
        tool_name: &str,
        env_profile: &str,
        decision: &str,
    ) -> Result<()> {
        let guard = self.conn.lock().unwrap();
        guard.execute(
            "INSERT INTO policy_rules (role, client_name, tool_name, env_profile, decision, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(role, client_name, tool_name, env_profile)
             DO UPDATE SET decision = excluded.decision, updated_at_ms = excluded.updated_at_ms",
            params![role, client_name, tool_name, env_profile, decision, now_ms()],
        )?;
        Ok(())
    }

    pub fn find_policy_decision(
        &self,
        role: &str,
        client_name: &str,
        tool_name: &str,
        env_profile: &str,
    ) -> Result<Option<String>> {
        let guard = self.conn.lock().unwrap();
        // Match exact `(role, client_name, tool_name, env_profile)` first, then wildcard `client_name = "*"` or `tool_name = "*"`
        guard
            .query_row(
                "SELECT decision FROM policy_rules
                 WHERE (role = ?1 OR role = '*')
                   AND (client_name = ?2 OR client_name = '*')
                   AND (tool_name = ?3 OR tool_name = '*')
                   AND (env_profile = ?4 OR env_profile = '*')
                 ORDER BY
                   (role = ?1) DESC,
                   (client_name = ?2) DESC,
                   (tool_name = ?3) DESC,
                   (env_profile = ?4) DESC
                 LIMIT 1",
                params![role, client_name, tool_name, env_profile],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_policy_rules(&self) -> Result<Vec<PolicyRuleRecord>> {
        let guard = self.conn.lock().unwrap();
        let mut stmt = guard.prepare(
            "SELECT role, client_name, tool_name, env_profile, decision, updated_at_ms
             FROM policy_rules ORDER BY updated_at_ms DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PolicyRuleRecord {
                role: row.get(0)?,
                client_name: row.get(1)?,
                tool_name: row.get(2)?,
                env_profile: row.get(3)?,
                decision: row.get(4)?,
                updated_at_ms: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn reset_policy_rules(&self) -> Result<usize> {
        let guard = self.conn.lock().unwrap();
        let removed = guard.execute("DELETE FROM policy_rules", [])?;
        Ok(removed)
    }

    pub fn find_version_by_commit(
        &self,
        app_id: &str,
        commit_hash: &str,
    ) -> Result<Option<VersionRecord>> {
        let guard = self.conn.lock().unwrap();
        guard
            .query_row(
                "SELECT id, app_id, commit_hash, actor, turn_id, message, state_snapshot_ref, pi_entry_id, created_at_ms
                 FROM versions
                 WHERE app_id = ?1 AND commit_hash = ?2
                 ORDER BY id DESC LIMIT 1",
                params![app_id, commit_hash],
                |row| {
                    Ok(VersionRecord {
                        id: row.get(0)?,
                        app_id: row.get(1)?,
                        commit_hash: row.get(2)?,
                        actor: row.get(3)?,
                        turn_id: row.get(4)?,
                        message: row.get(5)?,
                        state_snapshot_ref: row.get(6)?,
                        pi_entry_id: row.get(7)?,
                        created_at_ms: row.get(8)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn upsert_chat(
        &self,
        id: &str,
        app_id: &str,
        title: Option<&str>,
        pi_session_file: Option<&str>,
    ) -> Result<()> {
        let guard = self.conn.lock().unwrap();
        guard.execute(
            "INSERT INTO chats (id, app_id, title, pi_session_file, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(id) DO UPDATE SET
               title = COALESCE(excluded.title, chats.title),
               pi_session_file = COALESCE(excluded.pi_session_file, chats.pi_session_file)",
            params![id, app_id, title, pi_session_file, now_ms()],
        )?;
        Ok(())
    }

    pub fn get_chat(&self, chat_id: &str) -> Result<Option<ChatRecord>> {
        let guard = self.conn.lock().unwrap();
        guard
            .query_row(
                "SELECT id, app_id, title, pi_session_file, created_at_ms FROM chats WHERE id = ?1",
                params![chat_id],
                |row| {
                    Ok(ChatRecord {
                        id: row.get(0)?,
                        app_id: row.get(1)?,
                        title: row.get(2)?,
                        pi_session_file: row.get(3)?,
                        created_at_ms: row.get(4)?,
                    })
                },
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn list_chats(&self, app_id: &str) -> Result<Vec<ChatRecord>> {
        let guard = self.conn.lock().unwrap();
        let mut stmt = guard.prepare(
            "SELECT id, app_id, title, pi_session_file, created_at_ms
             FROM chats WHERE app_id = ?1 ORDER BY created_at_ms DESC",
        )?;
        let rows = stmt.query_map(params![app_id], |row| {
            Ok(ChatRecord {
                id: row.get(0)?,
                app_id: row.get(1)?,
                title: row.get(2)?,
                pi_session_file: row.get(3)?,
                created_at_ms: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_turn(
        &self,
        id: &str,
        chat_id: &str,
        app_id: &str,
        mode: &str,
        provider: Option<&str>,
        model: Option<&str>,
        status: &str,
        commit_hash: Option<&str>,
        tokens_used: Option<i64>,
    ) -> Result<()> {
        let guard = self.conn.lock().unwrap();
        guard.execute(
            "INSERT OR REPLACE INTO turns (id, chat_id, app_id, mode, provider, model, status, commit_hash, tokens_used, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                id,
                chat_id,
                app_id,
                mode,
                provider,
                model,
                status,
                commit_hash,
                tokens_used,
                now_ms()
            ],
        )?;
        Ok(())
    }

    pub fn set_setting(&self, key: &str, value_json: &str) -> Result<()> {
        let guard = self.conn.lock().unwrap();
        guard.execute(
            "INSERT INTO settings (key, value_json, updated_at_ms)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
            params![key, value_json, now_ms()],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let guard = self.conn.lock().unwrap();
        guard
            .query_row(
                "SELECT value_json FROM settings WHERE key = ?1",
                params![key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(Into::into)
    }
}

/// Performs an online atomic SQLite backup (`VACUUM` / Online Backup API) from `src_db` to `dest_db`
/// safely even while `src_db` is open in WAL mode (`P1-6` / `TS-INT-06`).
pub fn atomic_sqlite_online_backup(src_db: &Path, dest_db: &Path) -> Result<()> {
    if let Some(parent) = dest_db.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let src = Connection::open(src_db)?;
    configure_connection(&src)?;
    let mut dst = Connection::open(dest_db)?;
    let backup = rusqlite::backup::Backup::new(&src, &mut dst)?;
    backup.run_to_completion(100, Duration::from_millis(5), None)?;
    Ok(())
}

fn configure_connection(conn: &Connection) -> Result<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA foreign_keys = ON;",
    )?;
    Ok(())
}

fn apply_migrations(conn: &Connection) -> Result<()> {
    conn.execute_batch(MIGRATION_V1_SQL)?;
    conn.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, applied_at_ms) VALUES (1, ?1)",
        params![now_ms()],
    )?;
    Ok(())
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ts_int_04_sqlite_wal_20_concurrent_writers_zero_busy_and_idempotent_migrations() {
        let tmp = tempfile::tempdir().unwrap();
        let db_file = tmp.path().join("jooy.sqlite");

        // Re-opening repeatedly verifies idempotent migrations
        let db = CoreDb::open(&db_file).unwrap();
        let _db_again = CoreDb::open(&db_file).unwrap();

        db.insert_app(&AppRecord {
            id: "app_1".to_owned(),
            slug: "shop".to_owned(),
            name: "Shop".to_owned(),
            path: "/tmp/shop".to_owned(),
            template: "react-vite-shadcn".to_owned(),
            pack: Some("ecommerce-starter".to_owned()),
            created_at_ms: now_ms(),
            updated_at_ms: now_ms(),
        })
        .unwrap();

        // 20 concurrent OS/blocking tasks opening separate handles and writing versions + audit_logs
        let mut handles = Vec::new();
        for i in 0..20 {
            let db_i = db.open_additional_handle().unwrap();
            handles.push(tokio::task::spawn_blocking(move || {
                db_i.record_version(
                    "app_1",
                    &format!("sha_{i:04}"),
                    "pi",
                    Some(&format!("turn_{i}")),
                    "concurrent update",
                    Some(&format!("snap_{i}.db")),
                    Some(&format!("pi_entry_{i}")),
                )
                .expect("concurrent record_version must never fail with SQLITE_BUSY");
                db_i.record_audit_log(
                    "mcp",
                    "claude-code",
                    "version_checkpoint",
                    "sandbox",
                    "{}",
                    "ok",
                    None,
                )
                .expect("concurrent record_audit_log must never fail with SQLITE_BUSY");
            }));
        }

        for h in handles {
            h.await.unwrap();
        }

        let versions = db.list_versions("app_1").unwrap();
        assert_eq!(versions.len(), 20);
        assert!(versions[0].state_snapshot_ref.is_some());
    }
}
