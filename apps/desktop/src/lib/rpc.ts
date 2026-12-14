/**
 * Strongly-typed RPC & Event data layer derived 100% from `specta`-generated `bindings.ts` (`M4-T02`).
 * Zero untyped IPC payloads: every command name maps statically to its exact request and response contract.
 */

import { createContext, useContext } from "react";
import type {
  AppCreateParams,
  AppDeleteParams,
  AppDeleteResult,
  AppDetailResult,
  AppIdParams,
  AppImportParams,
  AppRunParams,
  AppStatusResult,
  AppStopResult,
  AppsListResult,
  ChatSendParams,
  ChatsListResult,
  CodeSearchParams,
  CodeSearchResult,
  ConsentListResult,
  ConsentRespondParams,
  ConsentRespondResult,
  DaemonEventWire,
  DbActionResult,
  DepsAddParams,
  DepsAddResult,
  DoctorParams,
  DoctorResult,
  EmptyParams,
  EnvSchemaParams,
  EnvSchemaResult,
  EnvSetSecretParams,
  EnvSetSecretResult,
  FileDeleteParams,
  FileDeleteResult,
  FileEditParams,
  FileEditResult,
  FileReadParams,
  FileReadResult,
  FileRenameParams,
  FileRenameResult,
  FileWriteParams,
  FileWriteResult,
  FilesListParams,
  FilesListResult,
  GitBranchParams,
  GitBranchResult,
  GitRemoteConnectParams,
  GitRemoteConnectResult,
  GitSyncParams,
  GitSyncResult,
  DeployParams,
  DeployResult,
  LogsReadParams,
  LogsReadResult,
  ModelSetKeyParams,
  ModelSetKeyResult,
  ModelsListResult,
  ModuleAddParams,
  ModuleAddResult,
  PackInstallParams,
  PackInstallResult,
  PacksListResult,
  PingParams,
  PingResult,
  PolicyListResult,
  PolicyResetResult,
  PolicySetParams,
  PolicySetResult,
  PreviewActParams,
  PreviewActResult,
  PreviewScreenshotParams,
  PreviewScreenshotResult,
  PreviewSelectionGetResult,
  PreviewSelectionSetParams,
  PreviewSnapshotParams,
  PreviewSnapshotResult,
  ProblemsCheckResult,
  RpcErrorPayload,
  ScopedTokenCreateParams,
  ScopedTokenCreateResult,
  ScopedTokenRevokeParams,
  ScopedTokenRevokeResult,
  ScopedTokensListResult,
  SystemInfoResult,
  TemplatesListResult,
  TunnelOpenParams,
  TunnelOpenResult,
  TurnCancelResult,
  TurnIdParams,
  TurnStatusResult,
  VaultUnlockParams,
  VaultUnlockResult,
  VersionCheckpointParams,
  VersionCheckpointResult,
  VersionDiffParams,
  VersionDiffResult,
  VersionRevertParams,
  VersionRevertResult,
  VersionsListParams,
  VersionsListResult,
  WebhookDeliveryWire,
  WebhookLogsParams,
  WebhookLogsResult,
  WebhookTriggerParams,
} from "../generated/bindings";

