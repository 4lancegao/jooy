import { useState } from "react";
import type { AppSummary } from "../../generated/bindings";
import { useStudioTransport } from "../../lib/rpc";

export interface AppsSidebarProps {
  apps: AppSummary[];
  activeAppId: string | null;
  busyAppId: string | null;
  onSelectApp: (appId: string) => void;
  onOpenCreateModal: () => void;
  onStartApp: (appId: string) => Promise<void>;
  onStopApp: (appId: string) => Promise<void>;
  onDeleteApp: (appId: string) => Promise<void>;
}

export function AppsSidebar({
  apps,
  activeAppId,
  busyAppId,
  onSelectApp,
  onOpenCreateModal,
  onStartApp,
  onStopApp,
  onDeleteApp,
}: AppsSidebarProps) {
  const transport = useStudioTransport();
  const [search, setSearch] = useState("");
  const [favorites, setFavorites] = useState<Set<string>>(() => new Set());

  const toggleFavorite = (id: string) => {
    setFavorites((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const filtered = apps
    .filter(
      (a) =>
        !search.trim() ||
        a.name.toLowerCase().includes(search.toLowerCase()) ||
        a.slug.toLowerCase().includes(search.toLowerCase()),
    )
    .sort((a, b) => Number(favorites.has(b.id)) - Number(favorites.has(a.id)));

  return (
    <aside className="studio-sidebar" aria-label="应用工作区列表">
      <div
        style={{
          padding: 10,
          borderBottom: "1px solid var(--border-subtle)",
          display: "flex",
          flexDirection: "column",
          gap: 8,
        }}
      >
        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
          <span style={{ fontWeight: 700, fontSize: 12.5 }}>应用工作区 ({apps.length})</span>
          <button
            className="btn btn-primary btn-xs"
            data-testid="open-create-app-btn"
            onClick={onOpenCreateModal}
          >
            + 新建 / 导入
          </button>
        </div>
        <input
          aria-label="搜索应用"
          className="input"
          placeholder="搜索项目或 slug..."
          value={search}
          onChange={(e) => setSearch(e.target.value)}
        />
      </div>

      <div style={{ flex: 1, overflowY: "auto", padding: 8, display: "flex", flexDirection: "column", gap: 6 }}>
        {filtered.length === 0 && (
          <div style={{ color: "var(--text-muted)", padding: 12, textAlign: "center" }}>
            暂无应用，点击右上角「+ 新建 / 导入」快速创建。
          </div>
        )}
        {filtered.map((app) => {
          const isSelected = app.slug === activeAppId || app.id === activeAppId;
          const isRunning = app.status === "running" || Boolean(app.primary_preview_url);
          const isFav = favorites.has(app.id);
          const isBusy = busyAppId === app.slug || busyAppId === app.id;

          return (
            <div
              key={app.id}
              data-testid={`app-card-${app.slug}`}
              onClick={() => onSelectApp(app.slug)}
              style={{
                padding: "9px 10px",
                borderRadius: 8,
                cursor: "pointer",
                border: isSelected
                  ? "1px solid var(--accent)"
                  : "1px solid var(--border-subtle)",
                background: isSelected ? "var(--accent-soft)" : "var(--bg-elevated)",
                display: "flex",
                flexDirection: "column",
                gap: 6,
              }}
            >
              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 6 }}>
                <div style={{ fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                  {app.name}
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 4 }}>
                  <button
                    className="btn btn-xs"
                    aria-label={`收藏 ${app.name}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      toggleFavorite(app.id);
                    }}
                  >
                    {isFav ? "★" : "☆"}
                  </button>
                  <span className={`pill ${isRunning ? "pill-running" : "pill-stopped"}`}>
                    {isRunning ? "运行中" : "已停止"}
                  </span>
                </div>
              </div>

              <div className="code-mono" style={{ fontSize: 11, color: "var(--text-secondary)" }}>
                {app.slug}
              </div>

              <div
                style={{ display: "flex", flexWrap: "wrap", gap: 4 }}
                onClick={(e) => e.stopPropagation()}
              >
                {isRunning ? (
                  <button
                    className="btn btn-xs"
                    disabled={isBusy}
                    onClick={() => onStopApp(app.slug)}
                  >
                    停止
                  </button>
                ) : (
                  <button
                    className="btn btn-xs btn-success"
                    disabled={isBusy}
                    onClick={() => onStartApp(app.slug)}
                  >
                    启动预览
                  </button>
                )}
                <button
                  className="btn btn-xs"
                  title="在文件管理器中打开"
                  onClick={() => transport.openInExternal("finder", app.path).catch(() => {})}
                >
                  目录
                </button>
                <button
                  className="btn btn-xs"
                  title="在 VS Code 中打开"
                  onClick={() => transport.openInExternal("vscode", app.path).catch(() => {})}
                >
                  VS Code
                </button>
                <button
                  className="btn btn-xs"
                  title="在 Cursor 中打开"
                  onClick={() => transport.openInExternal("cursor", app.path).catch(() => {})}
                >
                  Cursor
                </button>
                <button
                  className="btn btn-xs btn-danger"
                  aria-label={`移除 ${app.slug}`}
                  onClick={() => onDeleteApp(app.slug)}
                >
                  移除
                </button>
              </div>
            </div>
          );
        })}
      </div>
    </aside>
  );
}
