//! Milestone M6 End-to-End, Adversarial Commerce Security, Dual-Viewport Funnel Journey,
//! and Enterprise Multi-Workspace Scoped HTTP Token + `@jooy/sdk` Isolation Suite
//! (`M6-T01..M6-T06`, `TS-INT-10`, `TS-E2E-06`, `TS-E2E-07`, `TS-E2E-08`, `TS-EVAL-04`).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use jooy_api::{DaemonConfig, start_daemon};
use jooy_client::{ClientConnectOptions, DaemonClient};
use jooy_types::{
    ClientRole, EnvProfile, ScopedTokenCreateParams, ScopedTokenCreateResult,
    ScopedTokenRevokeParams, ScopedTokenRevokeResult, ScopedTokensListResult, Toolset,
};
use serde_json::{Value, json};

fn run_on_8mb_stack<F>(name: &str, f: impl FnOnce() -> F + Send + 'static)
where
    F: Future<Output = ()> + Send + 'static,
{
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(8 * 1024 * 1024)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 * 1024 * 1024)
                .build()
                .expect("build tokio runtime");
            rt.block_on(Box::pin(f()));
        })
        .expect("spawn 8MB test thread")
        .join()
        .expect("join 8MB test thread");
}

fn test_ipc_endpoint(dir: &Path, tag: &str) -> String {
    #[cfg(unix)]
    {
        let cand = dir.join(format!("{tag}.sock"));
        if cand.as_os_str().len() < 96 {
            cand.to_string_lossy().into_owned()
        } else {
            let fallback_dir = PathBuf::from(format!("/tmp/jooy-m6-{tag}-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&fallback_dir);
            fallback_dir.join("d.sock").to_string_lossy().into_owned()
        }
    }
    #[cfg(windows)]
    {
        let _ = dir;
        format!(r"\\.\pipe\jooy-m6-{tag}-{}", std::process::id())
    }
}

fn repo_root_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn jooy_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_jooy"))
}

struct CliDaemonCleanupGuard {
    home: PathBuf,
    workspace: PathBuf,
    ipc: String,
}

impl Drop for CliDaemonCleanupGuard {
    fn drop(&mut self) {
        let _ = Command::new(jooy_bin())
            .args(["--json", "daemon", "stop"])
            .env("JOOY_HOME", &self.home)
            .env("JOOY_WORKSPACE", &self.workspace)
            .env("JOOY_IPC_ENDPOINT", &self.ipc)
            .output();
    }
}

fn run_jooy_cli(
    jooy_home: &Path,
    workspace: &Path,
    ipc_endpoint: &str,
    args: &[&str],
    extra_env: &[(&str, &str)],
) -> Output {
    let packs_dir = repo_root_dir().join("packs");
    let mut cmd = Command::new(jooy_bin());
    cmd.args(args)
        .env("JOOY_HOME", jooy_home)
        .env("JOOY_WORKSPACE", workspace)
        .env("JOOY_IPC_ENDPOINT", ipc_endpoint)
        .env("JOOY_PACKS_DIR", packs_dir);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.output().expect("execute jooy CLI")
}

// ============================================================================
// 1. M6-T01 + TS-INT-10: Domain Pack Loader, Private Registry & `jooy module add`
// ============================================================================

#[test]
fn ts_m6_t01_domain_pack_loader_private_registry_and_module_add() {
    run_on_8mb_stack("m6-t01-packs", || async move {
        let tmp = tempfile::tempdir().unwrap();
        let jooy_home = tmp.path().join("jh");
        let workspace = tmp.path().join("ws");
        let ipc = test_ipc_endpoint(tmp.path(), "packs");
        std::fs::create_dir_all(&jooy_home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let _cleanup = CliDaemonCleanupGuard {
            home: jooy_home.clone(),
            workspace: workspace.clone(),
            ipc: ipc.clone(),
        };

        // 1. Official `ecommerce-starter` pack is discoverable OOTB
        let ls_out = run_jooy_cli(&jooy_home, &workspace, &ipc, &["--json", "pack", "ls"], &[]);
        assert_eq!(
            ls_out.status.code(),
            Some(0),
            "jooy pack ls failed: stdout={} stderr={}",
            String::from_utf8_lossy(&ls_out.stdout),
            String::from_utf8_lossy(&ls_out.stderr)
        );
        let ls_json: Value = serde_json::from_slice(&ls_out.stdout).unwrap();
        let packs = ls_json["packs"].as_array().unwrap();
        let ecom = packs
            .iter()
            .find(|p| p["id"] == "ecommerce-starter")
            .expect("ecommerce-starter must be built-in");
        let ecom_modules: Vec<&str> = ecom["modules"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(ecom_modules.contains(&"payments/stripe"));
        assert!(ecom_modules.contains(&"catalog/shopify-headless"));
        assert!(ecom_modules.contains(&"i18n/multi-currency"));

        // 2. External custom Domain Pack installation + private registry (`~/.jooy/registries.toml`)
        let custom_pack_dir = tmp.path().join("external-registry").join("b2b-wholesale");
        std::fs::create_dir_all(custom_pack_dir.join("scaffold")).unwrap();
        std::fs::create_dir_all(custom_pack_dir.join("skills")).unwrap();
        std::fs::write(
            custom_pack_dir.join("jooy.pack.toml"),
            r#"
id = "b2b-wholesale"
name = "B2B Wholesale Pack"
version = "0.1.0"
domain = "commerce"
description = "Custom B2B wholesale ordering portal pack"
base_template = "minimal-node"
skills = ["skills/wholesale.md"]

[parameters.tier]
description = "Contract tier"
default = "pro"
allowed = ["pro", "enterprise"]

[[services]]
name = "web"
kind = "web"
dev = "node server.mjs"
port_env = "PORT"
preview = "primary"
"#,
        )
        .unwrap();
        std::fs::write(
            custom_pack_dir.join("skills").join("wholesale.md"),
            "# Wholesale Rules\n- Tiered net-30 invoicing in integer cents.\n",
        )
        .unwrap();
        std::fs::write(
            custom_pack_dir.join("scaffold").join("server.mjs"),
            "import http from 'node:http';\nhttp.createServer((_, r) => r.end('b2b')).listen(process.env.PORT || 3000);\n",
        )
        .unwrap();

        let custom_src = custom_pack_dir.to_string_lossy().into_owned();
        let inst_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &[
                "--json",
                "pack",
                "install",
                &custom_src,
                "--registry-name",
                "acme-private",
            ],
            &[],
        );
        assert_eq!(inst_out.status.code(), Some(0));
        let registries_toml =
            std::fs::read_to_string(jooy_home.join("registries.toml")).expect("registries.toml");
        assert!(registries_toml.contains("acme-private"));

        // Invalid pack parameter must fail with exit code 3 (`INVALID_PACK_PARAM`)
        let bad_param_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &[
                "--json",
                "app",
                "create",
                "Bad Wholesale",
                "--pack",
                "b2b-wholesale",
                "--param",
                "tier=free-hobby",
            ],
            &[],
        );
        assert_eq!(bad_param_out.status.code(), Some(3));
        let bad_json: Value = serde_json::from_slice(&bad_param_out.stdout).unwrap();
        assert_eq!(bad_json["error_key"], "INVALID_PACK_PARAM");

        // 3. `jooy module add`: deterministically assemble `payments/stripe`, `catalog/shopify-headless`,
        //    and `i18n/multi-currency` into a plain `minimal-node` app!
        let create_plain = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &[
                "--json",
                "app",
                "create",
                "Plain Shop",
                "--slug",
                "plain-shop",
                "-t",
                "minimal-node",
            ],
            &[],
        );
        assert_eq!(create_plain.status.code(), Some(0));
        let plain_json: Value = serde_json::from_slice(&create_plain.stdout).unwrap();
        let plain_dir = PathBuf::from(plain_json["path"].as_str().unwrap());

        for mod_id in [
            "payments/stripe",
            "catalog/shopify-headless",
            "i18n/multi-currency",
        ] {
            let add_out = run_jooy_cli(
                &jooy_home,
                &workspace,
                &ipc,
                &["--json", "module", "add", "plain-shop", mod_id],
                &[],
            );
            assert_eq!(
                add_out.status.code(),
                Some(0),
                "module add {mod_id} failed: {}",
                String::from_utf8_lossy(&add_out.stdout)
            );
        }

        let app_toml = std::fs::read_to_string(plain_dir.join(".jooy").join("app.toml")).unwrap();
        assert!(app_toml.contains("payments/stripe"));
        assert!(app_toml.contains("catalog/shopify-headless"));
        assert!(app_toml.contains("i18n/multi-currency"));
        assert!(app_toml.contains("STRIPE_SECRET_KEY"));
        assert!(app_toml.contains("SHOPIFY_STOREFRONT_ACCESS_TOKEN"));
        assert!(app_toml.contains("[[webhooks]]"));
        assert!(
            plain_dir
                .join(".jooy")
                .join("skills")
                .join("stripe-payments.md")
                .is_file()
        );
        assert!(
            plain_dir
                .join(".jooy")
                .join("skills")
                .join("shopify-headless.md")
                .is_file()
        );
        assert!(
            plain_dir
                .join("modules")
                .join("payments-stripe.mjs")
                .is_file()
        );
        assert!(
            plain_dir
                .join("modules")
                .join("shopify-headless.mjs")
                .is_file()
        );
        assert!(
            plain_dir
                .join("modules")
                .join("multi-currency.mjs")
                .is_file()
        );

        // 4. `TS-INT-10` / `TS-E2E-07`: Live Stripe secret rejected in `sandbox` profile (`ENV_PREFIX_VIOLATION`, exit 3)!
        let synthetic_live_key = concat!("sk_", "live_999999999999999999999999");
        let prefix_violation_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &[
                "--json",
                "env",
                "set",
                "plain-shop",
                "STRIPE_SECRET_KEY",
                synthetic_live_key,
                "--profile",
                "sandbox",
            ],
            &[],
        );
        assert_eq!(prefix_violation_out.status.code(), Some(3));
        let pv_json: Value = serde_json::from_slice(&prefix_violation_out.stdout).unwrap();
        assert_eq!(pv_json["error_key"], "ENV_PREFIX_VIOLATION");
    });
}