export interface RpcMethodMap {
  "system.ping": { params: PingParams; result: PingResult };
  "system.info": { params: EmptyParams; result: SystemInfoResult };
  "system.doctor": { params: DoctorParams; result: DoctorResult };
  "templates.list": { params: EmptyParams; result: TemplatesListResult };
  "apps.list": { params: EmptyParams; result: AppsListResult };
  "app.create": { params: AppCreateParams; result: AppDetailResult };
  "app.get": { params: AppIdParams; result: AppDetailResult };
  "app.import": { params: AppImportParams; result: AppDetailResult };
  "app.delete": { params: AppDeleteParams; result: AppDeleteResult };
  "app.run": { params: AppRunParams; result: AppStatusResult };
  "app.stop": { params: AppIdParams; result: AppStopResult };
  "app.restart": { params: AppRunParams; result: AppStatusResult };
  "app.status": { params: AppIdParams; result: AppStatusResult };
  "logs.read": { params: LogsReadParams; result: LogsReadResult };
  "problems.check": { params: AppIdParams; result: ProblemsCheckResult };
  "preview.snapshot": { params: PreviewSnapshotParams; result: PreviewSnapshotResult };
  "preview.screenshot": { params: PreviewScreenshotParams; result: PreviewScreenshotResult };
  "preview.selection.get": { params: AppIdParams; result: PreviewSelectionGetResult };
  "preview.selection.set": { params: PreviewSelectionSetParams; result: PreviewSelectionGetResult };
  "versions.list": { params: VersionsListParams; result: VersionsListResult };
  "version.checkpoint": { params: VersionCheckpointParams; result: VersionCheckpointResult };
  "version.diff": { params: VersionDiffParams; result: VersionDiffResult };
  "version.revert": { params: VersionRevertParams; result: VersionRevertResult };
  "env.schema": { params: EnvSchemaParams; result: EnvSchemaResult };
  "env.set_secret": { params: EnvSetSecretParams; result: EnvSetSecretResult };
  "vault.unlock": { params: VaultUnlockParams; result: VaultUnlockResult };
  "files.list": { params: FilesListParams; result: FilesListResult };
  "file.read": { params: FileReadParams; result: FileReadResult };
  "code.search": { params: CodeSearchParams; result: CodeSearchResult };
  "file.write": { params: FileWriteParams; result: FileWriteResult };
  "file.edit": { params: FileEditParams; result: FileEditResult };
  "file.rename": { params: FileRenameParams; result: FileRenameResult };
  "file.delete": { params: FileDeleteParams; result: FileDeleteResult };
  "deps.add": { params: DepsAddParams; result: DepsAddResult };
  "models.list": { params: EmptyParams; result: ModelsListResult };
  "models.set_key": { params: ModelSetKeyParams; result: ModelSetKeyResult };
  "chats.list": { params: AppIdParams; result: ChatsListResult };
  "chat.send": { params: ChatSendParams; result: TurnStatusResult };
  "turn.status": { params: TurnIdParams; result: TurnStatusResult };
  "turn.cancel": { params: TurnIdParams; result: TurnCancelResult };
  "policy.list": { params: EmptyParams; result: PolicyListResult };
  "policy.set": { params: PolicySetParams; result: PolicySetResult };
  "policy.reset": { params: EmptyParams; result: PolicyResetResult };
  "consent.list": { params: EmptyParams; result: ConsentListResult };
  "consent.respond": { params: ConsentRespondParams; result: ConsentRespondResult };
  "git.remote.connect": { params: GitRemoteConnectParams; result: GitRemoteConnectResult };
  "git.branch": { params: GitBranchParams; result: GitBranchResult };
  "git.sync": { params: GitSyncParams; result: GitSyncResult };
  "deploy.preview": { params: DeployParams; result: DeployResult };
  "deploy.production": { params: DeployParams; result: DeployResult };
  "packs.list": { params: EmptyParams; result: PacksListResult };
  "pack.install": { params: PackInstallParams; result: PackInstallResult };
  "module.add": { params: ModuleAddParams; result: ModuleAddResult };
  "db.migrate": { params: AppIdParams; result: DbActionResult };
  "db.seed": { params: AppIdParams; result: DbActionResult };
  "webhook.trigger": { params: WebhookTriggerParams; result: WebhookDeliveryWire };
  "webhook.logs": { params: WebhookLogsParams; result: WebhookLogsResult };
  "tunnel.open": { params: TunnelOpenParams; result: TunnelOpenResult };
  "preview.act": { params: PreviewActParams; result: PreviewActResult };
  "token.create": { params: ScopedTokenCreateParams; result: ScopedTokenCreateResult };
  "token.list": { params: EmptyParams; result: ScopedTokensListResult };
  "token.revoke": { params: ScopedTokenRevokeParams; result: ScopedTokenRevokeResult };
}

export type RpcMethodName = keyof RpcMethodMap;

export interface PtyOutputMessage {
  session_id: string;
  data: string;
}

export interface McpInstallReportWire {
  client: string;
  scope: string;
  config_path: string;
  backup_path?: string | null;
  changed: boolean;
}

export interface CliPathInstallWire {
  installed_path: string;
  dir_in_path: boolean;
}

