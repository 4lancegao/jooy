// Shopify Headless Storefront API adapter (`catalog/shopify-headless` Feature Module).
export function buildShopifyStorefrontEndpoint(domain, apiVersion = "2025-01") {
  const cleanDomain = String(domain || "demo-shop.myshopify.com").replace(/^https?:\/\//, "").replace(/\/+$/, "");
  return `https://${cleanDomain}/api/${apiVersion}/graphql.json`;
}
