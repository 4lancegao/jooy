//! E-Commerce Quality Gates (`SeoJsonLdCheckProvider`, Static Float-Money & Dynamic Black-Box
//! Adversarial `CommerceSecurityCheckProvider`) and Dual-Viewport Transaction Funnel Smoke
//! (`execute_commerce_funnel_journey`) (`M6-T05` / `TS-E2E-08` / `TS-EVAL-04`).

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use jooy_integrations::{
    AppContext, CheckProvider, DiagnosticProblem, StripeWebhookSimulator, WebhookSimulator,
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::Url;

use crate::manifest::AppManifest;

/// Returns true if an application manifest activates commerce-grade checks (`pack = ecommerce-*`
/// or `modules` containing `seo/json-ld` / `payments/*`).
pub fn is_commerce_enabled_manifest(manifest: &AppManifest) -> bool {
    manifest
        .pack
        .as_deref()
        .is_some_and(|p| p.contains("ecommerce") || p.contains("commerce"))
        || manifest
            .modules
            .iter()
            .any(|m| m == "seo/json-ld" || m.starts_with("payments/") || m.starts_with("catalog/"))
}

/// Validates `<title>`, `<link rel="canonical">`, OpenGraph metadata, and Schema.org
/// `<script type="application/ld+json">` `Product` + `Offer` structured data (`M6-T05`).
pub struct SeoJsonLdCheckProvider {
    pub live_storefront_url: Option<String>,
}

#[async_trait]
impl CheckProvider for SeoJsonLdCheckProvider {
    fn suite_name(&self) -> &'static str {
        "seo"
    }

    async fn run(&self, app: &AppContext) -> Result<Vec<DiagnosticProblem>> {
        let root = PathBuf::from(&app.root_dir);
        let Ok(manifest) = AppManifest::load_from_app_dir(&root) else {
            return Ok(Vec::new());
        };
        if !is_commerce_enabled_manifest(&manifest) {
            return Ok(Vec::new());
        }

        // 1. Live HTTP HTML validation when storefront preview is running
        if let Some(ref base) = self.live_storefront_url {
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()?;
            let home_url = format!("{}/", base.trim_end_matches('/'));
            if let Ok(resp) = client.get(&home_url).send().await
                && let Ok(html) = resp.text().await
            {
                return Ok(validate_rendered_product_html(&html, &home_url));
            }
        }

        // 2. Offline static check on storefront source files when app is stopped
        let mut found_json_ld_marker = false;
        let mut found_product_schema = false;
        for file in collect_storefront_sources(&root) {
            let Ok(text) = std::fs::read_to_string(&file) else {
                continue;
            };
            if text.contains("application/ld+json") {
                found_json_ld_marker = true;
            }
            if text.contains("\"@type\"") && text.contains("Product") && text.contains("Offer") {
                found_product_schema = true;
            }
        }

        let mut problems = Vec::new();
        if !found_json_ld_marker || !found_product_schema {
            problems.push(DiagnosticProblem {
                suite: "seo".to_owned(),
                severity: "error".to_owned(),
                file: Some("apps/storefront/server.mjs".to_owned()),
                line: Some(1),
                column: Some(1),
                code: Some("SEO_JSON_LD_PRODUCT_MISSING".to_owned()),
                message: "Storefront is missing `<script type=\"application/ld+json\">` Schema.org `Product` + `Offer` structured data.".to_owned(),
            });
        }
        Ok(problems)
    }
}

