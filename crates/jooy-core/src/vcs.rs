//! Zero-external-dependency local Git engine (`M1-T08` / `TS-INT-06`) powered by vendored `git2`.
//!
//! Features:
//! - Works on bare-metal Windows / macOS / Linux with NO system `git` installed.
//! - Enforces `core.autocrlf = false` and `.gitattributes` (`* text=auto eol=lf`) (`P1-2`).
//! - Pre-turn & pre-revert dirty worktree protection (`Jooy-Actor: workspace-autosave`) (`P0-4`).
//! - Non-destructive `revert` (checks out target tree and creates a new commit on `HEAD`).
//! - LRU pruning for `.jooy/snapshots/` database snapshot files (`P1-6`).

use std::path::Path;

use anyhow::{Context, Result};
use git2::{
    DiffFormat, DiffOptions, IndexAddOption, ObjectType, Oid, Repository, Signature, StatusOptions,
    build::CheckoutBuilder,
};
use serde::{Deserialize, Serialize};

const DEFAULT_GIT_AUTHOR_NAME: &str = "Jooy Engine";
const DEFAULT_GIT_AUTHOR_EMAIL: &str = "engine@jooy.local";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommitInfo {
    pub sha: String,
    pub short_sha: String,
    pub summary: String,
    pub message: String,
    pub actor: Option<String>,
    pub turn_id: Option<String>,
    pub snapshot_ref: Option<String>,
    pub timestamp_secs: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevertOutcome {
    pub autosave_commit: Option<String>,
    pub revert_commit: String,
    pub target_commit: String,
}

fn jooy_signature() -> Result<Signature<'static>> {
    Ok(Signature::now(
        DEFAULT_GIT_AUTHOR_NAME,
        DEFAULT_GIT_AUTHOR_EMAIL,
    )?)
}

/// Initializes a new local Git repository with `core.autocrlf = false`, `.gitattributes`,
/// and `.gitignore` (ignoring `node_modules/` and `.jooy/snapshots/`), then records the initial commit.
pub fn init_app_repo(app_dir: &Path, initial_actor: &str) -> Result<String> {
    let repo = Repository::init(app_dir)
        .with_context(|| format!("git2 init failed in {}", app_dir.display()))?;
    {
        let mut cfg = repo.config()?;
        cfg.set_bool("core.autocrlf", false)?;
    }

    let gitattrs = app_dir.join(".gitattributes");
    if !gitattrs.exists() {
        std::fs::write(&gitattrs, "* text=auto eol=lf\n")?;
    }

    let gitignore = app_dir.join(".gitignore");
    let required_ignores = [
        "node_modules/",
        "dist/",
        ".next/",
        ".jooy/snapshots/",
        ".env.local",
    ];
    if gitignore.exists() {
        let mut content = std::fs::read_to_string(&gitignore)?;
        for entry in required_ignores {
            if !content.lines().any(|l| l.trim() == entry) {
                if !content.ends_with('\n') {
                    content.push('\n');
                }
                content.push_str(entry);
                content.push('\n');
            }
        }
        std::fs::write(&gitignore, content)?;
    } else {
        std::fs::write(&gitignore, format!("{}\n", required_ignores.join("\n")))?;
    }

    drop(repo);
    match create_checkpoint(app_dir, "Initial app scaffold", initial_actor, None, None)? {
        Some(sha) => Ok(sha),
        None => {
            // Even if empty, force an initial root commit so HEAD always resolves.
            let repo = Repository::open(app_dir)?;
            let mut index = repo.index()?;
            let tree_id = index.write_tree()?;
            let tree = repo.find_tree(tree_id)?;
            let sig = jooy_signature()?;
            let msg = format!("Initial app scaffold\n\nJooy-Actor: {initial_actor}");
            let oid = repo.commit(Some("HEAD"), &sig, &sig, &msg, &tree, &[])?;
            Ok(oid.to_string())
        }
    }
}

/// Checks whether the app working directory has uncommitted modifications or untracked non-ignored files.
pub fn is_worktree_dirty(app_dir: &Path) -> Result<bool> {
    let repo = Repository::open(app_dir)?;
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .recurse_untracked_dirs(true)
        .exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut opts))?;
    Ok(!statuses.is_empty())
}

