//! Application lifecycle service (`M1-T06` / `TS-INT-05`):
//! - `create`: scaffolds template, runs `hooks.post_create`, initializes `git2` repo, persists in `CoreDb`.
//! - `import`: inspects an existing directory (`package.json` / `.jooy/app.toml`), writes manifest & `AGENTS.md` if absent, initializes `git2` if needed, persists in `CoreDb`.
//! - `list` / `get` / `delete` (default unmanage; `purge = true` removes directory resiliently after caller stops services).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use jooy_runtime::remove_dir_all_resilient;
use rand::Rng;

use crate::db::{AppRecord, CoreDb, now_ms};
use crate::manifest::{AppManifest, MANIFEST_REL_PATH, ShorthandCommands};
use crate::packs::scaffold_pack_app;
use crate::templates::scaffold_template;
use crate::vcs::{create_checkpoint, init_app_repo};

#[derive(Clone)]
pub struct AppManager {
    db: CoreDb,
    workspace_root: PathBuf,
}

impl AppManager {
    pub fn new(db: CoreDb, workspace_root: PathBuf) -> Self {
        Self { db, workspace_root }
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn db(&self) -> &CoreDb {
        &self.db
    }

    pub fn create_app(
        &self,
        name: &str,
        slug_override: Option<&str>,
        template_id: &str,
        actor: &str,
    ) -> Result<(AppRecord, AppManifest, String)> {
        std::fs::create_dir_all(&self.workspace_root)
            .with_context(|| format!("create workspace root {}", self.workspace_root.display()))?;

        let slug = slugify(slug_override.unwrap_or(name))?;
        if self.db.find_app(&slug)?.is_some() {
            bail!("APP_ALREADY_EXISTS: an application with slug '{slug}' already exists");
        }

        let app_dir = self.workspace_root.join(&slug);
        if app_dir.exists() && app_dir.read_dir()?.next().is_some() {
            bail!(
                "TARGET_DIR_NOT_EMPTY: directory {} already exists and is not empty",
                app_dir.display()
            );
        }

        let app_id = generate_app_id();
        let manifest = scaffold_template(template_id, &app_id, name, &app_dir)?;
        let initial_sha = init_app_repo(&app_dir, actor)?;
        let now = now_ms();

        let rec = AppRecord {
            id: app_id.clone(),
            slug,
            name: name.to_owned(),
            path: app_dir.to_string_lossy().into_owned(),
            template: manifest.template.clone(),
            pack: manifest.pack.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.db.insert_app(&rec)?;
        self.db.record_version(
            &app_id,
            &initial_sha,
            actor,
            None,
            "Initial app scaffold",
            None,
            None,
        )?;

        Ok((rec, manifest, initial_sha))
    }

    pub fn create_app_from_pack(
        &self,
        jooy_home: &Path,
        name: &str,
        slug_override: Option<&str>,
        pack_id: &str,
        pack_params: Option<&BTreeMap<String, String>>,
        actor: &str,
    ) -> Result<(AppRecord, AppManifest, String)> {
        std::fs::create_dir_all(&self.workspace_root)
            .with_context(|| format!("create workspace root {}", self.workspace_root.display()))?;

        let slug = slugify(slug_override.unwrap_or(name))?;
        if self.db.find_app(&slug)?.is_some() {
            bail!("APP_ALREADY_EXISTS: an application with slug '{slug}' already exists");
        }

        let app_dir = self.workspace_root.join(&slug);
        if app_dir.exists() && app_dir.read_dir()?.next().is_some() {
            bail!(
                "TARGET_DIR_NOT_EMPTY: directory {} already exists and is not empty",
                app_dir.display()
            );
        }

        let app_id = generate_app_id();
        let manifest = scaffold_pack_app(jooy_home, pack_id, &app_id, name, pack_params, &app_dir)?;
        let initial_sha = init_app_repo(&app_dir, actor)?;
        let now = now_ms();

        let rec = AppRecord {
            id: app_id.clone(),
            slug,
            name: name.to_owned(),
            path: app_dir.to_string_lossy().into_owned(),
            template: manifest.template.clone(),
            pack: manifest.pack.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.db.insert_app(&rec)?;
        self.db.record_version(
            &app_id,
            &initial_sha,
            actor,
            None,
            &format!("Initial pack scaffold ({pack_id})"),
            None,
            None,
        )?;

        Ok((rec, manifest, initial_sha))
    }

    pub fn import_app(
        &self,
        source_dir: &Path,
        name_override: Option<&str>,
        actor: &str,
    ) -> Result<(AppRecord, AppManifest, String)> {
        if !source_dir.is_dir() {
            bail!(
                "APP_DIR_NOT_FOUND: import path {} does not exist or is not a directory",
                source_dir.display()
            );
        }
        let canonical =
            std::fs::canonicalize(source_dir).unwrap_or_else(|_| source_dir.to_path_buf());
        let inferred_name = name_override
            .map(ToOwned::to_owned)
            .or_else(|| {
                canonical
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| "imported-app".to_owned());

        let base_slug = slugify(&inferred_name)?;
        let slug = if self.db.find_app(&base_slug)?.is_none() {
            base_slug
        } else {
            let suffix: u16 = rand::rng().random_range(100..999);
            format!("{base_slug}-{suffix}")
        };

        let app_id = generate_app_id();
        let manifest = if canonical.join(MANIFEST_REL_PATH).is_file() {
            AppManifest::load_from_app_dir(&canonical)?
        } else {
            let (detected_template, commands) = detect_project_framework(&canonical);
            let m = AppManifest {
                schema_version: 1,
                id: app_id.clone(),
                name: Some(inferred_name.clone()),
                template: detected_template,
                pack: None,
                modules: Vec::new(),
                rules: vec!["AGENTS.md".to_owned()],
                commands: Some(commands),
                services: Vec::new(),
                hooks: Default::default(),
                env: Default::default(),
                webhooks: Vec::new(),
            };
            m.save_to_app_dir(&canonical)?;
            m
        };

        if !canonical.join("AGENTS.md").is_file() {
            std::fs::write(
                canonical.join("AGENTS.md"),
                format!("# AGENTS.md — {inferred_name}\n\nImported into Jooy.\n"),
            )?;
        }

        let head_sha = if canonical.join(".git").exists() {
            match create_checkpoint(&canonical, "Import into Jooy", actor, None, None)? {
                Some(sha) => sha,
                None => crate::vcs::list_commits(&canonical, 1)?
                    .into_iter()
                    .next()
                    .map(|c| c.sha)
                    .unwrap_or_else(|| "0000000".to_owned()),
            }
        } else {
            init_app_repo(&canonical, actor)?
        };

        let now = now_ms();
        let rec = AppRecord {
            id: app_id.clone(),
            slug,
            name: inferred_name,
            path: canonical.to_string_lossy().into_owned(),
            template: manifest.template.clone(),
            pack: manifest.pack.clone(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        self.db.insert_app(&rec)?;
        self.db.record_version(
            &app_id,
            &head_sha,
            actor,
            None,
            "Imported existing project",
            None,
            None,
        )?;

        Ok((rec, manifest, head_sha))
    }

    pub fn list_apps(&self) -> Result<Vec<AppRecord>> {
        self.db.list_apps()
    }

    pub fn get_app(&self, id_or_slug: &str) -> Result<(AppRecord, AppManifest)> {
        let rec = self.db.find_app(id_or_slug)?.ok_or_else(|| {
            anyhow::anyhow!("APP_NOT_FOUND: application '{id_or_slug}' not found")
        })?;
        let app_dir = PathBuf::from(&rec.path);
        let manifest = AppManifest::load_from_app_dir(&app_dir)?;
        Ok((rec, manifest))
    }

    pub async fn delete_app(&self, id_or_slug: &str, purge: bool) -> Result<AppRecord> {
        let rec = self.db.find_app(id_or_slug)?.ok_or_else(|| {
            anyhow::anyhow!("APP_NOT_FOUND: application '{id_or_slug}' not found")
        })?;
        self.db.remove_app(&rec.id)?;
        if purge {
            let app_dir = PathBuf::from(&rec.path);
            remove_dir_all_resilient(&app_dir).await?;
        }
        Ok(rec)
    }
}

fn generate_app_id() -> String {
    let bytes: [u8; 6] = rand::rng().random();
    let mut hex_str = String::with_capacity(12);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex_str, "{b:02x}");
    }
    format!("app_{hex_str}")
}

pub fn slugify(raw: &str) -> Result<String> {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches('-').to_owned();
    if trimmed.is_empty() {
        bail!("INVALID_APP_NAME: cannot derive valid ASCII slug from '{raw}'");
    }
    Ok(trimmed)
}

fn detect_project_framework(dir: &Path) -> (String, ShorthandCommands) {
    let pkg_path = dir.join("package.json");
    if let Ok(raw) = std::fs::read_to_string(&pkg_path)
        && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
    {
        let deps = val.get("dependencies").and_then(|d| d.as_object());
        let dev_deps = val.get("devDependencies").and_then(|d| d.as_object());
        let has_pkg = |k: &str| {
            deps.is_some_and(|m| m.contains_key(k)) || dev_deps.is_some_and(|m| m.contains_key(k))
        };
        let dev_cmd = val
            .get("scripts")
            .and_then(|s| s.get("dev"))
            .and_then(|v| v.as_str())
            .map(|_| "pnpm run dev".to_owned())
            .unwrap_or_else(|| "node index.js".to_owned());

        if has_pkg("next") {
            return (
                "nextjs".to_owned(),
                ShorthandCommands {
                    install: Some("pnpm install".to_owned()),
                    dev: Some(dev_cmd),
                    build: Some("pnpm run build".to_owned()),
                },
            );
        }
        if has_pkg("vite") {
            return (
                "react-vite".to_owned(),
                ShorthandCommands {
                    install: Some("pnpm install".to_owned()),
                    dev: Some(dev_cmd),
                    build: Some("pnpm run build".to_owned()),
                },
            );
        }
    }

    (
        "custom".to_owned(),
        ShorthandCommands {
            install: None,
            dev: Some("node server.mjs".to_owned()),
            build: None,
        },
    )
}
