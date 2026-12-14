//! GitHub repository creation & bidirectional Git synchronization (`M5-T01` / `TS-INT-06`).
//!
//! Priority strategy:
//! 1. Reuses system `git` binary (SSH agent / OS credential helper) when `prefer_system_git` is
//!    enabled, no explicit PAT override forces `git2`, and `git` is installed on `PATH`.
//! 2. Seamlessly falls back to **vendored `git2` (`libgit2` + native HTTPS)** with `SecretStore`
//!    PAT / OAuth token so bare-metal Windows, macOS, and Linux machines **without system `git`**
//!    can create GitHub repositories, connect remotes, create branches, push, pull, and detect
//!    merge conflicts out-of-the-box!

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use git2::{
    BranchType, Cred, Direction, FetchOptions, ObjectType, PushOptions, RemoteCallbacks,
    Repository, Signature, StatusOptions, build::CheckoutBuilder,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubCreateRepoRequest {
    pub name: String,
    pub description: Option<String>,
    pub private: bool,
    pub api_base: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubRepoCreated {
    pub full_name: String,
    pub html_url: String,
    pub clone_url: String,
    pub ssh_url: String,
    pub default_branch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitSyncStatus {
    pub remote_name: String,
    pub remote_url: Option<String>,
    pub current_branch: String,
    pub dirty: bool,
    pub has_conflicts: bool,
    pub conflict_files: Vec<String>,
    pub ahead: u32,
    pub behind: u32,
    pub local_head: Option<String>,
    pub remote_head: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitSyncOutcome {
    pub action: String,
    pub transport_used: String,
    pub branch: String,
    pub remote_url: String,
    pub local_head: Option<String>,
    pub remote_head: Option<String>,
    pub conflicts: Vec<String>,
}

/// Creates a new GitHub repository via `POST /user/repos` using a PAT or OAuth token (`M5-T01`).
pub async fn create_github_repository(
    token: &str,
    req: &GitHubCreateRepoRequest,
) -> Result<GitHubRepoCreated> {
    if token.trim().is_empty() {
        bail!(
            "GITHUB_TOKEN_MISSING: configure a GitHub token via `jooy models set-key github <PAT>` or `GITHUB_TOKEN`"
        );
    }
    let repo_name = req.name.trim();
    if repo_name.is_empty() {
        bail!("INVALID_REPO_NAME: repository name cannot be empty");
    }

    let base = req
        .api_base
        .as_deref()
        .unwrap_or(DEFAULT_GITHUB_API_BASE)
        .trim_end_matches('/');
    let endpoint = format!("{base}/user/repos");

    let client = reqwest::Client::new();
    let resp = client
        .post(&endpoint)
        .header("authorization", format!("Bearer {}", token.trim()))
        .header("accept", "application/vnd.github+json")
        .header("user-agent", "jooy-engine/0.1.0")
        .header("x-github-api-version", "2022-11-28")
        .json(&json!({
            "name": repo_name,
            "description": req.description.as_deref().unwrap_or("Managed by Jooy"),
            "private": req.private,
            "auto_init": false,
        }))
        .send()
        .await
        .with_context(|| format!("POST {endpoint}"))?;

    let status = resp.status();
    let body_text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("GITHUB_API_ERROR: GitHub returned HTTP {status}: {body_text}");
    }

    let val: serde_json::Value =
        serde_json::from_str(&body_text).context("parse GitHub /user/repos JSON")?;
    Ok(GitHubRepoCreated {
        full_name: val["full_name"].as_str().unwrap_or(repo_name).to_owned(),
        html_url: val["html_url"].as_str().unwrap_or("").to_owned(),
        clone_url: val["clone_url"].as_str().unwrap_or("").to_owned(),
        ssh_url: val["ssh_url"].as_str().unwrap_or("").to_owned(),
        default_branch: val["default_branch"].as_str().unwrap_or("main").to_owned(),
    })
}

/// Connects or updates a named Git remote (e.g. `origin`) using vendored `git2`.
pub fn connect_git_remote(app_dir: &Path, remote_name: &str, remote_url: &str) -> Result<String> {
    let name = if remote_name.trim().is_empty() {
        "origin"
    } else {
        remote_name.trim()
    };
    let url = remote_url.trim();
    if url.is_empty() {
        bail!("INVALID_REMOTE_URL: remote URL cannot be empty");
    }

    let repo = Repository::open(app_dir)
        .with_context(|| format!("open git repository at {}", app_dir.display()))?;
    if repo.find_remote(name).is_ok() {
        repo.remote_set_url(name, url)?;
    } else {
        repo.remote(name, url)?;
    }
    Ok(url.to_owned())
}

/// Creates a branch from `HEAD` (if it does not yet exist) and optionally checks it out via `git2`.
pub fn create_or_switch_branch(
    app_dir: &Path,
    branch_name: &str,
    checkout: bool,
) -> Result<String> {
    let clean_name = branch_name.trim();
    if clean_name.is_empty() || clean_name.contains("..") || clean_name.contains(' ') {
        bail!("INVALID_BRANCH_NAME: '{clean_name}' is not a valid Git branch name");
    }

    let repo = Repository::open(app_dir)?;
    let head_commit = repo
        .head()
        .context("repository has no HEAD commit")?
        .peel_to_commit()?;

    if repo.find_branch(clean_name, BranchType::Local).is_err() {
        repo.branch(clean_name, &head_commit, false)
            .with_context(|| format!("create branch '{clean_name}'"))?;
    }

    if checkout {
        let refname = format!("refs/heads/{clean_name}");
        let obj = repo.revparse_single(&refname)?;
        let mut cb = CheckoutBuilder::new();
        cb.safe();
        repo.checkout_tree(&obj, Some(&mut cb))?;
        repo.set_head(&refname)?;
    }

    Ok(clean_name.to_owned())
}

fn current_branch_name(repo: &Repository) -> String {
    repo.head()
        .ok()
        .and_then(|h| h.shorthand().map(str::to_owned))
        .filter(|s| !s.is_empty() && s != "HEAD")
        .unwrap_or_else(|| "main".to_owned())
}

/// Ensure `refs/heads/<branch>` exists if `HEAD` was initialized on an unborn or differently-named branch.
fn ensure_local_branch_ref(repo: &Repository, branch: &str) -> Result<git2::Oid> {
    let head_oid = repo
        .head()
        .context("repository has no commits to push")?
        .target()
        .ok_or_else(|| anyhow::anyhow!("symbolic HEAD has no target OID"))?;
    let refname = format!("refs/heads/{branch}");
    if repo.find_reference(&refname).is_err() {
        repo.reference(&refname, head_oid, true, "initialize branch ref")?;
        repo.set_head(&refname)?;
    }
    Ok(head_oid)
}

/// Inspects working tree dirty status, index conflicts, remote URL, and ahead/behind divergence (`M5-T01`).
pub fn inspect_git_sync_status(app_dir: &Path, remote_name: &str) -> Result<GitSyncStatus> {
    let name = if remote_name.trim().is_empty() {
        "origin"
    } else {
        remote_name.trim()
    };
    let repo = Repository::open(app_dir)?;
    let branch = current_branch_name(&repo);
    let remote_url = repo
        .find_remote(name)
        .ok()
        .and_then(|r| r.url().map(str::to_owned));

    let mut st_opts = StatusOptions::new();
    st_opts
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .exclude_submodules(true);
    let statuses = repo.statuses(Some(&mut st_opts))?;
    let dirty = !statuses.is_empty();

    let index = repo.index()?;
    let has_conflicts = index.has_conflicts();
    let mut conflict_set = BTreeSet::new();
    if has_conflicts && let Ok(conflicts) = index.conflicts() {
        for item in conflicts.flatten() {
            let entry = item.our.or(item.their).or(item.ancestor);
            if let Some(e) = entry
                && let Ok(p) = std::str::from_utf8(&e.path)
            {
                conflict_set.insert(p.to_owned());
            }
        }
    }

    let mut ahead = 0u32;
    let mut behind = 0u32;
    if let (Ok(local_ref), Ok(remote_ref)) = (
        repo.find_reference(&format!("refs/heads/{branch}")),
        repo.find_reference(&format!("refs/remotes/{name}/{branch}")),
    ) && let (Some(local_oid), Some(remote_oid)) = (local_ref.target(), remote_ref.target())
        && let Ok((a, b)) = repo.graph_ahead_behind(local_oid, remote_oid)
    {
        ahead = a as u32;
        behind = b as u32;
    }

    let local_head = repo
        .find_reference(&format!("refs/heads/{branch}"))
        .ok()
        .and_then(|r| r.target())
        .or_else(|| repo.head().ok().and_then(|h| h.target()))
        .map(|o| o.to_string());
    let remote_head = repo
        .find_reference(&format!("refs/remotes/{name}/{branch}"))
        .ok()
        .and_then(|r| r.target())
        .map(|o| o.to_string());

    Ok(GitSyncStatus {
        remote_name: name.to_owned(),
        remote_url,
        current_branch: branch,
        dirty,
        has_conflicts,
        conflict_files: conflict_set.into_iter().collect(),
        ahead,
        behind,
        local_head,
        remote_head,
    })
}

fn build_git2_callbacks(token: Option<&str>) -> RemoteCallbacks<'_> {
    let mut callbacks = RemoteCallbacks::new();
    if let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) {
        let owned_tok = tok.to_owned();
        callbacks.credentials(move |_url, username_from_url, _allowed| {
            let user = username_from_url.unwrap_or("x-access-token");
            Cred::userpass_plaintext(user, &owned_tok)
        });
    }
    callbacks
}

fn system_git_available() -> bool {
    let mut cmd = std::process::Command::new(if cfg!(windows) { "git.exe" } else { "git" });
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.status().is_ok_and(|s| s.success())
}

fn try_system_git(app_dir: &Path, args: &[&str]) -> Result<()> {
    let mut cmd = std::process::Command::new(if cfg!(windows) { "git.exe" } else { "git" });
    cmd.args(args)
        .current_dir(app_dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().context("execute system git")?;
    if !out.status.success() {
        bail!(
            "system git {:?} exited {}: {}",
            args,
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// Pushes the active (or specified) branch to `remote_name` (`origin`).
/// Uses system `git` first when `prefer_system_git` is true and no explicit token override is passed;
/// otherwise pushes directly via vendored `git2` (`TS-INT-06` bare-metal zero-git compliance).
pub fn push_app_repo(
    app_dir: &Path,
    remote_name: &str,
    branch_override: Option<&str>,
    token: Option<&str>,
    prefer_system_git: bool,
) -> Result<GitSyncOutcome> {
    let name = if remote_name.trim().is_empty() {
        "origin"
    } else {
        remote_name.trim()
    };
    let repo = Repository::open(app_dir)?;
    let branch = branch_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| current_branch_name(&repo));
    let local_oid = ensure_local_branch_ref(&repo, &branch)?;
    let remote_url = repo
        .find_remote(name)
        .with_context(|| format!("REMOTE_NOT_CONFIGURED: remote '{name}' does not exist"))?
        .url()
        .unwrap_or("")
        .to_owned();

    if prefer_system_git
        && token.is_none()
        && system_git_available()
        && try_system_git(app_dir, &["push", "-u", name, &branch]).is_ok()
    {
        return Ok(GitSyncOutcome {
            action: "push".to_owned(),
            transport_used: "system-git".to_owned(),
            branch,
            remote_url,
            local_head: Some(local_oid.to_string()),
            remote_head: Some(local_oid.to_string()),
            conflicts: Vec::new(),
        });
    }

    let mut remote = repo.find_remote(name)?;
    let mut push_err: Option<String> = None;
    {
        let mut callbacks = build_git2_callbacks(token);
        callbacks.push_update_reference(|refname, status_msg| {
            if let Some(msg) = status_msg {
                push_err = Some(format!("remote rejected {refname}: {msg}"));
            }
            Ok(())
        });
        let mut push_opts = PushOptions::new();
        push_opts.remote_callbacks(callbacks);
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        remote
            .push(&[&refspec], Some(&mut push_opts))
            .with_context(|| format!("GIT_PUSH_FAILED: failed to push '{branch}' to '{name}'"))?;
    }
    if let Some(err_detail) = push_err {
        bail!("GIT_PUSH_REJECTED: {err_detail}");
    }

    // Update local remote-tracking ref `refs/remotes/<name>/<branch>` so ahead/behind reflects the push immediately.
    let tracking_ref = format!("refs/remotes/{name}/{branch}");
    let _ = repo.reference(
        &tracking_ref,
        local_oid,
        true,
        "update remote tracking ref on push",
    );

    Ok(GitSyncOutcome {
        action: "push".to_owned(),
        transport_used: "git2".to_owned(),
        branch,
        remote_url,
        local_head: Some(local_oid.to_string()),
        remote_head: Some(local_oid.to_string()),
        conflicts: Vec::new(),
    })
}

/// Fetches and merges `<remote_name>/<branch>` into the local branch using system `git` or vendored `git2`,
/// detecting file-level merge conflicts cleanly without requiring system `git` (`M5-T01` / `TS-INT-06`).
pub fn pull_app_repo(
    app_dir: &Path,
    remote_name: &str,
    branch_override: Option<&str>,
    token: Option<&str>,
    prefer_system_git: bool,
) -> Result<GitSyncOutcome> {
    let name = if remote_name.trim().is_empty() {
        "origin"
    } else {
        remote_name.trim()
    };
    let repo = Repository::open(app_dir)?;
    let branch = branch_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| current_branch_name(&repo));
    let local_oid = ensure_local_branch_ref(&repo, &branch)?;
    let remote_url = repo
        .find_remote(name)
        .with_context(|| format!("REMOTE_NOT_CONFIGURED: remote '{name}' does not exist"))?
        .url()
        .unwrap_or("")
        .to_owned();

    if prefer_system_git
        && token.is_none()
        && system_git_available()
        && try_system_git(app_dir, &["pull", "--no-edit", name, &branch]).is_ok()
    {
        let new_head = repo
            .head()
            .ok()
            .and_then(|h| h.target())
            .map(|o| o.to_string());
        return Ok(GitSyncOutcome {
            action: "pull".to_owned(),
            transport_used: "system-git".to_owned(),
            branch,
            remote_url,
            local_head: new_head.clone(),
            remote_head: new_head,
            conflicts: Vec::new(),
        });
    }

    let mut remote = repo.find_remote(name)?;
    let mut fetch_opts = FetchOptions::new();
    fetch_opts.remote_callbacks(build_git2_callbacks(token));
    let refspec = format!("+refs/heads/{branch}:refs/remotes/{name}/{branch}");
    remote
        .fetch(&[&refspec], Some(&mut fetch_opts), None)
        .with_context(|| format!("GIT_FETCH_FAILED: failed to fetch '{branch}' from '{name}'"))?;
    let _ = remote.disconnect();
    let _ = Direction::Fetch;

    let remote_ref_name = format!("refs/remotes/{name}/{branch}");
    let Ok(fetch_ref) = repo.find_reference(&remote_ref_name) else {
        return Ok(GitSyncOutcome {
            action: "pull".to_owned(),
            transport_used: "git2".to_owned(),
            branch,
            remote_url,
            local_head: Some(local_oid.to_string()),
            remote_head: None,
            conflicts: Vec::new(),
        });
    };
    let fetch_commit = repo.reference_to_annotated_commit(&fetch_ref)?;
    let remote_oid = fetch_commit.id();

    let (analysis, _) = repo.merge_analysis(&[&fetch_commit])?;
    if analysis.is_up_to_date() {
        return Ok(GitSyncOutcome {
            action: "pull".to_owned(),
            transport_used: "git2".to_owned(),
            branch,
            remote_url,
            local_head: Some(local_oid.to_string()),
            remote_head: Some(remote_oid.to_string()),
            conflicts: Vec::new(),
        });
    }

    if analysis.is_fast_forward() {
        let target_obj = repo.find_object(remote_oid, Some(ObjectType::Commit))?;
        let mut cb = CheckoutBuilder::new();
        cb.force();
        repo.checkout_tree(&target_obj, Some(&mut cb))?;
        let local_ref_name = format!("refs/heads/{branch}");
        repo.reference(&local_ref_name, remote_oid, true, "Fast-forward pull")?;
        repo.set_head(&local_ref_name)?;
        return Ok(GitSyncOutcome {
            action: "pull".to_owned(),
            transport_used: "git2".to_owned(),
            branch,
            remote_url,
            local_head: Some(remote_oid.to_string()),
            remote_head: Some(remote_oid.to_string()),
            conflicts: Vec::new(),
        });
    }

    // Normal 3-way merge using `merge_trees` so conflicts are detected cleanly in memory first!
    let our_commit = repo.find_commit(local_oid)?;
    let their_commit = repo.find_commit(remote_oid)?;
    let ancestor_oid = repo.merge_base(local_oid, remote_oid)?;
    let ancestor_tree = repo.find_commit(ancestor_oid)?.tree()?;
    let our_tree = our_commit.tree()?;
    let their_tree = their_commit.tree()?;

    let mut merged_index = repo.merge_trees(&ancestor_tree, &our_tree, &their_tree, None)?;
    if merged_index.has_conflicts() {
        let mut conflict_files = BTreeSet::new();
        if let Ok(conflicts) = merged_index.conflicts() {
            for item in conflicts.flatten() {
                let entry = item.our.or(item.their).or(item.ancestor);
                if let Some(e) = entry
                    && let Ok(p) = std::str::from_utf8(&e.path)
                {
                    conflict_files.insert(p.to_owned());
                }
            }
        }
        return Ok(GitSyncOutcome {
            action: "pull".to_owned(),
            transport_used: "git2".to_owned(),
            branch,
            remote_url,
            local_head: Some(local_oid.to_string()),
            remote_head: Some(remote_oid.to_string()),
            conflicts: conflict_files.into_iter().collect(),
        });
    }

    let merged_tree_oid = merged_index.write_tree_to(&repo)?;
    let merged_tree = repo.find_tree(merged_tree_oid)?;
    let mut cb = CheckoutBuilder::new();
    cb.force();
    repo.checkout_tree(merged_tree.as_object(), Some(&mut cb))?;

    let mut repo_idx = repo.index()?;
    repo_idx.read_tree(&merged_tree)?;
    repo_idx.write()?;

    let sig = Signature::now("Jooy Engine", "engine@jooy.local")?;
    let merge_oid = repo.commit(
        Some(&format!("refs/heads/{branch}")),
        &sig,
        &sig,
        &format!("Merge remote-tracking branch '{name}/{branch}'\n\nJooy-Actor: git-sync"),
        &merged_tree,
        &[&our_commit, &their_commit],
    )?;

    Ok(GitSyncOutcome {
        action: "pull".to_owned(),
        transport_used: "git2".to_owned(),
        branch,
        remote_url,
        local_head: Some(merge_oid.to_string()),
        remote_head: Some(remote_oid.to_string()),
        conflicts: Vec::new(),
    })
}