/// Stages all working-tree changes and creates a commit with `Jooy-*` trailers.
/// Returns `Ok(None)` if there are no changes relative to `HEAD`.
pub fn create_checkpoint(
    app_dir: &Path,
    summary_msg: &str,
    actor: &str,
    turn_id: Option<&str>,
    snapshot_ref: Option<&str>,
) -> Result<Option<String>> {
    let repo = Repository::open(app_dir)
        .with_context(|| format!("open git repo at {}", app_dir.display()))?;

    let has_head = repo.head().is_ok();
    if has_head && !is_worktree_dirty(app_dir)? {
        return Ok(None);
    }

    let mut index = repo.index()?;
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
    index.update_all(["*"].iter(), None)?;
    index.write()?;

    let tree_id = index.write_tree()?;
    let tree = repo.find_tree(tree_id)?;
    let sig = jooy_signature()?;

    let mut full_msg = format!("{}\n\nJooy-Actor: {actor}", summary_msg.trim());
    if let Some(tid) = turn_id {
        full_msg.push_str(&format!("\nJooy-Turn: {tid}"));
    }
    if let Some(snap) = snapshot_ref {
        full_msg.push_str(&format!("\nJooy-Snapshot: {snap}"));
    }

    let oid = if let Ok(head_ref) = repo.head() {
        let parent = head_ref.peel_to_commit()?;
        if parent.tree_id() == tree_id {
            return Ok(None);
        }
        repo.commit(Some("HEAD"), &sig, &sig, &full_msg, &tree, &[&parent])?
    } else {
        repo.commit(Some("HEAD"), &sig, &sig, &full_msg, &tree, &[])?
    };

    Ok(Some(oid.to_string()))
}

/// Automatically saves uncommitted user/external-agent edits into a `workspace-autosave` commit
/// before starting a `pi` turn or rolling back (`P0-4`).
pub fn autosave_if_dirty(app_dir: &Path, reason: &str) -> Result<Option<String>> {
    if is_worktree_dirty(app_dir)? {
        create_checkpoint(
            app_dir,
            &format!("Autosave dirty workspace ({reason})"),
            "workspace-autosave",
            None,
            None,
        )
    } else {
        Ok(None)
    }
}

/// Resolves a full or short commit hash (or revspec like `HEAD`, `HEAD~1`) to a Commit `Oid`.
fn resolve_commit_oid(repo: &Repository, rev: &str) -> Result<Oid> {
    let obj = repo
        .revparse_single(rev)
        .with_context(|| format!("revision '{rev}' not found"))?;
    let commit = obj
        .peel(ObjectType::Commit)
        .with_context(|| format!("revision '{rev}' does not point to a commit"))?;
    Ok(commit.id())
}

/// Non-destructively reverts the working tree to `target_rev` by:
/// 1. Creating a `workspace-autosave` commit if the worktree is currently dirty (`P0-4`);
/// 2. Replacing the working tree & index with `target_rev`'s tree (keeping ignored `.jooy/snapshots/`);
/// 3. Committing a new `Revert to <short_sha>` commit on `HEAD` so full history remains intact.
pub fn revert_to_revision(app_dir: &Path, target_rev: &str, actor: &str) -> Result<RevertOutcome> {
    let autosave_commit = autosave_if_dirty(app_dir, "pre-revert")?;

    let repo = Repository::open(app_dir)?;
    let target_oid = resolve_commit_oid(&repo, target_rev)?;
    let target_commit = repo.find_commit(target_oid)?;
    let target_tree = target_commit.tree()?;
    let target_sha = target_oid.to_string();
    let short_sha = &target_sha[..7.min(target_sha.len())];

    let head_commit = repo.head()?.peel_to_commit()?;
    if head_commit.tree_id() == target_tree.id() {
        return Ok(RevertOutcome {
            autosave_commit,
            revert_commit: head_commit.id().to_string(),
            target_commit: target_sha,
        });
    }

    // Checkout target tree forcing tracked files to match target_tree and removing extra tracked files
    // added after `target_tree`, while leaving ignored `.jooy/snapshots/` untouched!
    let mut cb = CheckoutBuilder::new();
    cb.force().remove_untracked(false);
    repo.checkout_tree(target_tree.as_object(), Some(&mut cb))?;

    // Remove tracked files present in HEAD that do not exist in `target_tree`
    let head_tree = head_commit.tree()?;
    let diff = repo.diff_tree_to_tree(Some(&head_tree), Some(&target_tree), None)?;
    for delta in diff.deltas() {
        if delta.status() == git2::Delta::Deleted
            && let Some(old_rel) = delta.old_file().path()
        {
            let abs = app_dir.join(old_rel);
            if abs.is_file() {
                let _ = std::fs::remove_file(&abs);
            }
        }
    }

    let mut index = repo.index()?;
    index.read_tree(&target_tree)?;
    index.write()?;

    let sig = jooy_signature()?;
    let msg =
        format!("Revert to {short_sha}\n\nJooy-Actor: {actor}\nJooy-Revert-Target: {target_sha}");
    let new_oid = repo.commit(
        Some("HEAD"),
        &sig,
        &sig,
        &msg,
        &target_tree,
        &[&head_commit],
    )?;

    Ok(RevertOutcome {
        autosave_commit,
        revert_commit: new_oid.to_string(),
        target_commit: target_sha,
    })
}

