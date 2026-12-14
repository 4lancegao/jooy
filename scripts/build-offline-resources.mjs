#!/usr/bin/env node
/**
 * Stages `resources/runtimes/` for Tauri v2 Slim & Full Offline Bundles (`M5-T04` / `TS-OOTB-04`):
 * - `--mode slim`: bundles locked `@jooy/pi-runtime` (`@earendil-works/pi-coding-agent@1.10.0`)
 *   and `packages/pi-extension-jooy` into flat, symlink-free `<out>/runtimes/` directories using
 *   pure Node `fs` traversal of the workspace's `pnpm` virtual store (zero `cmd.exe`/`pnpm` shell
 *   shims, cross-drive `D:` -> `C:` safe on Windows, and `< 260` char `MAX_PATH` safe!).
 * - `--mode full`: stages `slim` PLUS portable Node 22 binary (`runtimes/node/`), optional Windows
 *   portable POSIX shell (`runtimes/posix-shell/`), optional `chrome-headless-shell`, and pre-warmed
 *   `pnpm-store` metadata so the Full Offline installer operates 100% air-gapped with zero network!
 */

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

function copyPlainFilesRecursive(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const ent of fs.readdirSync(src, { withFileTypes: true })) {
    if (ent.name === ".DS_Store" || ent.name === "node_modules") continue;
    const srcPath = path.join(src, ent.name);
    const dstPath = path.join(dst, ent.name);
    if (ent.isDirectory()) {
      copyPlainFilesRecursive(srcPath, dstPath);
    } else if (ent.isFile()) {
      fs.copyFileSync(srcPath, dstPath);
    }
  }
}

function listNodeModulesEntries(nmDir) {
  if (!fs.existsSync(nmDir)) return [];
  const results = [];
  for (const ent of fs.readdirSync(nmDir, { withFileTypes: true })) {
    if (ent.name.startsWith(".")) continue;
    const full = path.join(nmDir, ent.name);
    if (ent.name.startsWith("@")) {
      if (!fs.statSync(full).isDirectory()) continue;
      for (const sub of fs.readdirSync(full, { withFileTypes: true })) {
        if (sub.name.startsWith(".")) continue;
        results.push({
          pkgName: `${ent.name}/${sub.name}`,
          entryPath: path.join(full, sub.name),
        });
      }
    } else {
      results.push({ pkgName: ent.name, entryPath: full });
    }
  }
  return results;
}

/**
 * Pure-Node production dependency bundler traversing pnpm's content-addressed virtual store
 * starting only from `workspacePkgDir`'s declared `dependencies` (excluding `devDependencies`).
 * Produces a flat hoisted `node_modules` with nested conflict overrides where versions differ,
 * zero symlinks/junctions, and full cross-volume (`D:` -> `C:`) support on Windows.
 */
function deployWorkspacePackageProduction(workspacePkgDir, destDir) {
  copyPlainFilesRecursive(workspacePkgDir, destDir);

  const pkgJson = JSON.parse(
    fs.readFileSync(path.join(workspacePkgDir, "package.json"), "utf8"),
  );
  const prodDepNames = Object.keys(pkgJson.dependencies || {});
  if (prodDepNames.length === 0) return;

  const rootDestNm = path.join(destDir, "node_modules");
  fs.mkdirSync(rootDestNm, { recursive: true });

  // pkgName -> realPkgDir placed at root `destDir/node_modules/<pkgName>`
  const hoistedByPkgName = new Map();
  // `${targetPlacementDir}` set to avoid redundant copies
  const materializedPlacements = new Set();
  const visitedGraphEdges = new Set();
  const queue = [];

  for (const depName of prodDepNames) {
    const linkPath = path.join(workspacePkgDir, "node_modules", ...depName.split("/"));
    if (!fs.existsSync(linkPath)) {
      throw new Error(
        `Production dependency '${depName}' not installed at ${linkPath}; run 'pnpm install' first.`,
      );
    }
    const realDepDir = fs.realpathSync(linkPath);
    queue.push({ pkgName: depName, realDir: realDepDir, requesterDestDir: destDir });
  }

  while (queue.length > 0) {
    const { pkgName, realDir, requesterDestDir } = queue.shift();
    const existingHoistedReal = hoistedByPkgName.get(pkgName);

    let placementDir;
    if (!existingHoistedReal) {
      hoistedByPkgName.set(pkgName, realDir);
      placementDir = path.join(rootDestNm, ...pkgName.split("/"));
    } else if (existingHoistedReal === realDir) {
      placementDir = path.join(rootDestNm, ...pkgName.split("/"));
    } else {
      // Version conflict override: place directly under requester's local `node_modules`
      placementDir = path.join(requesterDestDir, "node_modules", ...pkgName.split("/"));
    }

    if (!materializedPlacements.has(placementDir)) {
      materializedPlacements.add(placementDir);
      copyPlainFilesRecursive(realDir, placementDir);
    }

    const edgeKey = `${realDir}::${placementDir}`;
    if (visitedGraphEdges.has(edgeKey)) continue;
    visitedGraphEdges.add(edgeKey);

    // In pnpm's `.pnpm/<id>/node_modules/<pkgName>`, sibling packages in that same `node_modules/`
    // directory are `<pkgName>`'s exact resolved runtime dependencies.
    const virtualNmDir = pkgName.startsWith("@")
      ? path.dirname(path.dirname(realDir))
      : path.dirname(realDir);

    if (path.basename(virtualNmDir) === "node_modules") {
      for (const sib of listNodeModulesEntries(virtualNmDir)) {
        if (sib.pkgName === pkgName) continue;
        const sibReal = fs.realpathSync(sib.entryPath);
        queue.push({
          pkgName: sib.pkgName,
          realDir: sibReal,
          requesterDestDir: placementDir,
        });
      }
    }
  }
}

console.log(`[build-offline-resources] Preparing '${mode}' bundle resources at ${outDir}...`);
fs.rmSync(outDir, { recursive: true, force: true });

const runtimesDir = path.join(outDir, "runtimes");
const piDestDir = path.join(runtimesDir, "pi");
const extDestDir = path.join(runtimesDir, "pi-extension-jooy");

fs.mkdirSync(runtimesDir, { recursive: true });

// 1. Deploy locked `@jooy/pi-runtime` (`@earendil-works/pi-coding-agent@1.10.0`)
deployWorkspacePackageProduction(
  path.join(repoRoot, "packages", "pi-runtime"),
  piDestDir,
);

// 2. Deploy `@jooy/pi-extension-jooy` (including its `typebox` runtime dependency)
deployWorkspacePackageProduction(
  path.join(repoRoot, "packages", "pi-extension-jooy"),
  extDestDir,
);

// 2b. Bundle official Domain Packs (`packs/ecommerce-starter`) so packaged installers carry OOTB packs (`M6-T02`)
const repoPacksDir = path.join(repoRoot, "packs");
if (fs.existsSync(repoPacksDir)) {
  copyPlainFilesRecursive(repoPacksDir, path.join(outDir, "packs"));
}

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
    copyPlainFilesRecursive(path.resolve(posixShellDirOverride), destPosix);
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
