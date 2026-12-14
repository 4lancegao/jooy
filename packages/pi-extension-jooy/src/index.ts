import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { Type } from "typebox";

// Immediately capture and scrub the ephemeral PiSession credential from `process.env`
// so child `bash` / `powershell` commands spawned by the model can NEVER leak it (`M3-T04`).
const JOOY_IPC_ENDPOINT = process.env.JOOY_IPC_ENDPOINT ?? "";
const JOOY_PI_SESSION_TOKEN = process.env.JOOY_PI_SESSION_TOKEN ?? "";
const JOOY_BOUND_APP_ID = process.env.JOOY_APP_ID ?? "";
const JOOY_DENIED_PATHS_RAW = process.env.JOOY_DENIED_PATHS ?? "";
const JOOY_PI_TEST_PROBE = process.env.JOOY_PI_TEST_PROBE === "1";
delete process.env.JOOY_PI_SESSION_TOKEN;

export type TurnMode = "build" | "ask" | "plan";

export interface ExtensionUiContext {
  confirm(title: string, message: string): Promise<boolean>;
  notify?(message: string, notifyType?: "info" | "warning" | "error"): void;
}

export interface BeforeAgentStartEvent {
  messageType?: "user" | "custom";
  prompt?: string;
  systemPrompt: string;
  systemPromptOptions?: {
    selectedTools?: string[];
    promptGuidelines?: string[];
  };
}

export interface PiExtensionApiSubset {
  on(
    event: "tool_call",
    handler: (
      event: { toolName: string; input: Record<string, unknown> },
      ctx: { cwd: string; ui: ExtensionUiContext },
    ) => Promise<{ block?: boolean; reason?: string } | undefined>,
  ): void;
  on(
    event: "before_agent_start",
    handler: (
      event: BeforeAgentStartEvent,
      ctx: { cwd: string; ui: ExtensionUiContext },
    ) => Promise<{ systemPrompt?: string } | undefined>,
  ): void;
  setActiveTools?(tools: string[]): void;
  registerTool(tool: {
    name: string;
    label: string;
    description: string;
    parameters: unknown;
    execute: (
      toolCallId: string,
      params: Record<string, unknown>,
    ) => Promise<{ content: Array<{ type: "text"; text: string }>; isError?: boolean }>;
  }): void;
}

function canonicalizeWithExistingAncestor(targetPath: string): string {
  const abs = path.resolve(targetPath);
  const tailSegments: string[] = [];
  let cursor = abs;
  while (!fs.existsSync(cursor)) {
    const parent = path.dirname(cursor);
    if (parent === cursor) {
      break;
    }
    tailSegments.unshift(path.basename(cursor));
    cursor = parent;
  }
  const realBase = fs.existsSync(cursor) ? fs.realpathSync(cursor) : cursor;
  return tailSegments.length > 0 ? path.join(realBase, ...tailSegments) : realBase;
}

function normalizeForPlatform(p: string): string {
  return process.platform === "win32" ? p.toLowerCase() : p;
}

/**
 * Symlink-aware check verifying `candidatePath` stays strictly inside `appRoot`
 * and never touches `deniedPaths` (`~/.jooy`, `~/.ssh`, `~/.aws`) (`M3-T04` / `TS-INT-12`).
 */
export function isPathInsideAppRoot(
  appRoot: string,
  candidatePath: string,
  deniedPaths: string[] = [],
): boolean {
  if (!candidatePath || candidatePath.includes("\0")) {
    return false;
  }
  const realRoot = normalizeForPlatform(canonicalizeWithExistingAncestor(appRoot));
  const resolvedCandidate = path.resolve(appRoot, candidatePath);
  const realTarget = normalizeForPlatform(canonicalizeWithExistingAncestor(resolvedCandidate));

  for (const denied of deniedPaths) {
    if (!denied) continue;
    const realDenied = normalizeForPlatform(canonicalizeWithExistingAncestor(denied));
    if (realTarget === realDenied || realTarget.startsWith(`${realDenied}${path.sep}`)) {
      return false;
    }
  }

  return realTarget === realRoot || realTarget.startsWith(`${realRoot}${path.sep}`);
}

