//! Cross-platform secret storage & real-time log redactor (`M1-T02` / `TS-UNIT-07` / `TS-INT-09`).
//!
//! Implements the Honest Three-Tier Headless Linux credential model (`P0-7`):
//! 1. Process environment variables (`JOOY_SECRET_<KEY>` or direct env var)
//! 2. OS native keychain (`keyring`), OR passphrase-unlocked `Argon2id + ChaCha20-Poly1305`
//!    encrypted vault (`~/.jooy/vault.enc`, unlocked into daemon memory via `JOOY_VAULT_PASSPHRASE`
//!    or `unlock_vault()` — NEVER using a hardcoded passphrase!)
//! 3. Explicit opt-in `UnencryptedFile0600` (`~/.jooy/secrets-unencrypted.json`) with a mandatory
//!    `jooy doctor` security warning.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result, bail};
use argon2::Argon2;
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use chacha20poly1305::{
    ChaCha20Poly1305, Key, Nonce,
    aead::{Aead, KeyInit},
};
use rand::Rng;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::ensure_private_dir;

const KEYRING_SERVICE: &str = "sh.jooy.secrets";
const ENCRYPTED_VAULT_FILE: &str = "vault.enc.json";
const UNENCRYPTED_FILE: &str = "secrets.unencrypted.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretBackendMode {
    /// Desktop default: OS Keychain (macOS Keychain / Win Credential Manager / D-Bus Secret Service).
    OsKeychain,
    /// Passphrase-derived `Argon2id + ChaCha20-Poly1305` encrypted vault (`vault.enc.json`).
    EncryptedVault,
    /// Explicit opt-in plaintext `0600` file for unattended headless boxes without passphrase; triggers `jooy doctor` warning.
    FileUnencrypted0600,
}

#[derive(Debug, Serialize, Deserialize)]
struct EncryptedVaultDisk {
    version: u8,
    salt_b64: String,
    nonce_b64: String,
    ciphertext_b64: String,
}

struct UnlockedVaultState {
    key: [u8; 32],
    salt: [u8; 16],
}

/// Thread-safe secret store paired with a live `SecretRedactor`.
#[derive(Clone)]
pub struct SecretStore {
    jooy_home: PathBuf,
    mode: SecretBackendMode,
    /// Derived 32-byte encryption key held ONLY in daemon RAM while unlocked.
    unlocked_vault: Arc<RwLock<Option<UnlockedVaultState>>>,
    redactor: SecretRedactor,
}

impl SecretStore {
    pub fn new(jooy_home: PathBuf, mode: SecretBackendMode, redactor: SecretRedactor) -> Self {
        let store = Self {
            jooy_home,
            mode,
            unlocked_vault: Arc::new(RwLock::new(None)),
            redactor,
        };
        if mode == SecretBackendMode::EncryptedVault
            && let Ok(pass) = std::env::var("JOOY_VAULT_PASSPHRASE")
            && !pass.is_empty()
        {
            let _ = store.unlock_vault(&pass);
        }
        store
    }

    pub fn mode(&self) -> SecretBackendMode {
        self.mode
    }

