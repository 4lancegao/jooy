//! Managed Node 22 LTS & portable runtime bootstrapper (`M1-T01a` / `TS-INT-03`):
//! - 2-second hard-timeout login-shell PATH probe (`/dev/null` stdin + sentinel extraction).
//! - Offline Full-Bundle `resources/runtimes/` detection (zero network requests).
//! - Primary + mirror fallback downloader with HTTP Range resume and strict SHA-256 verification.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Minimum Node.js version required by `@earendil-works/pi-coding-agent` and Vite/Next templates.
pub const MIN_NODE_VERSION: (u32, u32, u32) = (22, 19, 0);

#[cfg(unix)]
const PATH_SENTINEL_START: &str = "__JOOY_LOGIN_PATH_START__";
#[cfg(unix)]
const PATH_SENTINEL_END: &str = "__JOOY_LOGIN_PATH_END__";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeSource {
    OfflineBundle,
    ManagedCache,
    SystemPath,
    LoginShellPath,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedNodeRuntime {
    pub node_bin: PathBuf,
    pub version: String,
    pub source: RuntimeSource,
}

/// Parses `"v22.20.0"` or `"24.14.0"` into `(major, minor, patch)`.
pub fn parse_node_version(raw: &str) -> Option<(u32, u32, u32)> {
    let trimmed = raw.trim().trim_start_matches('v');
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next()?.parse().ok()?;
    let patch: u32 = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn is_node_version_qualified(raw: &str) -> bool {
    parse_node_version(raw).is_some_and(|ver| ver >= MIN_NODE_VERSION)
}

fn node_binary_name() -> &'static str {
    if cfg!(windows) { "node.exe" } else { "node" }
}

/// Probes the user's login shell `PATH` on Unix with a strict 2-second timeout and `/dev/null`
/// stdin so interactive `.zshrc` prompts or slow `conda`/`tmux` hooks never hang GUI startup (`P1-3`).
pub async fn probe_login_shell_path() -> Option<String> {
    #[cfg(windows)]
    {
        std::env::var("PATH").ok()
    }

    #[cfg(unix)]
    {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
        let expr =
            format!("printf '%s%s%s' '{PATH_SENTINEL_START}' \"$PATH\" '{PATH_SENTINEL_END}'");
        let mut cmd = Command::new(&shell);
        cmd.args(["-lic", &expr])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(2), cmd.output()).await else {
            tracing::warn!(
                shell,
                "login-shell PATH probe timed out after 2s; falling back"
            );
            return None;
        };
        let text = String::from_utf8_lossy(&out.stdout);
        let start = text.find(PATH_SENTINEL_START)? + PATH_SENTINEL_START.len();
        let end = text[start..].find(PATH_SENTINEL_END)? + start;
        let extracted = text[start..end].trim();
        if extracted.is_empty() {
            None
        } else {
            Some(extracted.to_owned())
        }
    }
}

async fn check_node_candidate(bin: &Path, source: RuntimeSource) -> Option<ResolvedNodeRuntime> {
    if !bin.is_file() {
        return None;
    }
    let mut cmd = Command::new(bin);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(3), cmd.output()).await else {
        return None;
    };
    if !out.status.success() {
        return None;
    }
    let ver = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if is_node_version_qualified(&ver) {
        Some(ResolvedNodeRuntime {
            node_bin: bin.to_path_buf(),
            version: ver,
            source,
        })
    } else {
        None
    }
}

/// Discovers the bundled `resources/` directory from `JOOY_OFFLINE_RESOURCES_DIR` or adjacent to
/// the running executable (`resources/` on Windows/Linux, `../Resources/` inside macOS `.app`).
pub fn discover_offline_resources_dir() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("JOOY_OFFLINE_RESOURCES_DIR")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let parent = exe.parent()?;
    [
        parent.join("resources"),
        parent.join("..").join("Resources"),
    ]
    .into_iter()
    .find(|candidate| candidate.is_dir())
}

/// Locates an existing qualified Node >= 22.19.0 runtime in priority order:
/// 1. Pre-bundled offline `resources/runtimes/` (Full Offline Bundle — zero network!)
/// 2. Managed `~/.jooy/runtimes/node/`
/// 3. Current process `PATH`
/// 4. Login shell `PATH` (macOS/Linux GUI apps launched from Finder/Dock)
pub async fn detect_node_runtime(
    jooy_home: &Path,
    offline_resources_dir: Option<&Path>,
) -> Option<ResolvedNodeRuntime> {
    let bin_name = node_binary_name();
    let auto_offline = discover_offline_resources_dir();
    let effective_offline = offline_resources_dir.or(auto_offline.as_deref());

    if let Some(res_dir) = effective_offline {
        for sub in [
            res_dir
                .join("runtimes")
                .join("node")
                .join("bin")
                .join(bin_name),
            res_dir.join("runtimes").join("node").join(bin_name),
        ] {
            if let Some(found) = check_node_candidate(&sub, RuntimeSource::OfflineBundle).await {
                return Some(found);
            }
        }
    }

    for sub in [
        jooy_home
            .join("runtimes")
            .join("node")
            .join("bin")
            .join(bin_name),
        jooy_home.join("runtimes").join("node").join(bin_name),
    ] {
        if let Some(found) = check_node_candidate(&sub, RuntimeSource::ManagedCache).await {
            return Some(found);
        }
    }

    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if let Some(found) =
                check_node_candidate(&dir.join(bin_name), RuntimeSource::SystemPath).await
            {
                return Some(found);
            }
        }
    }

    if let Some(login_path) = probe_login_shell_path().await {
        for dir in std::env::split_paths(&login_path) {
            if let Some(found) =
                check_node_candidate(&dir.join(bin_name), RuntimeSource::LoginShellPath).await
            {
                return Some(found);
            }
        }
    }

    None
}

