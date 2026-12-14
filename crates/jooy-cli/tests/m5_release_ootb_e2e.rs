//! Milestone M5 End-to-End, Security Gate, Cross-Platform Extreme Path & 100% Air-Gapped
//! Bare-Metal OOTB Verification Suite (`M5-T01..M5-T06`, `TS-INT-06`, `TS-INT-10`, `TS-E2E-07`,
//! `TS-XPLAT-06`, `TS-OOTB-01..04`).

use std::collections::VecDeque;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use axum::{Json, Router};
use git2::{IndexAddOption, Repository, Signature};
use jooy_api::{DaemonConfig, start_daemon};
use jooy_client::{ClientConnectOptions, DaemonClient};
use jooy_types::{
    AppCreateParams, AppDetailResult, ClientRole, ConsentDecisionScope, ConsentListResult,
    ConsentRespondParams, ConsentRespondResult, EmptyParams, GitBranchParams, GitBranchResult,
    GitRemoteConnectParams, GitRemoteConnectResult, GitSyncAction, GitSyncParams, GitSyncResult,
    ModelSetKeyParams, ModelSetKeyResult, VersionCheckpointParams, VersionCheckpointResult,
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
        let cand = dir.join(format!("{tag}.sock"));
        if cand.as_os_str().len() < 96 {
            cand.to_string_lossy().into_owned()
        } else {
            format!("/tmp/jooy-m5-{tag}-{}/d.sock", std::process::id())
        }
    }
    #[cfg(windows)]
    {
        let _ = dir;
        format!(r"\\.\pipe\jooy-m5-{tag}-{}", std::process::id())
    }
}

fn repo_root_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn commit_file_in_git2_repo(repo: &Repository, rel_path: &str, content: &str, msg: &str) {
    let workdir = repo.workdir().expect("non-bare workdir");
    let full = workdir.join(rel_path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&full, content).unwrap();

    let mut index = repo.index().unwrap();
    index
        .add_all(["*"].iter(), IndexAddOption::DEFAULT, None)
        .unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let sig = Signature::now("Collaborator", "collab@jooy.local").unwrap();

    if let Ok(head) = repo.head() {
        let parent = head.peel_to_commit().unwrap();
        repo.commit(Some("HEAD"), &sig, &sig, msg, &tree, &[&parent])
            .unwrap();
    } else {
        repo.commit(Some("HEAD"), &sig, &sig, msg, &tree, &[])
            .unwrap();
    }
}

// ============================================================================
// 1. M5-T01 / TS-INT-06: GitHub Repo Creation & Pure `git2` Push/Pull/Conflict
// ============================================================================

