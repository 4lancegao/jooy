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

const deployArgs = [
  "--config.node-linker=hoisted",
  "--filter",
  "@jooy/pi-runtime",
  "deploy",
  "--prod",
  "--legacy",
  targetDir,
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
fs.rmSync(path.join(targetDir, "node_modules", ".pnpm"), { recursive: true, force: true });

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
