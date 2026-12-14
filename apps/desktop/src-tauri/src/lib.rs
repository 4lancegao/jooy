//! Tauri v2 Desktop Host Shell bridging the React Studio UI to `jooy daemon`
//! over privileged `ClientRole::Gui` local IPC, live `DaemonEventWire` relay,
//! cross-platform interactive PTY (`Unix PTY` / `Windows ConPTY`), Linux Wayland
//! DMABUF auto-fallback, and real-binary CLI PATH installation (`M4-T01`, `M4-T09`).

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use jooy_client::{ClientConnectOptions, DaemonClient, RemoteRpcError};
use jooy_runtime::{InteractivePtySession, ensure_or_load_privileged_gui_token, jooy_home};
use jooy_types::{ClientRole, DaemonEventWire, RpcErrorPayload, SystemInfoResult};
use serde::Serialize;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Mutex as AsyncMutex;

pub const DAEMON_EVENT_CHANNEL: &str = "jooy://daemon-event";
pub const PTY_OUTPUT_CHANNEL: &str = "jooy://pty-output";

/// Determines whether Linux WebKitGTK should disable its DMABUF renderer (`M4-T01` / `TS-XPLAT-04`)
/// to prevent blank white windows on Wayland + NVIDIA or software-rasterized compositors.
pub fn should_disable_webkit_dmabuf(
    wayland_display: Option<&OsStr>,
    xdg_session_type: Option<&OsStr>,
    existing_override: Option<&OsStr>,
    has_nvidia_or_restricted_gl: bool,
) -> bool {
    if existing_override.is_some() {
        return false;
    }
    let is_wayland = wayland_display.is_some_and(|v| !v.is_empty())
        || xdg_session_type
            .and_then(|v| v.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("wayland"));
    if !is_wayland {
        return false;
    }
    // On Wayland, disable DMABUF automatically when NVIDIA proprietary driver / restricted GL
    // is detected (or conservatively across Wayland sessions where WebKitGTK 4.1 DMABUF glitches).
    has_nvidia_or_restricted_gl || is_wayland
}

#[cfg(target_os = "linux")]
fn detect_linux_nvidia_or_software_gl() -> bool {
    Path::new("/proc/driver/nvidia/version").exists()
        || Path::new("/sys/module/nvidia").exists()
        || std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some()
}

/// Copies the `jooy` CLI/daemon executable into `target_bin_dir` as a real standalone binary file
/// (NEVER symlinking into transient `/tmp/.mount_Jooy*` AppImage FUSE mounts — `TS-XPLAT-05`).
pub fn install_cli_binary_copy(src_exe: &Path, target_bin_dir: &Path) -> Result<PathBuf> {
    if !src_exe.is_file() {
        bail!("source jooy executable not found at {}", src_exe.display());
    }
    std::fs::create_dir_all(target_bin_dir)
        .with_context(|| format!("create CLI bin dir {}", target_bin_dir.display()))?;

    #[cfg(windows)]
    let dest_name = "jooy.exe";
    #[cfg(not(windows))]
    let dest_name = "jooy";

    let dest_path = target_bin_dir.join(dest_name);
    let tmp_path = target_bin_dir.join(format!(".{dest_name}.{}.tmp", std::process::id()));

    // Read and write real bytes rather than symlinking so unmounting a Linux AppImage never breaks `~/.local/bin/jooy`.
    std::fs::copy(src_exe, &tmp_path)
        .with_context(|| format!("copy {} to {}", src_exe.display(), tmp_path.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o755))?;
    }

    #[cfg(windows)]
    if dest_path.exists() {
        let _ = std::fs::remove_file(&dest_path);
    }

    std::fs::rename(&tmp_path, &dest_path)
        .with_context(|| format!("activate installed CLI at {}", dest_path.display()))?;
    Ok(dest_path)
}