/// Computes lowercase hex SHA-256 of a file on disk.
pub fn sha256_file_hex(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

/// Downloads a runtime archive trying `urls` in order (primary -> fallback mirrors),
/// resuming from `<dest>.part` via HTTP `Range` if interrupted, and strictly verifying
/// `expected_sha256_hex` (`TS-INT-03`).
pub async fn download_and_verify_archive(
    urls: &[String],
    expected_sha256_hex: &str,
    dest_archive: &Path,
    request_timeout: Duration,
) -> Result<PathBuf> {
    if urls.is_empty() {
        bail!("no download URLs configured for runtime bootstrap");
    }
    if let Some(parent) = dest_archive.parent() {
        std::fs::create_dir_all(parent)?;
    }

    // Fast path: already downloaded and verified.
    if dest_archive.is_file()
        && let Ok(actual) = sha256_file_hex(dest_archive)
        && actual.eq_ignore_ascii_case(expected_sha256_hex)
    {
        return Ok(dest_archive.to_path_buf());
    }

    let part_path = dest_archive.with_extension("part");
    let client = reqwest::Client::builder()
        .connect_timeout(request_timeout)
        .timeout(request_timeout)
        .build()
        .context("build runtime download HTTP client")?;

    let mut last_err: Option<anyhow::Error> = None;

    for url in urls {
        let existing_len = std::fs::metadata(&part_path).map_or(0, |m| m.len());
        let mut req = client.get(url);
        if existing_len > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={existing_len}-"));
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                tracing::warn!(url, error = %err, "primary/mirror runtime URL failed; trying next");
                last_err = Some(err.into());
                continue;
            }
        };

        let status = resp.status();
        if !status.is_success() {
            last_err = Some(anyhow::anyhow!("HTTP {status} from {url}"));
            continue;
        }

        // Only append if server honored 206 Partial Content; otherwise rewrite from byte 0.
        let mut file = if status == reqwest::StatusCode::PARTIAL_CONTENT && existing_len > 0 {
            tokio::fs::OpenOptions::new()
                .append(true)
                .open(&part_path)
                .await?
        } else {
            tokio::fs::File::create(&part_path).await?
        };

        let mut stream = resp.bytes_stream();
        let mut stream_err = None;
        while let Some(chunk_res) = stream.next().await {
            match chunk_res {
                Ok(chunk) => {
                    if let Err(e) = file.write_all(&chunk).await {
                        stream_err = Some(anyhow::Error::from(e));
                        break;
                    }
                }
                Err(e) => {
                    stream_err = Some(anyhow::Error::from(e));
                    break;
                }
            }
        }
        let _ = file.flush().await;
        drop(file);

        if let Some(err) = stream_err {
            tracing::warn!(url, error = %err, "stream interrupted; keeping .part for resume");
            last_err = Some(err);
            continue;
        }

        let actual_sha = sha256_file_hex(&part_path)?;
        if !actual_sha.eq_ignore_ascii_case(expected_sha256_hex) {
            let _ = std::fs::remove_file(&part_path);
            bail!("SHA256_MISMATCH for {url}: expected {expected_sha256_hex}, got {actual_sha}");
        }

        std::fs::rename(&part_path, dest_archive)?;
        return Ok(dest_archive.to_path_buf());
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("all runtime mirror URLs failed")))
}

