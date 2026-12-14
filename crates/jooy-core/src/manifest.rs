//! `.jooy/app.toml` single-service & multi-service e-commerce manifest parser (`M1-T04` / `TS-UNIT-05`).
//!
//! Normalizes minimal 3-line single-service configs and full 4-service (`storefront` + `admin`
//! + `api` + `worker`) manifests into a unified, topologically validated `NormalizedManifest`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use jooy_types::EnvProfile;
use serde::{Deserialize, Serialize};

pub const MANIFEST_REL_PATH: &str = ".jooy/app.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ServiceKind {
    #[default]
    Http,
    Worker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PreviewRole {
    #[default]
    Primary,
    Secondary,
    Api,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyRouteSpec {
    pub path_prefix: String,
    #[serde(default)]
    pub target_service: Option<String>,
    #[serde(default)]
    pub target_builtin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceSpec {
    pub name: String,
    #[serde(default)]
    pub kind: ServiceKind,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub install: Option<String>,
    pub dev: String,
    #[serde(default = "default_port_env")]
    pub port_env: String,
    #[serde(default)]
    pub fixed_port: Option<u16>,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub healthcheck: Option<String>,
    #[serde(default)]
    pub preview_role: PreviewRole,
    #[serde(default)]
    pub proxy_routes: Vec<ProxyRouteSpec>,
}

fn default_port_env() -> String {
    "PORT".to_owned()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShorthandCommands {
    pub install: Option<String>,
    pub dev: Option<String>,
    pub build: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifecycleHooks {
    pub post_create: Option<String>,
    pub db_migrate: Option<String>,
    pub db_seed: Option<String>,
    pub db_snapshot: Option<String>,
    pub db_restore: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValidatorPrefixMap {
    pub sandbox: Option<String>,
    pub live: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVarContract {
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub public: bool,
    #[serde(default)]
    pub secret: bool,
    #[serde(default)]
    pub profiles: Vec<EnvProfile>,
    #[serde(default)]
    pub validator_prefix: Option<ValidatorPrefixMap>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookEndpointSpec {
    pub name: String,
    pub service: String,
    pub path: String,
    pub provider: String,
    #[serde(default)]
    pub events: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    pub template: String,
    #[serde(default)]
    pub pack: Option<String>,
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default = "default_rules")]
    pub rules: Vec<String>,
    #[serde(default)]
    pub commands: Option<ShorthandCommands>,
    #[serde(default)]
    pub services: Vec<ServiceSpec>,
    #[serde(default)]
    pub hooks: LifecycleHooks,
    #[serde(default)]
    pub env: BTreeMap<String, EnvVarContract>,
    #[serde(default)]
    pub webhooks: Vec<WebhookEndpointSpec>,
}

fn default_schema_version() -> u32 {
    1
}

fn default_rules() -> Vec<String> {
    vec!["AGENTS.md".to_owned()]
}

impl AppManifest {
    pub fn parse_toml(raw: &str) -> Result<Self> {
        let manifest: Self = toml::from_str(raw).context("parse .jooy/app.toml")?;
        let _ = manifest.normalized_services_in_start_order()?;
        Ok(manifest)
    }

    pub fn load_from_app_dir(app_dir: &Path) -> Result<Self> {
        let path = app_dir.join(MANIFEST_REL_PATH);
        let raw =
            std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        Self::parse_toml(&raw)
    }

    pub fn save_to_app_dir(&self, app_dir: &Path) -> Result<()> {
        let path = app_dir.join(MANIFEST_REL_PATH);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let serialized = toml::to_string_pretty(self).context("serialize .jooy/app.toml")?;
        std::fs::write(&path, serialized)?;
        Ok(())
    }

    /// Returns all services normalized (converting `[commands]` shorthand into a single `web` service)
    /// and ordered topologically by `depends_on`, rejecting cycles or unknown dependencies (`TS-UNIT-05`).
    pub fn normalized_services_in_start_order(&self) -> Result<Vec<ServiceSpec>> {
        let raw_services = if !self.services.is_empty() {
            self.services.clone()
        } else {
            let install = match &self.commands {
                Some(c) => c.install.clone(),
                None if self.template == "minimal-node" => None,
                None => Some("pnpm install".to_owned()),
            };
            let dev = self
                .commands
                .as_ref()
                .and_then(|c| c.dev.clone())
                .unwrap_or_else(|| "pnpm run dev".to_owned());
            vec![ServiceSpec {
                name: "web".to_owned(),
                kind: ServiceKind::Http,
                cwd: None,
                install,
                dev,
                port_env: "PORT".to_owned(),
                fixed_port: None,
                depends_on: Vec::new(),
                healthcheck: Some("/".to_owned()),
                preview_role: PreviewRole::Primary,
                proxy_routes: Vec::new(),
            }]
        };

        let mut by_name: HashMap<String, ServiceSpec> = HashMap::new();
        for svc in &raw_services {
            if by_name.insert(svc.name.clone(), svc.clone()).is_some() {
                bail!("DUPLICATE_SERVICE: duplicate service name '{}'", svc.name);
            }
        }

        // Validate dependencies & proxy_routes targets
        for svc in &raw_services {
            for dep in &svc.depends_on {
                if !by_name.contains_key(dep) {
                    bail!(
                        "UNKNOWN_DEPENDENCY: service '{}' depends_on unknown service '{}'",
                        svc.name,
                        dep
                    );
                }
            }
            for route in &svc.proxy_routes {
                if let Some(ref target_svc) = route.target_service
                    && !by_name.contains_key(target_svc)
                {
                    bail!(
                        "UNKNOWN_PROXY_TARGET: service '{}' proxy_route '{}' references unknown service '{}'",
                        svc.name,
                        route.path_prefix,
                        target_svc
                    );
                }
            }
        }

        // Depth-first topological sort with 3-color cycle detection
        let mut visiting = HashSet::new();
        let mut visited = HashSet::new();
        let mut ordered = Vec::with_capacity(raw_services.len());

        fn dfs(
            name: &str,
            by_name: &HashMap<String, ServiceSpec>,
            visiting: &mut HashSet<String>,
            visited: &mut HashSet<String>,
            ordered: &mut Vec<ServiceSpec>,
        ) -> Result<()> {
            if visited.contains(name) {
                return Ok(());
            }
            if !visiting.insert(name.to_owned()) {
                bail!("CYCLE_DETECTED: circular service dependency involving '{name}'");
            }
            let svc = &by_name[name];
            for dep in &svc.depends_on {
                dfs(dep, by_name, visiting, visited, ordered)?;
            }
            visiting.remove(name);
            visited.insert(name.to_owned());
            ordered.push(svc.clone());
            Ok(())
        }

        for svc in &raw_services {
            dfs(
                &svc.name,
                &by_name,
                &mut visiting,
                &mut visited,
                &mut ordered,
            )?;
        }

        Ok(ordered)
    }

    /// Validates an environment variable value against `validator_prefix` guardrails (`TS-UNIT-05` / `TS-E2E-07`).
    /// E.g., prevents accidentally saving a live Stripe secret key (`sk_live_*`) into `sandbox`!
    pub fn validate_env_value(&self, key: &str, profile: EnvProfile, value: &str) -> Result<()> {
        let Some(contract) = self.env.get(key) else {
            return Ok(());
        };
        if let Some(ref prefixes) = contract.validator_prefix {
            let expected = match profile {
                EnvProfile::Sandbox => prefixes.sandbox.as_deref(),
                EnvProfile::Live => prefixes.live.as_deref(),
            };
            if let Some(prefix) = expected
                && !value.starts_with(prefix)
            {
                bail!(
                    "ENV_PREFIX_VIOLATION: variable '{key}' for profile '{profile:?}' must start with '{prefix}'"
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ts_unit_05_minimal_shorthand_normalizes_to_single_web_service() {
        let minimal = r#"
id = "app_demo"
template = "react-vite-shadcn"

[commands]
dev = "pnpm dev"
"#;
        let m = AppManifest::parse_toml(minimal).unwrap();
        let svcs = m.normalized_services_in_start_order().unwrap();
        assert_eq!(svcs.len(), 1);
        assert_eq!(svcs[0].name, "web");
        assert_eq!(svcs[0].kind, ServiceKind::Http);
        assert_eq!(svcs[0].preview_role, PreviewRole::Primary);
    }

    #[test]
    fn ts_unit_05_ecommerce_four_service_manifest_topological_order_and_stripe_prefix_guard() {
        let shop_toml = r#"
schema_version = 1
id = "app_shop_01"
name = "aurora-store"
template = "nextjs-commerce"
pack = "ecommerce/medusa-nextjs"
modules = ["payments/stripe", "seo/json-ld"]

[[services]]
name = "storefront"
kind = "http"
cwd = "apps/storefront"
dev = "pnpm dev"
depends_on = ["api"]
preview_role = "primary"
proxy_routes = [
  { path_prefix = "/api", target_service = "api" },
  { path_prefix = "/storage", target_builtin = "object-storage" }
]

[[services]]
name = "worker"
kind = "worker"
cwd = "apps/commerce-api"
dev = "pnpm worker"
depends_on = ["api"]
preview_role = "none"

[[services]]
name = "api"
kind = "http"
cwd = "apps/commerce-api"
dev = "pnpm dev"
healthcheck = "/health"
preview_role = "api"

[[services]]
name = "admin"
kind = "http"
cwd = "apps/admin"
dev = "pnpm dev"
depends_on = ["api"]
preview_role = "secondary"

[hooks]
db_migrate = "pnpm db:migrate"
db_seed = "pnpm db:seed"
db_snapshot = "node scripts/snap.mjs"
db_restore = "node scripts/restore.mjs"

[env.STRIPE_SECRET_KEY]
required = true
secret = true
profiles = ["sandbox", "live"]
validator_prefix = { sandbox = "sk_test_", live = "sk_live_" }

[[webhooks]]
name = "stripe"
service = "api"
path = "/webhooks/stripe"
provider = "stripe"
events = ["checkout.session.completed"]
"#;
        let m = AppManifest::parse_toml(shop_toml).unwrap();
        let ordered = m.normalized_services_in_start_order().unwrap();
        assert_eq!(ordered.len(), 4);
        // `api` MUST start first because storefront, worker, and admin depend on it!
        assert_eq!(ordered[0].name, "api");

        // Prefix guardrail blocks `sk_live_` in Sandbox!
        assert!(
            m.validate_env_value("STRIPE_SECRET_KEY", EnvProfile::Sandbox, "sk_test_12345")
                .is_ok()
        );
        let live_in_sandbox =
            m.validate_env_value("STRIPE_SECRET_KEY", EnvProfile::Sandbox, "sk_live_DANGER");
        assert!(live_in_sandbox.is_err());
        assert!(
            live_in_sandbox
                .unwrap_err()
                .to_string()
                .contains("ENV_PREFIX_VIOLATION")
        );
    }

    #[test]
    fn ts_unit_05_detects_dependency_cycles() {
        let cyclic = r#"
id = "app_cycle"
template = "custom"

[[services]]
name = "a"
dev = "node a.js"
depends_on = ["b"]

[[services]]
name = "b"
dev = "node b.js"
depends_on = ["a"]
"#;
        let err = AppManifest::parse_toml(cyclic).unwrap_err();
        assert!(err.to_string().contains("CYCLE_DETECTED"));
    }
}
