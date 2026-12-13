#!/usr/bin/env node
/**
 * Builds and stages the `jooy` daemon/CLI sidecar binary into
 * `apps/desktop/src-tauri/binaries/jooy-<target-triple>[.exe]` for Tauri v2 `bundle.externalBin` (`M4-T01` / `M4-T11`).
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");

const args = process.argv.slice(2);
const isRelease = !args.includes("--debug");
const targetIdx = args.indexOf("--target");
const explicitTarget = targetIdx !== -1 ? args[targetIdx + 1] : undefined;

function resolveRustHostTriple() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const match = /^host:\s*(\S+)/m.exec(out);
  if (!match?.[1]) {
    throw new Error(`Unable to parse host triple from rustc -vV:\n${out}`);
  }
  return match[1].trim();
}

const targetTriple = explicitTarget || resolveRustHostTriple();
const isWindowsTarget = targetTriple.includes("windows");
const exeSuffix = isWindowsTarget ? ".exe" : "";

const cargoArgs = ["build", "-p", "jooy-cli", "--bin", "jooy"];
if (isRelease) cargoArgs.push("--release");
if (explicitTarget) cargoArgs.push("--target", explicitTarget);

console.log(`[prepare-sidecar] Building jooy (${isRelease ? "release" : "debug"}) for ${targetTriple}...`);
execFileSync("cargo", cargoArgs, { cwd: repoRoot, stdio: "inherit" });

const profileDir = isRelease ? "release" : "debug";
const builtBinary = explicitTarget
  ? path.join(repoRoot, "target", explicitTarget, profileDir, `jooy${exeSuffix}`)
  : path.join(repoRoot, "target", profileDir, `jooy${exeSuffix}`);

if (!fs.existsSync(builtBinary)) {
  throw new Error(`Expected compiled sidecar binary not found at ${builtBinary}`);
}

const binariesDir = path.join(repoRoot, "apps", "desktop", "src-tauri", "binaries");
fs.mkdirSync(binariesDir, { recursive: true });

const destSidecar = path.join(binariesDir, `jooy-${targetTriple}${exeSuffix}`);
fs.copyFileSync(builtBinary, destSidecar);
if (!isWindowsTarget) {
  fs.chmodSync(destSidecar, 0o755);
}

const sizeMb = (fs.statSync(destSidecar).size / (1024 * 1024)).toFixed(2);
console.log(`[prepare-sidecar] Staged ${destSidecar} (${sizeMb} MiB)`);
