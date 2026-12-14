import http from "node:http";

const PORT = Number(process.env.PORT || 3102);
const HOST = process.env.HOST || "127.0.0.1";
const API_URL = process.env.JOOY_SERVICE_API_URL || "http://127.0.0.1:3101";
const STORE_NAME = process.env.NEXT_PUBLIC_STORE_NAME || "Aurora Commerce";

function escapeHtml(str) {
  return String(str)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function formatMoney(cents, currency) {
  const whole = Math.trunc(cents / 100);
  const rem = Math.abs(cents % 100)
    .toString()
    .padStart(2, "0");
  return `${whole}.${rem} ${currency}`;
}

function buildProductJsonLd(product, baseUrl) {
  const whole = Math.trunc(product.price_cents / 100);
  const rem = Math.abs(product.price_cents % 100)
    .toString()
    .padStart(2, "0");
  return JSON.stringify({
    "@context": "https://schema.org",
    "@type": "Product",
    sku: product.sku,
    name: product.title,
    description: product.description,
    image: `${baseUrl}${product.image_url}`,
    offers: {
      "@type": "Offer",
      priceCurrency: product.currency,
      price: `${whole}.${rem}`,
      availability:
        product.stock > 0
          ? "https://schema.org/InStock"
          : "https://schema.org/OutOfStock",
      url: `${baseUrl}/products/${product.slug}`,
    },
  });
}

const server = http.createServer(async (req, res) => {
  try {
    const baseUrl = `http://${req.headers.host || `${HOST}:${PORT}`}`;
    const url = new URL(req.url || "/", baseUrl);
    const pathname = url.pathname;

    if (pathname.startsWith("/products/")) {
      const slug = decodeURIComponent(pathname.slice("/products/".length));
      const upstream = await fetch(`${API_URL}/api/products/${encodeURIComponent(slug)}`);
      if (!upstream.ok) {
        res.writeHead(404, { "content-type": "text/html; charset=utf-8" });
        res.end("<!doctype html><html><head><title>Not Found</title></head><body><h1>Product Not Found</h1></body></html>");
        return;
      }
      const { product } = await upstream.json();
      const jsonLd = buildProductJsonLd(product, baseUrl);
      const html = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>${escapeHtml(product.title)} · ${escapeHtml(STORE_NAME)}</title>
  <link rel="canonical" href="${escapeHtml(baseUrl)}/products/${escapeHtml(product.slug)}" />
  <meta property="og:title" content="${escapeHtml(product.title)}" />
  <meta property="og:type" content="product" />
  <meta property="og:image" content="${escapeHtml(baseUrl)}${escapeHtml(product.image_url)}" />
  <script type="application/ld+json">${jsonLd}</script>
</head>
<body style="font-family:system-ui,sans-serif;max-width:960px;margin:0 auto;padding:24px;background:#0f172a;color:#f8fafc;">
  <header data-jooy-loc="apps/storefront/server.mjs:68:3" style="display:flex;justify-content:space-between;align-items:center;margin-bottom:24px;">
    <a href="/" style="color:#38bdf8;text-decoration:none;font-weight:700;">← ${escapeHtml(STORE_NAME)}</a>
    <span data-testid="sku-badge">${escapeHtml(product.sku)}</span>
  </header>
  <main data-jooy-loc="apps/storefront/server.mjs:72:3" style="display:grid;grid-template-columns:repeat(auto-fit,minmax(280px,1fr));gap:24px;">
    <img src="${escapeHtml(product.image_url)}" alt="${escapeHtml(product.title)}" style="width:100%;border-radius:14px;" />
    <section>
      <h1 data-jooy-loc="apps/storefront/server.mjs:75:7">${escapeHtml(product.title)}</h1>
      <p style="font-size:22px;color:#38bdf8;font-weight:700;">${escapeHtml(formatMoney(product.price_cents, product.currency))}</p>
      <p>${escapeHtml(product.description)}</p>
      <p data-testid="stock-count">In stock: ${product.stock}</p>
      <button id="add-to-cart-btn" data-jooy-loc="apps/storefront/server.mjs:79:7" data-sku="${escapeHtml(product.sku)}" style="padding:12px 20px;border-radius:8px;border:none;background:#38bdf8;color:#0f172a;font-weight:700;cursor:pointer;">Add to Cart</button>
    </section>
  </main>
</body>
</html>`;
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(html);
      return;
    }

    const upstream = await fetch(`${API_URL}/api/products`);
    const { products = [] } = await upstream.json();
    const featured = products[0];
    const jsonLd = featured ? buildProductJsonLd(featured, baseUrl) : "";

    const cardsHtml = products
      .map(
        (p) => `<article data-jooy-loc="apps/storefront/server.mjs:96:9" style="background:#1e293b;border-radius:12px;padding:16px;display:flex;flex-direction:column;gap:10px;">
        <img src="${escapeHtml(p.image_url)}" alt="${escapeHtml(p.title)}" style="width:100%;border-radius:8px;" />
        <h2 style="font-size:18px;margin:0;"><a href="/products/${escapeHtml(p.slug)}" style="color:#f8fafc;text-decoration:none;">${escapeHtml(p.title)}</a></h2>
        <div style="display:flex;justify-content:space-between;align-items:center;">
          <strong style="color:#38bdf8;">${escapeHtml(formatMoney(p.price_cents, p.currency))}</strong>
          <span style="font-size:13px;color:#94a3b8;">Stock: ${p.stock}</span>
        </div>
      </article>`,
      )
      .join("\n");

    const html = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>${escapeHtml(STORE_NAME)} · Official Storefront</title>
  <link rel="canonical" href="${escapeHtml(baseUrl)}/" />
  <meta property="og:title" content="${escapeHtml(STORE_NAME)}" />
  <meta property="og:type" content="website" />
  ${jsonLd ? `<script type="application/ld+json">${jsonLd}</script>` : ""}
</head>
<body style="font-family:system-ui,sans-serif;max-width:1200px;margin:0 auto;padding:24px;background:#0f172a;color:#f8fafc;">
  <header data-jooy-loc="apps/storefront/server.mjs:118:3" style="display:flex;justify-content:space-between;align-items:center;margin-bottom:28px;">
    <h1 data-jooy-loc="apps/storefront/server.mjs:119:5" style="margin:0;">${escapeHtml(STORE_NAME)}</h1>
    <span>${products.length} Curated SKUs</span>
  </header>
  <section data-jooy-loc="apps/storefront/server.mjs:122:3" style="display:grid;grid-template-columns:repeat(auto-fill,minmax(250px,1fr));gap:18px;">
    ${cardsHtml}
  </section>
</body>
</html>`;
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(html);
  } catch (err) {
    res.writeHead(500, { "content-type": "text/plain; charset=utf-8" });
    res.end(`Storefront error: ${String(err)}`);
  }
});

server.listen(PORT, HOST, () => {
  console.log(`[storefront] Ready on http://${HOST}:${PORT}`);
});