const HIGH_RISK_SHELL_PATTERNS: RegExp[] = [
  /\brm\s+-[a-zA-Z]*r[a-zA-Z]*f?\b/,
  /\bRemove-Item\b.*-Recurse/i,
  /\bgit\s+(push|reset\s+--hard|clean\s+-[a-zA-Z]*f)/i,
  /\bsudo\s+/,
  /\b(curl|wget)\b[^|]*\|\s*(sh|bash|zsh|pwsh|powershell)\b/i,
  /\bDROP\s+(TABLE|DATABASE)\b/i,
  /\[JOOY_REQUIRE_CONFIRM\]/,
];

const FORBIDDEN_CREDENTIAL_SHELL_PATTERNS: RegExp[] = [
  /daemon\.json/i,
  /gui\.host\.token/i,
  /vault\.enc/i,
  /\.ssh[\\/]+id_/i,
];

export function classifyShellCommandRisk(
  command: string,
): "allow" | "confirm" | "block_credentials" {
  for (const pat of FORBIDDEN_CREDENTIAL_SHELL_PATTERNS) {
    if (pat.test(command)) {
      return "block_credentials";
    }
  }
  for (const pat of HIGH_RISK_SHELL_PATTERNS) {
    if (pat.test(command)) {
      return "confirm";
    }
  }
  return "allow";
}

export function extractTurnModeDirective(prompt: string | undefined): TurnMode | null {
  if (!prompt) return null;
  const match = /\[JOOY_TURN_MODE:(build|ask|plan)\]/i.exec(prompt);
  if (!match?.[1]) return null;
  return match[1].toLowerCase() as TurnMode;
}

const MUTATING_TOOLS = new Set([
  "write",
  "edit",
  "bash",
  "powershell",
  "jooy_deps_add",
  "jooy_app_restart",
  "jooy_webhook_trigger",
]);

/**
 * Minimal zero-dependency Jooy IPC client (`Unix Domain Socket` + `Windows Named Pipe`)
 * using strict LF (`0x0A`) JSONL framing (`M3-T03`).
 */
async function callJooyDaemonRpc(
  endpoint: string,
  sessionToken: string,
  method: string,
  params: Record<string, unknown>,
): Promise<unknown> {
  return await new Promise((resolve, reject) => {
    const socket = net.createConnection(endpoint);
    let rawBuf = Buffer.alloc(0);
    let handshakeDone = false;
    let settled = false;

    const finish = (err?: Error, value?: unknown) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket.destroy();
      if (err) reject(err);
      else resolve(value);
    };

    const timer = setTimeout(() => {
      finish(new Error(`Jooy daemon RPC '${method}' timed out after 30s`));
    }, 30_000);

    const writeFrame = (obj: unknown) => {
      socket.write(`${JSON.stringify(obj)}\n`);
    };

    socket.on("error", (err) => {
      finish(new Error(`Jooy IPC connection error: ${err.message}`));
    });

    socket.on("connect", () => {
      writeFrame({
        jsonrpc: "2.0",
        id: "pi-hs-1",
        method: "session.handshake",
        params: {
          client_protocol: { major: 1, minor: 2 },
          requested_role: "pi_session",
          client_name: "pi",
          token: sessionToken,
        },
      });
    });

    socket.on("data", (chunk: Buffer) => {
      rawBuf = Buffer.concat([rawBuf, chunk]);
      let lfIdx: number;
      while ((lfIdx = rawBuf.indexOf(0x0a)) !== -1) {
        let line = rawBuf.subarray(0, lfIdx);
        rawBuf = rawBuf.subarray(lfIdx + 1);
        if (line.length > 0 && line[line.length - 1] === 0x0d) {
          line = line.subarray(0, line.length - 1);
        }
        if (line.length === 0) continue;
        let msg: {
          id?: string;
          result?: unknown;
          error?: { error_key?: string; message?: string; hint?: string };
        };
        try {
          msg = JSON.parse(line.toString("utf8"));
        } catch (parseErr) {
          finish(new Error(`Malformed JSONL response from Jooy daemon: ${String(parseErr)}`));
          return;
        }

        if (!handshakeDone && msg.id === "pi-hs-1") {
          if (msg.error) {
            finish(
              new Error(
                `[${msg.error.error_key ?? "HANDSHAKE_FAILED"}] ${msg.error.message ?? "handshake rejected"}`,
              ),
            );
            return;
          }
          handshakeDone = true;
          writeFrame({
            jsonrpc: "2.0",
            id: "pi-call-1",
            method,
            params,
          });
          continue;
        }

        if (handshakeDone && msg.id === "pi-call-1") {
          if (msg.error) {
            finish(
              new Error(
                `[${msg.error.error_key ?? "RPC_ERROR"}] ${msg.error.message ?? "RPC failed"}`,
              ),
            );
          } else {
            finish(undefined, msg.result ?? null);
          }
          return;
        }
      }
    });
  });
}

