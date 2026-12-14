//! Temporary public HTTPS sandbox tunnel provider (`M6-T04` / `TS-INT-10`).
//!
//! Supports:
//! 1. `JOOY_MOCK_TUNNEL_BASE_URL` override for deterministic offline / CI sandbox callback testing.
//! 2. Real `cloudflared tunnel --url http://127.0.0.1:<local_port>` quick tunnel discovery (`https://*.trycloudflare.com`).

use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use url::Url;

use crate::TunnelProvider;

pub struct CloudflareQuickTunnelProvider {
    pub cloudflared_bin: String,
    pub ready_timeout: Duration,
}

impl Default for CloudflareQuickTunnelProvider {
    fn default() -> Self {
        Self {
            cloudflared_bin: std::env::var("JOOY_CLOUDFLARED_BIN").unwrap_or_else(|_| {
                if cfg!(windows) {
                    "cloudflared.exe".to_owned()
                } else {
                    "cloudflared".to_owned()
                }
            }),
            ready_timeout: Duration::from_secs(12),
        }
    }
}

#[async_trait]
impl TunnelProvider for CloudflareQuickTunnelProvider {
    fn kind(&self) -> &'static str {
        "cloudflare-quick-tunnel"
    }

    async fn open_tunnel(&self, local_port: u16) -> Result<Url> {
        if let Ok(mock_base) = std::env::var("JOOY_MOCK_TUNNEL_BASE_URL")
            && !mock_base.trim().is_empty()
        {
            let clean = mock_base.trim().trim_end_matches('/');
            let full = format!("{clean}/tunnel/{local_port}");
            return Url::parse(&full)
                .with_context(|| format!("parse JOOY_MOCK_TUNNEL_BASE_URL '{full}'"));
        }

        let mut cmd = Command::new(&self.cloudflared_bin);
        cmd.args([
            "tunnel",
            "--no-autoupdate",
            "--url",
            &format!("http://127.0.0.1:{local_port}"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|err| {
            anyhow::anyhow!(
                "TUNNEL_BINARY_MISSING: failed to launch '{}' ({err}); install `cloudflared` or set `JOOY_CLOUDFLARED_BIN`",
                self.cloudflared_bin
            )
        })?;

        let stderr = child
            .stderr
            .take()
            .context("capture cloudflared stderr output")?;
        let mut lines = BufReader::new(stderr).lines();

        let discovered = tokio::time::timeout(self.ready_timeout, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(url) = extract_trycloudflare_url(&line) {
                    return Some(url);
                }
            }
            None
        })
        .await;

        match discovered {
            Ok(Some(public_url)) => {
                // Keep quick-tunnel child alive in background until daemon shuts down.
                tokio::spawn(async move {
                    let _ = child.wait().await;
                });
                Ok(public_url)
            }
            _ => {
                let _ = child.kill().await;
                bail!(
                    "TUNNEL_READY_TIMEOUT: cloudflared did not emit a https://*.trycloudflare.com URL within {:?}",
                    self.ready_timeout
                )
            }
        }
    }
}

pub fn extract_trycloudflare_url(line: &str) -> Option<Url> {
    for token in line.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| matches!(c, '|' | '"' | '\'' | '(' | ')'));
        if trimmed.starts_with("https://")
            && trimmed.contains(".trycloudflare.com")
            && let Ok(parsed) = Url::parse(trimmed)
        {
            return Some(parsed);
        }
    }
    None
}
