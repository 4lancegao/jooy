/**
 * `@jooy/sdk` — Official TypeScript HTTP JSON-RPC + SSE Client SDK (`M6-T06` / `TS-E2E-06`).
 *
 * Designed for multi-workspace enterprise hosts, external orchestrators, and per-tenant
 * containerized SaaS control planes talking to `jooy daemon --http 127.0.0.1:<port>` using
 * workspace-scoped Bearer tokens (`token.create`) or full admin daemon tokens.
 */

export * from "./generated.js";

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
  DeployParams,
  DeployResult,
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
  ShutdownResult,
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
} from "./generated.js";

export interface JooyRpcMethodContract {
  "system.ping": { params: PingParams; result: PingResult };
  "system.info": { params: EmptyParams; result: SystemInfoResult };
  "system.doctor": { params: DoctorParams; result: DoctorResult };
  "system.shutdown": { params: EmptyParams; result: ShutdownResult };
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
  "preview.selection_get": { params: AppIdParams; result: PreviewSelectionGetResult };
  "preview.selection_set": { params: PreviewSelectionSetParams; result: PreviewSelectionGetResult };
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

export class JooyHttpError extends Error {
  public readonly statusCode: number;
  public readonly rpcCode: number;
  public readonly errorKey: string;
  public readonly hint?: string | null;

  constructor(statusCode: number, payload: RpcErrorPayload) {
    super(`[HTTP ${statusCode} ${payload.error_key}] ${payload.message}`);
    this.name = "JooyHttpError";
    this.statusCode = statusCode;
    this.rpcCode = payload.code;
    this.errorKey = payload.error_key;
    this.hint = payload.hint;
  }
}

export interface JooyHttpClientOptions {
  /** Loopback HTTP base URL such as `http://127.0.0.1:7777`. */
  baseUrl: string;
  /** Daemon admin token or workspace-scoped Bearer token (`jooy_scoped_...`). */
  token: string;
  /** Optional custom `fetch` implementation for testing or custom TLS agents. */
  fetchImpl?: typeof fetch;
}

export class JooyHttpClient {
  private readonly baseUrl: string;
  private readonly token: string;
  private readonly fetchFn: typeof fetch;
  private nextSeq = 1;

  constructor(opts: JooyHttpClientOptions) {
    this.baseUrl = opts.baseUrl.replace(/\/+$/, "");
    this.token = opts.token;
    this.fetchFn = opts.fetchImpl ?? globalThis.fetch;
  }

  async call<M extends keyof JooyRpcMethodContract>(
    method: M,
    params: JooyRpcMethodContract[M]["params"],
  ): Promise<JooyRpcMethodContract[M]["result"]> {
    const id = `sdk-${this.nextSeq++}`;
    const res = await this.fetchFn(`${this.baseUrl}/rpc`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${this.token}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id,
        method,
        params,
      }),
    });

    const text = await res.text();
    let parsed: {
      result?: JooyRpcMethodContract[M]["result"];
      error?: RpcErrorPayload;
    } | null = null;
    try {
      parsed = text ? JSON.parse(text) : null;
    } catch {
      parsed = null;
    }

    if (!res.ok) {
      const errPayload: RpcErrorPayload = parsed?.error ?? {
        code: -32003,
        error_key: res.status === 403 ? "FORBIDDEN" : `HTTP_${res.status}`,
        message: text || `HTTP ${res.status}`,
        hint: null,
      };
      throw new JooyHttpError(res.status, errPayload);
    }

    if (parsed?.error) {
      throw new JooyHttpError(res.status, parsed.error);
    }

    return parsed?.result as JooyRpcMethodContract[M]["result"];
  }

  listApps(): Promise<AppsListResult> {
    return this.call("apps.list", {} as EmptyParams);
  }

  createApp(params: AppCreateParams): Promise<AppDetailResult> {
    return this.call("app.create", params);
  }

  getApp(appId: string): Promise<AppDetailResult> {
    return this.call("app.get", { app_id: appId });
  }

  runApp(params: AppRunParams): Promise<AppStatusResult> {
    return this.call("app.run", params);
  }

  stopApp(appId: string): Promise<AppStopResult> {
    return this.call("app.stop", { app_id: appId });
  }

  checkProblems(appId: string): Promise<ProblemsCheckResult> {
    return this.call("problems.check", { app_id: appId });
  }

  triggerWebhook(params: WebhookTriggerParams): Promise<WebhookDeliveryWire> {
    return this.call("webhook.trigger", params);
  }

  previewAct(params: PreviewActParams): Promise<PreviewActResult> {
    return this.call("preview.act", params);
  }

  /**
   * Streams live workspace-filtered SSE `DaemonEventWire` frames from `/events`.
   */
  async *streamEvents(signal?: AbortSignal): AsyncGenerator<DaemonEventWire, void, undefined> {
    const res = await this.fetchFn(`${this.baseUrl}/events`, {
      method: "GET",
      headers: {
        Authorization: `Bearer ${this.token}`,
        Accept: "text/event-stream",
      },
      signal,
    });

    if (!res.ok || !res.body) {
      throw new JooyHttpError(res.status, {
        code: -32003,
        error_key: `HTTP_${res.status}`,
        message: `Failed to subscribe to /events (HTTP ${res.status})`,
        hint: null,
      });
    }

    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = "";

    try {
      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        buffer += decoder.decode(value, { stream: true });
        let splitIdx: number;
        while ((splitIdx = buffer.indexOf("\n\n")) !== -1) {
          const block = buffer.slice(0, splitIdx);
          buffer = buffer.slice(splitIdx + 2);
          for (const line of block.split(/\r?\n/)) {
            if (line.startsWith("data:")) {
              const rawJson = line.slice(5).trim();
              if (rawJson) {
                yield JSON.parse(rawJson) as DaemonEventWire;
              }
            }
          }
        }
      }
    } finally {
      reader.releaseLock();
    }
  }
}
