-- Jooy Commerce Schema (100% SQL-compatible across PGlite/PostgreSQL and SQLite/LibSQL)
CREATE TABLE IF NOT EXISTS products (
  sku TEXT PRIMARY KEY,
  slug TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL,
  category TEXT NOT NULL,
  description TEXT NOT NULL,
  price_cents INTEGER NOT NULL CHECK (price_cents >= 0),
  currency TEXT NOT NULL,
  stock INTEGER NOT NULL CHECK (stock >= 0),
  variants_json TEXT NOT NULL,
  image_url TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS carts (
  session_id TEXT NOT NULL,
  sku TEXT NOT NULL,
  variant TEXT NOT NULL,
  qty INTEGER NOT NULL CHECK (qty > 0),
  updated_at_ms BIGINT NOT NULL,
  PRIMARY KEY (session_id, sku, variant)
);

CREATE TABLE IF NOT EXISTS orders (
  order_id TEXT PRIMARY KEY,
  customer_email TEXT NOT NULL,
  status TEXT NOT NULL,
  total_cents INTEGER NOT NULL CHECK (total_cents >= 0),
  currency TEXT NOT NULL,
  items_json TEXT NOT NULL,
  created_at_ms BIGINT NOT NULL,
  paid_at_ms BIGINT
);

CREATE TABLE IF NOT EXISTS processed_webhooks (
  event_id TEXT PRIMARY KEY,
  provider TEXT NOT NULL,
  event_type TEXT NOT NULL,
  processed_at_ms BIGINT NOT NULL
);

CREATE TABLE IF NOT EXISTS mail_outbox (
  mail_id TEXT PRIMARY KEY,
  order_id TEXT NOT NULL,
  recipient TEXT NOT NULL,
  subject TEXT NOT NULL,
  body TEXT NOT NULL,
  created_at_ms BIGINT NOT NULL
);
