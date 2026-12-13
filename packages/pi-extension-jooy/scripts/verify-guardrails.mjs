import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const piPkgDir = fs.realpathSync(
  path.resolve(__dirname, "../../pi-runtime/node_modules/@earendil-works/pi-coding-agent"),
);
const piPkg = JSON.parse(fs.readFileSync(path.join(piPkgDir, "package.json"), "utf8"));
const piCliEntry = path.resolve(piPkgDir, piPkg.bin.pi);
const extEntry = path.resolve(__dirname, "../src/index.ts");

// Boot real `pi --mode rpc` loading the async `pi-extension-jooy` and verify `get_state` succeeds
// while `JOOY_PI_SESSION_TOKEN` is scrubbed from child `bash`/`powershell` process environments!
const workDir = fs.mkdtempSync(path.join(os.tmpdir(), "jooy-ext-guard-"));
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
    extEntry,
  ],
  {
    cwd: workDir,
    env: {
      ...process.env,
      PI_CODING_AGENT_DIR: path.join(workDir, "agent"),
      PI_OFFLINE: "1",
      PI_SKIP_VERSION_CHECK: "1",
      JOOY_PI_SESSION_TOKEN: "super-secret-ephemeral-pi-token",
    },
    stdio: ["pipe", "pipe", "pipe"],
  },
);

let rawBuf = Buffer.alloc(0);
const responses = new Map();

await new Promise((resolve, reject) => {
  const timer = setTimeout(() => {
    child.kill("SIGKILL");
    reject(new Error("Timed out waiting for pi extension guardrail probe"));
  }, 20_000);

  child.stdout.on("data", (chunk) => {
    rawBuf = Buffer.concat([rawBuf, chunk]);
    let idx;
    while ((idx = rawBuf.indexOf(0x0a)) !== -1) {
      let frame = rawBuf.subarray(0, idx);
      rawBuf = rawBuf.subarray(idx + 1);
      if (frame.length > 0 && frame[frame.length - 1] === 0x0d) {
        frame = frame.subarray(0, frame.length - 1);
      }
      if (!frame.length) continue;
      const msg = JSON.parse(frame.toString("utf8"));
      if (msg.type === "response" && msg.id) {
        responses.set(msg.id, msg);
        if (responses.has("g-1") && responses.has("g-2")) {
          clearTimeout(timer);
          resolve();
        }
      }
    }
  });

  child.stdin.write(`${JSON.stringify({ id: "g-1", type: "get_state" })}\n`);
  child.stdin.write(
    `${JSON.stringify({
      id: "g-2",
      type: "bash",
      command: 'node -e "process.stdout.write(process.env.JOOY_PI_SESSION_TOKEN || \'SCRUBBED_OK\')"',
    })}\n`,
  );
});

assert.equal(responses.get("g-1")?.success, true);
const bashOut = JSON.stringify(responses.get("g-2")?.data ?? {});
assert.ok(
  bashOut.includes("SCRUBBED_OK") && !bashOut.includes("super-secret-ephemeral-pi-token"),
  `Expected JOOY_PI_SESSION_TOKEN to be scrubbed from child shell env, got: ${bashOut}`,
);

child.stdin.end();
await new Promise((resolve) => child.on("close", resolve));
fs.rmSync(workDir, { recursive: true, force: true });
console.log(JSON.stringify({ extensionGuardrailsLoaded: true, tokenScrubbedFromShell: true }));
