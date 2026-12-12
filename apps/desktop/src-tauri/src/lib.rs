//! Tauri v2 thin shell bridging the React UI to `jooy daemon` over local IPC (`M0-T01` / `M4-T01`).

use jooy_client::{ClientConnectOptions, DaemonClient};
use jooy_runtime::jooy_home;
use jooy_types::{ClientRole, SystemInfoResult};

#[tauri::command]
async fn daemon_status() -> Result<SystemInfoResult, String> {
    let home = jooy_home().map_err(|e| e.to_string())?;
    let mut client = DaemonClient::connect_existing(&ClientConnectOptions {
        jooy_home: home,
        role: ClientRole::Cli,
        client_name: "jooy-desktop-shell".to_owned(),
        explicit_token: std::env::var("JOOY_PRIVILEGED_GUI_TOKEN").ok(),
        daemon_executable: None,
    })
    .await
    .map_err(|e| e.to_string())?;

    client.system_info().await.map_err(|e| e.to_string())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Auto-apply Wayland DMABUF workaround on Linux if not already configured (`07-cross-platform-ootb.md`).
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
    {
        // SAFETY: Invoked once at process startup before multi-threaded WebView initialization.
        unsafe {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }

    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![daemon_status])
        .run(tauri::generate_context!())
        .expect("error while running Jooy Tauri application");
}
