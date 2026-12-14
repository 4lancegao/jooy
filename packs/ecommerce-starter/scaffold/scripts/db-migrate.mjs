#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const appRoot = path.resolve(__dirname, "..");
const dbPath = path.join(appRoot, "data.sqlite");
const sqlPath = path.join(appRoot, "migrations", "001_commerce_schema.sql");

const db = new DatabaseSync(dbPath);
db.exec("PRAGMA journal_mode = WAL;");
db.exec("PRAGMA busy_timeout = 5000;");
db.exec(fs.readFileSync(sqlPath, "utf8"));
db.close();

console.log(JSON.stringify({ migrated: true, dbPath }));