#[test]
fn ts_m5_t01_github_create_and_git2_push_pull_conflict_without_system_git() {
    run_on_8mb_stack("m5-t01-git2", || async move {
        let tmp = tempfile::tempdir().unwrap();
        let bare_remote_dir = tmp.path().join("remote-origin.git");
        let bare_repo = Repository::init_bare(&bare_remote_dir).expect("init bare remote via git2");
        bare_repo.set_head("refs/heads/main").unwrap();
        let bare_url = bare_remote_dir.to_string_lossy().into_owned();

        // Start local mock GitHub REST API (`POST /user/repos`)
        let captured_auth: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let captured_auth_clone = Arc::clone(&captured_auth);
        let bare_url_for_api = bare_url.clone();
        let gh_app = Router::new().route(
            "/user/repos",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let auth_hdr = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_owned);
                *captured_auth_clone.lock().unwrap() = auth_hdr;
                let repo_name = body["name"].as_str().unwrap_or("jooy-app").to_owned();
                let clone_url = bare_url_for_api.clone();
                async move {
                    (
                        StatusCode::CREATED,
                        Json(json!({
                            "full_name": format!("jooy-org/{repo_name}"),
                            "html_url": format!("https://github.com/jooy-org/{repo_name}"),
                            "clone_url": clone_url,
                            "ssh_url": format!("git@github.com:jooy-org/{repo_name}.git"),
                            "default_branch": "main",
                        })),
                    )
                }
            }),
        );
        let gh_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gh_base = format!("http://{}", gh_listener.local_addr().unwrap());
        let gh_task = tokio::spawn(async move {
            let _ = axum::serve(gh_listener, gh_app).await;
        });

        let home = tmp.path().join("home");
        let ipc = test_ipc_endpoint(tmp.path(), "git2");
        let daemon = start_daemon(DaemonConfig {
            jooy_home: home.clone(),
            ipc_endpoint: ipc,
            workspace_root: tmp.path().join("apps"),
            idle_timeout: None,
            privileged_gui_token: Some("m5-gui-tok".to_owned()),
            http_bind_addr: None,
            extra_http_router: None,
        })
        .await
        .unwrap();

        let mut client = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Cli,
            client_name: "m5-git-test".to_owned(),
            explicit_token: None,
            daemon_executable: None,
        })
        .await
        .unwrap();

        // Store GitHub PAT in SecretStore via `models.set_key`
        let mock_gh_pat = concat!("ghp_", "mock_secret_pat_987654321");
        let saved_key: ModelSetKeyResult = client
            .call(
                "models.set_key",
                &ModelSetKeyParams {
                    provider: "github".to_owned(),
                    api_key: mock_gh_pat.to_owned(),
                },
            )
            .await
            .unwrap();
        assert!(saved_key.saved);

        // Create app
        let created: AppDetailResult = client
            .call(
                "app.create",
                &AppCreateParams {
                    name: "Git2 Sync Store".to_owned(),
                    slug: Some("git2-store".to_owned()),
                    template: Some("minimal-node".to_owned()),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let app_dir = PathBuf::from(&created.path);

        // 1. Create GitHub repository & connect `origin`
        let remote_res: GitRemoteConnectResult = client
            .call(
                "git.remote.connect",
                &GitRemoteConnectParams {
                    app_id: created.slug.clone(),
                    remote_name: Some("origin".to_owned()),
                    remote_url: None,
                    create_github_repo: Some("git2-store-remote".to_owned()),
                    private: true,
                    github_api_base: Some(gh_base),
                },
            )
            .await
            .unwrap();
        assert_eq!(remote_res.remote_name, "origin");
        assert_eq!(remote_res.remote_url, bare_url);
        assert_eq!(
            remote_res.github_html_url.as_deref(),
            Some("https://github.com/jooy-org/git2-store-remote")
        );
        assert_eq!(
            captured_auth.lock().unwrap().as_deref(),
            Some(concat!("Bearer ghp_", "mock_secret_pat_987654321"))
        );

        // 2. Create & checkout feature branch, then switch back to `main`
        let feat_br: GitBranchResult = client
            .call(
                "git.branch",
                &GitBranchParams {
                    app_id: created.slug.clone(),
                    branch: "feat/campaign".to_owned(),
                    checkout: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(feat_br.branch, "feat/campaign");
        assert!(feat_br.checked_out);

        let main_br: GitBranchResult = client
            .call(
                "git.branch",
                &GitBranchParams {
                    app_id: created.slug.clone(),
                    branch: "main".to_owned(),
                    checkout: true,
                },
            )
            .await
            .unwrap();
        assert_eq!(main_br.branch, "main");

        // 3. Push via pure vendored `git2` (`prefer_system_git: false` — zero system `git` dependency!)
        let push_res: GitSyncResult = client
            .call(
                "git.sync",
                &GitSyncParams {
                    app_id: created.slug.clone(),
                    action: GitSyncAction::Push,
                    remote_name: Some("origin".to_owned()),
                    branch: Some("main".to_owned()),
                    prefer_system_git: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(push_res.transport_used, "git2");
        assert_eq!(push_res.ahead, 0);
        assert_eq!(push_res.behind, 0);
        assert!(!push_res.has_conflicts);

        // 4. Simulate external collaborator cloning bare remote via `git2`, adding a file, and pushing
        let collab_dir = tmp.path().join("collab-clone");
        {
            let collab_repo = Repository::clone(&bare_url, &collab_dir).unwrap();
            commit_file_in_git2_repo(
                &collab_repo,
                "COLLAB_NOTES.md",
                "# Added by collaborator\n",
                "docs: add collaborator notes",
            );
            let mut origin = collab_repo.find_remote("origin").unwrap();
            origin
                .push(&["refs/heads/main:refs/heads/main"], None)
                .unwrap();
        }

        // Fast-forward Pull via pure vendored `git2`
        let pull_ff: GitSyncResult = client
            .call(
                "git.sync",
                &GitSyncParams {
                    app_id: created.slug.clone(),
                    action: GitSyncAction::Pull,
                    remote_name: Some("origin".to_owned()),
                    branch: Some("main".to_owned()),
                    prefer_system_git: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(pull_ff.transport_used, "git2");
        assert!(!pull_ff.has_conflicts);
        assert!(
            app_dir.join("COLLAB_NOTES.md").is_file(),
            "fast-forward git2 pull must materialize collaborator file"
        );

        // 5. Simulate conflicting edit on `server.mjs` between collaborator and local workspace
        {
            let collab_repo = Repository::open(&collab_dir).unwrap();
            commit_file_in_git2_repo(
                &collab_repo,
                "server.mjs",
                "// Collaborator conflicting version\nconsole.log('REMOTE_CONFLICT');\n",
                "feat: remote conflicting change",
            );
            let mut origin = collab_repo.find_remote("origin").unwrap();
            origin
                .push(&["refs/heads/main:refs/heads/main"], None)
                .unwrap();
        }
        std::fs::write(
            app_dir.join("server.mjs"),
            "// Local conflicting version\nconsole.log('LOCAL_CONFLICT');\n",
        )
        .unwrap();
        let _cp: VersionCheckpointResult = client
            .call(
                "version.checkpoint",
                &VersionCheckpointParams {
                    app_id: created.slug.clone(),
                    message: "feat: local conflicting change".to_owned(),
                },
            )
            .await
            .unwrap();

        let pull_conflict: GitSyncResult = client
            .call(
                "git.sync",
                &GitSyncParams {
                    app_id: created.slug.clone(),
                    action: GitSyncAction::Pull,
                    remote_name: Some("origin".to_owned()),
                    branch: Some("main".to_owned()),
                    prefer_system_git: false,
                },
            )
            .await
            .unwrap();
        assert_eq!(pull_conflict.transport_used, "git2");
        assert!(
            pull_conflict.has_conflicts,
            "divergent edits on server.mjs must report conflict cleanly"
        );
        assert!(
            pull_conflict
                .conflict_files
                .iter()
                .any(|f| f == "server.mjs"),
            "conflict_files must list server.mjs, got {:?}",
            pull_conflict.conflict_files
        );

        drop(client);
        gh_task.abort();
        daemon.request_shutdown();
        daemon.wait().await.unwrap();
    });
}

// ============================================================================
// 2. M5-T02 & M5-T03 / TS-E2E-07 & TS-INT-10: Pre-Deploy `bundle-secrets`,
//    Vercel Preview/Prod (`X-live -> Ask` Hard Ceiling), and Docker Compose
// ============================================================================

fn run_jooy_cli(
    home: &Path,
    workspace: &Path,
    ipc: &str,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> Output {
    let bin = env!("CARGO_BIN_EXE_jooy");
    let mut cmd = Command::new(bin);
    cmd.args(args)
        .env("JOOY_HOME", home)
        .env("JOOY_WORKSPACE", workspace)
        .env("JOOY_IPC_ENDPOINT", ipc)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.output().expect("execute jooy CLI")
}

struct CliDaemonCleanupGuard {
    home: PathBuf,
    workspace: PathBuf,
    ipc: String,
}

impl Drop for CliDaemonCleanupGuard {
    fn drop(&mut self) {
        let _ = run_jooy_cli(
            &self.home,
            &self.workspace,
            &self.ipc,
            &["--json", "daemon", "stop"],
            &[],
        );
    }
}

#[test]
fn ts_m5_t02_t03_deploy_bundle_secrets_block_vercel_x_live_policy_and_docker_compose() {
    run_on_8mb_stack("m5-t02-t03-deploy", || async move {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let workspace = tmp.path().join("workspace");
        let ipc = test_ipc_endpoint(tmp.path(), "deploy");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let _cleanup = CliDaemonCleanupGuard {
            home: home.clone(),
            workspace: workspace.clone(),
            ipc: ipc.clone(),
        };

        // Start local mock Vercel `/v13/deployments` server
        let vercel_targets: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let vercel_targets_clone = Arc::clone(&vercel_targets);
        let vercel_app = Router::new().route(
            "/v13/deployments",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_owned();
                assert_eq!(auth, "Bearer vercel_mock_token_999");
                let target = body["target"].clone();
                vercel_targets_clone.lock().unwrap().push(target.clone());
                let url = if target.as_str() == Some("production") {
                    "shop-deploy-live.vercel.app"
                } else {
                    "shop-deploy-preview-123.vercel.app"
                };
                async move {
                    (
                        StatusCode::OK,
                        Json(json!({
                            "id": "dpl_mock_123",
                            "url": url,
                            "readyState": "READY",
                        })),
                    )
                }
            }),
        );
        let vercel_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let vercel_base = format!("http://{}", vercel_listener.local_addr().unwrap());
        let vercel_task = tokio::spawn(async move {
            let _ = axum::serve(vercel_listener, vercel_app).await;
        });

        // Create app via real `jooy` CLI (auto-spawns daemon!)
        let create_out = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "app",
                "create",
                "Shop Deploy",
                "--slug",
                "shop-deploy",
                "-t",
                "minimal-node",
            ],
            &[],
        );
        assert_eq!(
            create_out.status.code(),
            Some(0),
            "app create failed: {}",
            String::from_utf8_lossy(&create_out.stderr)
        );
        let created_json: Value = serde_json::from_slice(&create_out.stdout).unwrap();
        let app_id_val = created_json["id"].as_str().unwrap();
        let app_dir = PathBuf::from(created_json["path"].as_str().unwrap());

        // Upgrade `.jooy/app.toml` to a multi-service (`http` + `worker`) manifest
        std::fs::write(
            app_dir.join(".jooy").join("app.toml"),
            format!(
                r#"schema_version = 1
id = "{app_id_val}"
name = "Shop Deploy"
template = "minimal-node"

[[services]]
name = "web"
kind = "http"
dev = "node server.mjs"
healthcheck = "/"
preview_role = "primary"

[[services]]
name = "worker"
kind = "worker"
dev = "node worker.mjs"
depends_on = ["web"]

[env.STRIPE_SECRET_KEY]
required = false
secret = true
"#
            ),
        )
        .unwrap();
        std::fs::write(
            app_dir.join("worker.mjs"),
            "setInterval(() => {}, 60000);\n",
        )
        .unwrap();

        // Store Vercel token via `jooy models set-key vercel ...`
        let set_tok = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "models",
                "set-key",
                "vercel",
                "vercel_mock_token_999",
            ],
            &[],
        );
        assert_eq!(set_tok.status.code(), Some(0));

        // 1. TS-E2E-07 Part 1: Reject `sk_live_*` in `sandbox` profile (exit code 3)
        let fake_live_key = concat!("sk_", "live_FakeSandboxTestKey12345");
        let bad_env = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "env",
                "set",
                "shop-deploy",
                "STRIPE_SECRET_KEY",
                fake_live_key,
                "--profile",
                "sandbox",
            ],
            &[],
        );
        assert_eq!(
            bad_env.status.code(),
            Some(3),
            "expected exit 3, stdout={} stderr={}",
            String::from_utf8_lossy(&bad_env.stdout),
            String::from_utf8_lossy(&bad_env.stderr)
        );
        let bad_env_json: Value = serde_json::from_slice(&bad_env.stdout).unwrap();
        assert_eq!(bad_env_json["error_key"], "ENV_PREFIX_VIOLATION");

        // 2. TS-E2E-07 Part 2: Inject secret into built frontend bundle (`dist/bundle.js`)
        //    and assert BOTH `jooy check` AND `jooy deploy` block with exit code 2 + file:line!
        std::fs::create_dir_all(app_dir.join("dist")).unwrap();
        let fake_bundle_secret = concat!("sk_", "test_FakeLeakedClientBundleKey12345");
        std::fs::write(
            app_dir.join("dist").join("bundle.js"),
            format!("// compiled client bundle\nconst stripeKey = \"{fake_bundle_secret}\";\n"),
        )
        .unwrap();

        let check_leak = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &["--json", "check", "shop-deploy"],
            &[],
        );
        assert_eq!(
            check_leak.status.code(),
            Some(2),
            "jooy check must exit 2 when bundle-secrets detects leaked key"
        );
        let check_json: Value = serde_json::from_slice(&check_leak.stdout).unwrap();
        let probs = check_json["problems"].as_array().unwrap();
        assert!(
            probs.iter().any(|p| {
                p["suite"] == "bundle-secrets" && p["file"] == "dist/bundle.js" && p["line"] == 2
            }),
            "expected dist/bundle.js:2 in check problems, got {check_json}"
        );

        let deploy_blocked = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "deploy",
                "shop-deploy",
                "--target",
                "vercel",
                "--api-base",
                &vercel_base,
            ],
            &[],
        );
        assert_eq!(
            deploy_blocked.status.code(),
            Some(2),
            "jooy deploy must block with exit 2 on bundle-secrets leak"
        );
        let blocked_json: Value = serde_json::from_slice(&deploy_blocked.stdout).unwrap();
        assert_eq!(blocked_json["error_key"], "BUNDLE_SECRETS_DETECTED");
        assert!(
            blocked_json["message"]
                .as_str()
                .unwrap_or("")
                .contains("dist/bundle.js:2"),
            "deploy error must pinpoint dist/bundle.js:2, got {blocked_json}"
        );
        assert!(
            vercel_targets.lock().unwrap().is_empty(),
            "Vercel API must NEVER be called when bundle-secrets fails!"
        );

        // Remove leaked bundle file
        std::fs::remove_dir_all(app_dir.join("dist")).unwrap();

        // 3. Clean Vercel Preview Deploy (`X-sandbox` -> exit 0)
        let deploy_preview = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "deploy",
                "shop-deploy",
                "--target",
                "vercel",
                "--api-base",
                &vercel_base,
            ],
            &[],
        );
        assert_eq!(
            deploy_preview.status.code(),
            Some(0),
            "clean preview deploy failed: {}",
            String::from_utf8_lossy(&deploy_preview.stdout)
        );
        let preview_json: Value = serde_json::from_slice(&deploy_preview.stdout).unwrap();
        assert_eq!(preview_json["profile"], "sandbox");
        assert_eq!(
            preview_json["url_or_path"],
            "https://shop-deploy-preview-123.vercel.app"
        );

        // 4. `X-live -> Ask` Hard Safety Ceiling on `jooy deploy --prod`:
        //    Even after configuring wildcard `*` -> `allow` on `live`, `--prod` MUST still require
        //    human GUI consent (blocking with exit 5 when no GUI approver is online)!
        let _ = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "policy",
                "set",
                "jooy-cli",
                "*",
                "allow",
                "--profile",
                "live",
            ],
            &[],
        );

        let prod_no_gui = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "deploy",
                "shop-deploy",
                "--target",
                "vercel",
                "--prod",
                "--api-base",
                &vercel_base,
            ],
            &[],
        );
        assert_eq!(
            prod_no_gui.status.code(),
            Some(5),
            "deploy --prod (X-live) must never auto-allow without online GUI approval"
        );

        // Now connect a privileged GUI approver (`gui.host.token`) to approve `deploy.production`!
        let gui_token = jooy_runtime::ensure_or_load_privileged_gui_token(&home).unwrap();
        let mut gui_client = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Gui,
            client_name: "jooy-studio-gui".to_owned(),
            explicit_token: Some(gui_token),
            daemon_executable: None,
        })
        .await
        .unwrap();

        let approver_task = tokio::spawn(async move {
            for _ in 0..80 {
                let pending: ConsentListResult = gui_client
                    .call("consent.list", &EmptyParams::default())
                    .await
                    .unwrap();
                if let Some(item) = pending
                    .pending
                    .iter()
                    .find(|p| p.tool_name == "deploy.production")
                {
                    let _: ConsentRespondResult = gui_client
                        .call(
                            "consent.respond",
                            &ConsentRespondParams {
                                request_id: item.request_id.clone(),
                                scope: ConsentDecisionScope::AllowOnce,
                            },
                        )
                        .await
                        .unwrap();
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            false
        });

        let home_cl = home.clone();
        let ws_cl = workspace.clone();
        let ipc_cl = ipc.clone();
        let base_cl = vercel_base.clone();
        let prod_with_gui = tokio::task::spawn_blocking(move || {
            run_jooy_cli(
                &home_cl,
                &ws_cl,
                &ipc_cl,
                &[
                    "--json",
                    "deploy",
                    "shop-deploy",
                    "--target",
                    "vercel",
                    "--prod",
                    "--api-base",
                    &base_cl,
                ],
                &[],
            )
        })
        .await
        .unwrap();
        assert!(
            approver_task.await.unwrap(),
            "GUI approver must observe deploy.production request"
        );
        assert_eq!(
            prod_with_gui.status.code(),
            Some(0),
            "approved prod deploy failed: {}",
            String::from_utf8_lossy(&prod_with_gui.stdout)
        );
        let prod_json: Value = serde_json::from_slice(&prod_with_gui.stdout).unwrap();
        assert_eq!(prod_json["profile"], "live");
        assert_eq!(
            prod_json["url_or_path"],
            "https://shop-deploy-live.vercel.app"
        );

        // 5. Multi-Service (`http` + `worker`) Docker Compose Export (`M5-T02` / `TS-INT-10`)
        let compose_out = run_jooy_cli(
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "deploy",
                "shop-deploy",
                "--target",
                "docker-compose",
            ],
            &[],
        );
        assert_eq!(compose_out.status.code(), Some(0));
        let compose_json: Value = serde_json::from_slice(&compose_out.stdout).unwrap();
        assert_eq!(compose_json["services_exported"], 2);
        let compose_path = PathBuf::from(compose_json["url_or_path"].as_str().unwrap());
        assert!(compose_path.is_file());
        assert!(app_dir.join("Dockerfile").is_file());
        assert!(app_dir.join(".dockerignore").is_file());

        let yaml_text = std::fs::read_to_string(&compose_path).unwrap();
        assert!(yaml_text.contains("web:"));
        assert!(yaml_text.contains("worker:"));
        assert!(yaml_text.contains("condition: service_healthy"));

        // If Docker Compose CLI is installed on the host/runner, validate `docker compose config`!
        let docker_probe = Command::new("docker")
            .args(["compose", "version"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if docker_probe.is_ok_and(|s| s.success()) {
            let validate = Command::new("docker")
                .args(["compose", "-f"])
                .arg(&compose_path)
                .arg("config")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(
                validate.status.success(),
                "`docker compose config` failed:\n{}",
                String::from_utf8_lossy(&validate.stderr)
            );
        }

        let _ = run_jooy_cli(&home, &workspace, &ipc, &["--json", "daemon", "stop"], &[]);
        vercel_task.abort();
    });
}