/// Lists recent commits from `HEAD` backwards, parsing `Jooy-*` trailers.
pub fn list_commits(app_dir: &Path, limit: usize) -> Result<Vec<CommitInfo>> {
    let repo = Repository::open(app_dir)?;
    let Ok(head) = repo.head() else {
        return Ok(Vec::new());
    };
    let head_oid = head
        .target()
        .ok_or_else(|| anyhow::anyhow!("detached symbolic HEAD without target"))?;

    let mut revwalk = repo.revwalk()?;
    revwalk.push(head_oid)?;
    revwalk.set_sorting(git2::Sort::TIME | git2::Sort::TOPOLOGICAL)?;

    let mut out = Vec::new();
    for oid_res in revwalk.take(limit) {
        let oid = oid_res?;
        let commit = repo.find_commit(oid)?;
        let sha = oid.to_string();
        let short_sha = sha[..7.min(sha.len())].to_owned();
        let message = commit.message().unwrap_or("").trim().to_owned();
        let summary = commit.summary().unwrap_or("").to_owned();
        let (actor, turn_id, snapshot_ref) = parse_jooy_trailers(&message);
        out.push(CommitInfo {
            sha,
            short_sha,
            summary,
            message,
            actor,
            turn_id,
            snapshot_ref,
            timestamp_secs: commit.time().seconds(),
        });
    }
    Ok(out)
}

/// Generates a unified diff string between two revisions (or `from_rev..workdir` if `to_rev` is `None`).
pub fn unified_diff(
    app_dir: &Path,
    from_rev: Option<&str>,
    to_rev: Option<&str>,
) -> Result<String> {
    let repo = Repository::open(app_dir)?;
    let mut diff_opts = DiffOptions::new();
    diff_opts.include_untracked(true);

    let from_oid = match from_rev {
        Some(r) => resolve_commit_oid(&repo, r)?,
        None => repo.head()?.peel_to_commit()?.id(),
    };
    let from_tree = repo.find_commit(from_oid)?.tree()?;

    let diff = if let Some(to_r) = to_rev {
        let to_oid = resolve_commit_oid(&repo, to_r)?;
        let to_tree = repo.find_commit(to_oid)?.tree()?;
        repo.diff_tree_to_tree(Some(&from_tree), Some(&to_tree), Some(&mut diff_opts))?
    } else {
        repo.diff_tree_to_workdir_with_index(Some(&from_tree), Some(&mut diff_opts))?
    };

    let mut patch = String::new();
    diff.print(DiffFormat::Patch, |_delta, _hunk, line| {
        let origin = line.origin();
        if matches!(origin, '+' | '-' | ' ') {
            patch.push(origin);
        }
        patch.push_str(&String::from_utf8_lossy(line.content()));
        true
    })?;
    Ok(patch)
}

