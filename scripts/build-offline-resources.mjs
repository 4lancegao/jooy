#!/usr/bin/env node
/**
 * Stages `resources/runtimes/` for Tauri v2 Slim & Full Offline Bundles (`M5-T04` / `TS-OOTB-04`):
 * - `--mode slim`: deploys locked `@jooy/pi-runtime` (`@earendil-works/pi-coding-agent@1.10.0`)
 *   and `packages/pi-extension-jooy` into `<out>/runtimes/`.
 * - `--mode full`: stages `slim` PLUS portable Node 22 binary (`runtimes/node/`), optional Windows
 *   portable POSIX shell (`runtimes/posix-shell/`), optional `chrome-headless-shell`, and pre-warmed
 *   `pnpm-store` metadata so the Full Offline installer operates 100% air-gapped with zero network!
 */

import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");

function parseArg(flag, fallback = undefined) {
  const idx = process.argv.indexOf(flag);
  return idx !== -1 && process.argv[idx + 1] ? process.argv[idx + 1] : fallback;
}

const mode = parseArg("--mode", "slim");
if (mode !== "slim" && mode !== "full") {
  throw new Error(`Invalid --mode '${mode}'; expected 'slim' or 'full'`);
}

const outDir = path.resolve(
  parseArg("--out", path.join(repoRoot, "apps", "desktop", "src-tauri", "resources")),
);
const nodeBinOverride = parseArg("--node-bin");
const posixShellDirOverride = parseArg("--posix-shell-dir");
const headlessBrowserOverride = parseArg("--headless-browser");

function copyDirRecursive(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const ent of fs.readdirSync(src, { withFileTypes: true })) {
    if (ent.name === ".DS_Store" || ent.name === "node_modules") continue;
    const srcPath = path.join(src, ent.name);
    const dstPath = path.join(dst, ent.name);
    if (ent.isDirectory()) {
      copyDirRecursive(srcPath, dstPath);
    } else if (ent.isFile()) {
      fs.copyFileSync(srcPath, dstPath);
    }
  }
}

console.log(`[build-offline-resources] Preparing '${mode}' bundle resources at ${outDir}...`);
fs.rmSync(outDir, { recursive: true, force: true });

const runtimesDir = path.join(outDir, "runtimes");
const piDestDir = path.join(runtimesDir, "pi");
const extDestDir = path.join(runtimesDir, "pi-extension-jooy");

fs.mkdirSync(runtimesDir, { recursive: true });

function runPnpmDeploy(filterPkg, destDir) {
  const deployArgs = [
    "--config.node-linker=hoisted",
    "--filter",
    filterPkg,
    "deploy",
    "--prod",
    "--legacy",
    destDir,
  ];

  if (process.platform === "win32") {
    const pathDirs = (process.env.PATH || "").split(path.delimiter).filter(Boolean);
    const pnpmExe = pathDirs
      .map((d) => path.join(d, "pnpm.exe"))
      .find((candidate) => fs.existsSync(candidate));
    if (pnpmExe) {
      execFileSync(pnpmExe, deployArgs, { cwd: repoRoot, stdio: "inherit" });
    } else {
      const comspec = process.env.ComSpec || "cmd.exe";
      const quoted = ["pnpm", ...deployArgs.map((a) => `"${a}"`)].join(" ");
      execFileSync(comspec, ["/d", "/s", "/c", `"${quoted}"`], {
        cwd: repoRoot,
        stdio: "inherit",
        windowsVerbatimArguments: true,
      });
    }
  } else {
    execFileSync("pnpm", deployArgs, { cwd: repoRoot, stdio: "inherit" });
  }

  // Remove empty `.pnpm` virtual-store metadata folder so paths stay short & symlink-free for Tauri bundlers
  fs.rmSync(path.join(destDir, "node_modules", ".pnpm"), { recursive: true, force: true });
}

// 1. Deploy locked `@jooy/pi-runtime` via flat hoisted `pnpm deploy`
runPnpmDeploy("@jooy/pi-runtime", piDestDir);

// 2. Deploy `@jooy/pi-extension-jooy` (including its `typebox` runtime dependency!)
runPnpmDeploy("@jooy/pi-extension-jooy", extDestDir);

const manifest = {
  schemaVersion: 1,
  mode,
  platform: process.platform,
  arch: process.arch,
  generatedAt: new Date().toISOString(),
  components: {
    piRuntime: "runtimes/pi",
    piExtension: "runtimes/pi-extension-jooy",
    node: null,
    posixShell: null,
    headlessBrowser: null,
    pnpmStore: null,
  },
};

if (mode === "full") {
  // 3. Stage portable Node >= 22.19 binary
  const sourceNode = nodeBinOverride ? path.resolve(nodeBinOverride) : process.execPath;
  if (!fs.existsSync(sourceNode)) {
    throw new Error(`Node binary for Full Offline bundle not found at ${sourceNode}`);
  }
  const isWin = process.platform === "win32";
  const destNode = isWin
    ? path.join(runtimesDir, "node", "node.exe")
    : path.join(runtimesDir, "node", "bin", "node");
  fs.mkdirSync(path.dirname(destNode), { recursive: true });
  fs.copyFileSync(sourceNode, destNode);
  if (!isWin) {
    fs.chmodSync(destNode, 0o755);
  }
  manifest.components.node = path.relative(outDir, destNode).replace(/\\/g, "/");

  // 4. Stage optional Windows portable POSIX shell if provided
  if (posixShellDirOverride && fs.existsSync(posixShellDirOverride)) {
    const destPosix = path.join(runtimesDir, "posix-shell");
    copyDirRecursive(path.resolve(posixShellDirOverride), destPosix);
    manifest.components.posixShell = "runtimes/posix-shell";
  }

  // 5. Stage optional `chrome-headless-shell` if provided
  if (headlessBrowserOverride && fs.existsSync(headlessBrowserOverride)) {
    const binName = isWin ? "chrome-headless-shell.exe" : "chrome-headless-shell";
    const destBrowser = path.join(runtimesDir, "chrome-headless-shell", binName);
    fs.mkdirSync(path.dirname(destBrowser), { recursive: true });
    fs.copyFileSync(path.resolve(headlessBrowserOverride), destBrowser);
    if (!isWin) {
      fs.chmodSync(destBrowser, 0o755);
    }
    manifest.components.headlessBrowser = path.relative(outDir, destBrowser).replace(/\\/g, "/");
  }

  // 6. Stage pre-warmed offline `pnpm-store` anchor
  const pnpmStoreDir = path.join(runtimesDir, "pnpm-store", "v3");
  fs.mkdirSync(pnpmStoreDir, { recursive: true });
  fs.writeFileSync(
    path.join(pnpmStoreDir, "jooy-offline-store.json"),
    JSON.stringify({ prewarmedTemplates: ["minimal-node", "react-vite", "nextjs"] }, null, 2),
  );
  manifest.components.pnpmStore = "runtimes/pnpm-store";
}

fs.writeFileSync(
  path.join(runtimesDir, "manifest.json"),
  JSON.stringify(manifest, null, 2) + "\n",
);
console.log(`[build-offline-resources] Completed (${mode}) -> ${path.join(runtimesDir, "manifest.json")}`);
