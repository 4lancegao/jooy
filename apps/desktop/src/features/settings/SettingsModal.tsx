import { useEffect, useState } from "react";
import type {
  DoctorResult,
  EnvProfile,
  EnvVarSchemaItem,
  ModelInfoWire,
  PolicyDecision,
  PolicyRuleWire,
} from "../../generated/bindings";
import { useStudioTransport } from "../../lib/rpc";

export interface SettingsModalProps {
  activeAppId: string | null;
  models: ModelInfoWire[];
  onModelsUpdated: () => Promise<void>;
  onClose: () => void;
}

type SettingsTab = "models" | "env" | "mcp_policy" | "doctor";

const BYOK_PROVIDERS = [
  "openrouter",
  "anthropic",
  "openai",
  "google",
  "deepseek",
  "xai",
  "groq",
  "mistral",
  "together",
  "fireworks",
  "cerebras",
  "cohere",
  "qwen",
  "moonshot",
  "zhipu",
  "siliconflow",
];

export function SettingsModal({
  activeAppId,
  models,
  onModelsUpdated,
  onClose,
}: SettingsModalProps) {
  const transport = useStudioTransport();
  const [tab, setTab] = useState<SettingsTab>("models");

  // Models & Vault state
  const [provider, setProvider] = useState("anthropic");
  const [apiKey, setApiKey] = useState("");
  const [vaultPassphrase, setVaultPassphrase] = useState("");
  const [modelNotice, setModelNotice] = useState<string | null>(null);

  // App Environment (`sandbox` / `live`) state
  const [envProfile, setEnvProfile] = useState<EnvProfile>("sandbox");
  const [envVars, setEnvVars] = useState<EnvVarSchemaItem[]>([]);
  const [envKey, setEnvKey] = useState("");
  const [envVal, setEnvVal] = useState("");
  const [envNotice, setEnvNotice] = useState<string | null>(null);

  // MCP & Policy Matrix state
  const [policyRules, setPolicyRules] = useState<PolicyRuleWire[]>([]);
  const [polClient, setPolClient] = useState("claude-code");
  const [polTool, setPolTool] = useState("version.revert");
  const [polProfile, setPolProfile] = useState<EnvProfile>("sandbox");
  const [polDecision, setPolDecision] = useState<PolicyDecision>("allow");
  const [mcpNotice, setMcpNotice] = useState<string | null>(null);

  // Doctor state
  const [doctor, setDoctor] = useState<DoctorResult | null>(null);
  const [doctorLoading, setDoctorLoading] = useState(false);

  const configuredProviders = new Set(
    models.filter((m) => m.available).map((m) => m.provider),
  );

  useEffect(() => {
    if (tab === "env" && activeAppId) {
      transport
        .call("env.schema", { app_id: activeAppId, profile: envProfile })
        .then((res) => setEnvVars(res.variables))
        .catch(() => setEnvVars([]));
    } else if (tab === "mcp_policy") {
      transport
        .call("policy.list", {})
        .then((res) => setPolicyRules(res.rules))
        .catch(() => {});
    } else if (tab === "doctor") {
      setDoctorLoading(true);
      transport
        .call("system.doctor", { fix: false })
        .then(setDoctor)
        .catch(() => {})
        .finally(() => setDoctorLoading(false));
    }
  }, [tab, activeAppId, envProfile, transport]);

  const handleSaveProviderKey = async () => {
    if (!apiKey.trim()) return;
    const saved = await transport.call("models.set_key", {
      provider,
      api_key: apiKey.trim(),
    });
    // Clear input immediately so secret value is NEVER echoed in DOM (`TS-GUI-07`)!
    setApiKey("");
    setModelNotice(`已保存 ${saved.provider} 密钥（已脱敏保护：••••••••）`);
    await onModelsUpdated();
  };

  const handleUnlockVault = async () => {
    if (!vaultPassphrase.trim()) return;
    const res = await transport.call("vault.unlock", { passphrase: vaultPassphrase });
    setVaultPassphrase("");
    setModelNotice(res.unlocked ? "加密保险箱已解锁至守护进程内存" : "保险箱解锁失败");
  };

  const handleSaveEnvSecret = async () => {
    if (!activeAppId || !envKey.trim() || !envVal.trim()) return;
    try {
      await transport.call("env.set_secret", {
        app_id: activeAppId,
        key: envKey.trim(),
        value: envVal.trim(),
        profile: envProfile,
      });
      setEnvVal("");
      setEnvNotice(`已写入 [${envProfile}] ${envKey.trim()}（已脱敏）`);
      const refreshed = await transport.call("env.schema", {
        app_id: activeAppId,
        profile: envProfile,
      });
      setEnvVars(refreshed.variables);
    } catch (err) {
      setEnvNotice(`保存拒绝：${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const handleAddPolicyRule = async () => {
    const res = await transport.call("policy.set", {
      role: "mcp",
      client_name: polClient.trim() || "*",
      tool_name: polTool.trim(),
      profile: polProfile,
      decision: polDecision,
    });
    setMcpNotice(`策略已生效（实际决策：${res.effective_decision}）`);
    const list = await transport.call("policy.list", {});
    setPolicyRules(list.rules);
  };

  const handleResetPolicies = async () => {
    const res = await transport.call("policy.reset", {});
    setMcpNotice(`已重置 ${res.removed_rules} 条自定义授权策略`);
    setPolicyRules([]);
  };

  const handleRunDoctor = async (fix: boolean) => {
    setDoctorLoading(true);
    try {
      const res = await transport.call("system.doctor", { fix });
      setDoctor(res);
    } finally {
      setDoctorLoading(false);
    }
  };

  return (
    <div className="modal-backdrop" data-testid="settings-modal">
      <div className="modal-card">
        <div className="modal-header">
          <div style={{ display: "flex", gap: 6 }}>
            <button
              className={`btn btn-xs ${tab === "models" ? "btn-primary" : ""}`}
              onClick={() => setTab("models")}
            >
              模型与密钥保险箱
            </button>
            <button
              className={`btn btn-xs ${tab === "env" ? "btn-primary" : ""}`}
              data-testid="settings-tab-env"
              onClick={() => setTab("env")}
            >
              环境变量 (Sandbox / Live)
            </button>
            <button
              className={`btn btn-xs ${tab === "mcp_policy" ? "btn-primary" : ""}`}
              data-testid="settings-tab-mcp"
              onClick={() => setTab("mcp_policy")}
            >
              MCP 与授权策略
            </button>
            <button
              className={`btn btn-xs ${tab === "doctor" ? "btn-primary" : ""}`}
              data-testid="settings-tab-doctor"
              onClick={() => setTab("doctor")}
            >
              健康诊断 (Doctor)
            </button>
          </div>
          <button className="btn btn-xs" onClick={onClose}>
            关闭
          </button>
        </div>

        <div className="modal-body">
          {tab === "models" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div style={{ fontWeight: 600 }}>BYOK 云端模型密钥管理（回显严格打码）</div>
              <div style={{ display: "flex", gap: 8 }}>
                <select
                  aria-label="设置模型提供商"
                  className="select"
                  value={provider}
                  onChange={(e) => setProvider(e.target.value)}
                >
                  {BYOK_PROVIDERS.map((p) => (
                    <option key={p} value={p}>
                      {p} {configuredProviders.has(p) ? "（已配置 ••••••••）" : ""}
                    </option>
                  ))}
                </select>
                <input
                  aria-label="设置提供商 API Key"
                  className="input"
                  type="password"
                  style={{ flex: 1 }}
                  placeholder="输入新 API Key..."
                  value={apiKey}
                  onChange={(e) => setApiKey(e.target.value)}
                />
                <button
                  className="btn btn-primary"
                  data-testid="save-provider-key-btn"
                  onClick={handleSaveProviderKey}
                >
                  保存密钥
                </button>
              </div>

              <div style={{ display: "flex", flexWrap: "wrap", gap: 6 }}>
                {Array.from(configuredProviders).map((p) => (
                  <span key={p} className="pill pill-running" data-testid={`configured-provider-${p}`}>
                    {p}: ••••••••
                  </span>
                ))}
              </div>

              <div
                style={{
                  padding: 10,
                  borderRadius: 8,
                  border: "1px solid var(--border-subtle)",
                  background: "var(--bg-elevated)",
                  display: "flex",
                  gap: 8,
                  alignItems: "center",
                }}
              >
                <span style={{ fontSize: 12 }}>无钥匙串环境加密保险箱解锁：</span>
                <input
                  aria-label="保险箱口令"
                  className="input"
                  type="password"
                  style={{ flex: 1 }}
                  placeholder="输入 vault.enc 解锁口令"
                  value={vaultPassphrase}
                  onChange={(e) => setVaultPassphrase(e.target.value)}
                />
                <button className="btn" onClick={handleUnlockVault}>
                  解锁保险箱
                </button>
              </div>
              {modelNotice && (
                <div data-testid="settings-model-notice" style={{ color: "var(--success)" }}>
                  {modelNotice}
                </div>
              )}
            </div>
          )}

          {tab === "env" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
                <strong>
                  应用环境档案：{activeAppId ?? "（请先在左侧选择应用）"}
                </strong>
                <div style={{ display: "flex", gap: 6 }}>
                  <button
                    className={`btn btn-xs ${envProfile === "sandbox" ? "btn-primary" : ""}`}
                    onClick={() => setEnvProfile("sandbox")}
                  >
                    Sandbox（开发沙箱）
                  </button>
                  <button
                    className={`btn btn-xs ${envProfile === "live" ? "btn-danger" : ""}`}
                    onClick={() => setEnvProfile("live")}
                  >
                    Live（生产隔离）
                  </button>
                </div>
              </div>

              <div style={{ display: "flex", gap: 8 }}>
                <input
                  aria-label="环境变量名"
                  className="input code-mono"
                  placeholder="STRIPE_SECRET_KEY"
                  value={envKey}
                  onChange={(e) => setEnvKey(e.target.value)}
                />
                <input
                  aria-label="环境变量值"
                  className="input code-mono"
                  type="password"
                  style={{ flex: 1 }}
                  placeholder={
                    envProfile === "sandbox" ? "sk_test_...（禁止误填 sk_live_）" : "sk_live_..."
                  }
                  value={envVal}
                  onChange={(e) => setEnvVal(e.target.value)}
                />
                <button
                  className="btn btn-primary"
                  data-testid="save-env-secret-btn"
                  disabled={!activeAppId}
                  onClick={handleSaveEnvSecret}
                >
                  写入变量
                </button>
              </div>

              {envNotice && (
                <div data-testid="settings-env-notice" style={{ color: "var(--accent)" }}>
                  {envNotice}
                </div>
              )}

              <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
                {envVars.map((v) => (
                  <div
                    key={v.key}
                    style={{
                      display: "flex",
                      justifyContent: "space-between",
                      padding: "7px 10px",
                      borderRadius: 6,
                      background: "var(--bg-elevated)",
                    }}
                  >
                    <span className="code-mono">
                      {v.key} {v.required ? "*" : ""}
                    </span>
                    <span className={`pill ${v.is_configured ? "pill-running" : "pill-warn"}`}>
                      {v.is_configured ? "已配置 (••••••••)" : "未配置"}
                    </span>
                  </div>
                ))}
              </div>
            </div>
          )}

          {tab === "mcp_policy" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
              <div style={{ display: "flex", flexWrap: "wrap", gap: 8 }}>
                {(["claude-code", "cursor", "codex", "gemini", "vscode"] as const).map((c) => (
                  <button
                    key={c}
                    className="btn btn-xs"
                    onClick={async () => {
                      const r = await transport.installMcpClient(c, "user");
                      setMcpNotice(`已配置 ${r.client}: ${r.config_path}`);
                    }}
                  >
                    安装到 {c}
                  </button>
                ))}
                <button
                  className="btn btn-xs btn-primary"
                  onClick={async () => {
                    const r = await transport.installCliToPath();
                    setMcpNotice(`已拷贝实体 CLI 至 ${r.installed_path}`);
                  }}
                >
                  安装 jooy CLI 到 PATH
                </button>
              </div>

              <div style={{ fontWeight: 600 }}>分级权限策略矩阵（X-live 强制上限为 Ask）</div>
              <div style={{ display: "flex", gap: 6 }}>
                <input
                  aria-label="策略客户端名"
                  className="input"
                  value={polClient}
                  onChange={(e) => setPolClient(e.target.value)}
                  placeholder="claude-code"
                />
                <input
                  aria-label="策略工具名"
                  className="input code-mono"
                  value={polTool}
                  onChange={(e) => setPolTool(e.target.value)}
                  placeholder="version.revert"
                />
                <select
                  aria-label="策略环境档案"
                  className="select"
                  value={polProfile}
                  onChange={(e) => setPolProfile(e.target.value as EnvProfile)}
                >
                  <option value="sandbox">sandbox</option>
                  <option value="live">live</option>
                </select>
                <select
                  aria-label="策略决策"
                  className="select"
                  value={polDecision}
                  onChange={(e) => setPolDecision(e.target.value as PolicyDecision)}
                >
                  <option value="allow">allow</option>
                  <option value="ask">ask</option>
                  <option value="deny">deny</option>
                </select>
                <button className="btn btn-primary" onClick={handleAddPolicyRule}>
                  保存规则
                </button>
                <button className="btn btn-danger" onClick={handleResetPolicies}>
                  重置
                </button>
              </div>

              {mcpNotice && <div style={{ color: "var(--accent)" }}>{mcpNotice}</div>}

              <div style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                {policyRules.map((r, idx) => (
                  <div
                    key={`${r.client_name}-${r.tool_name}-${idx}`}
                    className="code-mono"
                    style={{
                      padding: "6px 10px",
                      borderRadius: 6,
                      background: "var(--bg-elevated)",
                      fontSize: 11.5,
                    }}
                  >
                    [{r.role}] {r.client_name} · {r.tool_name} ({r.env_profile}) → {r.decision}
                  </div>
                ))}
              </div>
            </div>
          )}

          {tab === "doctor" && (
            <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <strong>
                  系统健康状态：{doctor?.healthy ? "全部正常" : "存在待处理项"}
                </strong>
                <div style={{ display: "flex", gap: 8 }}>
                  <button
                    className="btn btn-xs"
                    disabled={doctorLoading}
                    onClick={() => handleRunDoctor(false)}
                  >
                    重新检测
                  </button>
                  <button
                    className="btn btn-xs btn-primary"
                    data-testid="doctor-fix-btn"
                    disabled={doctorLoading}
                    onClick={() => handleRunDoctor(true)}
                  >
                    一键自愈修复 (doctor --fix)
                  </button>
                </div>
              </div>

              {(doctor?.checks ?? []).map((chk) => (
                <div
                  key={chk.name}
                  data-testid={`doctor-check-${chk.name}`}
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    padding: "8px 10px",
                    borderRadius: 6,
                    background: "var(--bg-elevated)",
                  }}
                >
                  <span>{chk.name}</span>
                  <span
                    className={`pill ${chk.status === "ok" ? "pill-running" : "pill-warn"}`}
                  >
                    {chk.status}: {chk.detail}
                  </span>
                </div>
              ))}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
