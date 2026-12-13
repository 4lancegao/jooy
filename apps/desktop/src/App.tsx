import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type {
  AppStatusResult,
  AppSummary,
  ChatMode,
  ConsentDecisionScope,
  DaemonEventWire,
  ModelInfoWire,
  PendingConsentWire,
  SystemInfoResult,
  TemplateSummary,
} from "./generated/bindings";
import { AppsSidebar } from "./features/apps/AppsSidebar";
import { CreateAppModal } from "./features/apps/CreateAppModal";
import { ChatPanel, type ChatTurnMessage } from "./features/chat/ChatPanel";
import { EditorPane } from "./features/editor/EditorPane";
import { OnboardingModal } from "./features/onboarding/OnboardingModal";
import {
  PreviewPane,
  type PickedComponentAttachment,
} from "./features/preview/PreviewPane";
import { SettingsModal } from "./features/settings/SettingsModal";
import { BottomDrawer } from "./features/terminal/BottomDrawer";
import { TimelinePane } from "./features/timeline/TimelinePane";
import {
  StudioTransportContext,
  createTauriStudioTransport,
  type StudioTransport,
} from "./lib/rpc";

export interface AppProps {
  transport?: StudioTransport;
}

type CenterStageTab = "preview" | "editor" | "timeline";

