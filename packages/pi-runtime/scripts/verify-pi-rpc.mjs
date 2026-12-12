import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));

const piPkgDir = fs.realpathSync(
  path.resolve(__dirname, "../node_modules/@earendil-works/pi-coding-agent"),
);
const piPkgJsonPath = path.join(piPkgDir, "package.json");
const piPkg = JSON.parse(fs.readFileSync(piPkgJsonPath, "utf8"));
const piCliEntry = path.resolve(piPkgDir, piPkg.bin.pi);
const jooyExtPath = path.resolve(__dirname, "../../pi-extension-jooy/src/index.ts");

const isolatedDir = fs.mkdtempSync(path.join(os.tmpdir(), "jooy-pi-rpc-spike-"));

const child = spawn(
  process.execPath,
  [
    piCliEntry,
    "--mode",
    "rpc",
    "--no-session",
    "--offline",
    "--no-mcp",
    ...(process.platform === "win32" ? ["--tools", "read,powershell,bash,edit,write"] : []),
    "--extension",
    jooyExtPath,
  ],
  {
    cwd: isolatedDir,
    env: {
      ...process.env,
      PI_CODING_AGENT_DIR: path.join(isolatedDir, "agent"),
      PI_OFFLINE: "1",
      PI_SKIP_VERSION_CHECK: "1",
    },
    stdio: ["pipe", "pipe", "pipe"],
  },
);

let rawBuf = Buffer.alloc(0);
const responses = new Map();
let stderrLog = "";

child.stderr.on("data", (chunk) => {
  stderrLog += chunk.toString("utf8");
});

function sendRpc(cmd) {
  child.stdin.write(`${JSON.stringify(cmd)}\n`);
}

await new Promise((resolve, reject) => {
  const timer = setTimeout(() => {
    child.kill("SIGKILL");
    reject(new Error(`Timed out waiting for pi RPC responses. stderr=${stderrLog}`));
  }, 20000);

  child.stdout.on("data", (chunk) => {
    rawBuf = Buffer.concat([rawBuf, chunk]);
    let lfIndex;
    // Strict LF (0x0A) binary splitting per pi RPC specification (`M0-T06`)
    while ((lfIndex = rawBuf.indexOf(0x0a)) !== -1) {
      let frame = rawBuf.subarray(0, lfIndex);
      rawBuf = rawBuf.subarray(lfIndex + 1);
      if (frame.length > 0 && frame[frame.length - 1] === 0x0d) {
        frame = frame.subarray(0, frame.length - 1);
      }
      if (frame.length === 0) continue;
      const msg = JSON.parse(frame.toString("utf8"));
      if (msg.type === "response" && msg.id) {
        responses.set(msg.id, msg);
        if (responses.has("req-state") && responses.has("req-bash")) {
          clearTimeout(timer);
          resolve();
        }
      }
    }
  });

  child.on("error", (err) => {
    clearTimeout(timer);
    reject(err);
  });

  sendRpc({ id: "req-state", type: "get_state" });
  sendRpc({ id: "req-bash", type: "bash", command: "echo JOOY_PI_BASH_OK" });
});

const stateResp = responses.get("req-state");
if (!stateResp?.success) {
  throw new Error(`get_state failed: ${JSON.stringify(stateResp)}`);
}

const bashResp = responses.get("req-bash");
if (!bashResp?.success || !JSON.stringify(bashResp.data ?? "").includes("JOOY_PI_BASH_OK")) {
  throw new Error(`pi RPC bash execution failed: ${JSON.stringify(bashResp)} stderr=${stderrLog}`);
}

// Request orderly shutdown by closing stdin (`rpc.md` Shutdown contract)
child.stdin.end();
const exitCode = await new Promise((resolve) => {
  child.on("close", (code) => resolve(code));
});

fs.rmSync(isolatedDir, { recursive: true, force: true });

if (exitCode !== 0) {
  throw new Error(`pi exited with non-zero code ${exitCode}. stderr=${stderrLog}`);
}

console.log(
  JSON.stringify({
    spike: "M0-T06",
    piVersion: piPkg.version,
    platform: process.platform,
    rpcStateOk: true,
    rpcBashOk: true,
    orderlyShutdownCode: exitCode,
  }),
);
