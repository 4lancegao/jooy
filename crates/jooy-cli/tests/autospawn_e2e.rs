use std::collections::HashSet;
use std::path::Path;
use std::process::Command;

use jooy_types::PingResult;

fn test_ipc_endpoint(dir: &Path) -> String {
    #[cfg(unix)]
    {
        dir.join("e2e.sock").to_string_lossy().into_owned()
    }
    #[cfg(windows)]
    {
        let _ = dir;
        format!(r"\\.\pipe\jooy-cli-e2e-{}", std::process::id())
    }
}

#[test]
fn ts_int_02_concurrent_cli_subprocesses_autospawn_single_daemon_and_stop() {
    let exe = env!("CARGO_BIN_EXE_jooy");
    let temp = tempfile::tempdir().expect("tempdir");
    let home = temp.path().join("home");
    let ipc = test_ipc_endpoint(temp.path());

    // Launch 10 concurrent `jooy ping --json` OS processes against an empty JOOY_HOME.
    let mut handles = Vec::new();
    for i in 0..10 {
        let exe_path = exe.to_owned();
        let home_i = home.clone();
        let ipc_i = ipc.clone();
        handles.push(std::thread::spawn(move || {
            let output = Command::new(exe_path)
                .args(["--json", "ping", "--echo", &format!("cli-{i}")])
                .env("JOOY_HOME", &home_i)
                .env("JOOY_IPC_ENDPOINT", &ipc_i)
                .output()
                .expect("run jooy ping");
            assert!(
                output.status.success(),
                "jooy ping failed: stdout={} stderr={}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
            let parsed: PingResult =
                serde_json::from_slice(&output.stdout).expect("parse PingResult JSON");
            assert!(parsed.pong);
            assert_eq!(parsed.echo.as_deref(), Some(format!("cli-{i}").as_str()));
            parsed.daemon_pid
        }));
    }

    let mut pids = HashSet::new();
    for h in handles {
        pids.insert(h.join().expect("join cli thread"));
    }

    assert_eq!(
        pids.len(),
        1,
        "all 10 concurrent CLI clients must share a single auto-spawned daemon PID, got: {pids:?}"
    );

    // Gracefully stop the spawned daemon.
    let stop_out = Command::new(exe)
        .args(["--json", "daemon", "stop"])
        .env("JOOY_HOME", &home)
        .env("JOOY_IPC_ENDPOINT", &ipc)
        .output()
        .expect("run jooy daemon stop");
    assert!(stop_out.status.success());
}
