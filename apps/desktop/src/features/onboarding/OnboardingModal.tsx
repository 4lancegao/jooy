import { useEffect, useState } from "react";
import type { DoctorResult, ModelInfoWire, TemplateSummary } from "../../generated/bindings";
import { useStudioTransport } from "../../lib/rpc";

export interface OnboardingModalProps {
  models: ModelInfoWire[];
  templates: TemplateSummary[];
  onModelsUpdated: () => Promise<void>;
  onSelectModel: (provider: string, modelId: string) => void;
  onQuickCreateApp: (name: string, template: string) => Promise<void>;
  onOpenTerminalLogin: (provider: string) => void;
  onClose: () => void;
}

const POPULAR_PROVIDERS = [
  "openrouter",
  "anthropic",
  "openai",
  "google",
  "deepseek",
  "groq",
  "mistral",
  "xai",
];

export function OnboardingModal({
  models,
  templates,
  onModelsUpdated,
  onSelectModel,
  onQuickCreateApp,
  onOpenTerminalLogin,
  onClose,
}: OnboardingModalProps) {
  const transport = useStudioTransport();
  const [step, setStep] = useState<1 | 2 | 3>(1);
  const [selectedProvider, setSelectedProvider] = useState("openrouter");
  const [apiKeyInput, setApiKeyInput] = useState("");
  const [keyStatus, setKeyStatus] = useState<string | null>(null);
  const [mcpStatus, setMcpStatus] = useState<string | null>(null);
  const [doctor, setDoctor] = useState<DoctorResult | null>(null);
  const [doctorBusy, setDoctorBusy] = useState(false);
  const [starterName, setStarterName] = useState("My First Store");
  const [starterTemplate, setStarterTemplate] = useState(
    templates[0]?.id ?? "react-vite-shadcn",
  );
  const [creating, setCreating] = useState(false);

  const localModels = models.filter(
    (m) => m.available && (m.source === "local-autodiscovery" || m.provider === "ollama" || m.provider === "lmstudio"),
  );

  useEffect(() => {
    let active = true;
    setDoctorBusy(true);
    transport
      .call("system.doctor", { fix: false })
      .then((res) => {
        if (active) setDoctor(res);
      })
      .catch(() => {})
      .finally(() => {
        if (active) setDoctorBusy(false);
      });
    return () => {
      active = false;
    };
  }, [transport]);

  const handleSaveKey = async () => {
    if (!apiKeyInput.trim()) return;
    const res = await transport.call("models.set_key", {
      provider: selectedProvider,
      api_key: apiKeyInput.trim(),
    });
    setApiKeyInput("");
    setKeyStatus(`已安全保存 ${res.provider} 密钥`);
    await onModelsUpdated();
  };

  const handleInstallMcp = async (
    client: "claude-code" | "cursor" | "codex" | "gemini" | "vscode",
  ) => {
    try {
      const report = await transport.installMcpClient(client, "user");
      setMcpStatus(`已写入 ${report.client} MCP 配置：${report.config_path}`);
    } catch (err) {
      setMcpStatus(`MCP 配置失败：${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const handleRunFix = async () => {
    setDoctorBusy(true);
    try {
      const fixed = await transport.call("system.doctor", { fix: true });
      setDoctor(fixed);
    } finally {
      setDoctorBusy(false);
    }
  };

  const handleLaunchFirstApp = async () => {
    setCreating(true);
    try {
      await onQuickCreateApp(starterName.trim() || "My First App", starterTemplate);
      onClose();
    } finally {
      setCreating(false);
    }
  };

  const healthyCount = doctor ? doctor.checks.filter((c) => c.status === "ok").length : 0;
  const totalChecks = doctor ? Math.max(1, doctor.checks.length) : 1;
  const progressPct = doctor ? Math.round((healthyCount / totalChecks) * 100) : 45;

  return (
    <div className="modal-backdrop" data-testid="onboarding-modal">
      <div className="modal-card">
        <div className="modal-header">
          <div>
            <strong style={{ fontSize: 15 }}>欢迎使用 Jooy · 60 秒零配置向导</strong>
            <div style={{ color: "var(--text-secondary)", fontSize: 12, marginTop: 2 }}>
              第 {step} / 3 步 · 开源本地优先 AI 应用工作台
            </div>
          </div>
          <button className="btn btn-xs" onClick={onClose} aria-label="跳过向导">
            跳过并进入工作台
          </button>
        </div>

        <div className="modal-body">
          {step === 1 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
              {localModels.length > 0 && (
                <div
                  data-testid="onboarding-local-models"
                  style={{
                    padding: 12,
                    borderRadius: 8,
                    border: "1px solid var(--success)",
                    background: "var(--success-soft)",
                    display: "flex",
                    alignItems: "center",
                    justifyContent: "space-between",
                    gap: 10,
                  }}
                >
                  <div>
                    <div style={{ fontWeight: 700, color: "var(--success)" }}>
                      已发现本机在线模型（零配置即刻可用）
                    </div>
                    <div style={{ fontSize: 12, marginTop: 3 }}>
                      {localModels.map((m) => `${m.provider}/${m.id}`).join(" · ")}
                    </div>
                  </div>
                  <button
                    className="btn btn-primary"
                    data-testid="enable-local-model-btn"
                    onClick={() => {
                      const first = localModels[0]!;
                      onSelectModel(first.provider, first.id);
                      setStep(2);
                    }}
                  >
                    一键启用本地模型
                  </button>
                </div>
              )}

              <div
                style={{
                  padding: 12,
                  borderRadius: 8,
                  border: "1px solid var(--border-subtle)",
                  background: "var(--bg-elevated)",
                }}
              >
                <div style={{ fontWeight: 600, marginBottom: 8 }}>
                  方式 A：配置任意云端模型 API Key（20+ BYOK 开放接入）
                </div>
                <div style={{ display: "flex", gap: 8 }}>
                  <select
                    aria-label="选择云端模型提供商"
                    className="select"
                    value={selectedProvider}
                    onChange={(e) => setSelectedProvider(e.target.value)}
                  >
                    {POPULAR_PROVIDERS.map((p) => (
                      <option key={p} value={p}>
                        {p}
                      </option>
                    ))}
                  </select>
                  <input
                    aria-label="输入 API Key"
                    className="input"
                    type="password"
                    style={{ flex: 1 }}
                    placeholder="sk-...（安全存入本地系统钥匙串 / 加密保险箱）"
                    value={apiKeyInput}
                    onChange={(e) => setApiKeyInput(e.target.value)}
                  />
                  <button className="btn btn-primary" onClick={handleSaveKey}>
                    保存密钥
                  </button>
                  <button
                    className="btn"
                    onClick={() => {
                      onOpenTerminalLogin(selectedProvider);
                      onClose();
                    }}
                  >
                    订阅账号登录
                  </button>
                </div>
                {keyStatus && (
                  <div style={{ color: "var(--success)", fontSize: 12, marginTop: 6 }}>
                    {keyStatus}
                  </div>
                )}
              </div>

              <div
                style={{
                  padding: 12,
                  borderRadius: 8,
                  border: "1px solid var(--border-subtle)",
                  background: "var(--bg-elevated)",
                }}
              >
                <div style={{ fontWeight: 600, marginBottom: 6 }}>
                  方式 B：不配内置模型，一键接入外部编程 Agent（MCP）
                </div>
                <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
                  <button
                    className="btn"
                    data-testid="onboarding-mcp-claude-code"
                    onClick={() => handleInstallMcp("claude-code")}
                  >
                    一键接入 Claude Code MCP
                  </button>
                  <button className="btn" onClick={() => handleInstallMcp("cursor")}>
                    一键接入 Cursor MCP
                  </button>
                  <button className="btn" onClick={() => handleInstallMcp("codex")}>
                    一键接入 Codex MCP
                  </button>
                  <button className="btn" onClick={() => handleInstallMcp("vscode")}>
                    一键接入 VS Code MCP
                  </button>
                </div>
                {mcpStatus && (
                  <div
                    data-testid="onboarding-mcp-status"
                    style={{ color: "var(--accent)", fontSize: 12, marginTop: 8 }}
                  >
                    {mcpStatus}
                  </div>
                )}
              </div>

              <div style={{ display: "flex", justifyContent: "flex-end" }}>
                <button className="btn btn-primary" onClick={() => setStep(2)}>
                  下一步：运行时就绪检查
                </button>
              </div>
            </div>
          )}

          {step === 2 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div style={{ fontWeight: 600 }}>托管 Node 22 LTS 与跨平台环境自检进度</div>
              <div
                style={{
                  height: 10,
                  borderRadius: 999,
                  background: "var(--bg-elevated)",
                  overflow: "hidden",
                }}
              >
                <div
                  data-testid="runtime-readiness-bar"
                  style={{
                    width: `${progressPct}%`,
                    height: "100%",
                    background: "var(--success)",
                    transition: "width 200ms ease",
                  }}
                />
              </div>
              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                {(doctor?.checks ?? []).map((chk) => (
                  <div
                    key={chk.name}
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      padding: "6px 10px",
                      borderRadius: 6,
                      background: "var(--bg-elevated)",
                    }}
                  >
                    <span>{chk.name}</span>
                    <span className="code-mono" style={{ color: "var(--text-secondary)" }}>
                      [{chk.status}] {chk.detail}
                    </span>
                  </div>
                ))}
              </div>
              <div style={{ display: "flex", justifyContent: "space-between", marginTop: 6 }}>
                <button className="btn" onClick={() => setStep(1)}>
                  上一步
                </button>
                <div style={{ display: "flex", gap: 8 }}>
                  <button className="btn" disabled={doctorBusy} onClick={handleRunFix}>
                    {doctorBusy ? "正在自检..." : "自动初始化 / 自愈运行时"}
                  </button>
                  <button className="btn btn-primary" onClick={() => setStep(3)}>
                    下一步：创建首个应用
                  </button>
                </div>
              </div>
            </div>
          )}

          {step === 3 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div style={{ fontWeight: 600 }}>第 3 步：一键创建并预览首个应用</div>
              <div style={{ display: "flex", gap: 8 }}>
                <input
                  aria-label="首个应用名称"
                  className="input"
                  style={{ flex: 1 }}
                  value={starterName}
                  onChange={(e) => setStarterName(e.target.value)}
                />
                <select
                  aria-label="首个应用模板"
                  className="select"
                  value={starterTemplate}
                  onChange={(e) => setStarterTemplate(e.target.value)}
                >
                  {(templates.length > 0
                    ? templates
                    : [
                        {
                          id: "react-vite-shadcn",
                          name: "React + Vite + Tailwind",
                          domain: "general",
                          description: "",
                        },
                      ]
                  ).map((t) => (
                    <option key={t.id} value={t.id}>
                      {t.name} ({t.id})
                    </option>
                  ))}
                </select>
              </div>
              <div style={{ display: "flex", justifyContent: "space-between", marginTop: 8 }}>
                <button className="btn" onClick={() => setStep(2)}>
                  上一步
                </button>
                <button
                  className="btn btn-primary"
                  data-testid="onboarding-launch-btn"
                  disabled={creating}
                  onClick={handleLaunchFirstApp}
                >
                  {creating ? "正在创建并启动预览..." : "立即创建并打开工作台"}
                </button>
              </div>
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
