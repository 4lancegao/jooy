import path from "node:path";
import { Type } from "typebox";

export interface PiExtensionApiSubset {
  on(
    event: "tool_call",
    handler: (
      event: { toolName: string; input: Record<string, unknown> },
      ctx: { cwd: string },
    ) => Promise<{ block?: boolean; reason?: string } | undefined>,
  ): void;
  registerTool(tool: {
    name: string;
    label: string;
    description: string;
    parameters: unknown;
    execute: (
      toolCallId: string,
      params: Record<string, unknown>,
    ) => Promise<{ content: Array<{ type: "text"; text: string }> }>;
  }): void;
}

/**
 * Checks whether `candidatePath` stays strictly inside `appRoot` (`P0-3` / `M3-T04` guardrail).
 */
export function isPathInsideAppRoot(appRoot: string, candidatePath: string): boolean {
  const resolvedRoot = path.resolve(appRoot);
  const resolvedTarget = path.resolve(resolvedRoot, candidatePath);
  const normalizedRoot =
    process.platform === "win32" ? resolvedRoot.toLowerCase() : resolvedRoot;
  const normalizedTarget =
    process.platform === "win32" ? resolvedTarget.toLowerCase() : resolvedTarget;

  return (
    normalizedTarget === normalizedRoot ||
    normalizedTarget.startsWith(`${normalizedRoot}${path.sep}`)
  );
}

/**
 * Jooy extension entrypoint loaded by `pi --mode rpc -e <path>`.
 */
export default function jooyPiExtension(pi: PiExtensionApiSubset): void {
  pi.on("tool_call", async (event, ctx) => {
    if (
      (event.toolName === "write" || event.toolName === "edit" || event.toolName === "read") &&
      typeof event.input.path === "string"
    ) {
      if (!isPathInsideAppRoot(ctx.cwd, event.input.path)) {
        return {
          block: true,
          reason: `PATH_OUT_OF_BOUNDS: '${event.input.path}' escapes app root '${ctx.cwd}'`,
        };
      }
    }
    return undefined;
  });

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
}