export function App({ transport: injectedTransport }: AppProps = {}) {
  const transport = useMemo(
    () => injectedTransport ?? createTauriStudioTransport(),
    [injectedTransport],
  );

  const [theme, setTheme] = useState<"dark" | "light">("dark");
  const [stageTab, setStageTab] = useState<CenterStageTab>("preview");
  const [sysInfo, setSysInfo] = useState<SystemInfoResult | null>(null);
  const [templates, setTemplates] = useState<TemplateSummary[]>([]);
  const [models, setModels] = useState<ModelInfoWire[]>([]);
  const [apps, setApps] = useState<AppSummary[]>([]);
  const [activeAppId, setActiveAppId] = useState<string | null>(null);
  const [appStatus, setAppStatus] = useState<AppStatusResult | null>(null);
  const [busyAppId, setBusyAppId] = useState<string | null>(null);

  // Modals
  const [showOnboarding, setShowOnboarding] = useState(false);
  const [showCreateModal, setShowCreateModal] = useState(false);
  const [showSettings, setShowSettings] = useState(false);

  // Chat & Agent Turn State
  const [chatMode, setChatMode] = useState<ChatMode>("build");
  const [selectedProvider, setSelectedProvider] = useState("ollama");
  const [selectedModelId, setSelectedModelId] = useState("qwen2.5-coder:14b");
  const [messagesByApp, setMessagesByApp] = useState<Record<string, ChatTurnMessage[]>>({});
  const [activeTurnId, setActiveTurnId] = useState<string | null>(null);
  const [pendingConsents, setPendingConsents] = useState<PendingConsentWire[]>([]);
  const [pickedComponent, setPickedComponent] = useState<PickedComponentAttachment | null>(null);

  // Cross-pane coordination
  const [runtimeError, setRuntimeError] = useState<string | null>(null);
  const [editorFocusTarget, setEditorFocusTarget] = useState<{ file: string; line: number } | null>(
    null,
  );
  const [externalSyncTick, setExternalSyncTick] = useState(0);
  const [timelineRefreshTick, setTimelineRefreshTick] = useState(0);
  const [logRefreshTick, setLogRefreshTick] = useState(0);
  const [activityEvents, setActivityEvents] = useState<DaemonEventWire[]>([]);
  const [pendingTerminalCommand, setPendingTerminalCommand] = useState<string | null>(null);

  const activeAppIdRef = useRef<string | null>(null);
  activeAppIdRef.current = activeAppId;

  useEffect(() => {
    document.documentElement.setAttribute("data-theme", theme);
  }, [theme]);

  const refreshApps = useCallback(async () => {
    const list = await transport.call("apps.list", {});
    setApps(list.apps);
    setActiveAppId((prev) => {
      if (prev && list.apps.some((a) => a.slug === prev || a.id === prev)) {
        return prev;
      }
      return list.apps[0]?.slug ?? null;
    });
    return list.apps;
  }, [transport]);

  const refreshModels = useCallback(async () => {
    const res = await transport.call("models.list", {});
    setModels(res.models);
    const firstAvailable = res.models.find((m) => m.available) ?? res.models[0];
    if (firstAvailable) {
      setSelectedProvider(firstAvailable.provider);
      setSelectedModelId(firstAvailable.id);
    }
  }, [transport]);

  const refreshConsents = useCallback(async () => {
    try {
      const res = await transport.call("consent.list", {});
      setPendingConsents(res.pending);
    } catch {
      // Non-fatal during startup
    }
  }, [transport]);

  const refreshActiveAppStatus = useCallback(
    async (targetAppId: string | null) => {
      if (!targetAppId) {
        setAppStatus(null);
        return;
      }
      try {
        const st = await transport.call("app.status", { app_id: targetAppId });
        setAppStatus(st);
      } catch {
        setAppStatus(null);
      }
    },
    [transport],
  );

  // Initial Studio bootstrap
  useEffect(() => {
    let mounted = true;
    (async () => {
      try {
        const [info, tplRes, loadedApps] = await Promise.all([
          transport.call("system.info", {}),
          transport.call("templates.list", {}),
          refreshApps(),
        ]);
        if (!mounted) return;
        setSysInfo(info);
        setTemplates(tplRes.templates);
        await Promise.all([refreshModels(), refreshConsents()]);
        if (mounted && loadedApps.length === 0) {
          setShowOnboarding(true);
        }
      } catch {
        // Allow UI shell to stay interactive even if daemon is still starting
      }
    })();
    return () => {
      mounted = false;
    };
  }, [refreshApps, refreshConsents, refreshModels, transport]);

  useEffect(() => {
    refreshActiveAppStatus(activeAppId).catch(() => {});
  }, [activeAppId, refreshActiveAppStatus]);

  // Listen for iframe runtime error `postMessage` (`/__jooy/inject.js`)
  useEffect(() => {
    const handler = (ev: MessageEvent) => {
      if (ev.data && typeof ev.data === "object" && ev.data.type === "jooy:runtime:error") {
        setRuntimeError(String(ev.data.message ?? "Unknown browser error"));
      }
    };
    window.addEventListener("message", handler);
    return () => window.removeEventListener("message", handler);
  }, []);

  // Subscribe to real-time `DaemonEventWire` stream (`M4-T02`, `M4-T05`, `M4-T08`)
  useEffect(() => {
    return transport.subscribeDaemonEvents((ev) => {
      setActivityEvents((prev) => [ev, ...prev].slice(0, 120));

      if (
        ev.event_type === "app.created" ||
        ev.event_type === "app.started" ||
        ev.event_type === "app.stopped" ||
        ev.event_type === "app.deleted"
      ) {
        refreshApps().catch(() => {});
        refreshActiveAppStatus(activeAppIdRef.current).catch(() => {});
      } else if (
        ev.event_type === "consent.requested" ||
        ev.event_type === "consent.resolved"
      ) {
        refreshConsents().catch(() => {});
      } else if (ev.event_type === "log.error") {
        setRuntimeError(ev.detail);
        setLogRefreshTick((n) => n + 1);
      } else if (ev.event_type === "log.append") {
        setLogRefreshTick((n) => n + 1);
      } else if (
        ev.event_type === "version.created" ||
        ev.event_type === "version.reverted" ||
        ev.event_type === "file.written"
      ) {
        setExternalSyncTick((n) => n + 1);
        setTimelineRefreshTick((n) => n + 1);
      } else if (ev.event_type === "turn.delta" && ev.app_id) {
        const appKey = ev.app_id;
        setMessagesByApp((prev) => {
          const list = prev[appKey] ?? [];
          const last = list[list.length - 1];
          if (last && last.role === "assistant" && last.streaming) {
            const updated = [...list];
            updated[updated.length - 1] = {
              ...last,
              text: last.text + ev.detail,
            };
            return { ...prev, [appKey]: updated };
          }
          return prev;
        });
      }
    });
  }, [refreshActiveAppStatus, refreshApps, refreshConsents, transport]);

  const handleStartApp = async (appId: string) => {
    setBusyAppId(appId);
    try {
      const st = await transport.call("app.run", {
        app_id: appId,
        wait_ready: true,
        profile: "sandbox",
        timeout_secs: 35,
      });
      if (appId === activeAppId) setAppStatus(st);
      await refreshApps();
    } finally {
      setBusyAppId(null);
    }
  };

  const handleStopApp = async (appId: string) => {
    setBusyAppId(appId);
    try {
      await transport.call("app.stop", { app_id: appId });
      if (appId === activeAppId) await refreshActiveAppStatus(appId);
      await refreshApps();
    } finally {
      setBusyAppId(null);
    }
  };

  const handleDeleteApp = async (appId: string) => {
    await transport.call("app.delete", { app_id: appId, purge: false });
    await refreshApps();
  };

  const handleCreateApp = async (opts: {
    name: string;
    slug?: string;
    template: string;
    storeName?: string;
    currency?: string;
  }) => {
    const created = await transport.call("app.create", {
      name: opts.name,
      slug: opts.slug ?? null,
      template: opts.template,
    });
    await refreshApps();
    setActiveAppId(created.slug);
    await handleStartApp(created.slug);
  };

  const handleImportApp = async (path: string, name?: string) => {
    const imported = await transport.call("app.import", {
      path,
      name: name ?? null,
    });
    await refreshApps();
    setActiveAppId(imported.slug);
  };

  const handleSendPrompt = async (prompt: string) => {
    if (!activeAppId) return;
    const appKey = activeAppId;
    const userMsgId = `u_${Date.now()}`;
    const assistantMsgId = `a_${Date.now()}`;

    setMessagesByApp((prev) => ({
      ...prev,
      [appKey]: [
        ...(prev[appKey] ?? []),
        { id: userMsgId, role: "user", mode: chatMode, text: prompt },
        {
          id: assistantMsgId,
          role: "assistant",
          mode: chatMode,
          text: "",
          streaming: true,
        },
      ],
    }));

    setActiveTurnId(assistantMsgId);
    try {
      const turn = await transport.call("chat.send", {
        app_id: appKey,
        prompt,
        mode: chatMode,
        provider: selectedProvider,
        model: selectedModelId,
        chat_id: null,
        wait: true,
      });

      setMessagesByApp((prev) => {
        const list = prev[appKey] ?? [];
        return {
          ...prev,
          [appKey]: list.map((m) =>
            m.id === assistantMsgId
              ? {
                  ...m,
                  streaming: false,
                  text: turn.summary || m.text || `回合状态：${turn.status}`,
                  commitSha: turn.commit_sha,
                  filesChanged: turn.files_changed,
                  toolCalls: turn.tool_calls,
                }
              : m,
          ),
        };
      });
      setExternalSyncTick((n) => n + 1);
      setTimelineRefreshTick((n) => n + 1);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      setMessagesByApp((prev) => {
        const list = prev[appKey] ?? [];
        return {
          ...prev,
          [appKey]: list.map((m) =>
            m.id === assistantMsgId
              ? { ...m, streaming: false, text: `请求失败：${msg}` }
              : m,
          ),
        };
      });
    } finally {
      setActiveTurnId(null);
    }
  };

  const handleCancelTurn = async (turnId: string) => {
    await transport.call("turn.cancel", { turn_id: turnId }).catch(() => {});
    setActiveTurnId(null);
  };

  const handleRespondConsent = async (requestId: string, scope: ConsentDecisionScope) => {
    await transport.call("consent.respond", { request_id: requestId, scope });
    await refreshConsents();
  };

  const activeAppObj =
    apps.find((a) => a.slug === activeAppId || a.id === activeAppId) ?? null;
  const activeMessages = activeAppId ? messagesByApp[activeAppId] ?? [] : [];

  return (
    <StudioTransportContext.Provider value={transport}>
      <div className="studio-shell">
        {/* Top Studio Toolbar */}
        <header className="studio-topbar">
          <div className="studio-brand">
            <span>Jooy Studio</span>
            <span className="studio-brand-badge">
              v{sysInfo?.version ?? "0.1.0"} · RPC {sysInfo?.protocol.major ?? 1}.
              {sysInfo?.protocol.minor ?? 2}
            </span>
            {activeAppObj && (
              <span className="pill pill-accent code-mono">{activeAppObj.slug}</span>
            )}
          </div>

          <nav className="studio-tabs" aria-label="主工作区视图切换">
            <button
              data-testid="stage-tab-preview"
              className={`studio-tab ${stageTab === "preview" ? "active" : ""}`}
              onClick={() => setStageTab("preview")}
            >
              实时预览 Preview
            </button>
            <button
              data-testid="stage-tab-editor"
              className={`studio-tab ${stageTab === "editor" ? "active" : ""}`}
              onClick={() => setStageTab("editor")}
            >
              代码与 Diff Code
            </button>
            <button
              data-testid="stage-tab-timeline"
              className={`studio-tab ${stageTab === "timeline" ? "active" : ""}`}
              onClick={() => setStageTab("timeline")}
            >
              版本与活动流 Timeline
            </button>
          </nav>

          <div style={{ display: "flex", alignItems: "center", gap: 7 }}>
            {pendingConsents.length > 0 && (
              <span className="pill pill-warn" data-testid="topbar-pending-consent-badge">
                待审批 ({pendingConsents.length})
              </span>
            )}
            <button
              className="btn btn-xs"
              data-testid="open-onboarding-btn"
              onClick={() => setShowOnboarding(true)}
            >
              首启向导
            </button>
            <button
              className="btn btn-xs"
              data-testid="open-settings-btn"
              onClick={() => setShowSettings(true)}
            >
              设置与诊断
            </button>
            <button
              className="btn btn-xs"
              aria-label="切换亮暗主题"
              onClick={() => setTheme((t) => (t === "dark" ? "light" : "dark"))}
            >
              {theme === "dark" ? "浅色" : "深色"}
            </button>
          </div>
        </header>

        {/* 3-Pane Studio Workbench */}
        <div className="studio-body">
          <AppsSidebar
            apps={apps}
            activeAppId={activeAppId}
            busyAppId={busyAppId}
            onSelectApp={setActiveAppId}
            onOpenCreateModal={() => setShowCreateModal(true)}
            onStartApp={handleStartApp}
            onStopApp={handleStopApp}
            onDeleteApp={handleDeleteApp}
          />

          <main className="studio-center-col">
            <div className="studio-main-stage">
              {stageTab === "preview" && (
                <PreviewPane
                  activeAppId={activeAppId}
                  appStatus={appStatus}
                  runtimeError={runtimeError}
                  onStartApp={async () => {
                    if (activeAppId) await handleStartApp(activeAppId);
                  }}
                  onDismissError={() => setRuntimeError(null)}
                  onAskAiToFixError={(errText) => {
                    setRuntimeError(null);
                    setChatMode("build");
                    handleSendPrompt(
                      `Fix this runtime error detected in preview:\n${errText}`,
                    );
                  }}
                  onComponentPicked={(picked) => setPickedComponent(picked)}
                />
              )}

              {stageTab === "editor" && (
                <EditorPane
                  activeAppId={activeAppId}
                  focusTarget={editorFocusTarget}
                  externalSyncTick={externalSyncTick}
                  onSavedFile={() => setTimelineRefreshTick((n) => n + 1)}
                />
              )}

              {stageTab === "timeline" && (
                <TimelinePane
                  activeAppId={activeAppId}
                  activityEvents={activityEvents}
                  refreshTick={timelineRefreshTick}
                  onVersionChanged={async () => {
                    setExternalSyncTick((n) => n + 1);
                    await refreshActiveAppStatus(activeAppId);
                  }}
                />
              )}
            </div>

            <BottomDrawer
              activeAppId={activeAppId}
              activeAppPath={activeAppObj?.path ?? null}
              appStatus={appStatus}
              logRefreshTick={logRefreshTick}
              pendingTerminalCommand={pendingTerminalCommand}
              onConsumedTerminalCommand={() => setPendingTerminalCommand(null)}
            />
          </main>

          <ChatPanel
            activeAppId={activeAppId}
            models={models}
            selectedProvider={selectedProvider}
            selectedModelId={selectedModelId}
            mode={chatMode}
            messages={activeMessages}
            activeTurnId={activeTurnId}
            pendingConsents={pendingConsents}
            pickedComponent={pickedComponent}
            onChangeMode={setChatMode}
            onChangeModel={(prov, mod) => {
              setSelectedProvider(prov);
              setSelectedModelId(mod);
            }}
            onClearPickedComponent={() => setPickedComponent(null)}
            onJumpToComponentSource={(file, line) => {
              setEditorFocusTarget({ file, line });
              setStageTab("editor");
            }}
            onSendPrompt={handleSendPrompt}
            onCancelTurn={handleCancelTurn}
            onRespondConsent={handleRespondConsent}
          />
        </div>

        {/* Modals */}
        {showOnboarding && (
          <OnboardingModal
            models={models}
            templates={templates}
            onModelsUpdated={refreshModels}
            onSelectModel={(prov, mod) => {
              setSelectedProvider(prov);
              setSelectedModelId(mod);
            }}
            onQuickCreateApp={async (name, template) => {
              await handleCreateApp({ name, template });
            }}
            onOpenTerminalLogin={(prov) =>
              setPendingTerminalCommand(`jooy agent login ${prov}`)
            }
            onClose={() => setShowOnboarding(false)}
          />
        )}

        {showCreateModal && (
          <CreateAppModal
            templates={templates}
            onCreateApp={handleCreateApp}
            onImportApp={handleImportApp}
            onClose={() => setShowCreateModal(false)}
          />
        )}

        {showSettings && (
          <SettingsModal
            activeAppId={activeAppId}
            models={models}
            onModelsUpdated={refreshModels}
            onClose={() => setShowSettings(false)}
          />
        )}
      </div>
    </StudioTransportContext.Provider>
  );
}