// ============================================================================
// 2. TS-E2E-08 & TS-EVAL-04: 4-Service E-Commerce, Adversarial Price/Signature
//    Attacks, Duplicate Webhook Idempotency, Dual-Viewport Funnel & Git+DB Revert
// ============================================================================

#[test]
fn ts_e2e_08_and_eval_04_four_service_ecommerce_adversarial_tamper_webhook_idempotency_and_revert()
{
    run_on_8mb_stack("m6-e2e-08-commerce", || async move {
        let tmp = tempfile::tempdir().unwrap();
        let jooy_home = tmp.path().join("jh");
        let workspace = tmp.path().join("ws");
        let ipc = test_ipc_endpoint(tmp.path(), "ecom");
        std::fs::create_dir_all(&jooy_home).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        let _cleanup = CliDaemonCleanupGuard {
            home: jooy_home.clone(),
            workspace: workspace.clone(),
            ipc: ipc.clone(),
        };

        let mock_tunnel_env = [(
            "JOOY_MOCK_TUNNEL_BASE_URL",
            "https://sandbox-aurora.trycloudflare.com",
        )];

        // 1. Create full 4-service e-commerce app (`storefront` + `admin` + `api` + `worker` + 20 SKUs + 20 SVGs)
        let create_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &[
                "--json",
                "app",
                "create",
                "Aurora Flagship",
                "--slug",
                "aurora-shop",
                "--pack",
                "ecommerce-starter",
                "--param",
                "currency=USD",
            ],
            &mock_tunnel_env,
        );
        assert_eq!(
            create_out.status.code(),
            Some(0),
            "app create --pack ecommerce-starter failed: stdout={} stderr={}",
            String::from_utf8_lossy(&create_out.stdout),
            String::from_utf8_lossy(&create_out.stderr)
        );
        let create_json: Value = serde_json::from_slice(&create_out.stdout).unwrap();
        assert_eq!(create_json["pack"], "ecommerce-starter");
        let app_dir = PathBuf::from(create_json["path"].as_str().unwrap());
        assert!(app_dir.join("data.sqlite").is_file());
        assert!(
            app_dir
                .join(".jooy")
                .join("storage")
                .join("products")
                .join("sku-001.svg")
                .is_file()
        );
        assert!(
            app_dir
                .join(".jooy")
                .join("storage")
                .join("products")
                .join("sku-020.svg")
                .is_file()
        );

        // Verify `jooy db migrate` and `jooy db seed` succeed cleanly and idempotently
        let mig_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "db", "migrate", "aurora-shop"],
            &mock_tunnel_env,
        );
        assert_eq!(
            mig_out.status.code(),
            Some(0),
            "db migrate failed: stdout={} stderr={}",
            String::from_utf8_lossy(&mig_out.stdout),
            String::from_utf8_lossy(&mig_out.stderr)
        );
        let seed_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "db", "seed", "aurora-shop"],
            &mock_tunnel_env,
        );
        assert_eq!(seed_out.status.code(), Some(0));

        // Record baseline commit SHA + SQLite snapshot BEFORE any orders or inventory deductions!
        std::fs::write(
            app_dir.join("STORE_NOTES.md"),
            "# Aurora Flagship Store\nBaseline before orders.\n",
        )
        .unwrap();
        let cp_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &[
                "--json",
                "checkpoint",
                "aurora-shop",
                "-m",
                "baseline 20 SKUs before orders",
            ],
            &mock_tunnel_env,
        );
        assert_eq!(cp_out.status.code(), Some(0));
        let cp_json: Value = serde_json::from_slice(&cp_out.stdout).unwrap();
        let baseline_sha = cp_json["commit_sha"].as_str().unwrap().to_owned();

        // 2. Start all 4 services in topological order (`api` + `worker` -> `storefront` + `admin`)
        let run_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "run", "aurora-shop", "--wait-ready"],
            &mock_tunnel_env,
        );
        assert_eq!(
            run_out.status.code(),
            Some(0),
            "jooy run aurora-shop failed: stdout={} stderr={}",
            String::from_utf8_lossy(&run_out.stdout),
            String::from_utf8_lossy(&run_out.stderr)
        );
        let run_json: Value = serde_json::from_slice(&run_out.stdout).unwrap();
        assert_eq!(run_json["running"], true);
        let services = run_json["services"].as_array().unwrap();
        assert_eq!(
            services.len(),
            4,
            "expected 4 running services (api, worker, storefront, admin), got {services:?}"
        );
        let storefront_preview = services
            .iter()
            .find(|s| s["name"] == "storefront")
            .and_then(|s| s["preview_url"].as_str())
            .expect("storefront primary preview_url")
            .trim_end_matches('/')
            .to_owned();
        let admin_preview = services
            .iter()
            .find(|s| s["name"] == "admin")
            .and_then(|s| s["preview_url"].as_str())
            .expect("admin secondary preview_url")
            .trim_end_matches('/')
            .to_owned();
        assert_ne!(storefront_preview, admin_preview);

        // 3. Verify local object storage media (`/storage/products/sku-001.svg` & `/__jooy/storage/...`)
        let http = reqwest::Client::builder()
            .cookie_store(true)
            .build()
            .unwrap();
        for media_path in [
            "/__jooy/storage/products/sku-001.svg",
            "/storage/products/sku-001.svg",
        ] {
            let svg_res = http
                .get(format!("{storefront_preview}{media_path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(svg_res.status(), reqwest::StatusCode::OK);
            let svg_body = svg_res.text().await.unwrap();
            assert!(svg_body.contains("<svg"));
        }

        // 4. Execute dual-viewport (`1280x800` + `390x844`) buyer + merchant journey via `jooy preview act` (`M6-T05`)
        let act_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "preview", "act", "aurora-shop"],
            &mock_tunnel_env,
        );
        assert_eq!(
            act_out.status.code(),
            Some(0),
            "jooy preview act failed: stdout={} stderr={}",
            String::from_utf8_lossy(&act_out.stdout),
            String::from_utf8_lossy(&act_out.stderr)
        );
        let act_json: Value = serde_json::from_slice(&act_out.stdout).unwrap();
        assert_eq!(act_json["passed"], true);
        assert_eq!(act_json["order_status"], "paid");
        assert_eq!(act_json["seo_errors"], 0);
        let stock_before = act_json["stock_before"].as_f64().unwrap();
        let stock_after = act_json["stock_after_double_webhook"].as_f64().unwrap();
        assert_eq!(
            (stock_before - stock_after).round() as i64,
            1,
            "duplicate webhook replay inside preview.act must deduct stock ONLY ONCE"
        );

        // 5. Explicit Black-Box Adversarial Tests (`TS-E2E-08` & `TS-EVAL-04`):
        //    (a) Merchant Admin Login Cookie persistence (`401` on bad password -> `200` on valid password)
        //        + Buyer Cart Cookie persistence across reload
        let bad_admin_login = http
            .post(format!("{storefront_preview}/api/admin/login"))
            .json(&json!({ "password": "wrong-password" }))
            .send()
            .await
            .unwrap();
        assert_eq!(bad_admin_login.status(), reqwest::StatusCode::UNAUTHORIZED);

        let admin_login = http
            .post(format!("{storefront_preview}/api/admin/login"))
            .json(&json!({ "password": "jooy-merchant-demo" }))
            .send()
            .await
            .unwrap();
        assert_eq!(admin_login.status(), reqwest::StatusCode::OK);
        let admin_orders = http
            .get(format!("{storefront_preview}/api/admin/orders"))
            .send()
            .await
            .unwrap();
        assert_eq!(
            admin_orders.status(),
            reqwest::StatusCode::OK,
            "HttpOnly admin cookie must persist across same-origin preview proxy requests"
        );

        let add_cart = http
            .post(format!("{storefront_preview}/api/cart"))
            .json(&json!({ "sku": "SKU-002", "qty": 2 }))
            .send()
            .await
            .unwrap();
        assert_eq!(add_cart.status(), reqwest::StatusCode::OK);
        let read_cart: Value = http
            .get(format!("{storefront_preview}/api/cart"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(read_cart["items"][0]["sku"], "SKU-002");
        assert_eq!(read_cart["items"][0]["qty"], 2);

        //    (b) Adversarial ①: Client price tampering (`price: 1, price_cents: 1, total: 1`)
        //        SKU-002 authoritative price is `6800` cents -> 2 units MUST charge `13600` cents!
        let sku2_before: Value = http
            .get(format!("{storefront_preview}/api/products/SKU-002"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let sku2_stock_before = sku2_before["product"]["stock"].as_i64().unwrap();
        assert_eq!(sku2_before["product"]["price_cents"], 6800);

        let tamper_checkout: Value = http
            .post(format!("{storefront_preview}/api/checkout"))
            .json(&json!({
                "email": "attacker@jooy.local",
                "price": 1,
                "price_cents": 1,
                "total": 1,
                "total_cents": 1,
                "items": [{
                    "sku": "SKU-002",
                    "qty": 2,
                    "price": 1,
                    "price_cents": 1
                }]
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(
            tamper_checkout["total_cents"], 13600,
            "backend MUST ignore tampered client price=1 and compute authoritative 2 * 6800 = 13600 integer cents"
        );
        assert_eq!(tamper_checkout["tamper_attempt_ignored"], true);
        let order_id_2 = tamper_checkout["order_id"].as_str().unwrap().to_owned();

        //    (c) Adversarial ②: Forged Stripe signature with fresh timestamp (`401`) & expired timestamp (`400`)
        let fresh_ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let forged_res = http
            .post(format!("{storefront_preview}/webhooks/stripe"))
            .header(
                "Stripe-Signature",
                format!(
                    "t={fresh_ts},v1=0000000000000000000000000000000000000000000000000000000000000000"
                ),
            )
            .header("Content-Type", "application/json")
            .body(r#"{"id":"evt_forged","type":"checkout.session.completed"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(forged_res.status(), reqwest::StatusCode::UNAUTHORIZED);

        let expired_ts = fresh_ts.saturating_sub(3600);
        let expired_res = http
            .post(format!("{storefront_preview}/webhooks/stripe"))
            .header(
                "Stripe-Signature",
                format!(
                    "t={expired_ts},v1=0000000000000000000000000000000000000000000000000000000000000000"
                ),
            )
            .header("Content-Type", "application/json")
            .body(r#"{"id":"evt_expired","type":"checkout.session.completed"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(expired_res.status(), reqwest::StatusCode::BAD_REQUEST);

        //    (d) Adversarial ③: Deliver SAME `event_id` TWICE via `jooy webhook trigger` -> idempotent!
        let payload_str = json!({
            "id": "evt_cli_idem_002",
            "type": "checkout.session.completed",
            "data": {
                "object": {
                    "metadata": { "order_id": order_id_2 }
                }
            }
        })
        .to_string();

        for attempt in 1..=2 {
            let wh_out = run_jooy_cli(
                &jooy_home,
                &workspace,
                &ipc,
                &[
                    "--json",
                    "webhook",
                    "trigger",
                    "aurora-shop",
                    "checkout.session.completed",
                    "--provider",
                    "stripe",
                    "--event-id",
                    "evt_cli_idem_002",
                    "--payload",
                    &payload_str,
                ],
                &mock_tunnel_env,
            );
            assert_eq!(
                wh_out.status.code(),
                Some(0),
                "webhook trigger attempt #{attempt} failed: {}",
                String::from_utf8_lossy(&wh_out.stdout)
            );
        }

        let sku2_after: Value = http
            .get(format!("{storefront_preview}/api/products/SKU-002"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let sku2_stock_after = sku2_after["product"]["stock"].as_i64().unwrap();
        assert_eq!(
            sku2_stock_before - sku2_stock_after,
            2,
            "2-unit order paid via 2 duplicate webhook deliveries must deduct 2 units total (NOT 4)"
        );

        // Shopify HMAC-SHA256 webhook simulator also succeeds (`200 OK`)
        let shopify_wh = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &[
                "--json",
                "webhook",
                "trigger",
                "aurora-shop",
                "orders/paid",
                "--provider",
                "shopify",
            ],
            &mock_tunnel_env,
        );
        assert_eq!(shopify_wh.status.code(), Some(0));

        // Verify `jooy webhook logs` & `[JOOY:MAIL]` log capture (`jooy logs --source mail`)
        let wh_logs_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "webhook", "logs", "aurora-shop"],
            &mock_tunnel_env,
        );
        assert_eq!(wh_logs_out.status.code(), Some(0));
        let wh_logs_json: Value = serde_json::from_slice(&wh_logs_out.stdout).unwrap();
        assert!(wh_logs_json["deliveries"].as_array().unwrap().len() >= 3);

        let mail_logs_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "logs", "aurora-shop", "--source", "mail"],
            &mock_tunnel_env,
        );
        assert_eq!(mail_logs_out.status.code(), Some(0));
        let mail_logs_json: Value = serde_json::from_slice(&mail_logs_out.stdout).unwrap();
        assert!(
            !mail_logs_json["entries"].as_array().unwrap().is_empty(),
            "mail source logs must capture transactional order confirmation outbox lines"
        );

        // 6. Sandbox Quick Tunnel (`M6-T04`): `jooy tunnel open`
        let tun_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "tunnel", "open", "aurora-shop"],
            &mock_tunnel_env,
        );
        assert_eq!(tun_out.status.code(), Some(0));
        let tun_json: Value = serde_json::from_slice(&tun_out.stdout).unwrap();
        assert!(
            tun_json["public_url"]
                .as_str()
                .unwrap()
                .starts_with("https://sandbox-aurora.trycloudflare.com/tunnel/"),
            "unexpected tunnel URL: {tun_json}"
        );

        // 7. E-Commerce Quality Gates (`M6-T05`): `jooy check` (`bundle-secrets` + `typecheck` + `seo` + `commerce-security`)
        let clean_check = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "check", "aurora-shop"],
            &mock_tunnel_env,
        );
        assert_eq!(
            clean_check.status.code(),
            Some(0),
            "clean ecommerce-starter must pass all 4 check suites with 0 errors: {}",
            String::from_utf8_lossy(&clean_check.stdout)
        );

        // Inject floating-point money bug -> `jooy check` must exit 2 with `FLOAT_MONEY_ARITHMETIC`!
        let bad_money_file = app_dir
            .join("apps")
            .join("commerce-api")
            .join("bad-float-money.mjs");
        std::fs::write(
            &bad_money_file,
            "export const badDiscount = parseFloat(price) * 0.15;\n",
        )
        .unwrap();
        let bad_check = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "check", "aurora-shop"],
            &mock_tunnel_env,
        );
        assert_eq!(bad_check.status.code(), Some(2));
        let bad_check_json: Value = serde_json::from_slice(&bad_check.stdout).unwrap();
        assert!(
            bad_check_json["problems"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["suite"] == "commerce-security"
                    && p["code"] == "FLOAT_MONEY_ARITHMETIC"),
            "expected FLOAT_MONEY_ARITHMETIC diagnostic, got {bad_check_json}"
        );

        // 8. Stop services & non-destructively revert code + SQLite database snapshot (`jooy revert`)!
        let stop_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "stop", "aurora-shop"],
            &mock_tunnel_env,
        );
        assert_eq!(stop_out.status.code(), Some(0));

        let rev_out = run_jooy_cli(
            &jooy_home,
            &workspace,
            &ipc,
            &["--json", "revert", "aurora-shop", &baseline_sha],
            &mock_tunnel_env,
        );
        assert_eq!(rev_out.status.code(), Some(0));
        let rev_json: Value = serde_json::from_slice(&rev_out.stdout).unwrap();
        assert_eq!(rev_json["db_restored"], true);
        assert!(
            !bad_money_file.exists(),
            "revert must remove bad-float-money.mjs"
        );

        // Verify SQLite inventory and orders table rolled back to baseline (0 paid orders, SKU-001 stock == 24)!
        let db = rusqlite::Connection::open(app_dir.join("data.sqlite")).unwrap();
        let order_count: i64 = db
            .query_row("SELECT COUNT(*) FROM orders", [], |r| r.get(0))
            .unwrap();
        let sku1_restored_stock: i64 = db
            .query_row(
                "SELECT stock FROM products WHERE sku = 'SKU-001'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(order_count, 0, "SQLite orders must revert to 0");
        assert_eq!(sku1_restored_stock, 24, "SKU-001 stock must revert to 24");
    });
}