    /// Returns a security diagnostic warning if running in `FileUnencrypted0600` mode (`P0-7`).
    pub fn security_warning(&self) -> Option<&'static str> {
        if self.mode == SecretBackendMode::FileUnencrypted0600 {
            Some(
                "WARNING: Secret store is running in opt-in `file-unencrypted-0600` mode. Prefer OS Keychain, environment variables, or `EncryptedVault` (`JOOY_VAULT_PASSPHRASE`).",
            )
        } else {
            None
        }
    }

    /// Unlocks the `Argon2id + ChaCha20-Poly1305` encrypted vault into daemon memory (`P0-7`).
    pub fn unlock_vault(&self, passphrase: &str) -> Result<()> {
        if passphrase.is_empty() {
            bail!("vault passphrase cannot be empty");
        }
        ensure_private_dir(&self.jooy_home)?;
        let vault_path = self.jooy_home.join(ENCRYPTED_VAULT_FILE);

        let salt: [u8; 16] = if vault_path.is_file() {
            let raw = std::fs::read_to_string(&vault_path)?;
            let disk: EncryptedVaultDisk =
                serde_json::from_str(&raw).context("corrupt vault.enc.json")?;
            let decoded = B64.decode(&disk.salt_b64).context("invalid vault salt")?;
            decoded
                .try_into()
                .map_err(|_| anyhow::anyhow!("vault salt must be 16 bytes"))?
        } else {
            rand::rng().random()
        };

        let key = derive_argon2id_key(passphrase, &salt)?;

        // Verify passphrase immediately if vault file already exists on disk!
        if vault_path.is_file() {
            let _ = read_encrypted_map(&vault_path, &key)
                .context("VAULT_DECRYPT_FAILED: invalid passphrase or corrupted vault")?;
        }

        let mut guard = self.unlocked_vault.write().unwrap();
        *guard = Some(UnlockedVaultState { key, salt });
        Ok(())
    }

    pub fn is_vault_unlocked(&self) -> bool {
        self.unlocked_vault.read().unwrap().is_some()
    }

    /// Reads a secret: checks environment variables (`JOOY_SECRET_<KEY>` or `<KEY>`) first,
    /// then queries the active backend (`OsKeychain` / `EncryptedVault` / `FileUnencrypted0600`).
    pub fn get(&self, scope: &str, key: &str) -> Result<Option<String>> {
        let env_scoped = format!(
            "JOOY_SECRET_{}_{}",
            sanitize_env_token(scope),
            sanitize_env_token(key)
        );
        if let Ok(val) = std::env::var(&env_scoped)
            && !val.is_empty()
        {
            self.redactor.register_secret(&val);
            return Ok(Some(val));
        }

        let account = format!("{scope}:{key}");
        let resolved = match self.mode {
            SecretBackendMode::OsKeychain => {
                let entry = keyring::Entry::new(KEYRING_SERVICE, &account)
                    .context("init OS keyring entry")?;
                match entry.get_password() {
                    Ok(v) => Some(v),
                    Err(keyring::Error::NoEntry) => None,
                    Err(err) => return Err(err).context("OS keychain read error"),
                }
            }
            SecretBackendMode::EncryptedVault => {
                let guard = self.unlocked_vault.read().unwrap();
                let Some(ref state) = *guard else {
                    bail!(
                        "VAULT_LOCKED: encrypted vault is locked; set JOOY_VAULT_PASSPHRASE or run `jooy vault unlock`"
                    );
                };
                let vault_path = self.jooy_home.join(ENCRYPTED_VAULT_FILE);
                if !vault_path.is_file() {
                    None
                } else {
                    let map = read_encrypted_map(&vault_path, &state.key)?;
                    map.get(&account).cloned()
                }
            }
            SecretBackendMode::FileUnencrypted0600 => {
                let path = self.jooy_home.join(UNENCRYPTED_FILE);
                if !path.is_file() {
                    None
                } else {
                    let raw = std::fs::read_to_string(&path)?;
                    let map: BTreeMap<String, String> = serde_json::from_str(&raw)?;
                    map.get(&account).cloned()
                }
            }
        };

        if let Some(ref secret_val) = resolved {
            self.redactor.register_secret(secret_val);
        }
        Ok(resolved)
    }

    /// Stores a secret in the active backend and registers its value with `SecretRedactor`.
    pub fn set(&self, scope: &str, key: &str, value: &str) -> Result<()> {
        self.redactor.register_secret(value);
        let account = format!("{scope}:{key}");

        match self.mode {
            SecretBackendMode::OsKeychain => {
                let entry = keyring::Entry::new(KEYRING_SERVICE, &account)
                    .context("init OS keyring entry")?;
                entry
                    .set_password(value)
                    .context("failed to save secret in OS keychain")?;
            }
            SecretBackendMode::EncryptedVault => {
                let guard = self.unlocked_vault.read().unwrap();
                let Some(ref state) = *guard else {
                    bail!(
                        "VAULT_LOCKED: encrypted vault is locked; set JOOY_VAULT_PASSPHRASE or run `jooy vault unlock`"
                    );
                };
                ensure_private_dir(&self.jooy_home)?;
                let vault_path = self.jooy_home.join(ENCRYPTED_VAULT_FILE);
                let mut map = if vault_path.is_file() {
                    read_encrypted_map(&vault_path, &state.key)?
                } else {
                    BTreeMap::new()
                };
                map.insert(account, value.to_owned());
                write_encrypted_map(&vault_path, &state.key, &state.salt, &map)?;
            }
            SecretBackendMode::FileUnencrypted0600 => {
                ensure_private_dir(&self.jooy_home)?;
                let path = self.jooy_home.join(UNENCRYPTED_FILE);
                let mut map: BTreeMap<String, String> = if path.is_file() {
                    serde_json::from_str(&std::fs::read_to_string(&path)?)?
                } else {
                    BTreeMap::new()
                };
                map.insert(account, value.to_owned());
                write_private_file(&path, &serde_json::to_vec_pretty(&map)?)?;
            }
        }
        Ok(())
    }
}

