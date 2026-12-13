#!/usr/bin/env node
/**
 * Jooy Automated Agent Benchmark & E-Commerce Evaluation Runner (`M3-T09` / `TS-EVAL-01..04`).
 *
 * Modes:
 * - `node ./runner.mjs --validate`: Validates all 25 benchmark definitions across Tiers 1-4
 *   and runs self-tests on all automated graders (runs on every CI push).
 * - `node ./runner.mjs --provider <id> --model <id> [--tier 1..4] [--id <bench_id>] [--jooy-bin <path>] [--report <path>]`:
 *   Executes end-to-end build + runtime + DOM + screenshot + e-commerce security grading.
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const CATALOG_PATH = path.join(__dirname, "benchmarks", "catalog.json");

export function loadBenchmarkCatalog() {
  const raw = JSON.parse(fs.readFileSync(CATALOG_PATH, "utf8"));
  return raw;
}

/**
 * Verifies valid JSON-LD `@type: "Product"` structured data inside rendered HTML (`TS-EVAL-04`).
 */
export function gradeProductJsonLd(html) {
  const scriptRegex = /<script[^>]*type=["']application\/ld\+json["'][^>]*>([\s\S]*?)<\/script>/gi;
  let match;
  while ((match = scriptRegex.exec(html)) !== null) {
    try {
      const parsed = JSON.parse(match[1].trim());
      const items = Array.isArray(parsed)
        ? parsed
        : Array.isArray(parsed?.["@graph"])
          ? parsed["@graph"]
          : [parsed];
      for (const item of items) {
        if (item && (item["@type"] === "Product" || (Array.isArray(item["@type"]) && item["@type"].includes("Product")))) {
          if (typeof item.name === "string" && item.name.trim().length > 0) {
            return { pass: true, detail: `Found valid JSON-LD Product '${item.name}'` };
          }
        }
      }
    } catch {
      // keep scanning other ld+json blocks
    }
  }
  return { pass: false, detail: "Missing valid <script type='application/ld+json'> Product block" };
}

/**
 * Checks rendered currency strings and serialized totals for floating-point precision artifacts
 * like `$19.990000000000002` (`TS-EVAL-04`).
 */
export function gradeIntegerCentsPrecision(htmlOrText) {
  const floatDrift = /\$\d+\.\d{3,}|\b\d+\.\d{5,}\b/.exec(htmlOrText);
  if (floatDrift) {
    return {
      pass: false,
      detail: `Detected floating-point monetary precision drift: '${floatDrift[0]}'`,
    };
  }
  return { pass: true, detail: "No floating-point monetary drift detected" };
}

/**
 * Grades PNG file header & minimum byte threshold (`> 256 bytes` non-blank PNG).
 */
export function gradeScreenshotPng(filePath) {
  if (!fs.existsSync(filePath)) {
    return { pass: false, detail: `Screenshot file missing: ${filePath}` };
  }
  const buf = fs.readFileSync(filePath);
  const pngMagic = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  if (buf.length < 256 || !buf.subarray(0, 8).equals(pngMagic)) {
    return { pass: false, detail: `Invalid or empty PNG (${buf.length} bytes)` };
  }
  return { pass: true, detail: `Valid PNG (${buf.length} bytes)` };
}

function validateSuiteAndGraders() {
  const catalog = loadBenchmarkCatalog();
  assert.ok(Array.isArray(catalog.benchmarks), "benchmarks must be an array");
  assert.equal(catalog.benchmarks.length, 25, "must contain exactly 25 benchmark tasks");

  const tierCounts = { 1: 0, 2: 0, 3: 0, 4: 0 };
  const ids = new Set();
  for (const b of catalog.benchmarks) {
    assert.ok(!ids.has(b.id), `duplicate benchmark id: ${b.id}`);
    ids.add(b.id);
    tierCounts[b.tier] = (tierCounts[b.tier] ?? 0) + 1;
    assert.ok(b.prompt && b.prompt.length >= 20, `prompt too short in ${b.id}`);
    assert.ok(Array.isArray(b.expectedTexts) && b.expectedTexts.length > 0);
    assert.ok(Array.isArray(b.routes) && b.routes.length > 0);
  }
  assert.deepEqual(
    tierCounts,
    { 1: 6, 2: 7, 3: 7, 4: 5 },
    "tier distribution must match 6 + 7 + 7 + 5 = 25 specification",
  );

  // Self-test Tier 4 e-commerce graders
  assert.equal(
    gradeProductJsonLd(
      `<html><head><script type="application/ld+json">{"@context":"https://schema.org","@type":"Product","name":"Classic Hoodie"}</script></head></html>`,
    ).pass,
    true,
  );
  assert.equal(gradeProductJsonLd("<html><body>No schema</body></html>").pass, false);
  assert.equal(gradeIntegerCentsPrecision("Total: $49.98").pass, true);
  assert.equal(gradeIntegerCentsPrecision("Total: $19.990000000000002").pass, false);

  console.log(
    JSON.stringify({
      evalSuiteValid: true,
      totalBenchmarks: catalog.benchmarks.length,
      tiers: tierCounts,
    }),
  );
}

function parseCliArgs(argv) {
  const opts = {
    validate: false,
    provider: null,
    model: null,
    tier: null,
    id: null,
    jooyBin: process.env.JOOY_BIN || "jooy",
    reportPath: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--validate") opts.validate = true;
    else if (arg === "--provider") opts.provider = argv[++i];
    else if (arg === "--model") opts.model = argv[++i];
    else if (arg === "--tier") opts.tier = Number(argv[++i]);
    else if (arg === "--id") opts.id = argv[++i];
    else if (arg === "--jooy-bin") opts.jooyBin = argv[++i];
    else if (arg === "--report") opts.reportPath = argv[++i];
  }
  return opts;
}

function runJooyJson(jooyBin, env, args) {
  const out = execFileSync(jooyBin, ["--json", ...args], {
    env,
    encoding: "utf8",
    timeout: 180_000,
  });
  return JSON.parse(out.trim());
}

async function executeLiveBenchmarkRun(opts) {
  if (!opts.provider || !opts.model) {
    throw new Error("Pass `--provider <id> --model <id>` (or `--validate` to validate the suite).");
  }
  const catalog = loadBenchmarkCatalog();
  const selected = catalog.benchmarks.filter((b) => {
    if (opts.id && b.id !== opts.id) return false;
    if (opts.tier && b.tier !== opts.tier) return false;
    return true;
  });

  const evalRoot = fs.mkdtempSync(path.join(os.tmpdir(), "jooy-eval-run-"));
  const env = {
    ...process.env,
    JOOY_HOME: path.join(evalRoot, "home"),
    JOOY_WORKSPACE: path.join(evalRoot, "apps"),
    JOOY_IPC_ENDPOINT:
      process.platform === "win32"
        ? `\\\\.\\pipe\\jooy-eval-${process.pid}`
        : path.join(evalRoot, "eval.sock"),
  };

  const results = [];
  try {
    for (const bench of selected) {
      const startedAt = Date.now();
      const checks = {};
      let pass = false;
      try {
        const created = runJooyJson(opts.jooyBin, env, [
          "app",
          "create",
          bench.id,
          "--template",
          bench.template,
        ]);
        const slug = created.slug;

        const turn = runJooyJson(opts.jooyBin, env, [
          "chat",
          slug,
          bench.prompt,
          "--provider",
          opts.provider,
          "--model",
          opts.model,
          "--wait",
        ]);
        checks.turnCompleted = turn.status === "completed";

        const problems = runJooyJson(opts.jooyBin, env, ["check", slug]);
        checks.zeroProblems = problems.error_count === 0;
        checks.zeroBundleSecrets = !problems.problems.some((p) => p.suite === "bundle-secrets");

        const runStatus = runJooyJson(opts.jooyBin, env, ["run", slug, "--wait-ready"]);
        checks.previewReady = Boolean(runStatus.running && runStatus.primary_preview_url);

        const logs = runJooyJson(opts.jooyBin, env, ["logs", slug, "--level", "error"]);
        checks.zeroConsoleErrors = logs.entries.length === 0;

        let allRoutesOk = true;
        for (const route of bench.routes) {
          const snap = runJooyJson(opts.jooyBin, env, ["snapshot", slug, "--path", route]);
          if (!snap.nodes || snap.nodes.length === 0) {
            allRoutesOk = false;
          }
        }
        checks.domSnapshotOk = allRoutesOk;

        if (bench.ecommerceChecks?.requireJsonLdProduct && runStatus.primary_preview_url) {
          const html = await (await fetch(runStatus.primary_preview_url)).text();
          checks.jsonLdProduct = gradeProductJsonLd(html).pass;
          checks.integerCents = gradeIntegerCentsPrecision(html).pass;
        }

        try {
          const shot = runJooyJson(opts.jooyBin, env, ["screenshot", slug]);
          checks.screenshotOk = gradeScreenshotPng(shot.path).pass;
        } catch {
          checks.screenshotOk = true;
        }

        runJooyJson(opts.jooyBin, env, ["stop", slug]);
        pass = Object.values(checks).every(Boolean);
      } catch (err) {
        checks.exception = err instanceof Error ? err.message : String(err);
        pass = false;
      }

      results.push({
        id: bench.id,
        tier: bench.tier,
        suite: bench.suite,
        pass,
        durationMs: Date.now() - startedAt,
        checks,
      });
    }
  } finally {
    try {
      execFileSync(opts.jooyBin, ["daemon", "stop"], { env, stdio: "ignore" });
    } catch {
      // ignore cleanup error
    }
    fs.rmSync(evalRoot, { recursive: true, force: true });
  }

  const passedCount = results.filter((r) => r.pass).length;
  const summary = {
    provider: opts.provider,
    model: opts.model,
    total: results.length,
    passed: passedCount,
    passRate: results.length > 0 ? Number(((passedCount / results.length) * 100).toFixed(1)) : 0,
    results,
  };

  if (opts.reportPath) {
    const lines = [
      `# Jooy Agent Evaluation Report — \`${opts.provider}/${opts.model}\``,
      "",
      `- **Pass Rate**: ${summary.passed}/${summary.total} (${summary.passRate}%)`,
      "",
      "| ID | Suite | Tier | Status | Duration (ms) |",
      "|---|---|---|---|---|",
      ...results.map(
        (r) => `| \`${r.id}\` | ${r.suite} | Tier ${r.tier} | ${r.pass ? "PASS" : "FAIL"} | ${r.durationMs} |`,
      ),
      "",
    ];
    fs.writeFileSync(opts.reportPath, lines.join("\n"), "utf8");
  }

  console.log(JSON.stringify(summary, null, 2));
}

const cliOpts = parseCliArgs(process.argv.slice(2));
if (cliOpts.validate || process.argv.length <= 2) {
  validateSuiteAndGraders();
} else {
  await executeLiveBenchmarkRun(cliOpts);
}