interface DynamicToolCandidate {
  rpcCommand: string;
  toolName: string;
  label: string;
  description: string;
  parameters: unknown;
  /** Only register when `.jooy/app.toml` declares `[[webhooks]]` or `pack =` (`M3-T03` + `M6-T03`). */
  requiresCommerceOrWebhooks?: boolean;
  buildParams: (appId: string, input: Record<string, unknown>) => Record<string, unknown>;
}

function appManifestHasCommerceOrWebhooks(cwd: string): boolean {
  try {
    const manifestPath = path.join(cwd, ".jooy", "app.toml");
    if (!fs.existsSync(manifestPath)) return false;
    const raw = fs.readFileSync(manifestPath, "utf8");
    return raw.includes("[[webhooks]]") || /^\s*pack\s*=/m.test(raw);
  } catch {
    return false;
  }
}

const DYNAMIC_TOOL_CANDIDATES: DynamicToolCandidate[] = [
  {
    rpcCommand: "preview.snapshot",
    toolName: "jooy_preview_snapshot",
    label: "Jooy Preview DOM Snapshot",
    description:
      "Capture a compact semantic DOM / Accessibility snapshot (with `data-jooy-loc` source coordinates) of the running preview.",
    parameters: Type.Object({
      route_path: Type.Optional(Type.String({ description: "Optional route path such as '/cart'" })),
    }),
    buildParams: (appId, input) => ({
      app_id: appId,
      route_path: typeof input.route_path === "string" ? input.route_path : undefined,
    }),
  },
  {
    rpcCommand: "preview.screenshot",
    toolName: "jooy_preview_screenshot",
    label: "Jooy Preview Screenshot",
    description: "Capture a headless browser PNG screenshot of the running application preview.",
    parameters: Type.Object({
      route_path: Type.Optional(Type.String()),
      width: Type.Optional(Type.Number()),
      height: Type.Optional(Type.Number()),
    }),
    buildParams: (appId, input) => ({
      app_id: appId,
      route_path: typeof input.route_path === "string" ? input.route_path : undefined,
      width: typeof input.width === "number" ? input.width : 1280,
      height: typeof input.height === "number" ? input.height : 720,
    }),
  },
  {
    rpcCommand: "logs.read",
    toolName: "jooy_logs_read",
    label: "Jooy Runtime & Console Logs",
    description:
      "Read redacted dev-server stdout/stderr and forwarded browser `console.error` / `unhandledrejection` logs.",
    parameters: Type.Object({
      level: Type.Optional(Type.String({ description: "Optional filter such as 'error'" })),
      limit: Type.Optional(Type.Number()),
    }),
    buildParams: (appId, input) => ({
      app_id: appId,
      since_cursor: 0,
      limit: typeof input.limit === "number" ? input.limit : 80,
      level: typeof input.level === "string" ? input.level : undefined,
    }),
  },
  {
    rpcCommand: "problems.check",
    toolName: "jooy_problems_check",
    label: "Jooy Static & Bundle-Secret Diagnostics",
    description:
      "Run TypeScript/syntax diagnostics and client bundle secret leak scans (`bundle-secrets`) on the app.",
    parameters: Type.Object({}),
    buildParams: (appId) => ({ app_id: appId }),
  },
  {
    rpcCommand: "preview.selection_get",
    toolName: "jooy_selection_get",
    label: "Jooy Active Component Selection",
    description:
      "Inspect the UI element (`file:line:column`) currently highlighted by the user in Jooy's visual preview.",
    parameters: Type.Object({}),
    buildParams: (appId) => ({ app_id: appId }),
  },
  {
    rpcCommand: "env.schema",
    toolName: "jooy_env_schema",
    label: "Jooy Environment Variable Schema",
    description:
      "Inspect declared `.jooy/app.toml` environment variable names and configuration status (secret values are never exposed).",
    parameters: Type.Object({}),
    buildParams: (appId) => ({ app_id: appId, profile: "sandbox" }),
  },
  {
    rpcCommand: "deps.add",
    toolName: "jooy_deps_add",
    label: "Jooy Safe Package Installer",
    description:
      "Install validated npm packages into the application safely without raw shell injection.",
    parameters: Type.Object({
      packages: Type.Array(Type.String(), { minItems: 1 }),
      dev: Type.Optional(Type.Boolean()),
    }),
    buildParams: (appId, input) => ({
      app_id: appId,
      packages: Array.isArray(input.packages) ? input.packages : [],
      dev: Boolean(input.dev),
      dry_run: false,
    }),
  },
  {
    rpcCommand: "app.restart",
    toolName: "jooy_app_restart",
    label: "Jooy Restart Application Services",
    description: "Restart the application's managed dev servers and wait for readiness.",
    parameters: Type.Object({}),
    buildParams: (appId) => ({
      app_id: appId,
      wait_ready: true,
      profile: "sandbox",
    }),
  },
  // Domain-aware webhook tools: registered only when active in the daemon AND the current app
  // declares `[[webhooks]]` or `pack =` in `.jooy/app.toml` (`M3-T03` + `M6-T03` zero irrelevant tools)!
  {
    rpcCommand: "webhook.trigger",
    toolName: "jooy_webhook_trigger",
    label: "Jooy Signed Webhook Simulator",
    description:
      "Send a cryptographically signed sandbox webhook event (e.g. Stripe `checkout.session.completed` or Shopify `orders/paid`).",
    requiresCommerceOrWebhooks: true,
    parameters: Type.Object({
      provider: Type.String(),
      event_type: Type.String(),
      event_id: Type.Optional(Type.String()),
      payload_json: Type.Optional(Type.String()),
    }),
    buildParams: (appId, input) => ({
      app_id: appId,
      provider: input.provider,
      event_type: input.event_type,
      event_id: typeof input.event_id === "string" ? input.event_id : undefined,
      payload_json: typeof input.payload_json === "string" ? input.payload_json : undefined,
    }),
  },
  {
    rpcCommand: "webhook.logs",
    toolName: "jooy_webhook_logs",
    label: "Jooy Webhook Delivery Logs",
    description: "Inspect recent sandbox webhook delivery HTTP status codes, latencies, and payloads.",
    requiresCommerceOrWebhooks: true,
    parameters: Type.Object({
      limit: Type.Optional(Type.Number()),
    }),
    buildParams: (appId, input) => ({
      app_id: appId,
      limit: typeof input.limit === "number" ? input.limit : 25,
    }),
  },
];

