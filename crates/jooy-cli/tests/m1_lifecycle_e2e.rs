//! End-to-end CLI lifecycle, exit-code contract, and security redline test (`TS-E2E-01` & `TS-E2E-07`).

use std::path::Path;
use std::process::{Command, Output};

use jooy_preview::screenshot::discover_headless_browser;
use jooy_types::{
    AppDeleteResult, AppDetailResult, AppStatusResult, AppStopResult, DoctorResult,
    PreviewScreenshotResult, PreviewSnapshotResult, ProblemsCheckResult, VersionCheckpointResult,
    VersionRevertResult,
};

fn test_ipc_endpoint(dir: &Path) -> String {
    #[cfg(unix)]
    {
        dir.join("m1-e2e.sock").to_string_lossy().into_owned()
    }
    #[cfg(windows)]
    {
        let _ = dir;
        format!(r"\\.\pipe\jooy-m1-e2e-{}", std::process::id())
    }
}

fn run_jooy(exe: &str, home: &Path, workspace: &Path, ipc: &str, args: &[&str]) -> Output {
    Command::new(exe)
        .args(args)
        .env("JOOY_HOME", home)
        .env("JOOY_WORKSPACE", workspace)
        .env("JOOY_IPC_ENDPOINT", ipc)
        .output()
        .expect("spawn jooy CLI")
}

