//! Domain Pack Loader (`jooy.pack.toml`), Private Pack Registries (`~/.jooy/registries.toml`),
//! Feature Module Assembler (`jooy module add`), and Native 20-SKU Commerce Seeder (`M6-T01`, `M6-T02`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::manifest::{
    AppManifest, EnvVarContract, LifecycleHooks, PreviewRole, ProxyRouteSpec, ServiceKind,
    ServiceSpec, ValidatorPrefixMap, WebhookEndpointSpec,
};
use crate::vcs::create_checkpoint;

pub const PACK_MANIFEST_FILENAME: &str = "jooy.pack.toml";
pub const REGISTRIES_FILENAME: &str = "registries.toml";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackParameterSpec {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub allowed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackModuleSpec {
    pub id: String,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub files_dir: Option<String>,
    #[serde(default)]
    pub skill_file: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, EnvVarContract>,
    #[serde(default)]
    pub webhooks: Vec<WebhookEndpointSpec>,
    #[serde(default)]
    pub dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackManifest {
    #[serde(default = "default_one")]
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub domain: String,
    pub description: String,
    #[serde(default)]
    pub parameters: BTreeMap<String, PackParameterSpec>,
    #[serde(default)]
    pub modules: Vec<PackModuleSpec>,
}

fn default_one() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegistrySourceEntry {
    pub name: String,
    /// Local directory containing pack subfolders or a direct pack path / Git URL.
    pub source: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PackRegistriesConfig {
    #[serde(default)]
    pub registries: Vec<RegistrySourceEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedPackInfo {
    pub manifest: PackManifest,
    pub root_dir: PathBuf,
    pub source_label: String,
}

fn builtin_packs_root() -> PathBuf {
    if let Ok(explicit) = std::env::var("JOOY_BUILTIN_PACKS_DIR")
        && !explicit.trim().is_empty()
    {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return p;
        }
    }
    if let Some(res_dir) = jooy_runtime::bootstrap::discover_offline_resources_dir() {
        let bundled = res_dir.join("packs");
        if bundled.is_dir() {
            return bundled;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("packs")
}

pub fn load_registries_config(jooy_home: &Path) -> PackRegistriesConfig {
    let reg_path = jooy_home.join(REGISTRIES_FILENAME);
    if !reg_path.is_file() {
        return PackRegistriesConfig::default();
    }
    std::fs::read_to_string(&reg_path)
        .ok()
        .and_then(|raw| toml::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn register_private_pack_source(jooy_home: &Path, name: &str, source: &str) -> Result<PathBuf> {
    std::fs::create_dir_all(jooy_home)?;
    let mut cfg = load_registries_config(jooy_home);
    if let Some(existing) = cfg.registries.iter_mut().find(|r| r.name == name) {
        existing.source = source.to_owned();
    } else {
        cfg.registries.push(RegistrySourceEntry {
            name: name.to_owned(),
            source: source.to_owned(),
        });
    }
    let reg_path = jooy_home.join(REGISTRIES_FILENAME);
    std::fs::write(&reg_path, toml::to_string_pretty(&cfg)?)?;
    Ok(reg_path)
}

fn try_load_pack_dir(dir: &Path, source_label: &str) -> Option<ResolvedPackInfo> {
    let manifest_path = dir.join(PACK_MANIFEST_FILENAME);
    if !manifest_path.is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(&manifest_path).ok()?;
    let manifest: PackManifest = toml::from_str(&raw).ok()?;
    Some(ResolvedPackInfo {
        manifest,
        root_dir: dir.to_path_buf(),
        source_label: source_label.to_owned(),
    })
}

fn scan_packs_in_parent(
    parent: &Path,
    source_label: &str,
    out: &mut BTreeMap<String, ResolvedPackInfo>,
) {
    if !parent.is_dir() {
        return;
    }
    // Parent itself might be a single pack directory
    if let Some(single) = try_load_pack_dir(parent, source_label) {
        out.insert(single.manifest.id.clone(), single);
        return;
    }
    if let Ok(entries) = std::fs::read_dir(parent) {
        for ent in entries.flatten() {
            let p = ent.path();
            if p.is_dir()
                && let Some(found) = try_load_pack_dir(&p, source_label)
            {
                out.insert(found.manifest.id.clone(), found);
            }
        }
    }
}

/// Lists all available Domain Packs across built-in `packs/`, installed `~/.jooy/packs/`,
/// and configured private sources in `~/.jooy/registries.toml` (`M6-T01`).
pub fn list_available_packs(jooy_home: &Path) -> Vec<ResolvedPackInfo> {
    let mut by_id = BTreeMap::new();
    scan_packs_in_parent(&builtin_packs_root(), "builtin", &mut by_id);
    scan_packs_in_parent(&jooy_home.join("packs"), "installed", &mut by_id);

    let reg = load_registries_config(jooy_home);
    for entry in reg.registries {
        let p = PathBuf::from(&entry.source);
        if p.exists() {
            scan_packs_in_parent(&p, &format!("registry:{}", entry.name), &mut by_id);
        }
    }
    by_id.into_values().collect()
}

pub fn resolve_pack(jooy_home: &Path, pack_id: &str) -> Result<ResolvedPackInfo> {
    list_available_packs(jooy_home)
        .into_iter()
        .find(|p| p.manifest.id == pack_id)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "UNKNOWN_PACK: domain pack '{pack_id}' not found in builtin packs, ~/.jooy/packs, or ~/.jooy/registries.toml"
            )
        })
}

/// Installs an external Domain Pack from a local directory or Git URL into `~/.jooy/packs/<pack_id>` (`M6-T01`).
pub fn install_pack_from_source(jooy_home: &Path, source: &str) -> Result<ResolvedPackInfo> {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        bail!("INVALID_PACK_SOURCE: pack source path or Git URL cannot be empty");
    }

    let packs_dir = jooy_home.join("packs");
    std::fs::create_dir_all(&packs_dir)?;

    let src_path = PathBuf::from(trimmed);
    if src_path.is_dir() {
        let loaded = try_load_pack_dir(&src_path, "installed").ok_or_else(|| {
            anyhow::anyhow!(
                "INVALID_PACK_SOURCE: directory '{}' does not contain {}",
                src_path.display(),
                PACK_MANIFEST_FILENAME
            )
        })?;
        let dest = packs_dir.join(&loaded.manifest.id);
        if dest.exists() {
            std::fs::remove_dir_all(&dest)?;
        }
        copy_dir_all(&src_path, &dest)?;
        return try_load_pack_dir(&dest, "installed").context("reload installed pack manifest");
    }

    // Clone Git repository via vendored `git2` (zero system `git` dependency!)
    let staging = packs_dir.join(format!(".staging-pack-{}", std::process::id()));
    if staging.exists() {
        let _ = std::fs::remove_dir_all(&staging);
    }
    git2::Repository::clone(trimmed, &staging)
        .with_context(|| format!("PACK_CLONE_FAILED: failed to clone pack from '{trimmed}'"))?;
    let _ = std::fs::remove_dir_all(staging.join(".git"));

    let Some(loaded) = try_load_pack_dir(&staging, "installed") else {
        let _ = std::fs::remove_dir_all(&staging);
        bail!(
            "INVALID_PACK_SOURCE: cloned repository '{}' is missing {}",
            trimmed,
            PACK_MANIFEST_FILENAME
        );
    };
    let dest = packs_dir.join(&loaded.manifest.id);
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    std::fs::rename(&staging, &dest)?;
    try_load_pack_dir(&dest, "installed").context("reload cloned pack manifest")
}

/// Validates parameters, materializes a Domain Pack into `app_dir`, writes `.jooy/app.toml`,
/// `.jooy/skills/`, `AGENTS.md`, and seeds initial 20-SKU database & local media (`M6-T01`, `M6-T02`).
pub fn scaffold_pack_app(
    jooy_home: &Path,
    pack_id: &str,
    app_id: &str,
    app_name: &str,
    raw_params: Option<&BTreeMap<String, String>>,
    app_dir: &Path,
) -> Result<AppManifest> {
    let pack = resolve_pack(jooy_home, pack_id)?;

    // 1. Validate & resolve parameters
    let mut resolved_params = BTreeMap::new();
    for (key, spec) in &pack.manifest.parameters {
        let val = raw_params
            .and_then(|m| m.get(key))
            .cloned()
            .or_else(|| spec.default.clone())
            .unwrap_or_default();
        if !spec.allowed.is_empty() && !spec.allowed.iter().any(|a| a == &val) {
            bail!(
                "INVALID_PACK_PARAM: parameter '{key}' value '{val}' is not in allowed set {:?}",
                spec.allowed
            );
        }
        resolved_params.insert(key.clone(), val);
    }
    if let Some(extra) = raw_params {
        for k in extra.keys() {
            if !pack.manifest.parameters.contains_key(k) {
                bail!(
                    "INVALID_PACK_PARAM: unknown parameter '{k}' for pack '{}'",
                    pack.manifest.id
                );
            }
        }
    }

    let currency = resolved_params
        .get("currency")
        .cloned()
        .unwrap_or_else(|| "USD".to_owned());

    std::fs::create_dir_all(app_dir)?;
    let scaffold_src = pack.root_dir.join("scaffold");
    if scaffold_src.is_dir() {
        copy_dir_all(&scaffold_src, app_dir)?;
    }

    // 2. Copy domain skills into `.jooy/skills/`
    let mut rules = vec!["AGENTS.md".to_owned()];
    let skills_src = pack.root_dir.join("skills");
    if skills_src.is_dir() {
        let skills_dst = app_dir.join(".jooy").join("skills");
        copy_dir_all(&skills_src, &skills_dst)?;
        if let Ok(entries) = std::fs::read_dir(&skills_dst) {
            for ent in entries.flatten() {
                if ent.path().extension().and_then(|s| s.to_str()) == Some("md")
                    && let Some(fname) = ent.file_name().to_str()
                {
                    rules.push(format!(".jooy/skills/{fname}"));
                }
            }
        }
    }
    rules.sort();
    rules.dedup();

    // 3. Construct multi-service manifest (4 services for `ecommerce-starter`, or standard web service for generic custom packs)
    let is_ecommerce = pack.manifest.domain == "ecommerce"
        || app_dir.join("apps/commerce-api/server.mjs").is_file();

    let manifest = if is_ecommerce {
        let shared_routes = vec![
            ProxyRouteSpec {
                path_prefix: "/api".to_owned(),
                target_service: Some("api".to_owned()),
                target_builtin: None,
            },
            ProxyRouteSpec {
                path_prefix: "/webhooks".to_owned(),
                target_service: Some("api".to_owned()),
                target_builtin: None,
            },
            ProxyRouteSpec {
                path_prefix: "/storage".to_owned(),
                target_service: None,
                target_builtin: Some("object-storage".to_owned()),
            },
        ];

        let mut env = BTreeMap::new();
        env.insert(
            "NEXT_PUBLIC_STORE_NAME".to_owned(),
            EnvVarContract {
                required: true,
                default: Some(app_name.to_owned()),
                public: true,
                secret: false,
                profiles: Vec::new(),
                validator_prefix: None,
                description: Some("Public storefront display title".to_owned()),
            },
        );
        env.insert(
            "NEXT_PUBLIC_STORE_CURRENCY".to_owned(),
            EnvVarContract {
                required: true,
                default: Some(currency.clone()),
                public: true,
                secret: false,
                profiles: Vec::new(),
                validator_prefix: None,
                description: Some("Default ISO-4217 settlement currency".to_owned()),
            },
        );
        env.insert(
            "STRIPE_SECRET_KEY".to_owned(),
            EnvVarContract {
                required: false,
                default: None,
                public: false,
                secret: true,
                profiles: vec![
                    jooy_types::EnvProfile::Sandbox,
                    jooy_types::EnvProfile::Live,
                ],
                validator_prefix: Some(ValidatorPrefixMap {
                    sandbox: Some("sk_test_".to_owned()),
                    live: Some("sk_live_".to_owned()),
                }),
                description: Some("Server-only Stripe API secret key".to_owned()),
            },
        );
        env.insert(
            "STRIPE_WEBHOOK_SECRET".to_owned(),
            EnvVarContract {
                required: false,
                default: Some("jooy_sandbox_stripe_hmac".to_owned()),
                public: false,
                secret: true,
                profiles: vec![
                    jooy_types::EnvProfile::Sandbox,
                    jooy_types::EnvProfile::Live,
                ],
                validator_prefix: None,
                description: Some("Stripe HMAC-SHA256 webhook signing secret".to_owned()),
            },
        );

        let webhooks = vec![
            WebhookEndpointSpec {
                name: "stripe".to_owned(),
                service: "api".to_owned(),
                path: "/webhooks/stripe".to_owned(),
                provider: "stripe".to_owned(),
                events: vec![
                    "checkout.session.completed".to_owned(),
                    "payment_intent.succeeded".to_owned(),
                ],
            },
            WebhookEndpointSpec {
                name: "shopify".to_owned(),
                service: "api".to_owned(),
                path: "/webhooks/shopify".to_owned(),
                provider: "shopify".to_owned(),
                events: vec!["orders/paid".to_owned()],
            },
        ];

        AppManifest {
            schema_version: 1,
            id: app_id.to_owned(),
            name: Some(app_name.to_owned()),
            template: "ecommerce-fullstack".to_owned(),
            pack: Some(pack.manifest.id.clone()),
            modules: vec!["payments/stripe".to_owned(), "seo/json-ld".to_owned()],
            rules,
            commands: None,
            services: vec![
                ServiceSpec {
                    name: "api".to_owned(),
                    kind: ServiceKind::Http,
                    cwd: Some("apps/commerce-api".to_owned()),
                    install: None,
                    dev: "node --no-warnings server.mjs".to_owned(),
                    port_env: "PORT".to_owned(),
                    fixed_port: None,
                    depends_on: Vec::new(),
                    healthcheck: Some("/health".to_owned()),
                    preview_role: PreviewRole::Api,
                    proxy_routes: Vec::new(),
                },
                ServiceSpec {
                    name: "worker".to_owned(),
                    kind: ServiceKind::Worker,
                    cwd: Some("apps/commerce-api".to_owned()),
                    install: None,
                    dev: "node --no-warnings worker.mjs".to_owned(),
                    port_env: "PORT".to_owned(),
                    fixed_port: None,
                    depends_on: vec!["api".to_owned()],
                    healthcheck: None,
                    preview_role: PreviewRole::None,
                    proxy_routes: Vec::new(),
                },
                ServiceSpec {
                    name: "storefront".to_owned(),
                    kind: ServiceKind::Http,
                    cwd: Some("apps/storefront".to_owned()),
                    install: None,
                    dev: "node --no-warnings server.mjs".to_owned(),
                    port_env: "PORT".to_owned(),
                    fixed_port: None,
                    depends_on: vec!["api".to_owned()],
                    healthcheck: Some("/".to_owned()),
                    preview_role: PreviewRole::Primary,
                    proxy_routes: shared_routes.clone(),
                },
                ServiceSpec {
                    name: "admin".to_owned(),
                    kind: ServiceKind::Http,
                    cwd: Some("apps/admin".to_owned()),
                    install: None,
                    dev: "node --no-warnings server.mjs".to_owned(),
                    port_env: "PORT".to_owned(),
                    fixed_port: None,
                    depends_on: vec!["api".to_owned()],
                    healthcheck: Some("/login".to_owned()),
                    preview_role: PreviewRole::Secondary,
                    proxy_routes: shared_routes,
                },
            ],
            hooks: LifecycleHooks {
                post_create: None,
                db_migrate: Some("node --no-warnings ./scripts/db-migrate.mjs".to_owned()),
                db_seed: Some("node --no-warnings ./scripts/db-seed.mjs".to_owned()),
                db_snapshot: None,
                db_restore: None,
            },
            env,
            webhooks,
        }
    } else {
        AppManifest {
            schema_version: 1,
            id: app_id.to_owned(),
            name: Some(app_name.to_owned()),
            template: "minimal-node".to_owned(),
            pack: Some(pack.manifest.id.clone()),
            modules: Vec::new(),
            rules,
            commands: Some(crate::manifest::ShorthandCommands {
                install: None,
                dev: Some("node server.mjs".to_owned()),
                build: Some("node --check server.mjs".to_owned()),
            }),
            services: Vec::new(),
            hooks: LifecycleHooks::default(),
            env: BTreeMap::new(),
            webhooks: Vec::new(),
        }
    };

    manifest.save_to_app_dir(app_dir)?;
    std::fs::write(
        app_dir.join(".gitignore"),
        "node_modules/\n.jooy/snapshots/\n*.sqlite-wal\n*.sqlite-shm\n.env\n.env.*\n",
    )?;
    std::fs::write(
        app_dir.join("AGENTS.md"),
        format!(
            "# AGENTS.md — {app_name}\n\n\
             Managed by **Jooy** (`pack = {}`).\n\n\
             Read `.jooy/skills/commerce-rules.md` before modifying pricing, checkout, webhooks, or product templates.\n",
            pack.manifest.id
        ),
    )?;

    if is_ecommerce {
        migrate_commerce_database_native(app_dir)?;
        seed_commerce_database_native(app_dir, &currency)?;
    }

    Ok(manifest)
}

/// Assembles a Feature Module (`payments/stripe`, `catalog/shopify-headless`, `i18n/multi-currency`, etc.)
/// into an existing application (`M6-T01` `jooy module add`).
pub fn assemble_feature_module(
    jooy_home: &Path,
    app_dir: &Path,
    module_id: &str,
    actor: &str,
) -> Result<(AppManifest, Option<String>)> {
    let mut manifest = AppManifest::load_from_app_dir(app_dir)?;
    let all_packs = list_available_packs(jooy_home);

    // Search bound pack first, then all available packs
    let mut resolved: Option<(&ResolvedPackInfo, &PackModuleSpec)> = None;
    if let Some(ref bound_pack_id) = manifest.pack
        && let Some(p) = all_packs.iter().find(|p| &p.manifest.id == bound_pack_id)
        && let Some(m) = p.manifest.modules.iter().find(|m| m.id == module_id)
    {
        resolved = Some((p, m));
    }
    if resolved.is_none() {
        for p in &all_packs {
            if let Some(m) = p.manifest.modules.iter().find(|m| m.id == module_id) {
                resolved = Some((p, m));
                break;
            }
        }
    }

    let Some((pack, mod_spec)) = resolved else {
        bail!(
            "UNKNOWN_MODULE: feature module '{module_id}' not found in any installed Domain Pack"
        );
    };

    // 1. Record module in `manifest.modules`
    if !manifest.modules.iter().any(|m| m == &mod_spec.id) {
        manifest.modules.push(mod_spec.id.clone());
    }

    // 2. Merge environment variable contracts
    for (k, v) in &mod_spec.env {
        manifest.env.insert(k.clone(), v.clone());
    }

    // 3. Merge webhook endpoint declarations
    for wh in &mod_spec.webhooks {
        if let Some(existing) = manifest.webhooks.iter_mut().find(|w| w.name == wh.name) {
            *existing = wh.clone();
        } else {
            manifest.webhooks.push(wh.clone());
        }
    }

    // 4. Copy module template files
    if let Some(ref rel_files) = mod_spec.files_dir {
        let src = pack.root_dir.join(rel_files);
        if src.is_dir() {
            copy_dir_all(&src, app_dir)?;
        }
    }

    // 5. Copy module `.md` skill into `.jooy/skills/` and register in `manifest.rules`
    if let Some(ref skill_rel) = mod_spec.skill_file {
        let src_skill = pack.root_dir.join(skill_rel);
        if src_skill.is_file()
            && let Some(fname) = src_skill.file_name().and_then(|s| s.to_str())
        {
            let dst_dir = app_dir.join(".jooy").join("skills");
            std::fs::create_dir_all(&dst_dir)?;
            std::fs::copy(&src_skill, dst_dir.join(fname))?;
            let rule_ref = format!(".jooy/skills/{fname}");
            if !manifest.rules.iter().any(|r| r == &rule_ref) {
                manifest.rules.push(rule_ref);
            }
        }
    }

    // 6. Merge optional `package.json` dependencies
    if !mod_spec.dependencies.is_empty() {
        let pkg_path = app_dir.join("package.json");
        if pkg_path.is_file()
            && let Ok(raw) = std::fs::read_to_string(&pkg_path)
            && let Ok(mut pkg_json) = serde_json::from_str::<serde_json::Value>(&raw)
            && let Some(obj) = pkg_json.as_object_mut()
        {
            let deps_entry = obj
                .entry("dependencies")
                .or_insert_with(|| serde_json::json!({}));
            if let Some(deps_map) = deps_entry.as_object_mut() {
                for (dep_k, dep_v) in &mod_spec.dependencies {
                    deps_map
                        .entry(dep_k.clone())
                        .or_insert_with(|| serde_json::Value::String(dep_v.clone()));
                }
            }
            std::fs::write(&pkg_path, serde_json::to_string_pretty(&pkg_json)? + "\n")?;
        }
    }

    manifest.save_to_app_dir(app_dir)?;
    let commit_sha = create_checkpoint(
        app_dir,
        &format!("Assemble feature module {}", mod_spec.id),
        actor,
        None,
        None,
    )?;

    Ok((manifest, commit_sha))
}

const DEFAULT_COMMERCE_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS products (
  sku TEXT PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL,
  category TEXT NOT NULL,
  description TEXT NOT NULL,
  price_cents INTEGER NOT NULL CHECK (price_cents >= 0),
  currency TEXT NOT NULL,
  stock INTEGER NOT NULL CHECK (stock >= 0),
  variants_json TEXT NOT NULL,
  image_url TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS carts (
  session_id TEXT NOT NULL,
  sku TEXT NOT NULL,
  variant TEXT NOT NULL,
  qty INTEGER NOT NULL CHECK (qty > 0),
  updated_at_ms BIGINT NOT NULL,
  PRIMARY KEY (session_id, sku, variant)
);
CREATE TABLE IF NOT EXISTS orders (
  order_id TEXT PRIMARY KEY,
  customer_email TEXT NOT NULL,
  status TEXT NOT NULL,
  total_cents INTEGER NOT NULL CHECK (total_cents >= 0),
  currency TEXT NOT NULL,
  items_json TEXT NOT NULL,
  created_at_ms BIGINT NOT NULL,
  paid_at_ms BIGINT
);
CREATE TABLE IF NOT EXISTS processed_webhooks (
  event_id TEXT PRIMARY KEY,
  provider TEXT NOT NULL,
  event_type TEXT NOT NULL,
  processed_at_ms BIGINT NOT NULL
);
CREATE TABLE IF NOT EXISTS mail_outbox (
  mail_id TEXT PRIMARY KEY,
  order_id TEXT NOT NULL,
  recipient TEXT NOT NULL,
  subject TEXT NOT NULL,
  body TEXT NOT NULL,
  created_at_ms BIGINT NOT NULL
);
"#;

pub fn migrate_commerce_database_native(app_dir: &Path) -> Result<()> {
    let db_path = app_dir.join("data.sqlite");
    let ddl_file = app_dir.join("migrations").join("001_commerce_schema.sql");
    let ddl = if ddl_file.is_file() {
        std::fs::read_to_string(&ddl_file)?
    } else {
        DEFAULT_COMMERCE_DDL.to_owned()
    };
    let conn = Connection::open(&db_path)?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 5000;")?;
    conn.execute_batch(&ddl)?;
    Ok(())
}

pub fn seed_commerce_database_native(app_dir: &Path, currency: &str) -> Result<usize> {
    const ITEMS: &[(&str, &str, &str, &str, i64, i64, &str)] = &[
        (
            "SKU-001",
            "merino-crew-sweater",
            "Merino Wool Crew Sweater",
            "Apparel",
            8900,
            24,
            "#1e293b",
        ),
        (
            "SKU-002",
            "organic-oxford-shirt",
            "Organic Cotton Oxford Shirt",
            "Apparel",
            6800,
            30,
            "#0f766e",
        ),
        (
            "SKU-003",
            "selvedge-denim-jacket",
            "Selvedge Indigo Jacket",
            "Outerwear",
            14500,
            15,
            "#1d4ed8",
        ),
        (
            "SKU-004",
            "lightweight-rain-shell",
            "Breathable Alpine Rain Shell",
            "Outerwear",
            16900,
            18,
            "#334155",
        ),
        (
            "SKU-005",
            "linen-relaxed-trousers",
            "Tailored Linen Trousers",
            "Apparel",
            9500,
            22,
            "#78716c",
        ),
        (
            "SKU-006",
            "cashmere-ribbed-beanie",
            "Cashmere Ribbed Beanie",
            "Accessories",
            4500,
            40,
            "#7c2d12",
        ),
        (
            "SKU-007",
            "full-grain-leather-belt",
            "Full-Grain Bridle Belt",
            "Accessories",
            5900,
            35,
            "#451a03",
        ),
        (
            "SKU-008",
            "canvas-weekender-duffel",
            "Waxed Canvas Weekender",
            "Bags",
            18900,
            12,
            "#365314",
        ),
        (
            "SKU-009",
            "minimal-leather-tote",
            "Vegetable-Tanned Tote",
            "Bags",
            21500,
            10,
            "#92400e",
        ),
        (
            "SKU-010",
            "everyday-commuter-pack",
            "24L Weatherproof Daypack",
            "Bags",
            13900,
            20,
            "#1e1b4b",
        ),
        (
            "SKU-011",
            "suede-court-sneakers",
            "Italian Suede Court Sneakers",
            "Footwear",
            15800,
            16,
            "#374151",
        ),
        (
            "SKU-012",
            "goodyear-welt-boots",
            "Goodyear-Welted Chelsea Boots",
            "Footwear",
            24900,
            9,
            "#27272a",
        ),
        (
            "SKU-013",
            "running-knit-trainers",
            "Ultralight Knit Trainers",
            "Footwear",
            12800,
            28,
            "#0369a1",
        ),
        (
            "SKU-014",
            "ceramic-pour-over-set",
            "Matte Ceramic Pour-Over Set",
            "Home",
            6400,
            25,
            "#44403c",
        ),
        (
            "SKU-015",
            "titanium-travel-tumbler",
            "Double-Wall Titanium Tumbler",
            "Home",
            5200,
            32,
            "#475569",
        ),
        (
            "SKU-016",
            "walnut-desk-organizer",
            "Solid Walnut Desk Tray",
            "Home",
            7400,
            19,
            "#713f12",
        ),
        (
            "SKU-017",
            "polarized-acetate-frames",
            "Handcrafted Acetate Sunglasses",
            "Accessories",
            11900,
            21,
            "#171717",
        ),
        (
            "SKU-018",
            "merino-ankle-socks-3pk",
            "Cushioned Merino Socks (3-Pack)",
            "Accessories",
            3400,
            50,
            "#1f2937",
        ),
        (
            "SKU-019",
            "french-terry-hoodie",
            "Heavyweight French Terry Hoodie",
            "Apparel",
            9800,
            26,
            "#312e81",
        ),
        (
            "SKU-020",
            "quilted-liner-vest",
            "Recycled Ripstop Liner Vest",
            "Outerwear",
            11200,
            17,
            "#064e3b",
        ),
    ];

    migrate_commerce_database_native(app_dir)?;
    let storage_dir = app_dir.join(".jooy").join("storage").join("products");
    std::fs::create_dir_all(&storage_dir)?;

    let mut conn = Connection::open(app_dir.join("data.sqlite"))?;
    let tx = conn.transaction()?;
    let variants_json = r#"{"sizes":["S","M","L","XL"],"colors":["Obsidian","Sand","Slate"]}"#;

    for (sku, slug, title, category, price_cents, stock, hex_color) in ITEMS {
        let img_file = format!("{}.svg", sku.to_ascii_lowercase());
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"480\" height=\"360\" viewBox=\"0 0 480 360\">\n\
               <rect width=\"480\" height=\"360\" rx=\"18\" fill=\"{hex_color}\"/>\n\
               <text x=\"32\" y=\"64\" fill=\"#94a3b8\" font-family=\"system-ui,sans-serif\" font-size=\"16\" font-weight=\"600\">{sku} · {category}</text>\n\
               <text x=\"32\" y=\"180\" fill=\"#f8fafc\" font-family=\"system-ui,sans-serif\" font-size=\"26\" font-weight=\"700\">{title}</text>\n\
               <text x=\"32\" y=\"312\" fill=\"#38bdf8\" font-family=\"monospace\" font-size=\"22\">{}.{:02} {currency}</text>\n\
             </svg>\n",
            price_cents / 100,
            price_cents % 100
        );
        std::fs::write(storage_dir.join(&img_file), svg)?;

        let desc = format!(
            "{title} — crafted with durable materials and integer-cent inventory protection."
        );
        let img_url = format!("/__jooy/storage/products/{img_file}");
        tx.execute(
            "INSERT INTO products (sku, slug, title, category, description, price_cents, currency, stock, variants_json, image_url)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(sku) DO UPDATE SET
               title = excluded.title,
               price_cents = excluded.price_cents,
               currency = excluded.currency,
               stock = excluded.stock,
               variants_json = excluded.variants_json,
               image_url = excluded.image_url",
            params![sku, slug, title, category, desc, price_cents, currency, stock, variants_json, img_url],
        )?;
    }
    tx.commit()?;
    Ok(ITEMS.len())
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for ent in std::fs::read_dir(src)? {
        let ent = ent?;
        let name = ent.file_name();
        if name == ".DS_Store" || name == ".git" {
            continue;
        }
        let src_p = ent.path();
        let dst_p = dst.join(name);
        if src_p.is_dir() {
            copy_dir_all(&src_p, &dst_p)?;
        } else if src_p.is_file() {
            std::fs::copy(&src_p, &dst_p)?;
        }
    }
    Ok(())
}