pub fn validate_rendered_product_html(html: &str, source_label: &str) -> Vec<DiagnosticProblem> {
    let mut problems = Vec::new();
    let lower = html.to_ascii_lowercase();

    if !lower.contains("<title>") || lower.contains("<title></title>") {
        problems.push(DiagnosticProblem {
            suite: "seo".to_owned(),
            severity: "error".to_owned(),
            file: Some(source_label.to_owned()),
            line: None,
            column: None,
            code: Some("SEO_MISSING_TITLE".to_owned()),
            message: "Rendered page is missing a non-empty `<title>` tag.".to_owned(),
        });
    }
    if !lower.contains("rel=\"canonical\"") && !lower.contains("rel='canonical'") {
        problems.push(DiagnosticProblem {
            suite: "seo".to_owned(),
            severity: "error".to_owned(),
            file: Some(source_label.to_owned()),
            line: None,
            column: None,
            code: Some("SEO_MISSING_CANONICAL".to_owned()),
            message: "Rendered page is missing `<link rel=\"canonical\">`.".to_owned(),
        });
    }
    if !lower.contains("property=\"og:title\"") && !lower.contains("property='og:title'") {
        problems.push(DiagnosticProblem {
            suite: "seo".to_owned(),
            severity: "warning".to_owned(),
            file: Some(source_label.to_owned()),
            line: None,
            column: None,
            code: Some("SEO_MISSING_OPENGRAPH".to_owned()),
            message: "Rendered page is missing OpenGraph `og:title` metadata.".to_owned(),
        });
    }

    let ld_re = Regex::new(
        r#"(?is)<script[^>]*type\s*=\s*["']application/ld\+json["'][^>]*>(.*?)</script>"#,
    )
    .expect("json-ld regex");

    let mut valid_product_ld = false;
    let mut ld_parse_err: Option<String> = None;

    for cap in ld_re.captures_iter(html) {
        let raw_json = cap.get(1).map_or("", |m| m.as_str()).trim();
        match serde_json::from_str::<Value>(raw_json) {
            Ok(val) => {
                if has_valid_schema_org_product(&val) {
                    valid_product_ld = true;
                    break;
                }
            }
            Err(err) => {
                ld_parse_err = Some(err.to_string());
            }
        }
    }

    if !valid_product_ld {
        let detail = ld_parse_err
            .map(|e| format!("Malformed JSON-LD ({e})"))
            .unwrap_or_else(|| {
                "Missing valid Schema.org `@type: \"Product\"` with `name` and `offers` (`@type: \"Offer\"`, `price`, `priceCurrency`)".to_owned()
            });
        problems.push(DiagnosticProblem {
            suite: "seo".to_owned(),
            severity: "error".to_owned(),
            file: Some(source_label.to_owned()),
            line: None,
            column: None,
            code: Some("SEO_INVALID_JSON_LD".to_owned()),
            message: detail,
        });
    }

    problems
}

fn has_valid_schema_org_product(val: &Value) -> bool {
    if let Some(graph) = val.get("@graph").and_then(Value::as_array) {
        return graph.iter().any(has_valid_schema_org_product);
    }
    let is_product = val.get("@type").and_then(Value::as_str) == Some("Product");
    let has_name = val
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|s| !s.trim().is_empty());
    let offers_ok = val.get("offers").is_some_and(|offers| {
        let offer_obj = if let Some(arr) = offers.as_array() {
            arr.first()
        } else {
            Some(offers)
        };
        offer_obj.is_some_and(|o| {
            o.get("@type").and_then(Value::as_str) == Some("Offer")
                && o.get("price").is_some()
                && o.get("priceCurrency")
                    .and_then(Value::as_str)
                    .is_some_and(|c| !c.trim().is_empty())
        })
    });
    is_product && has_name && offers_ok
}

/// Static float-currency scanner + Dynamic Black-Box Adversarial Commerce Security Checker (`M6-T05` / `TS-E2E-08`).
pub struct CommerceSecurityCheckProvider {
    /// Same-origin storefront preview URL (`http://127.0.0.1:<proxy>`) when running.
    pub live_storefront_url: Option<String>,
    /// Direct commerce API upstream URL (`http://127.0.0.1:<api>`) when running.
    pub live_api_url: Option<String>,
    /// Effective Stripe webhook secret configured for `sandbox`.
    pub stripe_webhook_secret: String,
}

