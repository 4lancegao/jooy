import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "../../..");
const targetDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(repoRoot, "target", "pi-runtime-bundle");

execFileSync(
  process.execPath,
  [
    path.join(repoRoot, "scripts", "build-offline-resources.mjs"),
    "--mode",
    "slim",
    "--out",
    targetDir,
  ],
  { cwd: repoRoot, stdio: "inherit" },
);

const deployedPkg = path.join(
  targetDir,
  "runtimes",
  "pi",
  "node_modules",
  "@earendil-works",
  "pi-coding-agent",
  "package.json",
);
if (!fs.existsSync(deployedPkg)) {
  throw new Error(`Deployed pi-runtime missing ${deployedPkg}`);
}

console.log(JSON.stringify({ deployed: true, targetDir }));
