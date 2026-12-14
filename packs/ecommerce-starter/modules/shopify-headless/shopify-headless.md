# Shopify Headless Storefront Module Rules

- Query catalog nodes via Shopify Storefront GraphQL API (`X-Shopify-Storefront-Access-Token`).
- Verify `X-Shopify-Hmac-Sha256` base64 HMAC digests on `/webhooks/shopify` using `SHOPIFY_WEBHOOK_SECRET`.
