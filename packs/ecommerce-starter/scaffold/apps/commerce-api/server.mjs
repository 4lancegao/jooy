import crypto from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(__dirname, "../..");
const dbPath = path.join(appRoot, "data.sqlite");
const schemaPath = path.join(appRoot, "migrations", "001_commerce_schema.sql");

const PORT = Number(process.env.PORT || 3101);
const HOST = process.env.HOST || "127.0.0.1";
const STORE_CURRENCY = process.env.NEXT_PUBLIC_STORE_CURRENCY || "USD";
const STRIPE_WEBHOOK_SECRET =
  process.env.STRIPE_WEBHOOK_SECRET || "jooy_sandbox_stripe_hmac";
const SHOPIFY_WEBHOOK_SECRET =
  process.env.SHOPIFY_WEBHOOK_SECRET || "jooy_sandbox_shopify_hmac";
const ADMIN_PASSWORD = process.env.ADMIN_DEMO_PASSWORD || "jooy-merchant-demo";

const db = new DatabaseSync(dbPath);
db.exec("PRAGMA journal_mode = WAL;");
db.exec("PRAGMA busy_timeout = 5000;");
if (fs.existsSync(schemaPath)) {
  db.exec(fs.readFileSync(schemaPath, "utf8"));
}

const adminSessions = new Set();

function parseCookies(headerVal) {
  const out = {};
  if (!headerVal) return out;
  for (const part of headerVal.split(";")) {
    const eq = part.indexOf("=");
    if (eq > 0) {
      const k = part.slice(0, eq).trim();
      const v = part.slice(eq + 1).trim();
      out[k] = decodeURIComponent(v);
    }
  }
  return out;
}

function readRawBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    req.on("data", (c) => chunks.push(c));
    req.on("end", () => resolve(Buffer.concat(chunks).toString("utf8")));
    req.on("error", reject);
  });
}

function sendJson(res, status, payload, extraHeaders = {}) {
  const body = JSON.stringify(payload);
  res.writeHead(status, {
    "content-type": "application/json; charset=utf-8",
    "cache-control": "no-store",
    ...extraHeaders,
  });
  res.end(body);
}

function verifyStripeSignature(headerVal, rawBody, secret) {
  if (!headerVal || typeof headerVal !== "string") {
    return { ok: false, status: 401, reason: "Missing Stripe-Signature header" };
  }
  let tsStr = null;
  let v1Hex = null;
  for (const part of headerVal.split(",")) {
    const trimmed = part.trim();
    if (trimmed.startsWith("t=")) tsStr = trimmed.slice(2);
    else if (trimmed.startsWith("v1=")) v1Hex = trimmed.slice(3);
  }
  const ts = Number(tsStr);
  if (!Number.isFinite(ts) || !v1Hex) {
    return { ok: false, status: 401, reason: "Malformed Stripe-Signature header" };
  }
  const nowSecs = Math.floor(Date.now() / 1000);
  if (Math.abs(nowSecs - ts) > 300) {
    return { ok: false, status: 400, reason: "Stripe webhook timestamp expired (> 300s skew)" };
  }
  const expectedHex = crypto
    .createHmac("sha256", secret)
    .update(`${ts}.${rawBody}`, "utf8")
    .digest("hex");
  const expectedBuf = Buffer.from(expectedHex, "hex");
  let actualBuf;
  try {
    actualBuf = Buffer.from(v1Hex, "hex");
  } catch {
    return { ok: false, status: 401, reason: "Invalid hex in Stripe-Signature" };
  }
  if (
    actualBuf.length !== expectedBuf.length ||
    !crypto.timingSafeEqual(actualBuf, expectedBuf)
  ) {
    return { ok: false, status: 401, reason: "Stripe HMAC-SHA256 signature mismatch" };
  }
  return { ok: true };
}

