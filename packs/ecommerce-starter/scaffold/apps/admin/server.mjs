import http from "node:http";

const PORT = Number(process.env.PORT || 3103);
const HOST = process.env.HOST || "127.0.0.1";
const STORE_NAME = process.env.NEXT_PUBLIC_STORE_NAME || "Aurora Commerce";

const server = http.createServer((req, res) => {
  const url = new URL(req.url || "/", `http://${HOST}:${PORT}`);
  const title =
    url.pathname === "/login"
      ? `Merchant Login · ${STORE_NAME} Admin`
      : `Orders & Inventory · ${STORE_NAME} Admin`;

  const html = `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>${title}</title>
</head>
<body style="font-family:system-ui,sans-serif;max-width:960px;margin:0 auto;padding:24px;background:#090d16;color:#e2e8f0;">
  <header data-jooy-loc="apps/admin/server.mjs:21:3" style="display:flex;justify-content:space-between;align-items:center;margin-bottom:24px;">
    <h1 data-jooy-loc="apps/admin/server.mjs:22:5">${STORE_NAME} · Merchant Admin</h1>
    <nav style="display:flex;gap:14px;">
      <a href="/login" style="color:#38bdf8;">Login</a>
      <a href="/orders" style="color:#38bdf8;">Orders</a>
    </nav>
  </header>
  <main data-jooy-loc="apps/admin/server.mjs:28:3">
    <p>Manage real-time orders, fulfillments, and 20-SKU stock levels via same-origin <code>/api/admin/*</code>.</p>
  </main>
</body>
</html>`;
  res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
  res.end(html);
});

server.listen(PORT, HOST, () => {
  console.log(`[admin] Ready on http://${HOST}:${PORT}`);
});