#[test]
fn ts_e2e_01_and_07_full_cli_lifecycle_exit_codes_and_security_redlines() {
    let exe = env!("CARGO_BIN_EXE_jooy");
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let workspace = temp.path().join("workspace");
    let ipc = test_ipc_endpoint(temp.path());

    // 1. `jooy doctor --json` -> exit 0
    let doc_out = run_jooy(exe, &home, &workspace, &ipc, &["--json", "doctor"]);
    assert_eq!(
        doc_out.status.code(),
        Some(0),
        "doctor failed: {}",
        String::from_utf8_lossy(&doc_out.stderr)
    );
    let doc: DoctorResult = serde_json::from_slice(&doc_out.stdout).unwrap();
    assert!(doc.healthy);

    // 2. Missing app lookup -> exit code 4 (`APP_NOT_FOUND`)
    let missing_out = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "app", "get", "nonexistent-shop"],
    );
    assert_eq!(missing_out.status.code(), Some(4));

    // 3. `jooy app create "Aurora Store" --template minimal-node --json` -> exit 0
    let create_out = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &[
            "--json",
            "app",
            "create",
            "Aurora Store",
            "--template",
            "minimal-node",
        ],
    );
    assert_eq!(create_out.status.code(), Some(0));
    let created: AppDetailResult = serde_json::from_slice(&create_out.stdout).unwrap();
    assert_eq!(created.slug, "aurora-store");
    let initial_sha = created.head_commit.expect("initial git2 commit SHA");

    // 4. `TS-E2E-07`: Attempting to store a live Stripe secret (`sk_live_*`) into `sandbox` MUST fail with exit code 3!
    let live_key = format!("sk_{}_{}", "live", "AccidentalProdKey999");
    let bad_env_out = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &[
            "--json",
            "env",
            "set",
            "aurora-store",
            "STRIPE_SECRET_KEY",
            &live_key,
            "--profile",
            "sandbox",
        ],
    );
    assert_eq!(
        bad_env_out.status.code(),
        Some(3),
        "sandbox must reject sk_live_* with exit code 3"
    );

    // 5. `jooy run aurora-store --wait-ready --json` -> exit 0 & preview proxy live!
    let run_out = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "run", "aurora-store", "--wait-ready"],
    );
    assert_eq!(
        run_out.status.code(),
        Some(0),
        "run failed: stdout={} stderr={}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    let running: AppStatusResult = serde_json::from_slice(&run_out.stdout).unwrap();
    assert!(running.running);
    assert!(running.primary_preview_url.is_some());

    // 6. `jooy snapshot aurora-store --json` -> returns compact DOM tree with `data-jooy-loc`!
    let snap_out = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "snapshot", "aurora-store"],
    );
    assert_eq!(snap_out.status.code(), Some(0));
    let snap: PreviewSnapshotResult = serde_json::from_slice(&snap_out.stdout).unwrap();
    assert_eq!(snap.title.as_deref(), Some("Aurora Store"));
    assert!(snap.nodes.iter().any(|n| n.source_loc.is_some()));

    // 7. `jooy screenshot aurora-store --out ... --json` (when headless browser is present)
    if discover_headless_browser().is_some() {
        let shot_file = temp.path().join("aurora.png");
        let shot_out = run_jooy(
            exe,
            &home,
            &workspace,
            &ipc,
            &[
                "--json",
                "screenshot",
                "aurora-store",
                "--out",
                shot_file.to_str().unwrap(),
            ],
        );
        assert_eq!(
            shot_out.status.code(),
            Some(0),
            "screenshot failed: {}",
            String::from_utf8_lossy(&shot_out.stdout)
        );
        let shot: PreviewScreenshotResult = serde_json::from_slice(&shot_out.stdout).unwrap();
        assert!(shot.bytes > 1024.0);
        assert!(shot_file.is_file());
    }

    // 8. Clean check -> exit 0; then inject JS syntax error + leaked `sk_test_` -> `jooy check` exits with code 2!
    let clean_chk = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "check", "aurora-store"],
    );
    assert_eq!(clean_chk.status.code(), Some(0));

    let app_path = Path::new(&created.path);
    let fake_test_key = format!("sk_{}_{}", "test", "HardcodedClientKey123");
    std::fs::write(
        app_path.join("broken.mjs"),
        format!("const k = \"{fake_test_key}\";\nfunction broken( {{\n"),
    )
    .unwrap();

    let broken_chk = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "check", "aurora-store"],
    );
    assert_eq!(
        broken_chk.status.code(),
        Some(2),
        "jooy check must return exit code 2 when compile or secret-leak diagnostics exist"
    );
    let chk_res: ProblemsCheckResult = serde_json::from_slice(&broken_chk.stdout).unwrap();
    assert!(chk_res.error_count >= 2);

    // 9. `jooy checkpoint` + `jooy revert` back to `initial_sha` -> `broken.mjs` removed -> `jooy check` returns exit 0!
    let cp_out = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &[
            "--json",
            "checkpoint",
            "aurora-store",
            "-m",
            "Broken experiment",
        ],
    );
    assert_eq!(cp_out.status.code(), Some(0));
    let cp_res: VersionCheckpointResult = serde_json::from_slice(&cp_out.stdout).unwrap();
    assert!(cp_res.created);

    let rev_out = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "revert", "aurora-store", &initial_sha],
    );
    assert_eq!(rev_out.status.code(), Some(0));
    let rev_res: VersionRevertResult = serde_json::from_slice(&rev_out.stdout).unwrap();
    assert_eq!(rev_res.target_commit, initial_sha);
    assert!(!app_path.join("broken.mjs").exists());

    let healed_chk = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "check", "aurora-store"],
    );
    assert_eq!(healed_chk.status.code(), Some(0));

    // 10. `jooy stop` -> `jooy app rm --purge` without `--yes` (exit 3) -> `jooy app rm --purge --yes` (exit 0) -> `daemon stop`
    let stop_out = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "stop", "aurora-store"],
    );
    assert_eq!(stop_out.status.code(), Some(0));
    let stop_res: AppStopResult = serde_json::from_slice(&stop_out.stdout).unwrap();
    assert!(stop_res.stopped);

    let rm_no_yes = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "app", "rm", "aurora-store", "--purge"],
    );
    assert_eq!(rm_no_yes.status.code(), Some(3));

    let rm_ok = run_jooy(
        exe,
        &home,
        &workspace,
        &ipc,
        &["--json", "app", "rm", "aurora-store", "--purge", "--yes"],
    );
    assert_eq!(rm_ok.status.code(), Some(0));
    let rm_res: AppDeleteResult = serde_json::from_slice(&rm_ok.stdout).unwrap();
    assert!(rm_res.purged);
    assert!(!app_path.exists());

    let d_stop = run_jooy(exe, &home, &workspace, &ipc, &["--json", "daemon", "stop"]);
    assert_eq!(d_stop.status.code(), Some(0));
}