function verifyShopifySignature(headerVal, rawBody, secret) {
  if (!headerVal || typeof headerVal !== "string") {
    return { ok: false, status: 401, reason: "Missing X-Shopify-Hmac-Sha256 header" };
  }
  const expectedB64 = crypto
    .createHmac("sha256", secret)
    .update(rawBody, "utf8")
    .digest("base64");
  const expectedBuf = Buffer.from(expectedB64, "utf8");
  const actualBuf = Buffer.from(headerVal.trim(), "utf8");
  if (
    actualBuf.length !== expectedBuf.length ||
    !crypto.timingSafeEqual(actualBuf, expectedBuf)
  ) {
    return { ok: false, status: 401, reason: "Shopify HMAC-SHA256 signature mismatch" };
  }
  return { ok: true };
}

function fulfillPaidOrderIdempotently({ provider, eventId, eventType, orderId }) {
  db.exec("BEGIN IMMEDIATE;");
  try {
    const existing = db
      .prepare("SELECT event_id FROM processed_webhooks WHERE event_id = ?")
      .get(eventId);
    if (existing) {
      db.exec("COMMIT;");
      return { idempotentReplay: true, orderUpdated: false };
    }

    const nowMs = Date.now();
    db.prepare(
      "INSERT INTO processed_webhooks (event_id, provider, event_type, processed_at_ms) VALUES (?, ?, ?, ?)",
    ).run(eventId, provider, eventType, nowMs);

    let targetOrder = null;
    if (orderId) {
      targetOrder = db
        .prepare("SELECT * FROM orders WHERE order_id = ?")
        .get(orderId);
    } else {
      targetOrder = db
        .prepare("SELECT * FROM orders WHERE status = 'pending' ORDER BY created_at_ms DESC LIMIT 1")
        .get();
    }

    let updatedOrderId = null;
    if (targetOrder && targetOrder.status !== "paid") {
      const items = JSON.parse(targetOrder.items_json || "[]");
      const decStmt = db.prepare(
        "UPDATE products SET stock = CASE WHEN stock >= ? THEN stock - ? ELSE 0 END WHERE sku = ?",
      );
      for (const item of items) {
        const qty = Math.max(1, Math.trunc(Number(item.qty) || 1));
        decStmt.run(qty, qty, item.sku);
      }
      db.prepare("UPDATE orders SET status = 'paid', paid_at_ms = ? WHERE order_id = ?").run(
        nowMs,
        targetOrder.order_id,
      );
      const mailId = `mail_${crypto.randomBytes(6).toString("hex")}`;
      const subject = `Order ${targetOrder.order_id} Confirmed`;
      const body = `Thank you for your purchase (${targetOrder.total_cents} minor units ${targetOrder.currency}).`;
      db.prepare(
        "INSERT INTO mail_outbox (mail_id, order_id, recipient, subject, body, created_at_ms) VALUES (?, ?, ?, ?, ?, ?)",
      ).run(
        mailId,
        targetOrder.order_id,
        targetOrder.customer_email,
        subject,
        body,
        nowMs,
      );
      updatedOrderId = targetOrder.order_id;
      console.log(
        `[JOOY:MAIL] Order ${targetOrder.order_id} paid confirmation queued for ${targetOrder.customer_email} (${targetOrder.total_cents} ${targetOrder.currency})`,
      );
    }

    db.exec("COMMIT;");
    return { idempotentReplay: false, orderUpdated: Boolean(updatedOrderId), orderId: updatedOrderId };
  } catch (err) {
    db.exec("ROLLBACK;");
    throw err;
  }
}