fn sanitize_env_token(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect()
}

fn derive_argon2id_key(passphrase: &str, salt: &[u8; 16]) -> Result<[u8; 32]> {
    let mut out = [0u8; 32];
    Argon2::default()
        .hash_password_into(passphrase.as_bytes(), salt, &mut out)
        .map_err(|e| anyhow::anyhow!("Argon2id derivation error: {e}"))?;
    Ok(out)
}

fn read_encrypted_map(path: &Path, key_bytes: &[u8; 32]) -> Result<BTreeMap<String, String>> {
    let raw = std::fs::read_to_string(path)?;
    let disk: EncryptedVaultDisk = serde_json::from_str(&raw)?;
    let nonce_vec = B64.decode(&disk.nonce_b64).context("decode vault nonce")?;
    let nonce_arr: [u8; 12] = nonce_vec
        .try_into()
        .map_err(|_| anyhow::anyhow!("vault nonce must be 12 bytes"))?;
    let ciphertext = B64
        .decode(&disk.ciphertext_b64)
        .context("decode vault ciphertext")?;

    let cipher = ChaCha20Poly1305::new(Key::from_slice(key_bytes));
    let plaintext = cipher
        .decrypt(Nonce::from_slice(&nonce_arr), ciphertext.as_ref())
        .map_err(|_| anyhow::anyhow!("ChaCha20-Poly1305 authentication failed"))?;
    Ok(serde_json::from_slice(&plaintext)?)
}

fn write_encrypted_map(
    path: &Path,
    key_bytes: &[u8; 32],
    salt: &[u8; 16],
    map: &BTreeMap<String, String>,
) -> Result<()> {
    let nonce_arr: [u8; 12] = rand::rng().random();
    let cipher = ChaCha20Poly1305::new(Key::from_slice(key_bytes));
    let plaintext = serde_json::to_vec(map)?;
    let ciphertext = cipher
        .encrypt(Nonce::from_slice(&nonce_arr), plaintext.as_ref())
        .map_err(|_| anyhow::anyhow!("ChaCha20-Poly1305 encryption failed"))?;

    let disk = EncryptedVaultDisk {
        version: 1,
        salt_b64: B64.encode(salt),
        nonce_b64: B64.encode(nonce_arr),
        ciphertext_b64: B64.encode(ciphertext),
    };
    write_private_file(path, &serde_json::to_vec_pretty(&disk)?)
}

fn write_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Real-time sensitive string scrubber for logs, error stack traces, and audit summaries (`TS-UNIT-07`).
#[derive(Clone)]
pub struct SecretRedactor {
    exact_values: Arc<RwLock<Vec<String>>>,
    token_regex: Arc<Regex>,
    pg_uri_regex: Arc<Regex>,
}

impl Default for SecretRedactor {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretRedactor {
    pub fn new() -> Self {
        let token_regex = Regex::new(
            r"(?x)
            \b(?:
                sk_live_[A-Za-z0-9_]{6,} |
                sk_test_[A-Za-z0-9_]{6,} |
                whsec_[A-Za-z0-9_]{6,} |
                ghp_[A-Za-z0-9]{8,} |
                github_pat_[A-Za-z0-9_]{8,} |
                Bearer\s+[A-Za-z0-9._\-]{10,}
            )",
        )
        .expect("compile SecretRedactor token regex");

        let pg_uri_regex =
            Regex::new(r"(postgres(?:ql)?://[^:\s/]+:)([^@\s]+)(@)").expect("compile pg_uri_regex");

        Self {
            exact_values: Arc::new(RwLock::new(Vec::new())),
            token_regex: Arc::new(token_regex),
            pg_uri_regex: Arc::new(pg_uri_regex),
        }
    }

