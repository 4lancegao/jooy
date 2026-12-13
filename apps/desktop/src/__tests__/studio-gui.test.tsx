import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { App } from "../App";
import {
  buildElementCropDataUrl,
  parseSourceLocation,
} from "../../../../preview-inject/src/index";
import type {
  AppStatusResult,
  AppSummary,
  CommitInfoWire,
  ConsentDecisionScope,
  DaemonEventWire,
  DoctorResult,
  ModelInfoWire,
  PendingConsentWire,
} from "../generated/bindings";
import type { RpcMethodMap, RpcMethodName, StudioTransport } from "../lib/rpc";

afterEach(() => {
  cleanup();
});

interface MockHarness {
  transport: StudioTransport;
  emitDaemonEvent: (ev: DaemonEventWire) => void;
  files: Map<string, string>;
  pendingConsents: PendingConsentWire[];
  consentDecisions: Array<{ request_id: string; scope: ConsentDecisionScope }>;
  selectionUpdates: Array<{ file: string; line: number; column: number }>;
  mcpInstalled: string[];
  savedKeys: Array<{ provider: string; api_key: string }>;
  revertedTo: string[];
  doctorFixCalls: number;
}

function createMockStudioHarness(initialApps: AppSummary[] = []): MockHarness {
  const listeners = new Set<(ev: DaemonEventWire) => void>();
  const apps: AppSummary[] = [...initialApps];
  const files = new Map<string, string>([
    ["src/App.tsx", 'export function App() {\n  return <button data-jooy-loc="src/App.tsx:2:10">Buy</button>;\n}\n'],
    ["package.json", '{ "name": "aurora-shop" }\n'],
  ]);

  const models: ModelInfoWire[] = [
    {
      id: "qwen2.5-coder:14b",
      provider: "ollama",
      display_name: "Ollama · qwen2.5-coder:14b",
      source: "local-autodiscovery",
      available: true,
    },
    {
      id: "claude-sonnet-4-5",
      provider: "anthropic",
      display_name: "Claude Sonnet 4.5",
      source: "catalog",
      available: false,
    },
  ];

  const commits: CommitInfoWire[] = [
    {
      sha: "bbbb2222cccc3333dddd4444eeee5555ffff6666",
      short_sha: "bbbb2222",
      summary: "feat: add cart drawer via Claude Code",
      actor: "claude-code",
      turn_id: null,
      snapshot_ref: "snap_bbbb2222.sqlite",
      timestamp_secs: 1_750_000_200,
    },
    {
      sha: "aaaa1111bbbb2222cccc3333dddd4444eeee5555",
      short_sha: "aaaa1111",
      summary: "chore: initial storefront scaffold",
      actor: "pi",
      turn_id: "turn_1",
      snapshot_ref: "snap_aaaa1111.sqlite",
      timestamp_secs: 1_750_000_100,
    },
  ];

  const pendingConsents: PendingConsentWire[] = [];
  const consentDecisions: Array<{ request_id: string; scope: ConsentDecisionScope }> = [];
  const selectionUpdates: Array<{ file: string; line: number; column: number }> = [];
  const mcpInstalled: string[] = [];
  const savedKeys: Array<{ provider: string; api_key: string }> = [];
  const revertedTo: string[] = [];
  let doctorHealthy = false;
  let doctorFixCalls = 0;

  const buildStatus = (appId: string): AppStatusResult => ({
    app_id: appId,
    running: true,
    profile: "sandbox",
    primary_preview_url: "http://127.0.0.1:41001",
    services: [
      {
        name: "storefront",
        kind: "http",
        pid: 5101,
        upstream_port: 32101,
        preview_url: "http://127.0.0.1:41001",
        preview_role: "primary",
      },
      {
        name: "admin",
        kind: "http",
        pid: 5102,
        upstream_port: 32102,
        preview_url: "http://127.0.0.1:41002",
        preview_role: "admin",
      },
    ],
  });

  const handlers: {
    [K in RpcMethodName]?: (
      params: RpcMethodMap[K]["params"],
    ) => Promise<RpcMethodMap[K]["result"]>;
  } = {
    "system.info": async () => ({
      version: "0.1.0",
      protocol: { major: 1, minor: 2 },
      os: "linux",
      arch: "x86_64",
      jooy_home: "/tmp/jooy-test-home",
      ipc_endpoint: "/tmp/jooy-test/d.sock",
      registered_commands: 46,
    }),
    "system.doctor": async ({ fix }) => {
      if (fix) {
        doctorFixCalls += 1;
        doctorHealthy = true;
      }
      const res: DoctorResult = {
        healthy: doctorHealthy,
        checks: [
          { name: "node_runtime", status: "ok", detail: "Node v22.20.0 ready" },
          {
            name: "pnpm_store",
            status: doctorHealthy ? "ok" : "warn",
            detail: doctorHealthy ? "per-volume store warmed" : "cache cold",
          },
        ],
        warnings: doctorHealthy ? [] : ["pnpm store can be initialized"],
      };
      return res;
    },
    "templates.list": async () => ({
      templates: [
        {
          id: "react-vite-shadcn",
          name: "React + Vite + shadcn",
          domain: "general",
          description: "Modern React starter",
        },
        {
          id: "nextjs-fullstack",
          name: "Next.js Fullstack",
          domain: "commerce-ready",
          description: "Commerce-ready starter",
        },
      ],
    }),
    "apps.list": async () => ({ apps: [...apps] }),
    "app.create": async ({ name, slug, template }) => {
      const resolvedSlug =
        slug ||
        name
          .toLowerCase()
          .replace(/[^a-z0-9]+/g, "-")
          .replace(/^-|-$/g, "");
      const summary: AppSummary = {
        id: `app_${resolvedSlug}`,
        slug: resolvedSlug,
        name,
        path: `/workspace/${resolvedSlug}`,
        status: "running",
        primary_preview_url: "http://127.0.0.1:41001",
      };
      apps.push(summary);
      return {
        ...summary,
        template: template ?? "react-vite-shadcn",
        pack: null,
        head_commit: "aaaa1111",
      };
    },
    "app.run": async ({ app_id }) => buildStatus(app_id),
    "app.status": async ({ app_id }) => buildStatus(app_id),
    "app.stop": async ({ app_id }) => ({ app_id, stopped: true }),
    "app.delete": async ({ app_id }) => {
      const idx = apps.findIndex((a) => a.slug === app_id || a.id === app_id);
      if (idx >= 0) apps.splice(idx, 1);
      return { id: app_id, slug: app_id, purged: false };
    },
    "models.list": async () => ({ models: [...models] }),
    "models.set_key": async ({ provider, api_key }) => {
      savedKeys.push({ provider, api_key });
      for (const m of models) {
        if (m.provider === provider) m.available = true;
      }
      return { provider, saved: true };
    },
    "logs.read": async () => ({
      entries: [
        {
          cursor: 1,
          timestamp_ms: Date.now(),
          service: "storefront",
          source: "stdout",
          level: "info",
          message: "Storefront ready on 32101",
        },
      ],
      next_cursor: 2,
      truncated: false,
    }),
    "files.list": async () => ({
      files: Array.from(files.keys()).map((p) => ({
        path: p,
        is_dir: false,
        size_bytes: files.get(p)!.length,
      })),
    }),
    "file.read": async ({ path }) => ({
      path,
      content: files.get(path) ?? "",
    }),
    "file.write": async ({ path, content }) => {
      files.set(path, content);
      return { path, written: true };
    },
    "code.search": async ({ query }) => ({
      matches: Array.from(files.entries())
        .filter(([, body]) => body.includes(query))
        .map(([file]) => ({ file, line: 1, text: query })),
    }),
    "version.diff": async () => ({
      diff: "--- a/src/App.tsx\n+++ b/src/App.tsx\n@@ -1,2 +1,2 @@\n-Buy\n+Add to Cart",
    }),
    "versions.list": async () => ({ commits: [...commits] }),
    "version.checkpoint": async ({ message }) => {
      commits.unshift({
        sha: "cccc3333dddd4444eeee5555ffff666600001111",
        short_sha: "cccc3333",
        summary: message,
        actor: "gui",
        turn_id: null,
        snapshot_ref: "snap_cccc3333.sqlite",
        timestamp_secs: 1_750_000_300,
      });
      return { created: true, commit_sha: "cccc3333dddd4444eeee5555ffff666600001111" };
    },
    "version.revert": async ({ target_rev }) => {
      revertedTo.push(target_rev);
      return {
        autosave_commit: null,
        revert_commit: "dddd4444",
        target_commit: target_rev,
        db_restored: true,
      };
    },
    "preview.selection.set": async (params) => {
      selectionUpdates.push({
        file: params.file,
        line: params.line,
        column: params.column,
      });
      return {
        app_id: params.app_id,
        selection: {
          app_id: params.app_id,
          file: params.file,
          line: params.line,
          column: params.column,
          tag: params.tag ?? "button",
          snippet: params.snippet ?? "",
          updated_at_ms: Date.now(),
        },
      };
    },
    "chat.send": async ({ app_id, mode, prompt }) => {
      for (const l of listeners) {
        l({
          event_type: "turn.delta",
          app_id,
          client_name: "pi",
          detail: "正在更新组件...",
          timestamp_ms: Date.now(),
        });
      }
      return {
        turn_id: "turn_test_1",
        chat_id: "chat_1",
        app_id,
        mode: mode ?? "build",
        status: "completed",
        summary: `已完成修改：${prompt.slice(0, 40)}`,
        commit_sha: "eeee5555ffff6666",
        files_changed: ["src/App.tsx"],
        tool_calls: [
          {
            tool_name: "jooy_problems_check",
            summary: "0 TypeScript errors",
            status: "completed",
          },
        ],
      };
    },
    "consent.list": async () => ({ pending: [...pendingConsents] }),
    "consent.respond": async ({ request_id, scope }) => {
      consentDecisions.push({ request_id, scope });
      const idx = pendingConsents.findIndex((p) => p.request_id === request_id);
      if (idx >= 0) pendingConsents.splice(idx, 1);
      return { resolved: true };
    },
    "env.schema": async ({ app_id, profile }) => ({
      app_id,
      profile: profile ?? "sandbox",
      variables: [
        {
          key: "STRIPE_SECRET_KEY",
          required: true,
          secret: true,
          is_configured: true,
          description: "Stripe API key",
        },
      ],
    }),
    "env.set_secret": async ({ profile, value }) => {
      if (profile === "sandbox" && value.startsWith("sk_live_")) {
        throw new Error("ENV_PREFIX_VIOLATION: sk_live_ cannot be stored in sandbox");
      }
      return { saved: true };
    },
    "policy.list": async () => ({ rules: [] }),
    "policy.set": async ({ decision, profile }) => ({
      saved: true,
      effective_decision: profile === "live" && decision === "allow" ? "ask" : decision,
    }),
    "policy.reset": async () => ({ removed_rules: 1 }),
  };

  const transport: StudioTransport = {
    async call(method, params) {
      const fn = handlers[method];
      if (!fn) throw new Error(`Unhandled mock RPC method: ${method}`);
      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      return await (fn as any)(params);
    },
    subscribeDaemonEvents(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    subscribePtyOutput() {
      return () => {};
    },
    async ptySpawn() {
      return { session_id: "pty_mock_1" };
    },
    async ptyWrite() {
      return true;
    },
    async ptyResize() {
      return true;
    },
    async ptyClose() {
      return true;
    },
    async installMcpClient(client) {
      mcpInstalled.push(client);
      return {
        client,
        scope: "user",
        config_path: `/mock-home/.${client}.json`,
        backup_path: null,
        changed: true,
      };
    },
    async installCliToPath() {
      return { installed_path: "/mock-home/.local/bin/jooy", dir_in_path: true };
    },
    async openInExternal() {
      return true;
    },
  };

  return {
    transport,
    emitDaemonEvent: (ev) => {
      for (const l of listeners) l(ev);
    },
    files,
    pendingConsents,
    consentDecisions,
    selectionUpdates,
    mcpInstalled,
    savedKeys,
    revertedTo,
    get doctorFixCalls() {
      return doctorFixCalls;
    },
  };
}

const SEEDED_SHOP: AppSummary = {
  id: "app_aurora",
  slug: "aurora-shop",
  name: "Aurora Shop",
  path: "/workspace/aurora-shop",
  status: "running",
  primary_preview_url: "http://127.0.0.1:41001",
};

describe("Milestone M4 Desktop Studio GUI Suite (TS-GUI-02 .. TS-GUI-07)", () => {
  it("TS-GUI-03: 60-second zero-config onboarding discovers local Ollama, configures Claude Code MCP, and launches app in <= 3 steps", async () => {
    const harness = createMockStudioHarness([]);
    render(<App transport={harness.transport} />);

    // Clean environment with 0 apps auto-opens OnboardingModal and highlights local Ollama
    const localBanner = await screen.findByTestId("onboarding-local-models");
    expect(localBanner.textContent).toContain("ollama/qwen2.5-coder:14b");

    // 1-click Claude Code MCP installation
    fireEvent.click(screen.getByTestId("onboarding-mcp-claude-code"));
    await waitFor(() => {
      expect(harness.mcpInstalled).toContain("claude-code");
      expect(screen.getByTestId("onboarding-mcp-status").textContent).toContain("claude-code");
    });

    // Step 1 -> Step 2 via 1-click local model enable
    fireEvent.click(screen.getByTestId("enable-local-model-btn"));
    expect(await screen.findByTestId("runtime-readiness-bar")).toBeTruthy();

    // Step 2 -> Step 3 -> Launch first app
    fireEvent.click(screen.getByText("下一步：创建首个应用"));
    fireEvent.click(screen.getByTestId("onboarding-launch-btn"));

    await waitFor(() => {
      expect(screen.queryByTestId("onboarding-modal")).toBeNull();
      expect(screen.getByTestId("app-card-my-first-store")).toBeTruthy();
    });
  });

  it("TS-GUI-02: create app wizard, code editor save (HMR), and external Agent file sync", async () => {
    const harness = createMockStudioHarness([SEEDED_SHOP]);
    render(<App transport={harness.transport} />);

    await screen.findByTestId("app-card-aurora-shop");

    // Create a second app via CreateAppModal
    fireEvent.click(screen.getByTestId("open-create-app-btn"));
    fireEvent.change(screen.getByLabelText("新建应用名称"), {
      target: { value: "Velvet Watch Store" },
    });
    fireEvent.click(screen.getByTestId("confirm-create-app-btn"));
    await screen.findByTestId("app-card-velvet-watch-store");

    // Switch to Code Editor, edit src/App.tsx, and save
    fireEvent.click(screen.getByTestId("stage-tab-editor"));
    const editor = (await screen.findByTestId("code-editor-textarea")) as HTMLTextAreaElement;
    await waitFor(() => expect(editor.value).toContain("Buy"));

    fireEvent.change(editor, {
      target: { value: "export function App() { return <h1>Updated Title</h1>; }\n" },
    });
    fireEvent.click(screen.getByTestId("editor-save-btn"));
    await waitFor(() => {
      expect(harness.files.get("src/App.tsx")).toContain("Updated Title");
    });

    // Simulate external Agent modifying src/App.tsx on disk and emitting `file.written`
    harness.files.set("src/App.tsx", "export function App() { return <h1>Claude External Edit</h1>; }\n");
    act(() => {
      harness.emitDaemonEvent({
        event_type: "file.written",
        app_id: "velvet-watch-store",
        client_name: "claude-code",
        detail: "src/App.tsx",
        timestamp_ms: Date.now(),
      });
    });

    await waitFor(() => {
      expect((screen.getByTestId("code-editor-textarea") as HTMLTextAreaElement).value).toContain(
        "Claude External Edit",
      );
    });
  });

  it("TS-GUI-04: streaming chat, collapsible tool cards, and ConsentBroker allow_once & deny flows", async () => {
    const harness = createMockStudioHarness([SEEDED_SHOP]);
    harness.pendingConsents.push(
      {
        request_id: "consent_1",
        client_role: "mcp",
        client_name: "claude-code",
        tool_name: "version.revert",
        risk: "D",
        profile: "sandbox",
        summary: "Revert aurora-shop to aaaa1111",
        created_at_ms: Date.now(),
      },
      {
        request_id: "consent_2",
        client_role: "pi_session",
        client_name: "pi",
        tool_name: "deploy.live",
        risk: "X-live",
        profile: "live",
        summary: "Deploy to production Vercel",
        created_at_ms: Date.now(),
      },
    );

    render(<App transport={harness.transport} />);
    await screen.findByTestId("consent-approval-drawer");

    // Approve consent_1 once and deny consent_2 (X-live)
    fireEvent.click(screen.getByTestId("consent-allow-once-consent_1"));
    fireEvent.click(screen.getByTestId("consent-deny-consent_2"));

    await waitFor(() => {
      expect(harness.consentDecisions).toEqual([
        { request_id: "consent_1", scope: "allow_once" },
        { request_id: "consent_2", scope: "deny" },
      ]);
      expect(screen.queryByTestId("consent-approval-drawer")).toBeNull();
    });

    // Send a prompt and verify streaming assistant turn + collapsible tool call card
    const promptBox = screen.getByTestId("chat-prompt-input");
    fireEvent.change(promptBox, { target: { value: "给首页加上限时折扣横幅" } });
    fireEvent.click(screen.getByTestId("send-chat-btn"));

    const assistantMsg = await screen.findByTestId("chat-msg-assistant");
    await waitFor(() => {
      expect(assistantMsg.textContent).toContain("已完成修改");
      expect(assistantMsg.textContent).toContain("eeee5555");
    });
  });

  it("TS-GUI-05: multi-service preview switching (Storefront vs Admin), Mobile viewport, and visual component picker source chip", async () => {
    const harness = createMockStudioHarness([SEEDED_SHOP]);
    render(<App transport={harness.transport} />);

    // Both independent multi-service preview tabs (`storefront` & `admin`) must render
    const adminTab = await screen.findByTestId("preview-service-tab-admin");
    fireEvent.click(adminTab);
    const iframe = screen.getByTestId("preview-iframe") as HTMLIFrameElement;
    expect(iframe.src).toContain("http://127.0.0.1:41002");

    // Switch to Mobile viewport (390px)
    fireEvent.click(screen.getByTestId("viewport-mobile-btn"));
    expect(iframe.style.width).toBe("390px");

    // Simulate clicking a button inside preview iframe via `/__jooy/inject.js` postMessage
    act(() => {
      window.dispatchEvent(
        new MessageEvent("message", {
          data: {
            type: "jooy:picker:selected",
            tag: "button",
            file: "src/components/BuyButton.tsx",
            line: 18,
            column: 5,
            snippet: "立即购买",
            cropDataUrl: "data:image/svg+xml;utf8,<svg></svg>",
          },
        }),
      );
    });

    await waitFor(() => {
      expect(harness.selectionUpdates).toEqual([
        { file: "src/components/BuyButton.tsx", line: 18, column: 5 },
      ]);
      const chip = screen.getByTestId("chat-picked-component-chip");
      expect(chip.textContent).toContain("src/components/BuyButton.tsx:18");
    });
  });

  it("TS-GUI-06: version timeline actor badges, diff viewer, 1-click DB+code revert, and live multi-agent activity stream", async () => {
    const harness = createMockStudioHarness([SEEDED_SHOP]);
    render(<App transport={harness.transport} />);
    await screen.findByTestId("app-card-aurora-shop");

    act(() => {
      harness.emitDaemonEvent({
        event_type: "version.created",
        app_id: "aurora-shop",
        client_name: "claude-code",
        detail: "version_checkpoint (42ms)",
        timestamp_ms: Date.now(),
      });
    });

    fireEvent.click(screen.getByTestId("stage-tab-timeline"));
    const stream = await screen.findByTestId("live-activity-stream");
    expect(stream.textContent).toContain("claude-code");
    expect(stream.textContent).toContain("version_checkpoint (42ms)");

    // View diff & trigger 1-click revert on commit aaaa1111
    fireEvent.click(await screen.findByTestId("view-diff-aaaa1111"));
    const diffView = await screen.findByTestId("timeline-diff-view");
    expect(diffView.textContent).toContain("Add to Cart");

    fireEvent.click(screen.getByTestId("revert-btn-aaaa1111"));
    await waitFor(() => {
      expect(harness.revertedTo).toEqual(["aaaa1111bbbb2222cccc3333dddd4444eeee5555"]);
      expect(screen.getByTestId("timeline-notice").textContent).toContain(
        "已同步恢复数据库快照",
      );
    });
  });

  it("TS-GUI-07: settings center masked BYOK API keys, sandbox/live env guardrails, and graphical jooy doctor --fix", async () => {
    const harness = createMockStudioHarness([SEEDED_SHOP]);
    render(<App transport={harness.transport} />);
    await screen.findByTestId("app-card-aurora-shop");

    fireEvent.click(screen.getByTestId("open-settings-btn"));
    await screen.findByTestId("settings-modal");

    // Save Anthropic API key and verify strict masking (raw secret NEVER echoed in DOM)
    const rawSecret = "sk-ant-top-secret-never-echo-999";
    const keyInput = screen.getByLabelText("设置提供商 API Key") as HTMLInputElement;
    fireEvent.change(keyInput, { target: { value: rawSecret } });
    fireEvent.click(screen.getByTestId("save-provider-key-btn"));

    await waitFor(() => {
      expect(harness.savedKeys).toEqual([{ provider: "anthropic", api_key: rawSecret }]);
      expect(keyInput.value).toBe("");
      expect(screen.getByTestId("configured-provider-anthropic").textContent).toContain("••••••••");
      expect(document.body.innerHTML).not.toContain(rawSecret);
    });

    // Verify sandbox guardrail blocks accidental sk_live_ key in Settings Env tab
    fireEvent.click(screen.getByTestId("settings-tab-env"));
    fireEvent.change(screen.getByLabelText("环境变量名"), {
      target: { value: "STRIPE_SECRET_KEY" },
    });
    fireEvent.change(screen.getByLabelText("环境变量值"), {
      target: { value: "sk_live_oops_in_sandbox" },
    });
    fireEvent.click(screen.getByTestId("save-env-secret-btn"));
    await waitFor(() => {
      expect(screen.getByTestId("settings-env-notice").textContent).toContain(
        "ENV_PREFIX_VIOLATION",
      );
    });

    // Run graphical `jooy doctor --fix`
    fireEvent.click(screen.getByTestId("settings-tab-doctor"));
    await screen.findByTestId("doctor-check-pnpm_store");
    fireEvent.click(screen.getByTestId("doctor-fix-btn"));
    await waitFor(() => {
      expect(harness.doctorFixCalls).toBe(1);
      expect(screen.getByTestId("doctor-check-pnpm_store").textContent).toContain("ok:");
    });
  });

  it("TS-GUI-05b: preview-inject parses Unix/Windows data-jooy-loc coordinates and builds self-contained SVG crop thumbnails", () => {
    expect(parseSourceLocation("src/components/Card.tsx:24:7")).toEqual({
      file: "src/components/Card.tsx",
      line: 24,
      column: 7,
    });
    expect(parseSourceLocation("src\\pages\\Checkout.tsx:88:3")).toEqual({
      file: "src/pages/Checkout.tsx",
      line: 88,
      column: 3,
    });

    const cropUrl = buildElementCropDataUrl({
      tagName: "button",
      file: "src/components/Card.tsx",
      line: 24,
      textPreview: "Add to Bag — $49",
      width: 164,
      height: 40,
      bgColor: "#4f46e5",
      fgColor: "#ffffff",
    });
    expect(cropUrl.startsWith("data:image/svg+xml;utf8,")).toBe(true);
    expect(decodeURIComponent(cropUrl)).toContain("Add to Bag");
    expect(decodeURIComponent(cropUrl)).toContain("src/components/Card.tsx:24");
  });
});
