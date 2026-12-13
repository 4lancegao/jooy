import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "../../..");
const targetDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(repoRoot, "target", "pi-runtime-bundle");

fs.rmSync(targetDir, { recursive: true, force: true });
fs.mkdirSync(path.dirname(targetDir), { recursive: true });

const pnpmCmd = process.platform === "win32" ? "pnpm.cmd" : "pnpm";
execFileSync(
  pnpmCmd,
  ["--filter", "@jooy/pi-runtime", "deploy", "--prod", "--legacy", targetDir],
  {
    cwd: repoRoot,
    stdio: "inherit",
    shell: process.platform === "win32",
  },
);

const deployedPkg = path.join(
  targetDir,
  "node_modules",
  "@earendil-works",
  "pi-coding-agent",
  "package.json",
);
if (!fs.existsSync(deployedPkg)) {
  throw new Error(`Deployed pi-runtime missing ${deployedPkg}`);
}

console.log(JSON.stringify({ deployed: true, targetDir }));