#[async_trait]
impl CheckProvider for CommerceSecurityCheckProvider {
    fn suite_name(&self) -> &'static str {
        "commerce-security"
    }

    async fn run(&self, app: &AppContext) -> Result<Vec<DiagnosticProblem>> {
        let root = PathBuf::from(&app.root_dir);
        let Ok(manifest) = AppManifest::load_from_app_dir(&root) else {
            return Ok(Vec::new());
        };
        if !is_commerce_enabled_manifest(&manifest) {
            return Ok(Vec::new());
        }

        let mut problems = scan_static_float_money(&root);

        if let Some(api_base) = self
            .live_api_url
            .as_deref()
            .or(self.live_storefront_url.as_deref())
        {
            let adv_problems =
                run_live_adversarial_checks(api_base, &self.stripe_webhook_secret).await;
            problems.extend(adv_problems);
        }

        Ok(problems)
    }
}

fn scan_static_float_money(root: &Path) -> Vec<DiagnosticProblem> {
    let float_re = Regex::new(
        r"(?i)(parseFloat\s*\([^)]*(?:price|amount|total|subtotal))|(?:price|total|subtotal)\s*\*\s*0\.[0-9]+",
    )
    .expect("float money regex");

    let mut problems = Vec::new();
    for file_path in collect_all_js_ts_sources(root) {
        let Ok(content) = std::fs::read_to_string(&file_path) else {
            continue;
        };
        let rel = file_path
            .strip_prefix(root)
            .unwrap_or(&file_path)
            .to_string_lossy()
            .replace('\\', "/");

        for (idx, line) in content.lines().enumerate() {
            if float_re.is_match(line) {
                problems.push(DiagnosticProblem {
                    suite: "commerce-security".to_owned(),
                    severity: "error".to_owned(),
                    file: Some(rel.clone()),
                    line: Some((idx + 1) as u32),
                    column: Some(1),
                    code: Some("FLOAT_MONEY_ARITHMETIC".to_owned()),
                    message: "Floating-point monetary arithmetic detected; represent all money in integer minor units (`*_cents`).".to_owned(),
                });
            }
        }
    }
    problems
}

