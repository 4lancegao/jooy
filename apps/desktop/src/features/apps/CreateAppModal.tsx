import { useState } from "react";
import type { TemplateSummary } from "../../generated/bindings";

export interface CreateAppModalProps {
  templates: TemplateSummary[];
  onCreateApp: (opts: {
    name: string;
    slug?: string;
    template: string;
    storeName?: string;
    currency?: string;
  }) => Promise<void>;
  onImportApp: (path: string, name?: string) => Promise<void>;
  onClose: () => void;
}

export function CreateAppModal({
  templates,
  onCreateApp,
  onImportApp,
  onClose,
}: CreateAppModalProps) {
  const [tab, setTab] = useState<"create" | "import">("create");
  const [name, setName] = useState("");
  const [slug, setSlug] = useState("");
  const [template, setTemplate] = useState(templates[0]?.id ?? "react-vite-shadcn");
  const [storeName, setStoreName] = useState("");
  const [currency, setCurrency] = useState("USD");
  const [importPath, setImportPath] = useState("");
  const [importName, setImportName] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const availableTemplates =
    templates.length > 0
      ? templates
      : [
          {
            id: "react-vite-shadcn",
            name: "React + Vite + shadcn",
            domain: "general",
            description: "现代单页与组件化前端模板（预置 data-jooy-loc 定位）",
          },
          {
            id: "nextjs-fullstack",
            name: "Next.js Fullstack",
            domain: "commerce-ready",
            description: "全栈路由与电商扩展预留模板",
          },
          {
            id: "minimal-node",
            name: "Minimal Node HTTP",
            domain: "general",
            description: "零依赖轻量 Node HTTP 服务模板",
          },
        ];

  const handleSubmit = async () => {
    setError(null);
    setSubmitting(true);
    try {
      if (tab === "create") {
        if (!name.trim()) {
          setError("请输入项目名称");
          setSubmitting(false);
          return;
        }
        await onCreateApp({
          name: name.trim(),
          slug: slug.trim() || undefined,
          template,
          storeName: storeName.trim() || undefined,
          currency,
        });
      } else {
        if (!importPath.trim()) {
          setError("请输入本地目录路径");
          setSubmitting(false);
          return;
        }
        await onImportApp(importPath.trim(), importName.trim() || undefined);
      }
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="modal-backdrop" data-testid="create-app-modal">
      <div className="modal-card" style={{ width: "min(560px, 94vw)" }}>
        <div className="modal-header">
          <div style={{ display: "flex", gap: 8 }}>
            <button
              className={`btn btn-xs ${tab === "create" ? "btn-primary" : ""}`}
              onClick={() => setTab("create")}
            >
              从模板 / 领域包新建
            </button>
            <button
              className={`btn btn-xs ${tab === "import" ? "btn-primary" : ""}`}
              onClick={() => setTab("import")}
            >
              导入现有目录
            </button>
          </div>
          <button className="btn btn-xs" onClick={onClose}>
            关闭
          </button>
        </div>

        <div className="modal-body">
          {tab === "create" ? (
            <>
              <label style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                <span>应用名称 *</span>
                <input
                  aria-label="新建应用名称"
                  className="input"
                  placeholder="例如：Aurora Sneaker Shop"
                  value={name}
                  onChange={(e) => setName(e.target.value)}
                />
              </label>

              <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: 10 }}>
                <label style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                  <span>自定义 Slug（可选）</span>
                  <input
                    aria-label="自定义 Slug"
                    className="input"
                    placeholder="aurora-shop"
                    value={slug}
                    onChange={(e) => setSlug(e.target.value)}
                  />
                </label>

                <label style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                  <span>模板 / 领域包</span>
                  <select
                    aria-label="选择模板"
                    className="select"
                    value={template}
                    onChange={(e) => setTemplate(e.target.value)}
                  >
                    {availableTemplates.map((t) => (
                      <option key={t.id} value={t.id}>
                        {t.name} [{t.domain}]
                      </option>
                    ))}
                  </select>
                </label>
              </div>

              <div
                style={{
                  padding: 10,
                  borderRadius: 8,
                  border: "1px solid var(--border-subtle)",
                  background: "var(--bg-elevated)",
                  display: "grid",
                  gridTemplateColumns: "2fr 1fr",
                  gap: 10,
                }}
              >
                <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                    品牌/店铺展示名（电商模板参数预留）
                  </span>
                  <input
                    aria-label="店铺展示名"
                    className="input"
                    placeholder="Aurora Flagship"
                    value={storeName}
                    onChange={(e) => setStoreName(e.target.value)}
                  />
                </label>
                <label style={{ display: "flex", flexDirection: "column", gap: 4 }}>
                  <span style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                    默认结算币种
                  </span>
                  <select
                    aria-label="默认结算币种"
                    className="select"
                    value={currency}
                    onChange={(e) => setCurrency(e.target.value)}
                  >
                    <option value="USD">USD ($)</option>
                    <option value="CNY">CNY (¥)</option>
                    <option value="EUR">EUR (€)</option>
                  </select>
                </label>
              </div>
            </>
          ) : (
            <>
              <label style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                <span>现有项目本地路径 *</span>
                <input
                  aria-label="导入目录路径"
                  className="input code-mono"
                  placeholder="/path/to/existing-react-or-next-app"
                  value={importPath}
                  onChange={(e) => setImportPath(e.target.value)}
                />
              </label>
              <label style={{ display: "flex", flexDirection: "column", gap: 5 }}>
                <span>显示名称（可选）</span>
                <input
                  aria-label="导入显示名称"
                  className="input"
                  placeholder="Existing Storefront"
                  value={importName}
                  onChange={(e) => setImportName(e.target.value)}
                />
              </label>
            </>
          )}

          {error && <div style={{ color: "var(--danger)", fontSize: 12 }}>{error}</div>}

          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
            <button className="btn" onClick={onClose}>
              取消
            </button>
            <button
              className="btn btn-primary"
              data-testid="confirm-create-app-btn"
              disabled={submitting}
              onClick={handleSubmit}
            >
              {submitting ? "正在处理..." : tab === "create" ? "创建应用" : "导入应用"}
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
