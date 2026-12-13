import { useEffect, useState } from "react";
import type {
  ChatMode,
  ConsentDecisionScope,
  ModelInfoWire,
  PendingConsentWire,
  TurnToolCallWire,
} from "../../generated/bindings";
import type { PickedComponentAttachment } from "../preview/PreviewPane";

export interface ChatTurnMessage {
  id: string;
  role: "user" | "assistant";
  mode: ChatMode;
  text: string;
  streaming?: boolean;
  commitSha?: string | null;
  filesChanged?: string[];
  toolCalls?: TurnToolCallWire[];
}

export interface ChatPanelProps {
  activeAppId: string | null;
  models: ModelInfoWire[];
  selectedProvider: string;
  selectedModelId: string;
  mode: ChatMode;
  messages: ChatTurnMessage[];
  activeTurnId: string | null;
  pendingConsents: PendingConsentWire[];
  pickedComponent: PickedComponentAttachment | null;
  onChangeMode: (mode: ChatMode) => void;
  onChangeModel: (provider: string, modelId: string) => void;
  onClearPickedComponent: () => void;
  onJumpToComponentSource: (file: string, line: number) => void;
  onSendPrompt: (prompt: string) => Promise<void>;
  onCancelTurn: (turnId: string) => Promise<void>;
  onRespondConsent: (requestId: string, scope: ConsentDecisionScope) => Promise<void>;
}

