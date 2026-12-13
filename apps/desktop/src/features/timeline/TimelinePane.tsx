import { useCallback, useEffect, useState } from "react";
import type { CommitInfoWire, DaemonEventWire } from "../../generated/bindings";
import { useStudioTransport } from "../../lib/rpc";

export interface TimelinePaneProps {
  activeAppId: string | null;
  activityEvents: DaemonEventWire[];
  refreshTick: number;
  onVersionChanged: () => Promise<void>;
}

function actorBadgeLabel(actor: string | null | undefined): {
  label: string;
  cls: string;
} {
  const raw = (actor ?? "user").toLowerCase();
  if (raw.includes("pi")) return { label: "pi Agent", cls: "pill-accent" };
  if (raw.includes("autosave")) return { label: "autosave", cls: "pill-warn" };
  if (raw.includes("claude") || raw.includes("cursor") || raw.includes("mcp")) {
    return { label: actor ?? "MCP Agent", cls: "pill-running" };
  }
  return { label: actor ?? "GUI", cls: "pill-stopped" };
}

export function TimelinePane({
  activeAppId,
  activityEvents,
  refreshTick,
  onVersionChanged,
}: TimelinePaneProps) {
  const transport = useStudioTransport();
  const [commits, setCommits] = useState<CommitInfoWire[]>([]);
  const [checkpointMsg, setCheckpointMsg] = useState("");
  const [selectedSha, setSelectedSha] = useState<string | null>(null);
  const [commitDiff, setCommitDiff] = useState<string>("");
  const [busySha, setBusySha] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const loadVersions = useCallback(async () => {
    if (!activeAppId) {
      setCommits([]);
      return;
    }
    const res = await transport.call("versions.list", { app_id: activeAppId, limit: 40 });
    setCommits(res.commits);
  }, [activeAppId, transport]);

  useEffect(() => {
    loadVersions().catch(() => {});
  }, [loadVersions, refreshTick]);

  const handleCreateCheckpoint = async () => {
    if (!activeAppId || !checkpointMsg.trim()) return;
    const res = await transport.call("version.checkpoint", {
      app_id: activeAppId,
      message: checkpointMsg.trim(),
    });
    setCheckpointMsg("");
    setNotice(
      res.created
        ? `已创建快照：${res.commit_sha?.slice(0, 8) ?? ""}`
        : "工作区无新变更",
    );
    await loadVersions();
    await onVersionChanged();
  };

  const handleInspectDiff = async (sha: string, idx: number) => {
    if (!activeAppId) return;
    setSelectedSha(sha);
    const parentSha = commits[idx + 1]?.sha ?? null;
    const res = await transport.call("version.diff", {
      app_id: activeAppId,
      from_rev: parentSha,
      to_rev: sha,
    });
    setCommitDiff(res.diff);
  };

  const handleRevert = async (sha: string) => {
    if (!activeAppId) return;
    setBusySha(sha);
    try {
      const res = await transport.call("version.revert", {
        app_id: activeAppId,
        target_rev: sha,
      });
      setNotice(
        `已无损回滚至 ${res.target_commit.slice(0, 8)}${
          res.db_restored ? "（已同步恢复数据库快照）" : ""
        }`,
      );
      await loadVersions();
      await onVersionChanged();
    } finally {
      setBusySha(null);
    }
  };

  return (
    <section
      data-testid="timeline-pane"
      style={{
        display: "grid",
        gridTemplateColumns: "1.15fr 0.85fr",
        flex: 1,
        minHeight: 0,
      }}
    >
      {/* Left: Git2 + DB Snapshot Timeline */}
      <div
        style={{
          borderRight: "1px solid var(--border-subtle)",
          display: "flex",
          flexDirection: "column",
          minHeight: 0,
        }}
      >
        <div
          style={{
            padding: 10,
            borderBottom: "1px solid var(--border-subtle)",
            background: "var(--bg-panel)",
            display: "flex",
            gap: 8,
          }}
        >
          <input
            aria-label="手动版本备注"
            className="input"
            style={{ flex: 1 }}
            placeholder="输入快照说明（同时备份 Git 代码与关联本地数据库）..."
            value={checkpointMsg}
            onChange={(e) => setCheckpointMsg(e.target.value)}
          />
          <button
            className="btn btn-primary"
            disabled={!activeAppId || !checkpointMsg.trim()}
            onClick={handleCreateCheckpoint}
          >
            创建检查点
          </button>
        </div>

        {notice && (
          <div
            data-testid="timeline-notice"
            style={{
              padding: "6px 10px",
              background: "var(--success-soft)",
              color: "var(--success)",
              fontSize: 12,
            }}
          >
            {notice}
          </div>
        )}

        <div style={{ flex: 1, overflowY: "auto", padding: 10, display: "flex", flexDirection: "column", gap: 8 }}>
          {commits.map((c, idx) => {
            const badge = actorBadgeLabel(c.actor);
            return (
              <div
                key={c.sha}
                data-testid={`version-card-${c.short_sha}`}
                style={{
                  padding: 10,
                  borderRadius: 8,
                  background: "var(--bg-panel)",
                  border:
                    selectedSha === c.sha
                      ? "1px solid var(--accent)"
                      : "1px solid var(--border-subtle)",
                  display: "flex",
                  flexDirection: "column",
                  gap: 6,
                }}
              >
                <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <span className={`pill ${badge.cls}`}>{badge.label}</span>
                    <span className="code-mono" style={{ fontSize: 11.5, color: "var(--text-secondary)" }}>
                      {c.short_sha}
                    </span>
                    {c.snapshot_ref && (
                      <span className="pill pill-running">含数据库快照</span>
                    )}
                  </div>
                  <div style={{ display: "flex", gap: 5 }}>
                    <button
                      className="btn btn-xs"
                      data-testid={`view-diff-${c.short_sha}`}
                      onClick={() => handleInspectDiff(c.sha, idx)}
                    >
                      查看 Diff
                    </button>
                    <button
                      className="btn btn-xs btn-danger"
                      data-testid={`revert-btn-${c.short_sha}`}
                      disabled={busySha === c.sha}
                      onClick={() => handleRevert(c.sha)}
                    >
                      {busySha === c.sha ? "回滚中..." : "一键回滚"}
                    </button>
                  </div>
                </div>
                <div style={{ fontWeight: 600 }}>{c.summary}</div>
              </div>
            );
          })}

          {selectedSha && (
            <pre
              data-testid="timeline-diff-view"
              className="code-mono"
              style={{
                margin: 0,
                padding: 10,
                borderRadius: 8,
                background: "var(--bg-elevated)",
                fontSize: 11.5,
                overflowX: "auto",
              }}
            >
              {commitDiff || "（此提交无文件差异）"}
            </pre>
          )}
        </div>
      </div>

      {/* Right: Human + Multi-Agent Real-Time Activity Stream (`TS-GUI-06`) */}
      <div style={{ display: "flex", flexDirection: "column", minHeight: 0, background: "var(--bg-panel)" }}>
        <div
          style={{
            padding: "10px 12px",
            borderBottom: "1px solid var(--border-subtle)",
            fontWeight: 700,
          }}
        >
          人 + 多 Agent 实时活动流 ({activityEvents.length})
        </div>
        <div
          data-testid="live-activity-stream"
          style={{
            flex: 1,
            overflowY: "auto",
            padding: 10,
            display: "flex",
            flexDirection: "column",
            gap: 6,
          }}
        >
          {activityEvents.length === 0 && (
            <div style={{ color: "var(--text-muted)", fontSize: 12 }}>
              等待活动事件... 当 Claude Code、Cursor、CLI 或内置 pi 操作应用时将在此毫秒级同步展示。
            </div>
          )}
          {activityEvents.map((ev, i) => (
            <div
              key={`${ev.timestamp_ms ?? i}-${i}`}
              data-testid="activity-event-row"
              style={{
                padding: "7px 9px",
                borderRadius: 6,
                background: "var(--bg-elevated)",
                display: "flex",
                flexDirection: "column",
                gap: 3,
              }}
            >
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center" }}>
                <span className="pill pill-accent">
                  {ev.client_name ?? "daemon"}
                </span>
                <span className="code-mono" style={{ fontSize: 11, color: "var(--text-secondary)" }}>
                  {ev.event_type}
                </span>
              </div>
              <div className="code-mono" style={{ fontSize: 11.5, wordBreak: "break-word" }}>
                {ev.detail}
              </div>
            </div>
          ))}
        </div>
      </div>
    </section>
  );
}