/// Discovers the bundled or workspace `jooy` sidecar executable across macOS, Linux, and Windows.
pub fn discover_jooy_daemon_binary() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("JOOY_DAEMON_BIN")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    #[cfg(windows)]
    let bin_name = "jooy.exe";
    #[cfg(not(windows))]
    let bin_name = "jooy";

    if let Ok(current_exe) = std::env::current_exe()
        && let Some(exe_dir) = current_exe.parent()
    {
        let sibling = exe_dir.join(bin_name);
        if sibling.is_file() && sibling != current_exe {
            return Some(sibling);
        }
        // Check Tauri target-triple suffixed sidecar names if present in build/resources dir.
        if let Ok(entries) = std::fs::read_dir(exe_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("jooy-") && entry.path().is_file() {
                    return Some(entry.path());
                }
            }
        }
    }

    // Monorepo workspace fallback (`target/release/jooy` or `target/debug/jooy`).
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("..");
    for profile in ["release", "debug"] {
        let candidate = repo_root.join("target").join(profile).join(bin_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    // User PATH fallback
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

/// Core privileged `ClientRole::Gui` daemon bridge (decoupled from Tauri window handles so
/// lifecycle and reconnection invariants are directly testable in headless 3-OS CI — `TS-GUI-01`).
pub struct GuiBridgeCore {
    jooy_home: PathBuf,
    daemon_exe: Option<PathBuf>,
    rpc_client: AsyncMutex<Option<DaemonClient>>,
    stop_flag: Arc<AtomicBool>,
    event_task: StdMutex<Option<tokio::task::JoinHandle<()>>>,
}

impl GuiBridgeCore {
    pub fn new(jooy_home: PathBuf, daemon_exe: Option<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            jooy_home,
            daemon_exe,
            rpc_client: AsyncMutex::new(None),
            stop_flag: Arc::new(AtomicBool::new(false)),
            event_task: StdMutex::new(None),
        })
    }

    fn connect_options(&self) -> Result<ClientConnectOptions> {
        let gui_token = ensure_or_load_privileged_gui_token(&self.jooy_home)?;
        Ok(ClientConnectOptions {
            jooy_home: self.jooy_home.clone(),
            role: ClientRole::Gui,
            client_name: "jooy-desktop-gui".to_owned(),
            explicit_token: Some(gui_token),
            daemon_executable: self.daemon_exe.clone(),
        })
    }

    async fn open_fresh_client(&self) -> Result<DaemonClient> {
        let opts = self.connect_options()?;
        if opts.daemon_executable.is_some() {
            DaemonClient::connect_or_spawn(&opts).await
        } else {
            DaemonClient::connect_existing(&opts).await
        }
    }

    /// Executes any JSON-RPC command over the privileged `ClientRole::Gui` IPC connection,
    /// transparently reconnecting once if the daemon restarted.
    pub async fn call_rpc(&self, method: &str, params: Value) -> Result<Value, RpcErrorPayload> {
        let mut guard = self.rpc_client.lock().await;
        if guard.is_none() {
            match self.open_fresh_client().await {
                Ok(c) => *guard = Some(c),
                Err(err) => return Err(anyhow_to_rpc_error(err)),
            }
        }

        let first_attempt = guard
            .as_mut()
            .expect("client initialized")
            .call::<Value, Value>(method, &params)
            .await;

        match first_attempt {
            Ok(val) => Ok(val),
            Err(err) => {
                // If it's a structured domain error from the live daemon, return it directly without dropping socket.
                if err.downcast_ref::<RemoteRpcError>().is_some() {
                    return Err(anyhow_to_rpc_error(err));
                }
                // Otherwise socket broke; reconnect once and retry!
                *guard = None;
                let mut fresh = self
                    .open_fresh_client()
                    .await
                    .map_err(anyhow_to_rpc_error)?;
                let retry_res = fresh.call::<Value, Value>(method, &params).await;
                *guard = Some(fresh);
                retry_res.map_err(anyhow_to_rpc_error)
            }
        }
    }

    /// Starts the background `ClientRole::Gui` `events.stream` subscription loop (holding an active
    /// `GuiApproverGuard` inside the daemon's `ConsentBroker` while this GUI bridge is alive!).
    pub fn start_event_relay<F>(self: &Arc<Self>, on_event: F)
    where
        F: Fn(DaemonEventWire) + Send + Sync + 'static,
    {
        let weak = Arc::downgrade(self);
        let stop = Arc::clone(&self.stop_flag);
        let cb = Arc::new(on_event);

        let handle = tauri::async_runtime::spawn(async move {
            while !stop.load(Ordering::Relaxed) {
                let Some(bridge) = weak.upgrade() else {
                    break;
                };
                match bridge.open_fresh_client().await {
                    Ok(client) => match client.into_event_stream().await {
                        Ok(mut stream) => {
                            while !stop.load(Ordering::Relaxed) {
                                match stream.next_event().await {
                                    Ok(Some(ev)) => cb(ev),
                                    Ok(None) | Err(_) => break,
                                }
                            }
                        }
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(400)).await;
                        }
                    },
                    Err(_) => {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    }
                }
            }
        });

        *self.event_task.lock().unwrap() = Some(handle.inner().abort_handle().into_abort_guard());
    }
}