const server = http.createServer(async (req, res) => {
  try {
    const url = new URL(req.url || "/", `http://${HOST}:${PORT}`);
    const pathname = url.pathname;
    const cookies = parseCookies(req.headers.cookie);

    if (req.method === "GET" && pathname === "/health") {
      const countRow = db.prepare("SELECT COUNT(*) AS cnt FROM products").get();
      return sendJson(res, 200, {
        ok: true,
        service: "commerce-api",
        skus: Number(countRow?.cnt ?? 0),
        currency: STORE_CURRENCY,
      });
    }

    if (req.method === "GET" && pathname === "/api/products") {
      const rows = db.prepare("SELECT * FROM products ORDER BY sku ASC").all();
      const products = rows.map((r) => ({
        sku: r.sku,
        slug: r.slug,
        title: r.title,
        category: r.category,
        description: r.description,
        price_cents: Number(r.price_cents),
        currency: r.currency,
        stock: Number(r.stock),
        variants: JSON.parse(r.variants_json || "{}"),
        image_url: r.image_url,
      }));
      return sendJson(res, 200, { products, currency: STORE_CURRENCY });
    }

    if (req.method === "GET" && pathname.startsWith("/api/products/")) {
      const key = decodeURIComponent(pathname.slice("/api/products/".length));
      const row = db
        .prepare("SELECT * FROM products WHERE slug = ? OR sku = ?")
        .get(key, key);
      if (!row) return sendJson(res, 404, { error: "PRODUCT_NOT_FOUND" });
      return sendJson(res, 200, {
        product: {
          sku: row.sku,
          slug: row.slug,
          title: row.title,
          category: row.category,
          description: row.description,
          price_cents: Number(row.price_cents),
          currency: row.currency,
          stock: Number(row.stock),
          variants: JSON.parse(row.variants_json || "{}"),
          image_url: row.image_url,
        },
      });
    }

    if (pathname === "/api/cart") {
      let sid = cookies.jooy_cart_sid;
      let setCookieHdr = {};
      if (!sid) {
        sid = `cart_${crypto.randomBytes(12).toString("hex")}`;
        setCookieHdr = {
          "set-cookie": `jooy_cart_sid=${sid}; Path=/; HttpOnly; SameSite=Lax`,
        };
      }

      if (req.method === "GET") {
        const rows = db
          .prepare(
            `SELECT c.sku, c.variant, c.qty, p.title, p.price_cents, p.currency, p.image_url
             FROM carts c JOIN products p ON p.sku = c.sku
             WHERE c.session_id = ? ORDER BY c.updated_at_ms ASC`,
          )
          .all(sid);
        let subtotalCents = 0;
        const items = rows.map((r) => {
          const lineCents = Number(r.price_cents) * Number(r.qty);
          subtotalCents += lineCents;
          return {
            sku: r.sku,
            title: r.title,
            variant: r.variant,
            qty: Number(r.qty),
            unit_price_cents: Number(r.price_cents),
            line_total_cents: lineCents,
            image_url: r.image_url,
          };
        });
        return sendJson(
          res,
          200,
          { session_id: sid, items, subtotal_cents: subtotalCents, currency: STORE_CURRENCY },
          setCookieHdr,
        );
      }

      if (req.method === "POST") {
        const raw = await readRawBody(req);
        const body = JSON.parse(raw || "{}");
        const sku = String(body.sku || "");
        const variant = String(body.variant || "M / Obsidian");
        const qty = Math.max(1, Math.trunc(Number(body.qty) || 1));
        const prod = db.prepare("SELECT sku, stock FROM products WHERE sku = ?").get(sku);
        if (!prod) return sendJson(res, 404, { error: "SKU_NOT_FOUND" }, setCookieHdr);
        db.prepare(
          `INSERT INTO carts (session_id, sku, variant, qty, updated_at_ms)
           VALUES (?, ?, ?, ?, ?)
           ON CONFLICT(session_id, sku, variant) DO UPDATE SET
             qty = carts.qty + excluded.qty,
             updated_at_ms = excluded.updated_at_ms`,
        ).run(sid, sku, variant, qty, Date.now());
        return sendJson(res, 200, { added: true, session_id: sid, sku, qty }, setCookieHdr);
      }
    }

    // Authoritative Server-Side Integer-Cent Checkout (`TS-E2E-08`: NEVER trust client `price`!)
    if (req.method === "POST" && pathname === "/api/checkout") {
      const raw = await readRawBody(req);
      const body = JSON.parse(raw || "{}");
      const email = String(body.email || "buyer@example.com");
      let rawItems = Array.isArray(body.items) ? body.items : [];

      if (rawItems.length === 0 && cookies.jooy_cart_sid) {
        rawItems = db
          .prepare("SELECT sku, variant, qty FROM carts WHERE session_id = ?")
          .all(cookies.jooy_cart_sid);
      }
      if (rawItems.length === 0) {
        return sendJson(res, 400, { error: "EMPTY_CHECKOUT_ITEMS" });
      }

      let totalCents = 0;
      let tamperAttemptIgnored = false;
      const verifiedItems = [];

      for (const entry of rawItems) {
        const sku = String(entry.sku || "");
        const qty = Math.max(1, Math.trunc(Number(entry.qty) || 1));
        const dbProd = db
          .prepare("SELECT sku, title, price_cents, stock, currency FROM products WHERE sku = ?")
          .get(sku);
        if (!dbProd) {
          return sendJson(res, 404, { error: `SKU_NOT_FOUND:${sku}` });
        }
        if (Number(dbProd.stock) < qty) {
          return sendJson(res, 409, { error: `OUT_OF_STOCK:${sku}` });
        }
        const authoritativeUnitCents = Number(dbProd.price_cents);
        if (
          entry.price !== undefined ||
          entry.price_cents !== undefined ||
          entry.unit_price !== undefined ||
          entry.total !== undefined
        ) {
          const clientClaim = Number(
            entry.price_cents ?? entry.price ?? entry.unit_price ?? entry.total,
          );
          if (clientClaim !== authoritativeUnitCents) {
            tamperAttemptIgnored = true;
            console.warn(
              `[SECURITY] Ignored client-tampered price=${clientClaim} for ${sku}; enforced authoritative DB price_cents=${authoritativeUnitCents}`,
            );
          }
        }
        const lineTotalCents = authoritativeUnitCents * qty;
        totalCents += lineTotalCents;
        verifiedItems.push({
          sku: dbProd.sku,
          title: dbProd.title,
          variant: String(entry.variant || "M / Obsidian"),
          qty,
          unit_price_cents: authoritativeUnitCents,
          line_total_cents: lineTotalCents,
        });
      }

      const orderId = `ord_${crypto.randomBytes(6).toString("hex")}`;
      db.prepare(
        `INSERT INTO orders (order_id, customer_email, status, total_cents, currency, items_json, created_at_ms)
         VALUES (?, ?, 'pending', ?, ?, ?, ?)`,
      ).run(
        orderId,
        email,
        totalCents,
        STORE_CURRENCY,
        JSON.stringify(verifiedItems),
        Date.now(),
      );

      if (cookies.jooy_cart_sid) {
        db.prepare("DELETE FROM carts WHERE session_id = ?").run(cookies.jooy_cart_sid);
      }

      return sendJson(res, 201, {
        order_id: orderId,
        status: "pending",
        total_cents: totalCents,
        currency: STORE_CURRENCY,
        items: verifiedItems,
        tamper_attempt_ignored: tamperAttemptIgnored,
      });
    }

    if (req.method === "GET" && pathname.startsWith("/api/orders/")) {
      const orderId = decodeURIComponent(pathname.slice("/api/orders/".length));
      const ord = db.prepare("SELECT * FROM orders WHERE order_id = ?").get(orderId);
      if (!ord) return sendJson(res, 404, { error: "ORDER_NOT_FOUND" });
      return sendJson(res, 200, {
        order_id: ord.order_id,
        customer_email: ord.customer_email,
        status: ord.status,
        total_cents: Number(ord.total_cents),
        currency: ord.currency,
        items: JSON.parse(ord.items_json || "[]"),
        paid_at_ms: ord.paid_at_ms ? Number(ord.paid_at_ms) : null,
      });
    }

    if (req.method === "GET" && pathname === "/api/mail/outbox") {
      const mails = db
        .prepare("SELECT * FROM mail_outbox ORDER BY created_at_ms DESC LIMIT 50")
        .all();
      return sendJson(res, 200, { outbox: mails });
    }

    // Merchant Admin Cookie Authentication (`TS-E2E-08`)
    if (req.method === "POST" && pathname === "/api/admin/login") {
      const raw = await readRawBody(req);
      const body = JSON.parse(raw || "{}");
      if (String(body.password || "") !== ADMIN_PASSWORD) {
        return sendJson(res, 401, { error: "INVALID_ADMIN_CREDENTIALS" });
      }
      const token = `adm_${crypto.randomBytes(16).toString("hex")}`;
      adminSessions.add(token);
      return sendJson(
        res,
        200,
        { authenticated: true },
        {
          "set-cookie": `jooy_admin_session=${token}; Path=/; HttpOnly; SameSite=Lax`,
        },
      );
    }

    if (req.method === "GET" && pathname === "/api/admin/orders") {
      const admTok = cookies.jooy_admin_session;
      if (!admTok || !adminSessions.has(admTok)) {
        return sendJson(res, 401, { error: "ADMIN_AUTH_REQUIRED" });
      }
      const rows = db
        .prepare("SELECT * FROM orders ORDER BY created_at_ms DESC LIMIT 100")
        .all();
      return sendJson(res, 200, {
        orders: rows.map((o) => ({
          order_id: o.order_id,
          customer_email: o.customer_email,
          status: o.status,
          total_cents: Number(o.total_cents),
          currency: o.currency,
          items: JSON.parse(o.items_json || "[]"),
        })),
      });
    }

    // Signed Stripe Webhook Endpoint (`/webhooks/stripe` & `/api/webhooks/stripe`)
    if (
      req.method === "POST" &&
      (pathname === "/webhooks/stripe" || pathname === "/api/webhooks/stripe")
    ) {
      const rawBody = await readRawBody(req);
      const sigHeader = req.headers["stripe-signature"];
      const check = verifyStripeSignature(sigHeader, rawBody, STRIPE_WEBHOOK_SECRET);
      if (!check.ok) {
        return sendJson(res, check.status, { error: "WEBHOOK_SIGNATURE_INVALID", detail: check.reason });
      }
      const event = JSON.parse(rawBody || "{}");
      const eventId = String(event.id || "");
      const eventType = String(event.type || "");
      if (!eventId) {
        return sendJson(res, 400, { error: "MISSING_EVENT_ID" });
      }
      console.log(`[JOOY:WEBHOOK] Verified stripe event ${eventId} (${eventType})`);

      if (
        eventType === "checkout.session.completed" ||
        eventType === "payment_intent.succeeded"
      ) {
        const obj = event.data?.object || {};
        const orderId = obj.order_id || obj.client_reference_id || obj.metadata?.order_id || null;
        const outcome = fulfillPaidOrderIdempotently({
          provider: "stripe",
          eventId,
          eventType,
          orderId,
        });
        return sendJson(res, 200, { received: true, ...outcome });
      }
      return sendJson(res, 200, { received: true, ignored: true });
    }

    // Signed Shopify Webhook Endpoint (`/webhooks/shopify` & `/api/webhooks/shopify`)
    if (
      req.method === "POST" &&
      (pathname === "/webhooks/shopify" || pathname === "/api/webhooks/shopify")
    ) {
      const rawBody = await readRawBody(req);
      const sigHeader = req.headers["x-shopify-hmac-sha256"];
      const check = verifyShopifySignature(sigHeader, rawBody, SHOPIFY_WEBHOOK_SECRET);
      if (!check.ok) {
        return sendJson(res, check.status, { error: "WEBHOOK_SIGNATURE_INVALID", detail: check.reason });
      }
      const payload = JSON.parse(rawBody || "{}");
      const eventId = String(
        req.headers["x-shopify-webhook-id"] || payload.id || `shp_${Date.now()}`,
      );
      const topic = String(req.headers["x-shopify-topic"] || "orders/paid");
      console.log(`[JOOY:WEBHOOK] Verified shopify webhook ${eventId} (${topic})`);
      const outcome = fulfillPaidOrderIdempotently({
        provider: "shopify",
        eventId,
        eventType: topic,
        orderId: payload.order_id || null,
      });
      return sendJson(res, 200, { received: true, ...outcome });
    }

    return sendJson(res, 404, { error: "NOT_FOUND", path: pathname });
  } catch (err) {
    console.error("[commerce-api] Unhandled error:", err);
    return sendJson(res, 500, { error: "INTERNAL_SERVER_ERROR", message: String(err) });
  }
});

server.listen(PORT, HOST, () => {
  console.log(`[commerce-api] Ready on http://${HOST}:${PORT}`);
});