// ============================================================================
// 3. M5-T04 & M5-T06 / TS-XPLAT-06 & TS-OOTB-01..04:
//    100% Air-Gapped + Stripped-PATH (Zero System Node/Git/pnpm) + CJK/Spaces/CRLF
//    Full Offline Bundle + Live `pi --mode rpc` Shell & Edit Closed Loop
// ============================================================================

#[derive(Clone)]
enum OotbLlmStep {
    ShellProbe {
        id: String,
    },
    ToolCall {
        id: String,
        name: String,
        args: Value,
    },
    Text(String),
}

#[derive(Clone, Default)]
struct OotbLlmState {
    captured: Arc<Mutex<Vec<Value>>>,
    steps: Arc<Mutex<VecDeque<OotbLlmStep>>>,
}

fn sse_ok(body: String) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/event-stream")],
        body,
    )
        .into_response()
}

fn sse_tool_call(call_id: &str, name: &str, args: &Value) -> String {
    let args_str = serde_json::to_string(args).unwrap();
    let c1 = json!({
        "id": "chatcmpl-ootb",
        "choices": [{
            "index": 0,
            "delta": {
                "role": "assistant",
                "tool_calls": [{
                    "index": 0,
                    "id": call_id,
                    "type": "function",
                    "function": { "name": name, "arguments": args_str }
                }]
            }
        }]
    });
    let c2 = json!({
        "id": "chatcmpl-ootb",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "tool_calls" }]
    });
    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
}

