#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(__dirname, "..");
const dbPath = path.join(appRoot, "data.sqlite");
const sqlPath = path.join(appRoot, "migrations", "001_commerce_schema.sql");
const storageProductsDir = path.join(appRoot, ".jooy", "storage", "products");

fs.mkdirSync(storageProductsDir, { recursive: true });

const currency = process.env.NEXT_PUBLIC_STORE_CURRENCY || "USD";

const CATALOG_ITEMS = [
  ["SKU-001", "merino-crew-sweater", "Merino Wool Crew Sweater", "Apparel", 8900, 24, "#1e293b"],
  ["SKU-002", "organic-oxford-shirt", "Organic Cotton Oxford Shirt", "Apparel", 6800, 30, "#0f766e"],
  ["SKU-003", "selvedge-denim-jacket", "Selvedge Indigo Jacket", "Outerwear", 14500, 15, "#1d4ed8"],
  ["SKU-004", "lightweight-rain-shell", " Breathable Alpine Rain Shell", "Outerwear", 16900, 18, "#334155"],
  ["SKU-005", "linen-relaxed-trousers", "Tailored Linen Trousers", "Apparel", 9500, 22, "#78716c"],
  ["SKU-006", "cashmere-ribbed-beanie", "Cashmere Ribbed Beanie", "Accessories", 4500, 40, "#7c2d12"],
  ["SKU-007", "full-grain-leather-belt", "Full-Grain Bridle Belt", "Accessories", 5900, 35, "#451a03"],
  ["SKU-008", "canvas-weekender-duffel", "Waxed Canvas Weekender", "Bags", 18900, 12, "#365314"],
  ["SKU-009", "minimal-leather-tote", " Vegetable-Tanned Tote", "Bags", 21500, 10, "#92400e"],
  ["SKU-010", "everyday-commuter-pack", "24L Weatherproof Daypack", "Bags", 13900, 20, "#1e1b4b"],
  ["SKU-011", "suede-court-sneakers", "Italian Suede Court Sneakers", "Footwear", 15800, 16, "#374151"],
  ["SKU-012", "goodyear-welt-boots", "Goodyear-Welted Chelsea Boots", "Footwear", 24900, 9, "#27272a"],
  ["SKU-013", "running-knit-trainers", "Ultralight Knit Trainers", "Footwear", 12800, 28, "#0369a1"],
  ["SKU-014", "ceramic-pour-over-set", "Matte Ceramic Pour-Over Set", "Home", 6400, 25, "#44403c"],
  ["SKU-015", "titanium-travel-tumbler", "Double-Wall Titanium Tumbler", "Home", 5200, 32, "#475569"],
  ["SKU-016", "walnut-desk-organizer", "Solid Walnut Desk Tray", "Home", 7400, 19, "#713f12"],
  ["SKU-017", "polarized-acetate-frames", "Handcrafted Acetate Sunglasses", "Accessories", 11900, 21, "#171717"],
  ["SKU-018", "merino-ankle-socks-3pk", "Cushioned Merino Socks (3-Pack)", "Accessories", 3400, 50, "#1f2937"],
  ["SKU-019", "french-terry-hoodie", "Heavyweight French Terry Hoodie", "Apparel", 9800, 26, "#312e81"],
  ["SKU-020", "quilted-liner-vest", "Recycled Ripstop Liner Vest", "Outerwear", 11200, 17, "#064e3b"],
];

const db = new DatabaseSync(dbPath);
db.exec("PRAGMA journal_mode = WAL;");
db.exec("PRAGMA busy_timeout = 5000;");
db.exec(fs.readFileSync(sqlPath, "utf8"));

const upsert = db.prepare(`
  INSERT INTO products (sku, slug, title, category, description, price_cents, currency, stock, variants_json, image_url)
  VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
  ON CONFLICT(sku) DO UPDATE SET
    title = excluded.title,
    price_cents = excluded.price_cents,
    currency = excluded.currency,
    stock = excluded.stock,
    variants_json = excluded.variants_json,
    image_url = excluded.image_url
`);

db.exec("BEGIN IMMEDIATE;");
try {
  for (const [sku, slug, rawTitle, category, priceCents, stock, hexColor] of CATALOG_ITEMS) {
    const title = rawTitle.trim();
    const imgFile = `${sku.toLowerCase()}.svg`;
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="480" height="360" viewBox="0 0 480 360">
  <rect width="480" height="360" rx="18" fill="${hexColor}"/>
  <text x="32" y="64" fill="#94a3b8" font-family="system-ui,sans-serif" font-size="16" font-weight="600">${sku} · ${category}</text>
  <text x="32" y="180" fill="#f8fafc" font-family="system-ui,sans-serif" font-size="26" font-weight="700">${title}</text>
  <text x="32" y="312" fill="#38bdf8" font-family="monospace" font-size="22">${(priceCents / 100).toFixed(2)} ${currency}</text>
</svg>\n`;
    fs.writeFileSync(path.join(storageProductsDir, imgFile), svg);

    const variants = JSON.stringify({
      sizes: ["S", "M", "L", "XL"],
      colors: ["Obsidian", "Sand", " Slate"].map((c) => c.trim()),
    });
    upsert.run(
      sku,
      slug,
      title,
      category,
      `${title} — crafted with durable materials and backed by Jooy Commerce integer-cent inventory protection.`,
      priceCents,
      currency,
      stock,
      variants,
      `/__jooy/storage/products/${imgFile}`,
    );
  }
  db.exec("COMMIT;");
} catch (err) {
  db.exec("ROLLBACK;");
  throw err;
} finally {
  db.close();
}

console.log(JSON.stringify({ seeded: CATALOG_ITEMS.length, currency, dbPath }));