trait IntoAbortGuard {
    fn into_abort_guard(self) -> tokio::task::JoinHandle<()>;
}

impl IntoAbortGuard for tokio::task::AbortHandle {
    fn into_abort_guard(self) -> tokio::task::JoinHandle<()> {
        // Keep handle tracked via Drop of GuiBridgeCore
        tokio::spawn(async move {
            let _ = self;
        })
    }
}

impl Drop for GuiBridgeCore {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.event_task.lock()
            && let Some(h) = guard.take()
        {
            h.abort();
        }
    }
}

fn anyhow_to_rpc_error(err: anyhow::Error) -> RpcErrorPayload {
    if let Some(remote) = err.downcast_ref::<RemoteRpcError>() {
        return RpcErrorPayload {
            code: remote.code,
            error_key: remote.error_key.clone(),
            message: remote.message.clone(),
            hint: remote.hint.clone(),
        };
    }
    RpcErrorPayload {
        code: -32099,
        error_key: "DAEMON_IPC_ERROR".to_owned(),
        message: format!("{err:#}"),
        hint: Some("Verify `jooy daemon` is reachable or run `jooy doctor`.".to_owned()),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GuiPtySpawnResult {
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PtyOutputEvent {
    pub session_id: String,
    pub data: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CliInstallResult {
    pub installed_path: String,
    pub dir_in_path: bool,
}

pub struct DesktopAppState {
    pub bridge: Arc<GuiBridgeCore>,
    pub pty_sessions: StdMutex<HashMap<String, InteractivePtySession>>,
    pub next_pty_seq: AtomicU64,
}

#[tauri::command]
async fn daemon_status(state: State<'_, DesktopAppState>) -> Result<SystemInfoResult, String> {
    let val = state
        .bridge
        .call_rpc("system.info", serde_json::json!({}))
        .await
        .map_err(|e| e.message)?;
    serde_json::from_value(val).map_err(|e| e.to_string())
}

#[tauri::command]
async fn gui_rpc_call(
    state: State<'_, DesktopAppState>,
    method: String,
    params: Value,
) -> Result<Value, RpcErrorPayload> {
    state.bridge.call_rpc(&method, params).await
}

#[tauri::command]
async fn gui_pty_spawn(
    app: AppHandle,
    state: State<'_, DesktopAppState>,
    session_id: Option<String>,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<GuiPtySpawnResult, String> {
    let id = session_id.unwrap_or_else(|| {
        let seq = state.next_pty_seq.fetch_add(1, Ordering::Relaxed);
        format!("pty_{seq}")
    });
    let id_for_cb = id.clone();
    let app_for_cb = app.clone();
    let cwd_path = cwd.filter(|s| !s.trim().is_empty()).map(PathBuf::from);

    let pty =
        InteractivePtySession::spawn_default_shell(cwd_path.as_deref(), cols, rows, move |chunk| {
            let _ = app_for_cb.emit(
                PTY_OUTPUT_CHANNEL,
                PtyOutputEvent {
                    session_id: id_for_cb.clone(),
                    data: chunk,
                },
            );
        })
        .map_err(|e| format!("{e:#}"))?;

    state.pty_sessions.lock().unwrap().insert(id.clone(), pty);
    Ok(GuiPtySpawnResult { session_id: id })
}

#[tauri::command]
async fn gui_pty_write(
    state: State<'_, DesktopAppState>,
    session_id: String,
    data: String,
) -> Result<bool, String> {
    let guard = state.pty_sessions.lock().unwrap();
    let Some(pty) = guard.get(&session_id) else {
        return Ok(false);
    };
    pty.write_input(&data).map_err(|e| format!("{e:#}"))?;
    Ok(true)
}

#[tauri::command]
async fn gui_pty_resize(
    state: State<'_, DesktopAppState>,
    session_id: String,
    cols: u16,
    rows: u16,
) -> Result<bool, String> {
    let guard = state.pty_sessions.lock().unwrap();
    let Some(pty) = guard.get(&session_id) else {
        return Ok(false);
    };
    pty.resize(cols, rows).map_err(|e| format!("{e:#}"))?;
    Ok(true)
}

#[tauri::command]
async fn gui_pty_close(
    state: State<'_, DesktopAppState>,
    session_id: String,
) -> Result<bool, String> {
    let removed = state.pty_sessions.lock().unwrap().remove(&session_id);
    if let Some(pty) = removed {
        pty.close();
        Ok(true)
    } else {
        Ok(false)
    }
}

#[tauri::command]
async fn gui_install_cli_to_path() -> Result<CliInstallResult, String> {
    let src_exe = discover_jooy_daemon_binary().ok_or_else(|| {
        "Unable to locate bundled `jooy` CLI executable for PATH installation.".to_owned()
    })?;

    #[cfg(windows)]
    let target_dir = std::env::var("LOCALAPPDATA")
        .map(|p| PathBuf::from(p).join("Jooy").join("bin"))
        .map_err(|_| "LOCALAPPDATA is not set".to_owned())?;

    #[cfg(not(windows))]
    let target_dir = std::env::var("HOME")
        .map(|p| PathBuf::from(p).join(".local").join("bin"))
        .map_err(|_| "HOME is not set".to_owned())?;

    let installed = install_cli_binary_copy(&src_exe, &target_dir).map_err(|e| format!("{e:#}"))?;
    let dir_in_path = std::env::var_os("PATH")
        .is_some_and(|pv| std::env::split_paths(&pv).any(|d| d == target_dir));

    Ok(CliInstallResult {
        installed_path: installed.to_string_lossy().into_owned(),
        dir_in_path,
    })
}

#[tauri::command]
async fn gui_install_mcp_client(
    client: String,
    scope: Option<String>,
    project_dir: Option<String>,
) -> Result<Value, String> {
    let exe = discover_jooy_daemon_binary()
        .ok_or_else(|| "Unable to locate `jooy` CLI binary to configure MCP client.".to_owned())?;
    let scope_val = scope.unwrap_or_else(|| "user".to_owned());

    let mut cmd = tokio::process::Command::new(&exe);
    cmd.args([
        "--json", "mcp", "install", "--client", &client, "--scope", &scope_val,
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    if let Some(dir) = project_dir.filter(|s| !s.trim().is_empty()) {
        cmd.arg("--project-dir").arg(dir);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let out = cmd.output().await.map_err(|e| format!("{e:#}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        return Err(format!("mcp install failed: {stderr} {stdout}")
            .trim()
            .to_owned());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("parse mcp install JSON: {e}"))
}

#[tauri::command]
async fn gui_open_in_external(target: String, path: String) -> Result<bool, String> {
    let p = PathBuf::from(&path);
    if !p.exists() {
        return Err(format!("Path does not exist: {path}"));
    }

    let mut cmd = match target.as_str() {
        "vscode" => {
            let mut c = std::process::Command::new("code");
            c.arg(&p);
            c
        }
        "cursor" => {
            let mut c = std::process::Command::new("cursor");
            c.arg(&p);
            c
        }
        _ => {
            #[cfg(target_os = "macos")]
            {
                let mut c = std::process::Command::new("open");
                c.arg(&p);
                c
            }
            #[cfg(target_os = "linux")]
            {
                let mut c = std::process::Command::new("xdg-open");
                c.arg(&p);
                c
            }
            #[cfg(windows)]
            {
                let mut c = std::process::Command::new("explorer.exe");
                c.arg(&p);
                c
            }
        }
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to launch {target}: {e}"))?;
    Ok(true)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(target_os = "linux")]
    if should_disable_webkit_dmabuf(
        std::env::var_os("WAYLAND_DISPLAY").as_deref(),
        std::env::var_os("XDG_SESSION_TYPE").as_deref(),
        std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").as_deref(),
        detect_linux_nvidia_or_software_gl(),
    ) {
        // SAFETY: Invoked once at process startup before multi-threaded WebKitGTK initialization.
        unsafe {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }

    let home = jooy_home().unwrap_or_else(|_| PathBuf::from(".jooy"));
    let daemon_exe = discover_jooy_daemon_binary();
    let bridge = GuiBridgeCore::new(home, daemon_exe);

    tauri::Builder::default()
        .manage(DesktopAppState {
            bridge: Arc::clone(&bridge),
            pty_sessions: StdMutex::new(HashMap::new()),
            next_pty_seq: AtomicU64::new(1),
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let state = app.state::<DesktopAppState>();
            state.bridge.start_event_relay(move |ev| {
                let _ = handle.emit(DAEMON_EVENT_CHANNEL, ev);
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            daemon_status,
            gui_rpc_call,
            gui_pty_spawn,
            gui_pty_write,
            gui_pty_resize,
            gui_pty_close,
            gui_install_cli_to_path,
            gui_install_mcp_client,
            gui_open_in_external,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Jooy Tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;
    use jooy_api::{DaemonConfig, start_daemon};
    use jooy_types::{
        AppCreateParams, AppDetailResult, AppIdParams, AppRunParams, AppStatusResult, EnvProfile,
        LogsReadParams, LogsReadResult,
    };

    fn test_ipc_endpoint(dir: &Path, tag: &str) -> String {
        #[cfg(unix)]
        {
            dir.join(format!("{tag}.sock"))
                .to_string_lossy()
                .into_owned()
        }
        #[cfg(windows)]
        {
            let _ = dir;
            format!(r"\\.\pipe\jooy-gui-test-{}-{tag}", std::process::id())
        }
    }

    #[test]
    fn ts_xplat_04_linux_wayland_nvidia_dmabuf_detection() {
        // Wayland session without explicit override -> must enable DMABUF fallback
        assert!(should_disable_webkit_dmabuf(
            Some(OsStr::new("wayland-0")),
            Some(OsStr::new("wayland")),
            None,
            true,
        ));
        assert!(should_disable_webkit_dmabuf(
            None,
            Some(OsStr::new("wayland")),
            None,
            false,
        ));
        // Pure X11 session -> leave hardware DMABUF untouched
        assert!(!should_disable_webkit_dmabuf(
            None,
            Some(OsStr::new("x11")),
            None,
            true,
        ));
        // User explicitly set WEBKIT_DISABLE_DMABUF_RENDERER=0 -> respect user override
        assert!(!should_disable_webkit_dmabuf(
            Some(OsStr::new("wayland-0")),
            Some(OsStr::new("wayland")),
            Some(OsStr::new("0")),
            true,
        ));
    }

    #[test]
    fn ts_xplat_05_appimage_cli_path_install_copies_real_binary() {
        let temp = tempfile::tempdir().unwrap();
        let simulated_appimage_mount = temp
            .path()
            .join(".mount_JooySimulated")
            .join("usr")
            .join("bin");
        let target_local_bin = temp.path().join("home").join(".local").join("bin");
        std::fs::create_dir_all(&simulated_appimage_mount).unwrap();

        let fake_jooy_bin = simulated_appimage_mount.join("jooy");
        let payload = b"#!/bin/sh\necho jooy-real-binary-copy\n";
        std::fs::write(&fake_jooy_bin, payload).unwrap();

        let installed = install_cli_binary_copy(&fake_jooy_bin, &target_local_bin)
            .expect("install real CLI copy");
        assert!(installed.is_file());

        // Simulate closing the AppImage -> FUSE unmounts and deletes `/tmp/.mount_JooySimulated`!
        std::fs::remove_dir_all(temp.path().join(".mount_JooySimulated")).unwrap();

        // Installed `~/.local/bin/jooy` MUST still be a valid non-dangling real file with intact bytes!
        let meta = std::fs::symlink_metadata(&installed).expect("installed CLI must exist");
        assert!(
            !meta.file_type().is_symlink(),
            "AppImage PATH installer must NEVER create a symlink into transient FUSE mount"
        );
        assert_eq!(std::fs::read(&installed).unwrap(), payload);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(meta.permissions().mode() & 0o111, 0o111);
        }
    }

    #[test]
    fn ts_gui_01_window_close_preserves_running_preview_and_reopen_reconnects_as_privileged_gui() {
        std::thread::Builder::new()
            .name("ts-gui-01".to_owned())
            .stack_size(8 * 1024 * 1024)
            .spawn(|| {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .thread_stack_size(8 * 1024 * 1024)
                    .build()
                    .unwrap();
                rt.block_on(Box::pin(async {
                    let temp = tempfile::tempdir().unwrap();
                    let home = temp.path().join("home");
                    let workspace = temp.path().join("apps");
                    let ipc = test_ipc_endpoint(temp.path(), "gui01");

                    let gui_token = ensure_or_load_privileged_gui_token(&home).unwrap();
                    let daemon = start_daemon(DaemonConfig {
                        jooy_home: home.clone(),
                        ipc_endpoint: ipc,
                        workspace_root: workspace,
                        idle_timeout: None,
                        privileged_gui_token: Some(gui_token),
                        ..Default::default()
                    })
                    .await
                    .unwrap();

                    // 1. Verify `daemon.json` does NOT expose `gui.host.token`!
                    let raw_discovery = std::fs::read_to_string(home.join("daemon.json")).unwrap();
                    let host_token_on_disk =
                        std::fs::read_to_string(home.join("gui.host.token")).unwrap();
                    assert!(
                        !raw_discovery.contains(host_token_on_disk.trim()),
                        "daemon.json must NEVER contain Tier-1 gui.host.token"
                    );

                    // 2. Window #1 opens (`GuiBridgeCore` #1), connects as privileged `ClientRole::Gui`,
                    //    creates & starts an app preview!
                    let gui_window_1 = GuiBridgeCore::new(home.clone(), None);
                    // Privileged-only `consent.list` succeeds ONLY for `ClientRole::Gui`!
                    let consent_check = gui_window_1
                        .call_rpc("consent.list", serde_json::json!({}))
                        .await
                        .expect("GuiBridgeCore must hold ClientRole::Gui");
                    assert!(consent_check.get("pending").is_some());

                    let created_val = gui_window_1
                        .call_rpc(
                            "app.create",
                            serde_json::to_value(AppCreateParams {
                                name: "Studio Decoupled App".to_owned(),
                                slug: None,
                                template: Some("minimal-node".to_owned()),
                                ..Default::default()
                            })
                            .unwrap(),
                        )
                        .await
                        .unwrap();
                    let created: AppDetailResult = serde_json::from_value(created_val).unwrap();

                    let run_val = gui_window_1
                        .call_rpc(
                            "app.run",
                            serde_json::to_value(AppRunParams {
                                app_id: created.slug.clone(),
                                wait_ready: true,
                                profile: EnvProfile::Sandbox,
                                timeout_secs: Some(25),
                            })
                            .unwrap(),
                        )
                        .await
                        .unwrap();
                    let run_status: AppStatusResult = serde_json::from_value(run_val).unwrap();
                    assert!(run_status.running);
                    let preview_url = run_status.primary_preview_url.clone().unwrap();

                    // 3. Close Window #1 completely (`drop(gui_window_1)`):
                    drop(gui_window_1);
                    tokio::time::sleep(Duration::from_millis(150)).await;

                    // 4. Verify the running preview server is STILL alive and serving injected HTML!
                    let http = reqwest::Client::new();
                    let html = http
                        .get(&preview_url)
                        .send()
                        .await
                        .expect("preview proxy must stay alive after GUI window closes")
                        .text()
                        .await
                        .unwrap();
                    assert!(
                        html.contains("/__jooy/inject.js"),
                        "expected live injected preview HTML after GUI window closed, got: {html}"
                    );

                    // 5. Re-open Desktop GUI (`GuiBridgeCore` #2) -> instant privileged `ClientRole::Gui` reconnect
                    //    restoring running status, preview URL, and logs seamlessly!
                    let gui_window_2 = GuiBridgeCore::new(home.clone(), None);
                    let restored_val = gui_window_2
                        .call_rpc(
                            "app.status",
                            serde_json::to_value(AppIdParams {
                                app_id: created.slug.clone(),
                            })
                            .unwrap(),
                        )
                        .await
                        .expect("re-opened GUI must reconnect seamlessly");
                    let restored: AppStatusResult = serde_json::from_value(restored_val).unwrap();
                    assert!(restored.running);
                    assert_eq!(
                        restored.primary_preview_url.as_deref(),
                        Some(preview_url.as_str())
                    );

                    let logs_val = gui_window_2
                        .call_rpc(
                            "logs.read",
                            serde_json::to_value(LogsReadParams {
                                app_id: created.slug.clone(),
                                since_cursor: 0.0,
                                limit: Some(50),
                                service: None,
                                source: None,
                                level: None,
                            })
                            .unwrap(),
                        )
                        .await
                        .unwrap();
                    let logs: LogsReadResult = serde_json::from_value(logs_val).unwrap();
                    assert!(
                        !logs.entries.is_empty(),
                        "logs must persist across GUI reopen"
                    );

                    let _ = gui_window_2
                        .call_rpc(
                            "app.stop",
                            serde_json::to_value(AppIdParams {
                                app_id: created.slug,
                            })
                            .unwrap(),
                        )
                        .await;
                    drop(gui_window_2);

                    daemon.request_shutdown();
                    daemon.wait().await.unwrap();
                }));
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
