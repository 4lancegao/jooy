//! Cross-platform OS process sandbox abstraction (`M3-T04`) protecting `~/.jooy` and `~/.ssh`
//! from untrusted agent subprocess reads and scrubbing sensitive daemon/vault variables.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMechanism {
    /// macOS Seatbelt (`sandbox-exec` profile reserve).
    MacosSeatbelt,
    /// Linux Landlock LSM (`landlock_restrict_self` reserve).
    LinuxLandlock,
    /// Windows Restricted Token + Job Object isolation.
    WindowsRestrictedToken,
    /// Universal cross-platform environment scrubbing + extension path guardrail.
    EnvScrubAndExtensionGuard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxPolicy {
    pub allowed_write_root: PathBuf,
    pub denied_read_paths: Vec<PathBuf>,
}

impl SandboxPolicy {
    pub fn for_app(app_root: &Path, jooy_home: &Path) -> Self {
        let mut denied = vec![jooy_home.join("daemon.json"), jooy_home.join("vault.enc")];
        if let Some(user_home) = user_home_dir() {
            denied.push(user_home.join(".ssh"));
            denied.push(user_home.join(".aws"));
        }
        Self {
            allowed_write_root: app_root.to_path_buf(),
            denied_read_paths: denied,
        }
    }
}

pub trait ProcessSandbox: Send + Sync {
    fn mechanism(&self) -> SandboxMechanism;

    /// Scrubs sensitive Jooy host credentials from the child `Command` and injects
    /// denied-path policy hints enforced by `pi-extension-jooy`.
    fn apply_to_command(
        &self,
        cmd: &mut Command,
        policy: &SandboxPolicy,
        extra_env: &HashMap<String, String>,
    );
}

/// Active default cross-platform sandbox scrubbing privileged host variables and passing
/// explicit `JOOY_DENIED_PATHS` boundaries to `pi-extension-jooy`.
#[derive(Debug, Default, Clone)]
pub struct DefaultProcessSandbox;

const SCRUBBED_HOST_ENV_KEYS: &[&str] = &[
    "JOOY_PRIVILEGED_GUI_TOKEN",
    "JOOY_VAULT_PASSPHRASE",
    "JOOY_UNENCRYPTED_SECRETS",
    "SSH_AUTH_SOCK",
];

impl ProcessSandbox for DefaultProcessSandbox {
    fn mechanism(&self) -> SandboxMechanism {
        SandboxMechanism::EnvScrubAndExtensionGuard
    }

    fn apply_to_command(
        &self,
        cmd: &mut Command,
        policy: &SandboxPolicy,
        extra_env: &HashMap<String, String>,
    ) {
        for key in SCRUBBED_HOST_ENV_KEYS {
            cmd.env_remove(key);
        }
        let denied_joined = std::env::join_paths(&policy.denied_read_paths)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        cmd.env("JOOY_APP_ROOT", &policy.allowed_write_root);
        cmd.env("JOOY_DENIED_PATHS", denied_joined);
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
    }
}

fn user_home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    if let Ok(p) = std::env::var("USERPROFILE")
        && !p.trim().is_empty()
    {
        return Some(PathBuf::from(p));
    }
    if let Ok(h) = std::env::var("HOME")
        && !h.trim().is_empty()
    {
        return Some(PathBuf::from(h));
    }
    None
}