// ============================================================================
// 3. M6-T06 / TS-E2E-06: Multi-Workspace Scoped HTTP Tokens (`403` Isolation)
//    & Official `@jooy/sdk` TypeScript Client Closed-Loop Verification
// ============================================================================

#[test]
fn ts_e2e_06_multi_workspace_scoped_http_tokens_403_isolation_and_ts_sdk_closed_loop() {
    run_on_8mb_stack("m6-e2e-06-scoped-sdk", || async move {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let root_ws = tmp.path().join("admin-ws");
        let ws_a = tmp.path().join("tenant-alpha-ws");
        let ws_b = tmp.path().join("tenant-beta-ws");
        std::fs::create_dir_all(&ws_a).unwrap();
        std::fs::create_dir_all(&ws_b).unwrap();

        let ipc = test_ipc_endpoint(tmp.path(), "scoped");

        // Verify `jooy api openrpc` CLI emits valid OpenRPC 1.3.2 document
        let openrpc_out = Command::new(jooy_bin())
            .args(["api", "openrpc"])
            .output()
            .unwrap();
        assert_eq!(openrpc_out.status.code(), Some(0));
        let openrpc_doc: Value = serde_json::from_slice(&openrpc_out.stdout).unwrap();
        assert_eq!(openrpc_doc["openrpc"], "1.3.2");

        let daemon = start_daemon(DaemonConfig {
            jooy_home: home.clone(),
            ipc_endpoint: ipc,
            workspace_root: root_ws,
            idle_timeout: None,
            privileged_gui_token: Some("m6-admin-gui".to_owned()),
            http_bind_addr: Some("127.0.0.1:0".parse().unwrap()),
            extra_http_router: None,
        })
        .await
        .unwrap();

        let http_base = format!("http://{}", daemon.discovery.http_addr.as_ref().unwrap());

        let mut admin_client = DaemonClient::connect_existing(&ClientConnectOptions {
            jooy_home: home.clone(),
            role: ClientRole::Cli,
            client_name: "m6-admin".to_owned(),
            explicit_token: None,
            daemon_executable: None,
        })
        .await
        .unwrap();

        // Mint Scoped Token A (`tenant-alpha`, Sandbox, `System + Apps + Runtime + Observe + Files`)
        let tok_a: ScopedTokenCreateResult = admin_client
            .call(
                "token.create",
                &ScopedTokenCreateParams {
                    label: "tenant-alpha".to_owned(),
                    workspace_root: ws_a.to_string_lossy().into_owned(),
                    allowed_toolsets: Some(vec![
                        Toolset::System,
                        Toolset::Apps,
                        Toolset::Runtime,
                        Toolset::Observe,
                        Toolset::Files,
                    ]),
                    profile: EnvProfile::Sandbox,
                },
            )
            .await
            .unwrap();

        // Mint Scoped Token B (`tenant-beta`, Sandbox, `Apps` ONLY — `Files` excluded!)
        let tok_b: ScopedTokenCreateResult = admin_client
            .call(
                "token.create",
                &ScopedTokenCreateParams {
                    label: "tenant-beta".to_owned(),
                    workspace_root: ws_b.to_string_lossy().into_owned(),
                    allowed_toolsets: Some(vec![Toolset::Apps]),
                    profile: EnvProfile::Sandbox,
                },
            )
            .await
            .unwrap();

        let listed: ScopedTokensListResult =
            admin_client.call("token.list", &json!({})).await.unwrap();
        assert_eq!(listed.tokens.len(), 2);

        // Execute a real Node 22 script importing `@jooy/sdk` (`packages/sdk/dist/index.js`)
        // to verify full typed SDK workflow + 100% HTTP 403 cross-workspace & scope isolation!
        let sdk_entry = repo_root_dir()
            .join("packages")
            .join("sdk")
            .join("dist")
            .join("index.js");
        assert!(
            sdk_entry.is_file(),
            "expected built @jooy/sdk at {}; run `pnpm --filter @jooy/sdk build`",
            sdk_entry.display()
        );
        let sdk_url = url::Url::from_file_path(&sdk_entry).unwrap().to_string();
        let script_path = tmp.path().join("verify-multi-tenant-sdk.mjs");
        std::fs::write(
            &script_path,
            format!(
                r#"
import assert from "node:assert/strict";
import {{ JooyHttpClient, JooyHttpError }} from {sdk_url:?};

const baseUrl = process.env.TEST_JOOY_BASE_URL;
const tokenA = process.env.TEST_TOKEN_A;
const tokenB = process.env.TEST_TOKEN_B;
const wsBPath = process.env.TEST_WS_B_PATH;

const clientA = new JooyHttpClient({{ baseUrl, token: tokenA }});
const clientB = new JooyHttpClient({{ baseUrl, token: tokenB }});

// 1. Each tenant creates an app inside their own isolated workspace
const appA = await clientA.createApp({{
  name: "Alpha Store",
  slug: "alpha-store",
  template: "minimal-node",
}});
const appB = await clientB.createApp({{
  name: "Beta Store",
  slug: "beta-store",
  template: "minimal-node",
}});

assert.notEqual(appA.id, appB.id);

// 2. `apps.list` returns ONLY the caller's own workspace applications
const listA = await clientA.listApps();
assert.deepEqual(listA.apps.map((a) => a.slug), ["alpha-store"]);

const listB = await clientB.listApps();
assert.deepEqual(listB.apps.map((a) => a.slug), ["beta-store"]);

// 3. Cross-workspace access by slug OR UUID MUST return HTTP 403 Forbidden (`WORKSPACE_SCOPE_FORBIDDEN`)
for (const target of ["beta-store", appB.id, "nonexistent-foreign-app"]) {{
  await assert.rejects(
    () => clientA.getApp(target),
    (err) => err instanceof JooyHttpError && err.statusCode === 403 && err.errorKey === "WORKSPACE_SCOPE_FORBIDDEN",
    `Token A getApp(${{target}}) must fail with 403 WORKSPACE_SCOPE_FORBIDDEN`,
  );
}}

await assert.rejects(
  () => clientA.call("file.read", {{ app_id: appB.id, path: "server.mjs" }}),
  (err) => err instanceof JooyHttpError && err.statusCode === 403 && err.errorKey === "WORKSPACE_SCOPE_FORBIDDEN",
);

await assert.rejects(
  () => clientA.stopApp(appB.id),
  (err) => err instanceof JooyHttpError && err.statusCode === 403 && err.errorKey === "WORKSPACE_SCOPE_FORBIDDEN",
);

await assert.rejects(
  () => clientA.call("app.import", {{ path: wsBPath }}),
  (err) => err instanceof JooyHttpError && err.statusCode === 403 && err.errorKey === "WORKSPACE_SCOPE_FORBIDDEN",
);

// 4. Toolset whitelist (`Token B` only has `Apps`, so `file.read` -> 403 `TOOLSET_SCOPE_FORBIDDEN`)
await assert.rejects(
  () => clientB.call("file.read", {{ app_id: appB.id, path: "server.mjs" }}),
  (err) => err instanceof JooyHttpError && err.statusCode === 403 && err.errorKey === "TOOLSET_SCOPE_FORBIDDEN",
);

// 5. Profile escalation (`Sandbox` token attempting `live` profile -> 403 `PROFILE_SCOPE_FORBIDDEN`)
await assert.rejects(
  () => clientA.runApp({{ app_id: appA.id, wait_ready: true, profile: "live" }}),
  (err) => err instanceof JooyHttpError && err.statusCode === 403 && err.errorKey === "PROFILE_SCOPE_FORBIDDEN",
);

// 6. Global/Admin RPC (`token.list`) & `/mcp` HTTP mount -> 403 Forbidden!
await assert.rejects(
  () => clientA.call("token.list", {{}}),
  (err) => err instanceof JooyHttpError && err.statusCode === 403,
);

const mcpRes = await fetch(`${{baseUrl}}/mcp`, {{
  method: "POST",
  headers: {{ Authorization: `Bearer ${{tokenA}}`, "Content-Type": "application/json" }},
  body: "{{}}",
}});
assert.equal(mcpRes.status, 403);

// 7. Full closed-loop inside Tenant A's authorized workspace via `@jooy/sdk`
const runRes = await clientA.runApp({{ app_id: appA.id, wait_ready: true }});
assert.equal(runRes.running, true);
const checkRes = await clientA.checkProblems(appA.id);
assert.equal(checkRes.error_count, 0);
const stopRes = await clientA.stopApp(appA.id);
assert.equal(stopRes.stopped, true);

console.log("SDK_MULTI_WORKSPACE_OK");
"#
            ),
        )
        .unwrap();

        let pi_paths = jooy_agent_host::bootstrap::resolve_pi_runtime_paths(&home)
            .await
            .expect("resolve node 22 runtime");
        let node_out = Command::new(&pi_paths.node_bin)
            .arg(&script_path)
            .env("TEST_JOOY_BASE_URL", &http_base)
            .env("TEST_TOKEN_A", &tok_a.token)
            .env("TEST_TOKEN_B", &tok_b.token)
            .env("TEST_WS_B_PATH", &ws_b)
            .output()
            .expect("run node multi-tenant SDK test");
        assert_eq!(
            node_out.status.code(),
            Some(0),
            "Node @jooy/sdk verification failed: stdout={} stderr={}",
            String::from_utf8_lossy(&node_out.stdout),
            String::from_utf8_lossy(&node_out.stderr)
        );
        assert!(String::from_utf8_lossy(&node_out.stdout).contains("SDK_MULTI_WORKSPACE_OK"));

        // 8. Revoke Token A -> subsequent HTTP call must return `401 Unauthorized`!
        let rev: ScopedTokenRevokeResult = admin_client
            .call(
                "token.revoke",
                &ScopedTokenRevokeParams {
                    token_id: tok_a.token_id.clone(),
                },
            )
            .await
            .unwrap();
        assert!(rev.revoked);

        let after_revoke = reqwest::Client::new()
            .post(format!("{http_base}/rpc"))
            .bearer_auth(&tok_a.token)
            .json(&json!({
                "jsonrpc": "2.0",
                "id": "rev-1",
                "method": "apps.list",
                "params": {}
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(after_revoke.status(), reqwest::StatusCode::UNAUTHORIZED);

        daemon.request_shutdown();
        daemon.wait().await.unwrap();
    });
}