export interface StudioTransport {
  call<M extends RpcMethodName>(
    method: M,
    params: RpcMethodMap[M]["params"],
  ): Promise<RpcMethodMap[M]["result"]>;
  subscribeDaemonEvents(listener: (ev: DaemonEventWire) => void): () => void;
  subscribePtyOutput(listener: (msg: PtyOutputMessage) => void): () => void;
  ptySpawn(opts: { cwd?: string; cols: number; rows: number }): Promise<{ session_id: string }>;
  ptyWrite(sessionId: string, data: string): Promise<boolean>;
  ptyResize(sessionId: string, cols: number, rows: number): Promise<boolean>;
  ptyClose(sessionId: string): Promise<boolean>;
  installMcpClient(
    client: "claude-code" | "cursor" | "codex" | "gemini" | "vscode",
    scope?: "user" | "project",
    projectDir?: string,
  ): Promise<McpInstallReportWire>;
  installCliToPath(): Promise<CliPathInstallWire>;
  openInExternal(target: "finder" | "vscode" | "cursor", path: string): Promise<boolean>;
}

export class StudioRpcError extends Error {
  public readonly code: number;
  public readonly errorKey: string;
  public readonly hint?: string | null;

  constructor(payload: RpcErrorPayload) {
    super(payload.message);
    this.name = "StudioRpcError";
    this.code = payload.code;
    this.errorKey = payload.error_key;
    this.hint = payload.hint;
  }
}

export function createTauriStudioTransport(): StudioTransport {
  return {
    async call(method, params) {
      const { invoke } = await import("@tauri-apps/api/core");
      try {
        return await invoke("gui_rpc_call", { method, params });
      } catch (rawErr) {
        if (
          rawErr &&
          typeof rawErr === "object" &&
          "error_key" in rawErr &&
          "message" in rawErr
        ) {
          throw new StudioRpcError(rawErr as RpcErrorPayload);
        }
        throw new Error(typeof rawErr === "string" ? rawErr : JSON.stringify(rawErr));
      }
    },

    subscribeDaemonEvents(listener) {
      let unlisten: (() => void) | null = null;
      let cancelled = false;
      import("@tauri-apps/api/event")
        .then(({ listen }) =>
          listen<DaemonEventWire>("jooy://daemon-event", (ev) => {
            if (!cancelled) listener(ev.payload);
          }),
        )
        .then((fn) => {
          if (cancelled) fn();
          else unlisten = fn;
        })
        .catch(() => {});
      return () => {
        cancelled = true;
        if (unlisten) unlisten();
      };
    },

    subscribePtyOutput(listener) {
      let unlisten: (() => void) | null = null;
      let cancelled = false;
      import("@tauri-apps/api/event")
        .then(({ listen }) =>
          listen<PtyOutputMessage>("jooy://pty-output", (ev) => {
            if (!cancelled) listener(ev.payload);
          }),
        )
        .then((fn) => {
          if (cancelled) fn();
          else unlisten = fn;
        })
        .catch(() => {});
      return () => {
        cancelled = true;
        if (unlisten) unlisten();
      };
    },

    async ptySpawn(opts) {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke("gui_pty_spawn", {
        sessionId: null,
        cwd: opts.cwd ?? null,
        cols: opts.cols,
        rows: opts.rows,
      });
    },

    async ptyWrite(sessionId, data) {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke("gui_pty_write", { sessionId, data });
    },

    async ptyResize(sessionId, cols, rows) {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke("gui_pty_resize", { sessionId, cols, rows });
    },

    async ptyClose(sessionId) {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke("gui_pty_close", { sessionId });
    },

    async installMcpClient(client, scope = "user", projectDir) {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke("gui_install_mcp_client", {
        client,
        scope,
        projectDir: projectDir ?? null,
      });
    },

    async installCliToPath() {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke("gui_install_cli_to_path");
    },

    async openInExternal(target, path) {
      const { invoke } = await import("@tauri-apps/api/core");
      return await invoke("gui_open_in_external", { target, path });
    },
  };
}

export const StudioTransportContext = createContext<StudioTransport | null>(null);

export function useStudioTransport(): StudioTransport {
  const ctx = useContext(StudioTransportContext);
  if (!ctx) {
    throw new Error("useStudioTransport must be used inside StudioTransportContext.Provider");
  }
  return ctx;
}