fn sse_text(text: &str) -> String {
    let c1 = json!({
        "id": "chatcmpl-ootb",
        "choices": [{ "index": 0, "delta": { "role": "assistant", "content": text } }]
    });
    let c2 = json!({
        "id": "chatcmpl-ootb",
        "choices": [{ "index": 0, "delta": {}, "finish_reason": "stop" }]
    });
    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
}

#[test]
fn ts_xplat_06_and_ootb_04_airgapped_cjk_spaces_crlf_full_bundle_pi_closed_loop() {
    run_on_8mb_stack("m5-t06-ootb-airgap", || async move {
        let tmp = tempfile::tempdir().unwrap();

        // 1. Build REAL Full Offline Bundle resources (`runtimes/node`, `runtimes/pi`, `runtimes/pi-extension-jooy`)
        let offline_res_dir = tmp.path().join("full-offline-resources");
        let build_script = repo_root_dir()
            .join("scripts")
            .join("build-offline-resources.mjs");
        let stage_status = Command::new("node")
            .arg(&build_script)
            .args(["--mode", "full", "--out"])
            .arg(&offline_res_dir)
            .current_dir(repo_root_dir())
            .status()
            .expect("run build-offline-resources.mjs --mode full");
        assert!(
            stage_status.success(),
            "build-offline-resources.mjs --mode full must succeed"
        );
        assert!(
            offline_res_dir
                .join("runtimes")
                .join("manifest.json")
                .is_file()
        );

        // 2. Start Air-Gap Canary Proxy (`TS-OOTB-04`): counts & blocks ANY non-loopback HTTP/HTTPS request!
        let external_attempts = Arc::new(AtomicUsize::new(0));
        let ext_counter = Arc::clone(&external_attempts);
        let canary_proxy = Router::new().fallback(any(move || {
            ext_counter.fetch_add(1, Ordering::SeqCst);
            async {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    "AIRGAP_VIOLATION: external network blocked in TS-OOTB-04",
                )
            }
        }));
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_url = format!("http://{}", proxy_listener.local_addr().unwrap());
        let proxy_task = tokio::spawn(async move {
            let _ = axum::serve(proxy_listener, canary_proxy).await;
        });

        // 3. Start local mock Ollama server on `127.0.0.1`
        let llm_state = OotbLlmState::default();
        let llm_state_for_route = llm_state.clone();
        let ollama_app = Router::new()
            .route(
                "/api/tags",
                get(|| async { Json(json!({ "models": [{ "name": "qwen2.5-coder:14b" }] })) }),
            )
            .route(
                "/v1/chat/completions",
                post(move |Json(body): Json<Value>| {
                    let st = llm_state_for_route.clone();
                    async move {
                        st.captured.lock().unwrap().push(body.clone());
                        let next = st.steps.lock().unwrap().pop_front();
                        match next {
                            Some(OotbLlmStep::ShellProbe { id }) => {
                                let has_bash = body["tools"]
                                    .as_array()
                                    .map(|arr| arr.iter().any(|t| t["function"]["name"] == "bash"))
                                    .unwrap_or(false);
                                if has_bash {
                                    sse_ok(sse_tool_call(
                                        &id,
                                        "bash",
                                        &json!({ "command": "echo AIRGAP_OOTB_SHELL_777" }),
                                    ))
                                } else {
                                    sse_ok(sse_tool_call(
                                        &id,
                                        "powershell",
                                        &json!({ "command": "Write-Output AIRGAP_OOTB_SHELL_777" }),
                                    ))
                                }
                            }
                            Some(OotbLlmStep::ToolCall { id, name, args }) => {
                                sse_ok(sse_tool_call(&id, &name, &args))
                            }
                            Some(OotbLlmStep::Text(t)) => sse_ok(sse_text(&t)),
                            None => sse_ok(sse_text("Done.")),
                        }
                    }
                }),
            );
        let ollama_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ollama_base = format!("http://{}", ollama_listener.local_addr().unwrap());
        let ollama_task = tokio::spawn(async move {
            let _ = axum::serve(ollama_listener, ollama_app).await;
        });

        // 4. Construct Bare-Metal Stripped `PATH` (ZERO system `node`, ZERO system `git`, ZERO `pnpm`!)
        let bare_path = {
            #[cfg(unix)]
            {
                let bare_bin = tmp.path().join("bare-unix-bin");
                std::fs::create_dir_all(&bare_bin).unwrap();
                for tool in ["sh", "bash"] {
                    for src_dir in ["/bin", "/usr/bin"] {
                        let cand = Path::new(src_dir).join(tool);
                        let dst = bare_bin.join(tool);
                        if cand.is_file() && !dst.exists() {
                            std::os::unix::fs::symlink(&cand, &dst).unwrap();
                        }
                    }
                }
                bare_bin.to_string_lossy().into_owned()
            }
            #[cfg(windows)]
            {
                let sys_root =
                    std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
                format!(r"{sys_root}\System32;{sys_root}\System32\WindowsPowerShell\v1.0")
            }
        };

        // 5. Extreme CJK + Spaces paths (`TS-XPLAT-06`)
        //    Note: Keep `JOOY_HOME` short on Unix so Unix domain socket path stays < 104 bytes (`SUN_LEN`),
        //    while putting the application workspace inside CJK + Spaces!
        let jooy_home = tmp.path().join("jh");
        let cjk_workspace = tmp.path().join("测试 用户").join("Jooy 离线工作区");
        let ootb_ipc = test_ipc_endpoint(tmp.path(), "ootb");
        std::fs::create_dir_all(jooy_home.join("pi")).unwrap();
        std::fs::write(
            jooy_home.join("pi").join("endpoints.json"),
            serde_json::to_vec_pretty(&json!({ "ollama_url": ollama_base })).unwrap(),
        )
        .unwrap();
        std::fs::create_dir_all(&cjk_workspace).unwrap();
        let _cleanup = CliDaemonCleanupGuard {
            home: jooy_home.clone(),
            workspace: cjk_workspace.clone(),
            ipc: ootb_ipc.clone(),
        };

        let offline_str = offline_res_dir.to_string_lossy().into_owned();
        let airgap_env: Vec<(&str, &str)> = vec![
            ("PATH", &bare_path),
            ("JOOY_OFFLINE_RESOURCES_DIR", &offline_str),
            ("JOOY_DISABLE_SYSTEM_GIT_BASH", "1"),
            ("HTTP_PROXY", &proxy_url),
            ("HTTPS_PROXY", &proxy_url),
            ("NODE_USE_ENV_PROXY", "1"),
            ("NO_PROXY", "127.0.0.1,localhost"),
        ];

        // Step A: `jooy doctor` & `jooy models ls` must resolve Node 22 (`OfflineBundle`) + local Ollama!
        let doc_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "doctor"],
            &airgap_env,
        );
        assert_eq!(
            doc_out.status.code(),
            Some(0),
            "airgapped jooy doctor failed: stdout={} stderr={}",
            String::from_utf8_lossy(&doc_out.stdout),
            String::from_utf8_lossy(&doc_out.stderr)
        );
        let models_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "models", "ls"],
            &airgap_env,
        );
        assert_eq!(models_out.status.code(), Some(0));
        let models_json: Value = serde_json::from_slice(&models_out.stdout).unwrap();
        assert!(
            models_json["models"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m["provider"] == "ollama" && m["id"] == "qwen2.5-coder:14b"),
            "airgap models ls must auto-discover local Ollama model"
        );
        let doc_json: Value = serde_json::from_slice(&doc_out.stdout).unwrap();
        assert_eq!(doc_json["healthy"], true);
        let node_check = doc_json["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "node_runtime")
            .expect("node_runtime check");
        assert_eq!(node_check["status"], "ok");
        assert!(
            node_check["detail"]
                .as_str()
                .unwrap_or("")
                .contains("OfflineBundle"),
            "expected OfflineBundle Node runtime, got {node_check}"
        );

        // Step B: Create app inside CJK + Spaces workspace & write CRLF (`\r\n`) source (`TS-XPLAT-06`)
        let create_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &[
                "--json",
                "app",
                "create",
                "跨境 旗舰店",
                "--slug",
                "airgap-shop",
                "-t",
                "minimal-node",
            ],
            &airgap_env,
        );
        assert_eq!(create_out.status.code(), Some(0));
        let create_json: Value = serde_json::from_slice(&create_out.stdout).unwrap();
        let app_dir = PathBuf::from(create_json["path"].as_str().unwrap());
        assert!(app_dir.to_string_lossy().contains("测试 用户"));

        let orig_server = std::fs::read_to_string(app_dir.join("server.mjs")).unwrap();
        let crlf_server = orig_server.replace("\r\n", "\n").replace('\n', "\r\n");
        std::fs::write(app_dir.join("server.mjs"), &crlf_server).unwrap();

        let cp_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "checkpoint", "airgap-shop", "-m", "crlf baseline"],
            &airgap_env,
        );
        assert_eq!(cp_out.status.code(), Some(0));
        let versions_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "versions", "airgap-shop"],
            &airgap_env,
        );
        let versions_json: Value = serde_json::from_slice(&versions_out.stdout).unwrap();
        let baseline_sha = versions_json["commits"][0]["sha"]
            .as_str()
            .unwrap()
            .to_owned();

        // Step C: Start app using bundled Node 22 (`PATH` has zero system `node`!), take DOM snapshot
        //         and real headless PNG screenshot if system Chrome/Edge is available!
        let run_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "run", "airgap-shop", "--wait-ready"],
            &airgap_env,
        );
        assert_eq!(
            run_out.status.code(),
            Some(0),
            "airgap jooy run failed: stdout={} stderr={}",
            String::from_utf8_lossy(&run_out.stdout),
            String::from_utf8_lossy(&run_out.stderr)
        );

        let snap_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "snapshot", "airgap-shop"],
            &airgap_env,
        );
        assert_eq!(snap_out.status.code(), Some(0));
        let snap_json: Value = serde_json::from_slice(&snap_out.stdout).unwrap();
        assert!(!snap_json["nodes"].as_array().unwrap().is_empty());

        if jooy_preview::screenshot::discover_headless_browser().is_some() {
            let png_path = tmp.path().join("airgap-shot.png");
            let png_str = png_path.to_string_lossy().into_owned();
            let shot_out = run_jooy_cli(
                &jooy_home,
                &cjk_workspace,
                &ootb_ipc,
                &["--json", "screenshot", "airgap-shop", "--out", &png_str],
                &airgap_env,
            );
            assert_eq!(
                shot_out.status.code(),
                Some(0),
                "headless screenshot failed: {}",
                String::from_utf8_lossy(&shot_out.stdout)
            );
            let png_bytes = std::fs::read(&png_path).unwrap();
            assert!(png_bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]));
            assert!(png_bytes.len() > 500);
        }

        // Step D: Drive REAL bundled `node` + `pi --mode rpc` + `pi-extension-jooy` (`TS-OOTB-02` & `TS-OOTB-04`):
        //         1) Execute shell command (`bash` on Unix, native `powershell` on bare Windows with zero Git!)
        //         2) Edit CRLF `server.mjs` inside CJK + Spaces workspace
        //         3) Run `jooy_problems_check` callback over IPC
        {
            let mut q = llm_state.steps.lock().unwrap();
            q.push_back(OotbLlmStep::ShellProbe {
                id: "call_ootb_shell_1".to_owned(),
            });
            q.push_back(OotbLlmStep::ToolCall {
                id: "call_ootb_edit_2".to_owned(),
                name: "edit".to_owned(),
                args: json!({
                    "path": "server.mjs",
                    "oldText": "跨境 旗舰店",
                    "newText": "跨境 旗舰店 (Airgap Pi Updated)"
                }),
            });
            q.push_back(OotbLlmStep::ToolCall {
                id: "call_ootb_check_3".to_owned(),
                name: "jooy_problems_check".to_owned(),
                args: json!({ "app_id": "airgap-shop" }),
            });
            q.push_back(OotbLlmStep::Text(
                "Air-gapped OOTB shell + edit + check completed.".to_owned(),
            ));
        }

        let chat_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &[
                "--json",
                "chat",
                "airgap-shop",
                "Run shell probe, update shop title in server.mjs, and run problems check",
                "--provider",
                "ollama",
                "--model",
                "qwen2.5-coder:14b",
            ],
            &airgap_env,
        );
        assert_eq!(
            chat_out.status.code(),
            Some(0),
            "airgap pi chat failed: stdout={} stderr={}",
            String::from_utf8_lossy(&chat_out.stdout),
            String::from_utf8_lossy(&chat_out.stderr)
        );
        let chat_json: Value = serde_json::from_slice(&chat_out.stdout).unwrap();
        assert_eq!(chat_json["status"], "completed", "turn failed: {chat_json}");

        let updated_disk = std::fs::read_to_string(app_dir.join("server.mjs")).unwrap();
        assert!(
            updated_disk.contains("跨境 旗舰店 (Airgap Pi Updated)"),
            "pi edit must update CRLF server.mjs inside CJK+spaces directory"
        );

        let captured_reqs = llm_state.captured.lock().unwrap().clone();
        let serialized_reqs = serde_json::to_string(&captured_reqs).unwrap();
        assert!(
            serialized_reqs.contains("AIRGAP_OOTB_SHELL_777"),
            "pi shell tool (bash / bare-Windows powershell) must execute and return AIRGAP_OOTB_SHELL_777"
        );

        // Step E: Revert via vendored `git2` back to `baseline_sha`
        let rev_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "revert", "airgap-shop", &baseline_sha],
            &airgap_env,
        );
        assert_eq!(rev_out.status.code(), Some(0));
        let reverted_disk = std::fs::read_to_string(app_dir.join("server.mjs")).unwrap();
        assert!(!reverted_disk.contains("Airgap Pi Updated"));

        // Step F: Stop app, purge directory (verifying zero Windows file-lock residue!), and stop daemon
        let stop_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "stop", "airgap-shop"],
            &airgap_env,
        );
        assert_eq!(stop_out.status.code(), Some(0));

        let rm_out = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "app", "rm", "airgap-shop", "--purge", "--yes"],
            &airgap_env,
        );
        assert_eq!(
            rm_out.status.code(),
            Some(0),
            "app rm --purge failed: {}",
            String::from_utf8_lossy(&rm_out.stdout)
        );
        assert!(
            !app_dir.exists(),
            "purged app directory must be 100% removed with zero open handle locks"
        );

        let _ = run_jooy_cli(
            &jooy_home,
            &cjk_workspace,
            &ootb_ipc,
            &["--json", "daemon", "stop"],
            &airgap_env,
        );

        // Step G: Mathematical proof of 0 external network requests (`TS-OOTB-04`)!
        assert_eq!(
            external_attempts.load(Ordering::SeqCst),
            0,
            "TS-OOTB-04 violated: Air-Gap Canary Proxy intercepted external network requests!"
        );

        ollama_task.abort();
        proxy_task.abort();
    });
}