/// Enforces an LRU file count limit on `.jooy/snapshots/` to prevent disk bloat (`P1-6`).
pub fn prune_snapshots_lru(app_dir: &Path, max_keep: usize) -> Result<()> {
    let snap_dir = app_dir.join(".jooy").join("snapshots");
    if !snap_dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
    for ent in std::fs::read_dir(&snap_dir)? {
        let ent = ent?;
        let p = ent.path();
        if p.is_file() {
            let mtime = ent
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            entries.push((mtime, p));
        }
    }
    if entries.len() <= max_keep {
        return Ok(());
    }
    entries.sort_by_key(|(mtime, _)| *mtime);
    let to_remove = entries.len() - max_keep;
    for (_, path) in entries.into_iter().take(to_remove) {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

fn parse_jooy_trailers(message: &str) -> (Option<String>, Option<String>, Option<String>) {
    let mut actor = None;
    let mut turn_id = None;
    let mut snapshot = None;
    for line in message.lines() {
        if let Some(v) = line.strip_prefix("Jooy-Actor:") {
            actor = Some(v.trim().to_owned());
        } else if let Some(v) = line.strip_prefix("Jooy-Turn:") {
            turn_id = Some(v.trim().to_owned());
        } else if let Some(v) = line.strip_prefix("Jooy-Snapshot:") {
            snapshot = Some(v.trim().to_owned());
        }
    }
    (actor, turn_id, snapshot)
}

fn parse_revert_target_trailer(message: &str) -> Option<String> {
    for line in message.lines() {
        if let Some(v) = line.strip_prefix("Jooy-Revert-Target:") {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Returns the full SHA of `HEAD` in `app_dir`, or `Ok(None)` if unborn.
pub fn head_commit_sha(app_dir: &Path) -> Result<Option<String>> {
    let repo = Repository::open(app_dir)?;
    let Ok(head) = repo.head() else {
        return Ok(None);
    };
    let commit = head.peel_to_commit()?;
    Ok(Some(commit.id().to_string()))
}

/// Lists changed file paths between `from_rev` and `to_rev` (or `from_rev..workdir` when `to_rev` is `None`).
pub fn changed_files_between(
    app_dir: &Path,
    from_rev: &str,
    to_rev: Option<&str>,
) -> Result<Vec<String>> {
    let repo = Repository::open(app_dir)?;
    let from_oid = resolve_commit_oid(&repo, from_rev)?;
    let from_tree = repo.find_commit(from_oid)?.tree()?;
    let diff = if let Some(to_r) = to_rev {
        let to_oid = resolve_commit_oid(&repo, to_r)?;
        let to_tree = repo.find_commit(to_oid)?.tree()?;
        repo.diff_tree_to_tree(Some(&from_tree), Some(&to_tree), None)?
    } else {
        let mut opts = DiffOptions::new();
        opts.include_untracked(true);
        repo.diff_tree_to_workdir_with_index(Some(&from_tree), Some(&mut opts))?
    };

    let mut files = Vec::new();
    for delta in diff.deltas() {
        if let Some(p) = delta.new_file().path().or_else(|| delta.old_file().path()) {
            let s = p.to_string_lossy().replace('\\', "/");
            if !files.contains(&s) {
                files.push(s);
            }
        }
    }
    Ok(files)
}

/// Walks backwards from `start_rev` along logical history (`Jooy-Revert-Target` jumps directly to the
/// reverted-to commit instead of traversing discarded intermediate commits, otherwise `parent(0)`).
/// Used by `M3-T07` hybrid timeline sync to locate the nearest ancestor `pi` commit (`TS-E2E-05`).
pub fn logical_lineage_commits(
    app_dir: &Path,
    start_rev: &str,
    max_depth: usize,
) -> Result<Vec<String>> {
    let repo = Repository::open(app_dir)?;
    let mut cur = Some(resolve_commit_oid(&repo, start_rev)?);
    let mut visited = std::collections::HashSet::new();
    let mut chain = Vec::new();

    while let Some(oid) = cur {
        if chain.len() >= max_depth || !visited.insert(oid) {
            break;
        }
        chain.push(oid.to_string());
        let commit = repo.find_commit(oid)?;
        if let Some(msg) = commit.message()
            && let Some(target_rev) = parse_revert_target_trailer(msg)
            && let Ok(target_oid) = resolve_commit_oid(&repo, &target_rev)
        {
            cur = Some(target_oid);
            continue;
        }
        cur = commit.parent_id(0).ok();
    }
    Ok(chain)
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::db::atomic_sqlite_online_backup;

    #[test]
    fn ts_int_06_git2_works_without_system_git_protects_dirty_worktree_and_restores_wal_db() {
        let tmp = tempfile::tempdir().unwrap();
        let app_dir = tmp.path().join("shop");
        std::fs::create_dir_all(app_dir.join("src")).unwrap();
        std::fs::write(app_dir.join("src/App.tsx"), "export const V = 1;\n").unwrap();

        // 1. Init repo via vendored `git2` (never invokes `git` binary)
        let c0 = init_app_repo(&app_dir, "cli").unwrap();
        assert!(!c0.is_empty());
        assert!(!is_worktree_dirty(&app_dir).unwrap());

        // 2. Create an active WAL-mode SQLite database with 20 sample products + take online snapshot
        let live_db_path = app_dir.join("data.sqlite");
        {
            let conn = Connection::open(&live_db_path).unwrap();
            conn.execute_batch(
                "PRAGMA journal_mode = WAL;
                 CREATE TABLE products (id INTEGER PRIMARY KEY, sku TEXT, price_cents INTEGER);
                 INSERT INTO products (sku, price_cents) VALUES ('SKU-1', 1999), ('SKU-2', 2999);",
            )
            .unwrap();
        }
        let snap_rel = ".jooy/snapshots/c1.sqlite";
        let snap_abs = app_dir.join(snap_rel);
        atomic_sqlite_online_backup(&live_db_path, &snap_abs).unwrap();

        std::fs::write(app_dir.join("src/App.tsx"), "export const V = 2;\n").unwrap();
        let c1 = create_checkpoint(
            &app_dir,
            "Add catalog v2",
            "pi",
            Some("turn_01"),
            Some(snap_rel),
        )
        .unwrap()
        .unwrap();

        // 3. Mutate code to v3 AND corrupt/drop products table, PLUS leave an uncommitted dirty file!
        std::fs::write(app_dir.join("src/App.tsx"), "export const V = 3;\n").unwrap();
        std::fs::write(app_dir.join("src/extra.ts"), "export const EXTRA = true;\n").unwrap();
        let _c2 = create_checkpoint(&app_dir, "Bad refactor v3", "pi", Some("turn_02"), None)
            .unwrap()
            .unwrap();
        {
            let conn = Connection::open(&live_db_path).unwrap();
            conn.execute_batch("DELETE FROM products;").unwrap();
        }
        // Leave uncommitted Monaco edit in `src/dirty.ts`
        std::fs::write(app_dir.join("src/dirty.ts"), "// half-written edit\n").unwrap();

        // 4. Revert back to `c1`: MUST auto-save `src/dirty.ts` first, remove `src/extra.ts`,
        // restore `src/App.tsx` to V = 2, and preserve `.jooy/snapshots/c1.sqlite` so DB restores!
        let outcome = revert_to_revision(&app_dir, &c1, "gui").unwrap();
        assert!(
            outcome.autosave_commit.is_some(),
            "dirty worktree must be auto-saved before revert"
        );
        assert_eq!(
            std::fs::read_to_string(app_dir.join("src/App.tsx")).unwrap(),
            "export const V = 2;\n"
        );
        assert!(!app_dir.join("src/extra.ts").exists());
        assert!(
            snap_abs.is_file(),
            "ignored snapshot file must survive checkout_tree"
        );

        // Restore WAL DB from snapshot and verify 2 products are intact!
        atomic_sqlite_online_backup(&snap_abs, &live_db_path).unwrap();
        {
            let conn = Connection::open(&live_db_path).unwrap();
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM products", [], |r| r.get(0))
                .unwrap();
            assert_eq!(count, 2);
        }

        // Verify autosave commit is preserved in history so the user never lost `src/dirty.ts`!
        let history = list_commits(&app_dir, 10).unwrap();
        assert!(
            history
                .iter()
                .any(|c| c.actor.as_deref() == Some("workspace-autosave"))
        );
        let diff_patch = unified_diff(&app_dir, Some(&c0), Some(&c1)).unwrap();
        assert!(diff_patch.contains("+export const V = 2;"));
    }
}