export function ChatPanel({
  activeAppId,
  models,
  selectedProvider,
  selectedModelId,
  mode,
  messages,
  activeTurnId,
  pendingConsents,
  pickedComponent,
  onChangeMode,
  onChangeModel,
  onClearPickedComponent,
  onJumpToComponentSource,
  onSendPrompt,
  onCancelTurn,
  onRespondConsent,
}: ChatPanelProps) {
  const [input, setInput] = useState("");
  const [attachedImageName, setAttachedImageName] = useState<string | null>(null);
  const [expandedTools, setExpandedTools] = useState<Set<string>>(() => new Set());
  const [nowMs, setNowMs] = useState(() => Date.now());

  useEffect(() => {
    if (pendingConsents.length === 0) return;
    const timer = setInterval(() => setNowMs(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [pendingConsents.length]);

  const toggleToolExpand = (msgId: string) => {
    setExpandedTools((prev) => {
      const next = new Set(prev);
      if (next.has(msgId)) next.delete(msgId);
      else next.add(msgId);
      return next;
    });
  };

  const handleSubmit = async () => {
    if (!input.trim() || !activeAppId) return;
    const segments: string[] = [];
    if (pickedComponent) {
      const s = pickedComponent.selection;
      segments.push(
        `[Selected UI Component: <${s.tag ?? "element"}> at ${s.file}:${s.line}:${s.column}${
          s.snippet ? ` ("${s.snippet}")` : ""
        }]`,
      );
    }
    if (attachedImageName) {
      segments.push(`[Reference Image: ${attachedImageName}]`);
    }
    segments.push(input.trim());

    const composed = segments.join("\n");
    setInput("");
    setAttachedImageName(null);
    onClearPickedComponent();
    await onSendPrompt(composed);
  };

  const selectableModels =
    models.filter((m) => m.available).length > 0
      ? models.filter((m) => m.available)
      : models.slice(0, 12);

  return (
    <aside className="studio-chat-col" aria-label="AI 编码助手与审批面板">
      {/* Header: Mode switcher + Model dropdown */}
      <div
        style={{
          padding: "8px 10px",
          borderBottom: "1px solid var(--border-subtle)",
          display: "flex",
          flexDirection: "column",
          gap: 7,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <strong style={{ fontSize: 12.5 }}>内置 pi 助手（全模型开放）</strong>
          <div style={{ display: "flex", gap: 4 }}>
            {(["build", "ask", "plan"] as ChatMode[]).map((m) => (
              <button
                key={m}
                data-testid={`chat-mode-${m}`}
                className={`btn btn-xs ${mode === m ? "btn-primary" : ""}`}
                onClick={() => onChangeMode(m)}
              >
                {m === "build" ? "Build" : m === "ask" ? "Ask 只读" : "Plan 规划"}
              </button>
            ))}
          </div>
        </div>

        <select
          aria-label="选择对话模型"
          className="select"
          value={`${selectedProvider}::${selectedModelId}`}
          onChange={(e) => {
            const [prov, mod] = e.target.value.split("::");
            if (prov && mod) onChangeModel(prov, mod);
          }}
        >
          {selectableModels.map((m) => (
            <option key={`${m.provider}::${m.id}`} value={`${m.provider}::${m.id}`}>
              [{m.provider}] {m.display_name || m.id} ({m.source})
            </option>
          ))}
          {selectableModels.length === 0 && (
            <option value={`${selectedProvider}::${selectedModelId}`}>
              [{selectedProvider}] {selectedModelId}
            </option>
          )}
        </select>
      </div>

      {/* Inline ConsentBroker Approval Cards (`M4-T05` / `TS-GUI-04`) */}
      {pendingConsents.length > 0 && (
        <div
          data-testid="consent-approval-drawer"
          style={{
            padding: 10,
            borderBottom: "1px solid var(--warning)",
            background: "var(--warning-soft)",
            display: "flex",
            flexDirection: "column",
            gap: 8,
          }}
        >
          {pendingConsents.map((req) => {
            const elapsedSec = req.created_at_ms
              ? Math.max(0, Math.floor((nowMs - req.created_at_ms) / 1000))
              : 0;
            const remainingSec = Math.max(0, 120 - elapsedSec);
            const isXLive = req.risk === "X-live";

            return (
              <div
                key={req.request_id}
                data-testid={`consent-card-${req.request_id}`}
                style={{
                  padding: 9,
                  borderRadius: 8,
                  background: "var(--bg-panel)",
                  border: "1px solid var(--warning)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                  <span className={`pill ${isXLive ? "pill-danger" : "pill-warn"}`}>
                    权限审批 · {req.risk} ({req.profile})
                  </span>
                  <span className="code-mono" style={{ fontSize: 11, color: "var(--text-secondary)" }}>
                    剩余 {remainingSec}s
                  </span>
                </div>
                <div style={{ fontWeight: 600, fontSize: 12 }}>
                  {req.client_name} 请求执行 <span className="code-mono">{req.tool_name}</span>
                </div>
                <div
                  className="code-mono"
                  style={{ fontSize: 11, color: "var(--text-secondary)", wordBreak: "break-word" }}
                >
                  {req.summary}
                </div>
                <div style={{ display: "flex", flexWrap: "wrap", gap: 5 }}>
                  <button
                    className="btn btn-xs btn-primary"
                    data-testid={`consent-allow-once-${req.request_id}`}
                    onClick={() => onRespondConsent(req.request_id, "allow_once")}
                  >
                    允许一次
                  </button>
                  <button
                    className="btn btn-xs"
                    disabled={isXLive}
                    title={isXLive ? "X-live 生产级操作强制每次人工审批" : undefined}
                    onClick={() => onRespondConsent(req.request_id, "allow_session")}
                  >
                    本会话允许
                  </button>
                  <button
                    className="btn btn-xs"
                    disabled={isXLive}
                    onClick={() => onRespondConsent(req.request_id, "allow_always")}
                  >
                    始终允许
                  </button>
                  <button
                    className="btn btn-xs btn-danger"
                    data-testid={`consent-deny-${req.request_id}`}
                    onClick={() => onRespondConsent(req.request_id, "deny")}
                  >
                    拒绝
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      )}

      {/* Streaming Message History */}
      <div
        data-testid="chat-messages-list"
        style={{
          flex: 1,
          overflowY: "auto",
          padding: 10,
          display: "flex",
          flexDirection: "column",
          gap: 10,
        }}
      >
        {messages.length === 0 && (
          <div style={{ color: "var(--text-muted)", fontSize: 12, padding: 8 }}>
            描述你想构建或修改的功能，或点击预览顶部的「点选组件」直接指哪改哪。外部 Agent（Claude Code / Cursor）也可同时通过 MCP 协同操作。
          </div>
        )}

        {messages.map((m) => {
          const toolsOpen = expandedTools.has(m.id);
          return (
            <div
              key={m.id}
              data-testid={`chat-msg-${m.role}`}
              style={{
                padding: "9px 11px",
                borderRadius: 8,
                background: m.role === "user" ? "var(--accent-soft)" : "var(--bg-elevated)",
                border: "1px solid var(--border-subtle)",
                display: "flex",
                flexDirection: "column",
                gap: 6,
              }}
            >
              <div style={{ display: "flex", justifyContent: "space-between", fontSize: 11, color: "var(--text-secondary)" }}>
                <span>{m.role === "user" ? "你" : "pi Agent"} · {m.mode}</span>
                {m.streaming && <span className="pill pill-accent">生成中...</span>}
              </div>

              <div style={{ whiteSpace: "pre-wrap", lineHeight: 1.5 }}>{m.text}</div>

              {m.toolCalls && m.toolCalls.length > 0 && (
                <div>
                  <button
                    className="btn btn-xs"
                    data-testid={`toggle-tools-${m.id}`}
                    onClick={() => toggleToolExpand(m.id)}
                  >
                    {toolsOpen ? "收起工具记录" : `查看 ${m.toolCalls.length} 项工具调用`}
                  </button>
                  {toolsOpen && (
                    <div style={{ marginTop: 6, display: "flex", flexDirection: "column", gap: 4 }}>
                      {m.toolCalls.map((tc, i) => (
                        <div
                          key={`${tc.tool_name}-${i}`}
                          className="code-mono"
                          style={{
                            padding: "4px 7px",
                            borderRadius: 5,
                            background: "var(--bg-panel)",
                            fontSize: 11,
                          }}
                        >
                          [{tc.status}] {tc.tool_name} — {tc.summary}
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              )}

              {m.filesChanged && m.filesChanged.length > 0 && (
                <div style={{ display: "flex", flexWrap: "wrap", gap: 4 }}>
                  {m.filesChanged.map((f) => (
                    <span key={f} className="pill pill-accent code-mono">
                      {f}
                    </span>
                  ))}
                </div>
              )}

              {m.commitSha && (
                <div className="code-mono" style={{ fontSize: 11, color: "var(--success)" }}>
                  版本已提交：{m.commitSha.slice(0, 8)}
                </div>
              )}
            </div>
          );
        })}
      </div>

      {/* Composer with Picked Component Source Chip & Drag-Drop Reference Image */}
      <div
        onDragOver={(e) => e.preventDefault()}
        onDrop={(e) => {
          e.preventDefault();
          const file = e.dataTransfer.files?.[0];
          if (file) setAttachedImageName(file.name);
        }}
        style={{
          padding: 10,
          borderTop: "1px solid var(--border-subtle)",
          display: "flex",
          flexDirection: "column",
          gap: 7,
        }}
      >
        {pickedComponent && (
          <div
            data-testid="chat-picked-component-chip"
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 8,
              padding: "6px 8px",
              borderRadius: 7,
              background: "var(--bg-elevated)",
              border: "1px solid var(--accent)",
            }}
          >
            <div
              style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer", minWidth: 0 }}
              onClick={() =>
                onJumpToComponentSource(
                  pickedComponent.selection.file,
                  pickedComponent.selection.line,
                )
              }
            >
              {pickedComponent.cropDataUrl && (
                <img
                  src={pickedComponent.cropDataUrl}
                  alt="组件局部裁剪图"
                  style={{ width: 64, height: 24, borderRadius: 4, objectFit: "cover" }}
                />
              )}
              <span
                className="code-mono"
                style={{
                  fontSize: 11,
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                &lt;{pickedComponent.selection.tag ?? "el"}&gt; {pickedComponent.selection.file}:
                {pickedComponent.selection.line}
              </span>
            </div>
            <button
              className="btn btn-xs"
              aria-label="移除点选组件"
              onClick={onClearPickedComponent}
            >
              ×
            </button>
          </div>
        )}

        {attachedImageName && (
          <div className="pill pill-accent" style={{ alignSelf: "flex-start" }}>
            参考图：{attachedImageName}
            <button
              className="btn btn-xs"
              onClick={() => setAttachedImageName(null)}
              style={{ marginLeft: 4 }}
            >
              ×
            </button>
          </div>
        )}

        <textarea
          aria-label="对话输入框"
          data-testid="chat-prompt-input"
          className="textarea"
          rows={3}
          disabled={!activeAppId}
          placeholder={
            activeAppId
              ? "输入修改需求（可拖拽上传参考图，Ctrl/Cmd+Enter 发送）..."
              : "请先选择或创建应用"
          }
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
              e.preventDefault();
              handleSubmit();
            }
          }}
        />

        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
          <label className="btn btn-xs" style={{ cursor: "pointer" }}>
            上传参考图
            <input
              type="file"
              accept="image/*"
              style={{ display: "none" }}
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) setAttachedImageName(f.name);
              }}
            />
          </label>

          {activeTurnId ? (
            <button
              className="btn btn-danger"
              data-testid="cancel-turn-btn"
              onClick={() => onCancelTurn(activeTurnId)}
            >
              中止生成
            </button>
          ) : (
            <button
              className="btn btn-primary"
              data-testid="send-chat-btn"
              disabled={!activeAppId || !input.trim()}
              onClick={handleSubmit}
            >
              发送 ({mode})
            </button>
          )}
        </div>
      </div>
    </aside>
  );
}