/// Extracts a verified `.tar.gz` runtime archive into `dest_dir` (stripping 1 top-level folder if present).
pub fn extract_tar_gz_strip_root(archive_path: &Path, dest_dir: &Path) -> Result<()> {
    if dest_dir.exists() {
        std::fs::remove_dir_all(dest_dir)?;
    }
    std::fs::create_dir_all(dest_dir)?;

    let file = std::fs::File::open(archive_path)?;
    let gz = GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);

    for entry_res in archive.entries()? {
        let mut entry = entry_res?;
        let rel = entry.path()?.into_owned();
        let mut comps = rel.components();
        let _root = comps.next();
        let stripped: PathBuf = comps.collect();
        if stripped.as_os_str().is_empty() {
            continue;
        }
        let out_path = dest_dir.join(stripped);
        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        entry.unpack(&out_path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use axum::{
        Router,
        body::Body,
        http::{HeaderMap, StatusCode, header},
        response::Response,
        routing::get,
    };
    use flate2::{Compression, write::GzEncoder};
    use tokio::net::TcpListener;

    use super::*;

    fn build_sample_tar_gz() -> (Vec<u8>, String) {
        let mut tar_buf = Vec::new();
        {
            let enc = GzEncoder::new(&mut tar_buf, Compression::default());
            let mut builder = tar::Builder::new(enc);
            let payload = b"#!/bin/sh\necho v22.20.0\n";
            let mut hdr = tar::Header::new_gnu();
            hdr.set_size(payload.len() as u64);
            hdr.set_mode(0o755);
            hdr.set_cksum();
            builder
                .append_data(&mut hdr, "node-v22.20.0/bin/node", &payload[..])
                .unwrap();
            let enc = builder.into_inner().unwrap();
            enc.finish().unwrap();
        }
        let mut hasher = Sha256::new();
        hasher.update(&tar_buf);
        let sha = hex::encode(hasher.finalize());
        (tar_buf, sha)
    }

    #[test]
    fn node_version_qualification_checks_22_19_threshold() {
        assert!(!is_node_version_qualified("v18.20.4"));
        assert!(!is_node_version_qualified("v22.18.9"));
        assert!(is_node_version_qualified("v22.19.0"));
        assert!(is_node_version_qualified("v24.14.0"));
    }

    #[tokio::test]
    async fn ts_int_03_mirror_fallback_range_resume_sha256_tamper_and_offline_bundle() {
        let (archive_bytes, expected_sha) = build_sample_tar_gz();
        let shared_bytes = std::sync::Arc::new(archive_bytes);

        // Local mirror stub supporting HTTP Range resume!
        let b_clone = std::sync::Arc::clone(&shared_bytes);
        let app = Router::new()
            .route(
                "/hang",
                get(|| async {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    StatusCode::GATEWAY_TIMEOUT
                }),
            )
            .route(
                "/node.tar.gz",
                get(move |headers: HeaderMap| {
                    let data = std::sync::Arc::clone(&b_clone);
                    async move {
                        if let Some(range_val) =
                            headers.get(header::RANGE).and_then(|v| v.to_str().ok())
                            && let Some(offset_str) = range_val
                                .strip_prefix("bytes=")
                                .and_then(|s| s.strip_suffix('-'))
                            && let Ok(offset) = offset_str.parse::<usize>()
                            && offset < data.len()
                        {
                            return Response::builder()
                                .status(StatusCode::PARTIAL_CONTENT)
                                .body(Body::from(data[offset..].to_vec()))
                                .unwrap();
                        }
                        Response::builder()
                            .status(StatusCode::OK)
                            .body(Body::from(data.as_ref().clone()))
                            .unwrap()
                    }
                }),
            );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("cache").join("node.tar.gz");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();

        // 1. Pre-seed 50% `.part` file to verify HTTP Range breakpoint resume + primary timeout -> mirror fallback!
        let half = shared_bytes.len() / 2;
        std::fs::write(dest.with_extension("part"), &shared_bytes[..half]).unwrap();

        let urls = vec![
            format!("http://{addr}/hang"),
            format!("http://{addr}/node.tar.gz"),
        ];
        let downloaded =
            download_and_verify_archive(&urls, &expected_sha, &dest, Duration::from_millis(250))
                .await
                .expect("primary timeout must fall back to mirror and resume 50% .part");
        assert!(downloaded.is_file());
        assert!(!dest.with_extension("part").exists());

        // Extract and verify layout
        let extracted_dir = tmp.path().join("runtimes").join("node");
        extract_tar_gz_strip_root(&downloaded, &extracted_dir).unwrap();
        assert!(extracted_dir.join("bin").join("node").is_file());

        // 2. Tampered SHA-256 -> MUST reject with SHA256_MISMATCH and delete `.part`!
        let bad_dest = tmp.path().join("cache").join("tampered.tar.gz");
        let tamper_err = download_and_verify_archive(
            &[format!("http://{addr}/node.tar.gz")],
            "0000000000000000000000000000000000000000000000000000000000000000",
            &bad_dest,
            Duration::from_secs(2),
        )
        .await
        .unwrap_err();
        assert!(tamper_err.to_string().contains("SHA256_MISMATCH"));
        assert!(!bad_dest.exists());
        assert!(!bad_dest.with_extension("part").exists());

        // 3. Offline bundle fast-path (unix shell script returning v22.20.0)
        #[cfg(unix)]
        {
            let offline_res = tmp.path().join("offline-bundle");
            let offline_node = offline_res
                .join("runtimes")
                .join("node")
                .join("bin")
                .join("node");
            std::fs::create_dir_all(offline_node.parent().unwrap()).unwrap();
            std::fs::write(&offline_node, "#!/bin/sh\necho v22.20.0\n").unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&offline_node, std::fs::Permissions::from_mode(0o755))
                .unwrap();

            let empty_home = tmp.path().join("empty-home");
            let detected = detect_node_runtime(&empty_home, Some(&offline_res))
                .await
                .expect("detect pre-bundled offline runtime without network");
            assert_eq!(detected.source, RuntimeSource::OfflineBundle);
            assert_eq!(detected.version, "v22.20.0");
        }

        srv.abort();
    }
}
