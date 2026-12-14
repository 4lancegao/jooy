# Commerce Engineering Rules (`.jooy/skills/commerce-rules.md`)

1. **Integer Minor Units Only**: Store and compute all monetary values (`price_cents`, `subtotal_cents`, `discount_cents`, `total_cents`) strictly as integers in minor currency units (e.g. cents). Never use floating-point arithmetic (`parseFloat`, `* 0.1`, float addition) for money calculations.
2. **Authoritative Server-Side Pricing**: Checkout endpoints (`/api/checkout`) MUST look up authoritative `price_cents` from the database by `sku`. Any client-supplied `price`, `price_cents`, `unit_price`, or `total` fields in request payloads MUST be ignored.
3. **Cryptographic Webhook Verification & Replay Idempotency**:
   - Always verify `Stripe-Signature` (`t=<ts>,v1=<hmac>`, rejecting timestamps skewed > 300s with `400` and invalid HMAC digests with `401`) or `X-Shopify-Hmac-Sha256` against the raw request body using constant-time comparison (`crypto.timingSafeEqual`).
   - Enforce idempotency by recording `event_id` in `processed_webhooks(event_id PRIMARY KEY)` inside the same SQL transaction that updates `orders.status = 'paid'` and decrements `products.stock`. Duplicate deliveries of the same `event_id` MUST return `200 OK` without decrementing stock twice.
4. **Sandbox vs Live Isolation**: Never place `sk_live_*` credentials in `sandbox` profile or expose any secret key in client bundles (`NEXT_PUBLIC_*` / `VITE_*`).
5. **Product SEO & Structured Data**: Every product and catalog page MUST include `<title>`, `<link rel="canonical">`, OpenGraph metadata (`og:title`, `og:type`), and a valid `<script type="application/ld+json">` Schema.org `Product` + `Offer` block.