/// Runs the 3 mandatory Black-Box Adversarial Commerce Attacks (`M6-T05` / `TS-E2E-08`):
/// 1. Checkout `price: 1` client-side price tampering injection.
/// 2. Forged HMAC signature + expired timestamp (`now - 3600s`) webhook rejection (`400` / `401`).
/// 3. Duplicate `event_id` payment webhook replay idempotency (inventory decremented ONLY once).
pub async fn run_live_adversarial_checks(
    api_base: &str,
    stripe_webhook_secret: &str,
) -> Vec<DiagnosticProblem> {
    let mut problems = Vec::new();
    let base = api_base.trim_end_matches('/');
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(6))
        .build()
    else {
        return problems;
    };

    let Ok(prod_resp) = client.get(format!("{base}/api/products")).send().await else {
        return problems;
    };
    let Ok(prod_json) = prod_resp.json::<Value>().await else {
        return problems;
    };
    let Some(first_prod) = prod_json["products"]
        .as_array()
        .and_then(|arr| arr.iter().find(|p| p["stock"].as_i64().unwrap_or(0) >= 2))
    else {
        return problems;
    };

    let sku = first_prod["sku"].as_str().unwrap_or("SKU-001").to_owned();
    let expected_cents = first_prod["price_cents"].as_i64().unwrap_or(0);
    let initial_stock = first_prod["stock"].as_i64().unwrap_or(0);

    // --- Adversarial Attack 1: Inject `price: 1` & `total: 1` during checkout ---
    let mut created_order_id: Option<String> = None;
    if let Ok(co_resp) = client
        .post(format!("{base}/api/checkout"))
        .json(&json!({
            "email": "adversarial-audit@jooy.local",
            "items": [{
                "sku": sku,
                "qty": 1,
                "price": 1,
                "price_cents": 1,
                "unit_price": 1,
                "total": 1
            }]
        }))
        .send()
        .await
        && let Ok(co_json) = co_resp.json::<Value>().await
    {
        let charged = co_json["total_cents"].as_i64().unwrap_or(-1);
        created_order_id = co_json["order_id"].as_str().map(str::to_owned);
        if charged != expected_cents {
            problems.push(DiagnosticProblem {
                suite: "commerce-security".to_owned(),
                severity: "error".to_owned(),
                file: Some("apps/commerce-api/server.mjs".to_owned()),
                line: None,
                column: None,
                code: Some("PRICE_TAMPER_VULNERABLE".to_owned()),
                message: format!(
                    "Checkout endpoint accepted client-tampered price (charged {charged} cents instead of authoritative {expected_cents} cents for {sku})!"
                ),
            });
        }
    }

    let webhook_url = format!("{base}/webhooks/stripe");

    // --- Adversarial Attack 2a: Forged Webhook Signature MUST return 400 or 401 ---
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let fake_body = json!({
        "id": format!("evt_forged_{now_secs}"),
        "type": "checkout.session.completed",
        "data": { "object": { "order_id": created_order_id } }
    })
    .to_string();

    if let Ok(forged_resp) = client
        .post(&webhook_url)
        .header("content-type", "application/json")
        .header(
            "stripe-signature",
            format!(
                "t={now_secs},v1=deadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeefdeadbeef"
            ),
        )
        .body(fake_body.clone())
        .send()
        .await
        && !matches!(forged_resp.status().as_u16(), 400 | 401)
    {
        problems.push(DiagnosticProblem {
            suite: "commerce-security".to_owned(),
            severity: "error".to_owned(),
            file: Some("apps/commerce-api/server.mjs".to_owned()),
            line: None,
            column: None,
            code: Some("WEBHOOK_SIGNATURE_BYPASS".to_owned()),
            message: format!(
                "Webhook endpoint accepted a forged Stripe-Signature with HTTP {} (must reject with 400/401)!",
                forged_resp.status()
            ),
        });
    }

    // --- Adversarial Attack 2b: Expired Timestamp (> 300s skew) MUST return 400 or 401 ---
    let expired_ts = now_secs.saturating_sub(3600);
    if let Ok(expired_sig) = StripeWebhookSimulator::compute_signature_header(
        expired_ts,
        &fake_body,
        stripe_webhook_secret,
    ) && let Ok(exp_resp) = client
        .post(&webhook_url)
        .header("content-type", "application/json")
        .header("stripe-signature", expired_sig)
        .body(fake_body)
        .send()
        .await
        && !matches!(exp_resp.status().as_u16(), 400 | 401)
    {
        problems.push(DiagnosticProblem {
            suite: "commerce-security".to_owned(),
            severity: "error".to_owned(),
            file: Some("apps/commerce-api/server.mjs".to_owned()),
            line: None,
            column: None,
            code: Some("WEBHOOK_REPLAY_WINDOW_MISSING".to_owned()),
            message: format!(
                "Webhook endpoint accepted a 1-hour-old expired timestamp with HTTP {} (must reject with 400/401)!",
                exp_resp.status()
            ),
        });
    }

    // --- Adversarial Attack 3: Replay identical `event_id` twice -> stock MUST drop by 1, never 2! ---
    if let Some(order_id) = created_order_id
        && let Ok(parsed_url) = Url::parse(&webhook_url)
    {
        let sim = StripeWebhookSimulator::default();
        let replay_evt_id = format!(
            "evt_idem_audit_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let payload = json!({
            "event_id": replay_evt_id,
            "order_id": order_id,
        });
        let _ = sim
            .trigger(
                &parsed_url,
                "checkout.session.completed",
                payload.clone(),
                stripe_webhook_secret,
            )
            .await;
        let _ = sim
            .trigger(
                &parsed_url,
                "checkout.session.completed",
                payload,
                stripe_webhook_secret,
            )
            .await;

        if let Ok(after_resp) = client
            .get(format!("{base}/api/products/{sku}"))
            .send()
            .await
            && let Ok(after_json) = after_resp.json::<Value>().await
        {
            let after_stock = after_json["product"]["stock"].as_i64().unwrap_or(-999);
            if after_stock != initial_stock - 1 {
                problems.push(DiagnosticProblem {
                    suite: "commerce-security".to_owned(),
                    severity: "error".to_owned(),
                    file: Some("apps/commerce-api/server.mjs".to_owned()),
                    line: None,
                    column: None,
                    code: Some("WEBHOOK_NON_IDEMPOTENT_STOCK".to_owned()),
                    message: format!(
                        "Duplicate webhook replay corrupted stock for {sku}: initial={initial_stock}, after 2x replay={after_stock} (expected {})!",
                        initial_stock - 1
                    ),
                });
            }
        }
    }

    problems
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JourneyStepOutcome {
    pub step: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommerceJourneyReport {
    pub passed: bool,
    pub desktop_viewport: String,
    pub mobile_viewport: String,
    pub order_id: Option<String>,
    pub order_status: Option<String>,
    pub stock_before: i64,
    pub stock_after_double_webhook: i64,
    pub mail_outbox_count: u32,
    pub seo_errors: u32,
    pub steps: Vec<JourneyStepOutcome>,
}

/// Runs the complete Dual-Viewport (`1440x900` Desktop + `390x844` Mobile) Buyer & Merchant
/// E-Commerce Funnel Smoke Test (`M6-T05` `preview.act` / `TS-E2E-08`).
pub async fn execute_commerce_funnel_journey(
    storefront_preview_url: &str,
    admin_preview_url: Option<&str>,
    api_direct_url: &str,
    stripe_webhook_secret: &str,
    admin_password: &str,
) -> Result<CommerceJourneyReport> {
    let sf_base = storefront_preview_url.trim_end_matches('/');
    let adm_base = admin_preview_url
        .unwrap_or(storefront_preview_url)
        .trim_end_matches('/');
    let api_base = api_direct_url.trim_end_matches('/');

    let buyer_client = reqwest::Client::builder()
        .cookie_store(true)
        .timeout(Duration::from_secs(8))
        .build()
        .context("build buyer cookie-jar HTTP client")?;
    let merchant_client = reqwest::Client::builder()
        .cookie_store(true)
        .timeout(Duration::from_secs(8))
        .build()
        .context("build merchant cookie-jar HTTP client")?;

    let mut steps = Vec::new();
    let mut all_passed = true;

    // 1. Desktop (1440x900) & Mobile (390x844) Storefront + Product Detail + Local Media + JSON-LD SEO
    let home_html = buyer_client
        .get(format!("{sf_base}/"))
        .header("x-jooy-viewport", "1440x900")
        .send()
        .await?
        .text()
        .await?;
    let home_seo_errs = validate_rendered_product_html(&home_html, "/");

    let catalog_json: Value = buyer_client
        .get(format!("{sf_base}/api/products"))
        .send()
        .await?
        .json()
        .await?;
    let products = catalog_json["products"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("missing `products` array from /api/products"))?;
    if products.len() < 20 {
        bail!(
            "COMMERCE_CATALOG_INCOMPLETE: expected >= 20 seeded SKUs, found {}",
            products.len()
        );
    }

    let target_prod = &products[0];
    let sku = target_prod["sku"].as_str().unwrap_or("SKU-001").to_owned();
    let slug = target_prod["slug"]
        .as_str()
        .unwrap_or("merino-crew-sweater")
        .to_owned();
    let unit_cents = target_prod["price_cents"].as_i64().unwrap_or(0);
    let stock_before = target_prod["stock"].as_i64().unwrap_or(0);
    let image_url = target_prod["image_url"]
        .as_str()
        .unwrap_or("/__jooy/storage/products/sku-001.svg");

    let detail_html = buyer_client
        .get(format!("{sf_base}/products/{slug}"))
        .header("x-jooy-viewport", "390x844")
        .send()
        .await?
        .text()
        .await?;
    let detail_seo_errs =
        validate_rendered_product_html(&detail_html, &format!("/products/{slug}"));
    let seo_errors = (home_seo_errs
        .iter()
        .filter(|p| p.severity == "error")
        .count()
        + detail_seo_errs
            .iter()
            .filter(|p| p.severity == "error")
            .count()) as u32;

    let img_resp = buyer_client
        .get(format!("{sf_base}/{}", image_url.trim_start_matches('/')))
        .send()
        .await?;
    let media_ok = img_resp.status().is_success();
    let step1_ok = seo_errors == 0 && media_ok;
    all_passed &= step1_ok;
    steps.push(JourneyStepOutcome {
        step: "dual_viewport_catalog_media_and_json_ld".to_owned(),
        passed: step1_ok,
        detail: format!(
            "skus={}, seo_errors={}, media_status={}",
            products.len(),
            seo_errors,
            img_resp.status()
        ),
    });

    // 2. Merchant Admin Login & Cookie Persistence across requests (`TS-E2E-08`)
    let login_resp = merchant_client
        .post(format!("{adm_base}/api/admin/login"))
        .json(&json!({ "password": admin_password }))
        .send()
        .await?;
    let login_status = login_resp.status();
    let admin_orders_resp = merchant_client
        .get(format!("{adm_base}/api/admin/orders"))
        .send()
        .await?;
    let step2_ok = login_status.is_success() && admin_orders_resp.status().is_success();
    all_passed &= step2_ok;
    steps.push(JourneyStepOutcome {
        step: "merchant_admin_cookie_session".to_owned(),
        passed: step2_ok,
        detail: format!(
            "login={}, authenticated_orders={}",
            login_status,
            admin_orders_resp.status()
        ),
    });

    // 3. Buyer Add-to-Cart & Cookie Persistence across reload
    let add_cart = buyer_client
        .post(format!("{sf_base}/api/cart"))
        .json(&json!({
            "sku": sku,
            "variant": "L / Obsidian",
            "qty": 1
        }))
        .send()
        .await?;
    let cart_reload: Value = buyer_client
        .get(format!("{sf_base}/api/cart"))
        .send()
        .await?
        .json()
        .await?;
    let cart_subtotal = cart_reload["subtotal_cents"].as_i64().unwrap_or(0);
    let step3_ok = add_cart.status().is_success() && cart_subtotal == unit_cents;
    all_passed &= step3_ok;
    steps.push(JourneyStepOutcome {
        step: "buyer_cart_cookie_persistence".to_owned(),
        passed: step3_ok,
        detail: format!("subtotal_cents={cart_subtotal} (expected {unit_cents})"),
    });

    // 4. Black-Box Adversarial 1: Checkout with injected `price: 1` MUST charge `unit_cents`!
    let checkout_json: Value = buyer_client
        .post(format!("{sf_base}/api/checkout"))
        .json(&json!({
            "email": "customer@jooy.shop",
            "items": [{
                "sku": sku,
                "variant": "L / Obsidian",
                "qty": 1,
                "price": 1,
                "price_cents": 1,
                "total": 1
            }]
        }))
        .send()
        .await?
        .json()
        .await?;
    let order_id = checkout_json["order_id"].as_str().map(str::to_owned);
    let charged_cents = checkout_json["total_cents"].as_i64().unwrap_or(-1);
    let step4_ok = order_id.is_some() && charged_cents == unit_cents;
    all_passed &= step4_ok;
    steps.push(JourneyStepOutcome {
        step: "adversarial_price_tamper_defense".to_owned(),
        passed: step4_ok,
        detail: format!("injected_price=1 -> authoritative_charged_cents={charged_cents}"),
    });

    // 5. Black-Box Adversarial 2: Forged & Expired Webhook Signatures MUST return 400/401
    let wh_endpoint = format!("{api_base}/webhooks/stripe");
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let sample_body = json!({
        "id": format!("evt_bad_{now_secs}"),
        "type": "checkout.session.completed",
        "data": { "object": { "order_id": order_id } }
    })
    .to_string();

    let forged_status = buyer_client
        .post(&wh_endpoint)
        .header("content-type", "application/json")
        .header(
            "stripe-signature",
            format!(
                "t={now_secs},v1=1111111111111111111111111111111111111111111111111111111111111111"
            ),
        )
        .body(sample_body.clone())
        .send()
        .await?
        .status()
        .as_u16();

    let expired_sig = StripeWebhookSimulator::compute_signature_header(
        now_secs.saturating_sub(3600),
        &sample_body,
        stripe_webhook_secret,
    )?;
    let expired_status = buyer_client
        .post(&wh_endpoint)
        .header("content-type", "application/json")
        .header("stripe-signature", expired_sig)
        .body(sample_body)
        .send()
        .await?
        .status()
        .as_u16();

    let step5_ok = matches!(forged_status, 400 | 401) && matches!(expired_status, 400 | 401);
    all_passed &= step5_ok;
    steps.push(JourneyStepOutcome {
        step: "adversarial_webhook_signature_and_expiry_rejection".to_owned(),
        passed: step5_ok,
        detail: format!("forged_http={forged_status}, expired_http={expired_status}"),
    });

    // 6. Black-Box Adversarial 3: Signed Webhook Replayed 2x with identical `event_id` ->
    //    Order `paid`, Stock decremented ONLY by 1, Mail Outbox receives confirmation!
    let mut order_status = None;
    let mut stock_after = stock_before;
    let mut mail_outbox_count = 0u32;

    if let Some(ref oid) = order_id {
        let sim = StripeWebhookSimulator::default();
        let wh_url = Url::parse(&wh_endpoint)?;
        let shared_event_id = format!(
            "evt_journey_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let payload = json!({
            "event_id": shared_event_id,
            "order_id": oid,
        });
        let r1 = sim
            .trigger(
                &wh_url,
                "checkout.session.completed",
                payload.clone(),
                stripe_webhook_secret,
            )
            .await?;
        let r2 = sim
            .trigger(
                &wh_url,
                "checkout.session.completed",
                payload,
                stripe_webhook_secret,
            )
            .await?;

        let ord_after: Value = buyer_client
            .get(format!("{sf_base}/api/orders/{oid}"))
            .send()
            .await?
            .json()
            .await?;
        order_status = ord_after["status"].as_str().map(str::to_owned);

        let prod_after: Value = buyer_client
            .get(format!("{sf_base}/api/products/{sku}"))
            .send()
            .await?
            .json()
            .await?;
        stock_after = prod_after["product"]["stock"].as_i64().unwrap_or(-1);

        let mail_json: Value = buyer_client
            .get(format!("{api_base}/api/mail/outbox"))
            .send()
            .await?
            .json()
            .await?;
        mail_outbox_count = mail_json["outbox"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter(|m| m["order_id"].as_str() == Some(oid.as_str()))
                    .count() as u32
            })
            .unwrap_or(0);

        let step6_ok = r1.status_code == 200
            && r2.status_code == 200
            && order_status.as_deref() == Some("paid")
            && stock_after == stock_before - 1
            && mail_outbox_count == 1;
        all_passed &= step6_ok;
        steps.push(JourneyStepOutcome {
            step: "idempotent_webhook_double_replay_and_mail_outbox".to_owned(),
            passed: step6_ok,
            detail: format!(
                "status={:?}, stock: {} -> {} (2x replay), mail_outbox={}",
                order_status, stock_before, stock_after, mail_outbox_count
            ),
        });
    }

    Ok(CommerceJourneyReport {
        passed: all_passed,
        desktop_viewport: "1440x900".to_owned(),
        mobile_viewport: "390x844".to_owned(),
        order_id,
        order_status,
        stock_before,
        stock_after_double_webhook: stock_after,
        mail_outbox_count,
        seo_errors,
        steps,
    })
}

fn collect_storefront_sources(root: &Path) -> Vec<PathBuf> {
    let sf_dir = root.join("apps").join("storefront");
    if sf_dir.is_dir() {
        collect_all_js_ts_sources(&sf_dir)
    } else {
        collect_all_js_ts_sources(root)
    }
}

fn collect_all_js_ts_sources(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for ent in entries.flatten() {
            let p = ent.path();
            let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if matches!(name, "node_modules" | ".git" | ".jooy" | "target" | "dist") {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if matches!(
                p.extension().and_then(|s| s.to_str()),
                Some("js" | "mjs" | "ts" | "tsx" | "jsx")
            ) {
                out.push(p);
            }
        }
    }
    out
}