const JOOY_BUILD_GUIDELINES = `
## Jooy Closed-Loop Engineering Rules
- Keep all file reads and edits strictly inside the current application root directory.
- Prefer \`jooy_deps_add\` when installing npm dependencies rather than raw shell package installs.
- After modifying code in Build mode, verify quality with \`jooy_problems_check\` and \`jooy_logs_read\` (\`level: "error"\`).
- If an automatic repair attempt fails, retry at most 3 times before reporting the exact root cause cleanly.
`.trim();

/**
 * Async Jooy extension factory loaded by `pi --mode rpc --extension <path>` (`M3-T03`, `M3-T04`, `M3-T06`, `M3-T10`).
 */
export default async function jooyPiExtension(pi: PiExtensionApiSubset): Promise<void> {
  const deniedPaths = JOOY_DENIED_PATHS_RAW
    ? JOOY_DENIED_PATHS_RAW.split(path.delimiter).filter(Boolean)
    : [];
  let currentMode: TurnMode = "build";
  let fullBuildTools: string[] | null = null;

  pi.on("before_agent_start", async (event) => {
    const detected = extractTurnModeDirective(event.prompt);
    if (detected) {
      currentMode = detected;
    }

    if (event.systemPromptOptions?.selectedTools) {
      if (fullBuildTools === null) {
        fullBuildTools = [...event.systemPromptOptions.selectedTools];
      }
      const nextTools =
        currentMode === "ask" || currentMode === "plan"
          ? fullBuildTools.filter((t) => !MUTATING_TOOLS.has(t))
          : [...fullBuildTools];
      event.systemPromptOptions.selectedTools = nextTools;
      pi.setActiveTools?.(nextTools);
    }

    if (currentMode === "ask" || currentMode === "plan") {
      const modeRule =
        currentMode === "ask"
          ? "\n\n[JOOY READ-ONLY ASK MODE] Answer the user's question by inspecting files and read-only `jooy_*` tools. Do NOT modify files or execute shell commands."
          : "\n\n[JOOY READ-ONLY PLAN MODE] Produce a clear, step-by-step implementation plan by inspecting the project. Do NOT modify files or execute shell commands until switched to Build mode.";
      return {
        systemPrompt: `${event.systemPrompt}${modeRule}`,
      };
    }

    return {
      systemPrompt: `${event.systemPrompt}\n\n${JOOY_BUILD_GUIDELINES}`,
    };
  });

  pi.on("tool_call", async (event, ctx) => {
    // 1. Strict read-only gate for `ask` and `plan` modes (`M3-T06` / `TS-INT-12`)
    if (currentMode !== "build" && MUTATING_TOOLS.has(event.toolName)) {
      return {
        block: true,
        reason: `READ_ONLY_MODE: tool '${event.toolName}' is disabled while in '${currentMode}' mode.`,
      };
    }

    // 2. Symlink-aware app-root & denied-credential path guardrail (`M3-T04` / `TS-INT-12`)
    if (
      (event.toolName === "write" || event.toolName === "edit" || event.toolName === "read") &&
      typeof event.input.path === "string"
    ) {
      if (!isPathInsideAppRoot(ctx.cwd, event.input.path, deniedPaths)) {
        return {
          block: true,
          reason: `PATH_OUT_OF_BOUNDS: '${event.input.path}' escapes app root '${ctx.cwd}' or accesses a protected path`,
        };
      }
    }

    // 3. Shell command credential filter & interactive `ConsentBroker` bridge (`M3-T04` / `TS-INT-12`)
    if (
      (event.toolName === "bash" || event.toolName === "powershell") &&
      typeof event.input.command === "string"
    ) {
      const risk = classifyShellCommandRisk(event.input.command);
      if (risk === "block_credentials") {
        return {
          block: true,
          reason:
            "SENSITIVE_CREDENTIAL_ACCESS_BLOCKED: agent shell commands must never read Jooy daemon tokens, vaults, or SSH keys.",
        };
      }
      if (risk === "confirm") {
        const approved = await ctx.ui.confirm(
          "Jooy High-Risk Command Approval",
          `Allow pi agent to run command in ${ctx.cwd}:\n${event.input.command}`,
        );
        if (!approved) {
          return {
            block: true,
            reason:
              "CONSENT_DENIED: high-risk command was rejected or no privileged GUI approver was online.",
          };
        }
      }
    }

    return undefined;
  });

  // Always keep lightweight connectivity probe registered (used by standalone `M0-T06` smoke script).
  pi.registerTool({
    name: "jooy_env_probe",
    label: "Jooy Environment Probe",
    description: "Verify Jooy daemon callback connectivity from inside embedded pi.",
    parameters: Type.Object({
      echo: Type.Optional(Type.String()),
    }),
    async execute(_toolCallId, params) {
      const echo = typeof params.echo === "string" ? params.echo : "ok";
      return {
        content: [{ type: "text", text: JSON.stringify({ status: "connected", echo }) }],
      };
    },
  });

  // Dynamically query the live Jooy daemon for active commands and register ONLY implemented tools (`M3-T03`)!
  if (JOOY_IPC_ENDPOINT && JOOY_PI_SESSION_TOKEN) {
    let activeCommands = new Set<string>();
    try {
      const res = (await callJooyDaemonRpc(
        JOOY_IPC_ENDPOINT,
        JOOY_PI_SESSION_TOKEN,
        "system.active_commands",
        {},
      )) as { commands?: string[] } | null;
      if (res && Array.isArray(res.commands)) {
        activeCommands = new Set(res.commands);
      }
    } catch {
      // If daemon was not reachable during standalone unit smoke, skip daemon-backed tools cleanly.
    }

    const hasWebhooksOrPack = appManifestHasCommerceOrWebhooks(process.cwd());
    for (const candidate of DYNAMIC_TOOL_CANDIDATES) {
      if (!activeCommands.has(candidate.rpcCommand)) {
        continue;
      }
      if (candidate.requiresCommerceOrWebhooks && !hasWebhooksOrPack) {
        continue;
      }
      pi.registerTool({
        name: candidate.toolName,
        label: candidate.label,
        description: candidate.description,
        parameters: candidate.parameters,
        async execute(_toolCallId, params) {
          try {
            const rpcParams = candidate.buildParams(JOOY_BOUND_APP_ID, params);
            const result = await callJooyDaemonRpc(
              JOOY_IPC_ENDPOINT,
              JOOY_PI_SESSION_TOKEN,
              candidate.rpcCommand,
              rpcParams,
            );
            return {
              content: [{ type: "text", text: JSON.stringify(result) }],
            };
          } catch (err) {
            const message = err instanceof Error ? err.message : String(err);
            return {
              isError: true,
              content: [{ type: "text", text: JSON.stringify({ error: message }) }],
            };
          }
        },
      });
    }

    if (JOOY_PI_TEST_PROBE) {
      pi.registerTool({
        name: "jooy_daemon_rpc_test",
        label: "Jooy Anti-Recursion Test Probe",
        description: "Test helper invoking an arbitrary daemon RPC method as ClientRole::PiSession.",
        parameters: Type.Object({
          method: Type.String(),
          params_json: Type.Optional(Type.String()),
        }),
        async execute(_toolCallId, params) {
          const method = typeof params.method === "string" ? params.method : "system.ping";
          const parsedParams =
            typeof params.params_json === "string" && params.params_json.trim()
              ? (JSON.parse(params.params_json) as Record<string, unknown>)
              : {};
          try {
            const result = await callJooyDaemonRpc(
              JOOY_IPC_ENDPOINT,
              JOOY_PI_SESSION_TOKEN,
              method,
              parsedParams,
            );
            return {
              content: [{ type: "text", text: JSON.stringify({ ok: true, result }) }],
            };
          } catch (err) {
            const message = err instanceof Error ? err.message : String(err);
            return {
              isError: true,
              content: [{ type: "text", text: JSON.stringify({ ok: false, error: message }) }],
            };
          }
        },
      });
    }
  }
}