    pub fn register_secret(&self, secret: &str) {
        let trimmed = secret.trim();
        if trimmed.len() < 4 {
            return;
        }
        let mut guard = self.exact_values.write().unwrap();
        if !guard.iter().any(|s| s == trimmed) {
            guard.push(trimmed.to_owned());
            // Replace longest secrets first so substrings don't leave tails.
            guard.sort_by_key(|b| std::cmp::Reverse(b.len()));
        }
    }

    pub fn redact(&self, input: &str) -> String {
        let mut out = input.to_owned();
        {
            let guard = self.exact_values.read().unwrap();
            for secret in guard.iter() {
                if out.contains(secret) {
                    out = out.replace(secret, "[REDACTED]");
                }
            }
        }
        out = self
            .token_regex
            .replace_all(&out, "[REDACTED]")
            .into_owned();
        out = self
            .pg_uri_regex
            .replace_all(&out, "${1}[REDACTED]${3}")
            .into_owned();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_unit_07_redacts_registered_secrets_payment_keys_tokens_and_db_uris() {
        let redactor = SecretRedactor::new();
        redactor.register_secret("my-custom-merchant-secret-9988");

        let noisy_log = "Error connecting to postgresql://shop_admin:SuperS3cretDbPass!@db.internal:5432/prod \
            with key sk_live_987654321abcdef and webhook whsec_112233445566, \
            auth Authorization: Bearer eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9, \
            gh token ghp_abcd1234efgh5678, custom=my-custom-merchant-secret-9988";

        let scrubbed = redactor.redact(noisy_log);
        assert!(!scrubbed.contains("SuperS3cretDbPass!"));
        assert!(!scrubbed.contains("sk_live_987654321abcdef"));
        assert!(!scrubbed.contains("whsec_112233445566"));
        assert!(!scrubbed.contains("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9"));
        assert!(!scrubbed.contains("ghp_abcd1234efgh5678"));
        assert!(!scrubbed.contains("my-custom-merchant-secret-9988"));
        assert!(scrubbed.contains("postgresql://shop_admin:[REDACTED]@db.internal:5432/prod"));
    }

    #[test]
    fn ts_int_09_encrypted_vault_refuses_locked_access_and_unencrypted_warns() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("jooy-home");

        // 1. EncryptedVault: unlock -> write -> re-open locked (MUST fail!) -> unlock with wrong pass (MUST fail!) -> unlock with right pass (SUCCEEDS!)
        let store1 = SecretStore::new(
            home.clone(),
            SecretBackendMode::EncryptedVault,
            SecretRedactor::new(),
        );
        assert!(store1.security_warning().is_none());
        assert!(store1.get("app1", "STRIPE_SECRET_KEY").is_err());

        store1.unlock_vault("correct-horse-battery-staple").unwrap();
        store1
            .set("app1", "STRIPE_SECRET_KEY", "sk_test_vault_value_12345")
            .unwrap();

        // Simulate daemon restart WITHOUT passphrase -> cannot decrypt (no fake security theater!)
        let store_restarted = SecretStore::new(
            home.clone(),
            SecretBackendMode::EncryptedVault,
            SecretRedactor::new(),
        );
        let locked_err = store_restarted
            .get("app1", "STRIPE_SECRET_KEY")
            .unwrap_err();
        assert!(locked_err.to_string().contains("VAULT_LOCKED"));

        // Wrong passphrase -> authentication failure
        assert!(store_restarted.unlock_vault("wrong-passphrase").is_err());

        // Correct passphrase -> recovers secret cleanly
        store_restarted
            .unlock_vault("correct-horse-battery-staple")
            .unwrap();
        assert_eq!(
            store_restarted
                .get("app1", "STRIPE_SECRET_KEY")
                .unwrap()
                .as_deref(),
            Some("sk_test_vault_value_12345")
        );

        // 2. Opt-in `FileUnencrypted0600` mode surfaces explicit security warning
        let unenc = SecretStore::new(
            tmp.path().join("unenc-home"),
            SecretBackendMode::FileUnencrypted0600,
            SecretRedactor::new(),
        );
        assert!(unenc.security_warning().is_some());
        unenc.set("app1", "PUBLIC_TOKEN", "tok_1234").unwrap();
        assert_eq!(
            unenc.get("app1", "PUBLIC_TOKEN").unwrap().as_deref(),
            Some("tok_1234")
        );
    }
}
