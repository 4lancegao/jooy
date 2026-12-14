//! Cross-platform headless screenshot engine with browser fallback chain (`M0-T08` / `M1-T10`):
//! 1. Managed `chrome-headless-shell` / explicit `JOOY_HEADLESS_BROWSER`
//! 2. System Chromium-based browser (Chrome / pre-installed Windows Edge / Chromium / Brave)

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use tokio::process::Command;
use url::Url;

const PNG_SIGNATURE: [u8; 8] = [137, 80, 78, 71, 13, 10, 26, 10];

/// Probes available Chromium-family binaries capable of `--headless` screenshot rendering.
pub fn discover_headless_browser() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("JOOY_HEADLESS_BROWSER")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();

    let shell_bin = if cfg!(windows) {
        "chrome-headless-shell.exe"
    } else {
        "chrome-headless-shell"
    };
    if let Ok(offline_dir) = std::env::var("JOOY_OFFLINE_RESOURCES_DIR")
        && !offline_dir.trim().is_empty()
    {
        candidates.push(
            PathBuf::from(offline_dir)
                .join("runtimes")
                .join("chrome-headless-shell")
                .join(shell_bin),
        );
    }
    if let Ok(home_dir) = std::env::var("JOOY_HOME")
        && !home_dir.trim().is_empty()
    {
        candidates.push(
            PathBuf::from(home_dir)
                .join("runtimes")
                .join("chrome-headless-shell")
                .join(shell_bin),
        );
    }

    #[cfg(target_os = "macos")]
    {
        candidates.extend([
            PathBuf::from("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            PathBuf::from("/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
            PathBuf::from("/Applications/Chromium.app/Contents/MacOS/Chromium"),
            PathBuf::from("/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        ]);
    }

    #[cfg(windows)]
    {
        for env_key in ["PROGRAMFILES", "PROGRAMFILES(X86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                candidates.push(PathBuf::from(base).join(r"Google\Chrome\Application\chrome.exe"));
            }
        }
        // Microsoft Edge is pre-installed on bare Windows 10/11 (`07-cross-platform-ootb.md`).
        for env_key in ["PROGRAMFILES(X86)", "PROGRAMFILES", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                candidates.push(PathBuf::from(base).join(r"Microsoft\Edge\Application\msedge.exe"));
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(path_var) = std::env::var("PATH") {
            for bin_name in [
                "chrome-headless-shell",
                "google-chrome",
                "google-chrome-stable",
                "chromium",
                "chromium-browser",
                "microsoft-edge",
            ] {
                for dir in std::env::split_paths(&path_var) {
                    candidates.push(dir.join(bin_name));
                }
            }
        }
        // Standard system paths when launched from a desktop entry / AppImage or stripped PATH (`TS-OOTB-01`).
        // Prefer direct ELF binaries (`/opt/google/chrome/chrome`) ahead of `/usr/bin/*` shell wrappers.
        candidates.extend([
            PathBuf::from("/usr/bin/chrome-headless-shell"),
            PathBuf::from("/opt/google/chrome/chrome"),
            PathBuf::from("/usr/bin/google-chrome"),
            PathBuf::from("/usr/bin/google-chrome-stable"),
            PathBuf::from("/usr/bin/chromium"),
            PathBuf::from("/usr/bin/chromium-browser"),
            PathBuf::from("/snap/bin/chromium"),
            PathBuf::from("/usr/bin/microsoft-edge"),
        ]);
    }

    candidates.into_iter().find(|p| p.is_file())
}

fn is_strict_loopback(url: &Url) -> bool {
    matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
}

/// Captures a PNG screenshot of a local loopback preview URL (`127.0.0.1` / `localhost`).
pub async fn capture_loopback_screenshot_png(
    browser_bin: &Path,
    target_url: &Url,
    viewport: (u32, u32),
    output_png: &Path,
    work_dir: &Path,
) -> Result<Duration> {
    if !is_strict_loopback(target_url) {
        bail!(
            "refusing to run local dev screenshot engine against non-loopback origin: {target_url}"
        );
    }

    let profile_dir = work_dir.join("headless-profile");
    std::fs::create_dir_all(&profile_dir).context("create ephemeral browser profile dir")?;

    let mut cmd = Command::new(browser_bin);
    cmd.arg("--headless=new")
        .arg("--disable-gpu")
        .arg("--hide-scrollbars")
        .arg("--mute-audio")
        .arg("--no-first-run")
        .arg("--no-default-browser-check")
        .arg("--disable-extensions")
        .arg("--password-store=basic")
        .arg("--use-mock-keychain")
        .arg("--disable-background-networking")
        .arg("--disable-sync")
        .arg("--disable-default-apps")
        .arg("--disable-component-update")
        .arg("--disable-breakpad")
        .arg("--disable-crash-reporter")
        .arg("--metrics-recording-only")
        .arg("--no-proxy-server")
        .arg("--host-resolver-rules=MAP * ~NOTFOUND , EXCLUDE 127.0.0.1 , EXCLUDE localhost")
        .arg("--virtual-time-budget=1500")
        .arg(format!("--user-data-dir={}", profile_dir.display()))
        .arg(format!("--window-size={},{}", viewport.0, viewport.1))
        .arg(format!("--screenshot={}", output_png.display()));

    // Ubuntu 24.04+ AppArmor userns (`P0-6`) and Windows Server Session 0 headless runners require `--no-sandbox`.
    // Safe ONLY because `is_strict_loopback` verified `127.0.0.1` / `localhost` above.
    #[cfg(any(target_os = "linux", windows))]
    {
        cmd.arg("--no-sandbox").arg("--disable-dev-shm-usage");
    }

    // Prevent headless Linux Chrome from hanging 25s attempting D-Bus `org.freedesktop.secrets` activation,
    // and ensure `/usr/bin:/bin` is available if `browser_bin` is a distro shell wrapper calling `readlink`/`mkdir`.
    #[cfg(target_os = "linux")]
    {
        let cur_path = std::env::var("PATH").unwrap_or_default();
        let wrapper_safe_path = if cur_path.is_empty() {
            "/usr/bin:/bin".to_owned()
        } else {
            format!("{cur_path}:/usr/bin:/bin")
        };
        cmd.arg("--no-zygote")
            .env("DBUS_SESSION_BUS_ADDRESS", "/dev/null")
            .env("PATH", wrapper_safe_path);
    }

    let stderr_log_path = work_dir.join("browser-stderr.log");
    let stderr_file = std::fs::File::create(&stderr_log_path)
        .context("create ephemeral browser stderr log file")?;

    cmd.arg(target_url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file));

    let started = Instant::now();
    let mut tree = jooy_runtime::ManagedProcessTree::spawn(cmd)
        .with_context(|| format!("failed to launch browser {}", browser_bin.display()))?;
    let wait_res = tokio::time::timeout(Duration::from_secs(25), tree.wait()).await;
    // Always terminate helper/crashpad descendants so zero handles leak on Windows CI or `--user-data-dir`.
    let _ = tree.terminate_tree(Duration::from_millis(300)).await;

    let status = wait_res
        .context("headless browser screenshot timed out after 25s")?
        .with_context(|| format!("wait on browser {}", browser_bin.display()))?;

    if !output_png.is_file() {
        let stderr_text = std::fs::read_to_string(&stderr_log_path).unwrap_or_default();
        bail!(
            "browser exited (status={status}) without writing screenshot {}: stderr={stderr_text}",
            output_png.display()
        );
    }

    validate_png_dimensions(output_png, viewport)?;
    Ok(started.elapsed())
}

/// Validates PNG signature, minimum payload size, and positive `IHDR` dimensions (`TS-INT-08`).
pub fn validate_png_dimensions(png_path: &Path, expected_viewport: (u32, u32)) -> Result<()> {
    let bytes =
        std::fs::read(png_path).with_context(|| format!("read PNG {}", png_path.display()))?;
    if bytes.len() < 64 || bytes[..8] != PNG_SIGNATURE {
        bail!("invalid or truncated PNG output at {}", png_path.display());
    }
    if &bytes[12..16] != b"IHDR" {
        bail!("missing PNG IHDR chunk in {}", png_path.display());
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width < expected_viewport.0 / 2 || height < expected_viewport.1 / 2 {
        bail!(
            "unexpected PNG dimensions {width}x{height} for viewport {}x{}",
            expected_viewport.0,
            expected_viewport.1
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::{Router, http::header, routing::get};
    use tokio::net::TcpListener;

    use super::*;
    use crate::{PreviewProxyConfig, start_preview_proxy};

    #[tokio::test]
    async fn m0_t08_headless_screenshot_produces_valid_png_when_browser_present() {
        let Some(browser) = discover_headless_browser() else {
            eprintln!("No system Chromium/Edge/Chrome found; skipping live browser capture");
            return;
        };

        let upstream = Router::new().route(
            "/",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                    "<!doctype html><html><head><style>body{background:#1e293b;color:#f8fafc;font-family:sans-serif;padding:40px}</style></head><body><h1>Jooy Headless Capture OK</h1></body></html>",
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, upstream).await;
        });

        let proxy = start_preview_proxy(
            "127.0.0.1:0".parse().unwrap(),
            PreviewProxyConfig::new(format!("http://{addr}")),
        )
        .await
        .unwrap();

        let tmp = tempfile::tempdir().unwrap();
        let png_path = tmp.path().join("shot.png");
        let url = Url::parse(&format!("{}/", proxy.base_url())).unwrap();

        let elapsed =
            capture_loopback_screenshot_png(&browser, &url, (1280, 720), &png_path, tmp.path())
                .await
                .expect("capture loopback screenshot PNG");

        let size = std::fs::metadata(&png_path).unwrap().len();
        assert!(size > 1024, "expected non-trivial PNG size, got {size} B");
        eprintln!(
            "M0-T08 live capture OK via {} in {elapsed:?} ({size} bytes)",
            browser.display()
        );

        proxy.stop();
        server_task.abort();
    }
}
