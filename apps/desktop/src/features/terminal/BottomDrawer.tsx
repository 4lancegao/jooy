import { useEffect, useRef, useState } from "react";
import type { AppStatusResult, LogEntryWire } from "../../generated/bindings";
import { parseAnsiSegments } from "../../lib/ansi";
import { useStudioTransport } from "../../lib/rpc";

export interface BottomDrawerProps {
  activeAppId: string | null;
  activeAppPath: string | null;
  appStatus: AppStatusResult | null;
  logRefreshTick: number;
  pendingTerminalCommand: string | null;
  onConsumedTerminalCommand: () => void;
}

type LogCategory = "all" | "server" | "browser" | "network" | "webhook" | "mail" | "errors";

export function BottomDrawer({
  activeAppId,
  activeAppPath,
  appStatus,
  logRefreshTick,
  pendingTerminalCommand,
  onConsumedTerminalCommand,
}: BottomDrawerProps) {
  const transport = useStudioTransport();
  const [open, setOpen] = useState(true);
  const [tab, setTab] = useState<"logs" | "terminal">("logs");

  // Logs state
  const [serviceFilter, setServiceFilter] = useState<string>("all");
  const [category, setCategory] = useState<LogCategory>("all");
  const [logs, setLogs] = useState<LogEntryWire[]>([]);

  // Interactive PTY state
  const [ptySessionId, setPtySessionId] = useState<string | null>(null);
  const [ptyBuffer, setPtyBuffer] = useState<string>("");
  const [ptyInput, setPtyInput] = useState<string>("");
  const termBoxRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!activeAppId || !open || tab !== "logs") return;
    transport
      .call("logs.read", {
        app_id: activeAppId,
        since_cursor: 0,
        limit: 150,
        service: serviceFilter === "all" ? null : serviceFilter,
        source:
          category === "browser"
            ? "browser"
            : category === "webhook"
              ? "webhook"
              : category === "mail"
                ? "mail"
                : null,
        level: category === "errors" ? "error" : null,
      })
      .then((res) => setLogs(res.entries))
      .catch(() => {});
  }, [activeAppId, open, tab, serviceFilter, category, logRefreshTick, transport]);

  useEffect(() => {
    return transport.subscribePtyOutput((msg) => {
      setPtyBuffer((prev) => {
        const merged = prev + msg.data;
        return merged.length > 32_000 ? merged.slice(merged.length - 24_000) : merged;
      });
    });
  }, [transport]);

  const ensurePtyStarted = async (): Promise<string | null> => {
    if (ptySessionId) return ptySessionId;
    try {
      const box = termBoxRef.current;
      const cols = box ? Math.max(40, Math.floor(box.clientWidth / 7.5)) : 100;
      const rows = box ? Math.max(10, Math.floor(box.clientHeight / 17)) : 18;
      const spawned = await transport.ptySpawn({
        cwd: activeAppPath ?? undefined,
        cols,
        rows,
      });
      setPtySessionId(spawned.session_id);
      return spawned.session_id;
    } catch (err) {
      setPtyBuffer((prev) => `${prev}\n[PTY 启动提示: ${String(err)}]\n`);
      return null;
    }
  };

  useEffect(() => {
    if (tab === "terminal" && open && !ptySessionId) {
      ensurePtyStarted().catch(() => {});
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab, open]);

  useEffect(() => {
    if (!pendingTerminalCommand) return;
    setOpen(true);
    setTab("terminal");
    ensurePtyStarted()
      .then((sid) => {
        if (sid) {
          return transport.ptyWrite(sid, `${pendingTerminalCommand}\n`);
        }
        return false;
      })
      .finally(() => onConsumedTerminalCommand());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingTerminalCommand]);

  // Dynamic PTY window resize synchronization (`TS-XPLAT-03`)
  useEffect(() => {
    const el = termBoxRef.current;
    if (!el || !ptySessionId || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => {
      const entry = entries[0];
      if (!entry) return;
      const cols = Math.max(40, Math.floor(entry.contentRect.width / 7.5));
      const rows = Math.max(10, Math.floor(entry.contentRect.height / 17));
      transport.ptyResize(ptySessionId, cols, rows).catch(() => {});
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [ptySessionId, transport]);

  const sendPtyLine = async () => {
    const sid = await ensurePtyStarted();
    if (!sid || !ptyInput) return;
    await transport.ptyWrite(sid, `${ptyInput}\n`);
    setPtyInput("");
  };

  const sendCtrlC = async () => {
    if (!ptySessionId) return;
    await transport.ptyWrite(ptySessionId, "\x03");
  };

  const filteredLogs = logs.filter((entry) => {
    if (category === "server") return entry.source !== "browser";
    if (category === "network") return /4\d\d|5\d\d|fetch|http/i.test(entry.message);
    return true;
  });

  const ansiSegments = parseAnsiSegments(ptyBuffer);

  return (
    <div
      style={{
        height: open ? 205 : 34,
        borderTop: "1px solid var(--border-subtle)",
        background: "var(--bg-panel)",
        display: "flex",
        flexDirection: "column",
        minHeight: 0,
      }}
    >
      <div
        style={{
          height: 34,
          padding: "0 10px",
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          borderBottom: open ? "1px solid var(--border-subtle)" : "none",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
          <button
            className={`btn btn-xs ${tab === "logs" && open ? "btn-primary" : ""}`}
            onClick={() => {
              setTab("logs");
              setOpen(true);
            }}
          >
            分类日志 ({logs.length})
          </button>
          <button
            data-testid="drawer-tab-terminal"
            className={`btn btn-xs ${tab === "terminal" && open ? "btn-primary" : ""}`}
            onClick={() => {
              setTab("terminal");
              setOpen(true);
            }}
          >
            跨平台终端 (PTY)
          </button>

          {open && tab === "logs" && (
            <>
              <select
                aria-label="按服务筛选日志"
                className="select"
                style={{ padding: "2px 6px", fontSize: 11 }}
                value={serviceFilter}
                onChange={(e) => setServiceFilter(e.target.value)}
              >
                <option value="all">全部服务</option>
                {(appStatus?.services ?? []).map((s) => (
                  <option key={s.name} value={s.name}>
                    {s.name}
                  </option>
                ))}
              </select>

              {(
                [
                  ["all", "全部"],
                  ["server", "Server"],
                  ["browser", "Browser"],
                  ["network", "Network"],
                  ["webhook", "Webhook"],
                  ["mail", "Mail Outbox"],
                  ["errors", "仅错误"],
                ] as const
              ).map(([key, label]) => (
                <button
                  key={key}
                  className={`btn btn-xs ${category === key ? "btn-primary" : ""}`}
                  onClick={() => setCategory(key)}
                >
                  {label}
                </button>
              ))}
            </>
          )}
        </div>

        <button className="btn btn-xs" onClick={() => setOpen((v) => !v)}>
          {open ? "折叠" : "展开"}
        </button>
      </div>

      {open && tab === "logs" && (
        <div
          className="code-mono"
          style={{ flex: 1, overflowY: "auto", padding: "6px 10px", fontSize: 11.5, lineHeight: 1.5 }}
        >
          {filteredLogs.length === 0 ? (
            <div style={{ color: "var(--text-muted)" }}>暂无匹配日志输出。</div>
          ) : (
            filteredLogs.map((l, idx) => (
              <div
                key={`${l.cursor ?? idx}-${idx}`}
                style={{
                  color: l.level === "error" ? "var(--danger)" : "var(--text-primary)",
                }}
              >
                [{l.service}/{l.source}] {l.message}
              </div>
            ))
          )}
        </div>
      )}

      {open && tab === "terminal" && (
        <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: "column" }}>
          <div
            ref={termBoxRef}
            data-testid="pty-terminal-output"
            className="code-mono"
            style={{
              flex: 1,
              overflowY: "auto",
              padding: "6px 10px",
              background: "#050811",
              color: "#e2e8f0",
              fontSize: 11.5,
              whiteSpace: "pre-wrap",
            }}
          >
            {ansiSegments.map((seg, idx) => (
              <span key={idx} className={seg.className || undefined}>
                {seg.text}
              </span>
            ))}
          </div>
          <div style={{ display: "flex", gap: 6, padding: "4px 8px", borderTop: "1px solid var(--border-subtle)" }}>
            <input
              aria-label="终端命令输入"
              className="input code-mono"
              style={{ flex: 1, padding: "3px 8px" }}
              placeholder="输入 Shell 命令（例如 jooy status 或 pi /login）..."
              value={ptyInput}
              onChange={(e) => setPtyInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  sendPtyLine();
                } else if (e.ctrlKey && e.key.toLowerCase() === "c") {
                  e.preventDefault();
                  sendCtrlC();
                }
              }}
            />
            <button className="btn btn-xs btn-primary" onClick={sendPtyLine}>
              执行
            </button>
            <button className="btn btn-xs btn-danger" onClick={sendCtrlC}>
              Ctrl+C 中断
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
