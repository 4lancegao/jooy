import { useCallback, useEffect, useState } from "react";
import type { CodeSearchMatchWire, FileEntryWire } from "../../generated/bindings";
import { useStudioTransport } from "../../lib/rpc";

export interface EditorPaneProps {
  activeAppId: string | null;
  focusTarget: { file: string; line: number } | null;
  externalSyncTick: number;
  onSavedFile: (path: string) => void;
}

export function EditorPane({
  activeAppId,
  focusTarget,
  externalSyncTick,
  onSavedFile,
}: EditorPaneProps) {
  const transport = useStudioTransport();
  const [files, setFiles] = useState<FileEntryWire[]>([]);
  const [filterText, setFilterText] = useState("");
  const [searchQuery, setSearchQuery] = useState("");
  const [searchHits, setSearchHits] = useState<CodeSearchMatchWire[]>([]);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [highlightLine, setHighlightLine] = useState<number | null>(null);
  const [diskContent, setDiskContent] = useState("");
  const [draftContent, setDraftContent] = useState("");
  const [showDiff, setShowDiff] = useState(false);
  const [workingDiff, setWorkingDiff] = useState("");
  const [externalConflict, setExternalConflict] = useState(false);
  const [saving, setSaving] = useState(false);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);

  const isDirty = draftContent !== diskContent;

  const loadFiles = useCallback(async () => {
    if (!activeAppId) {
      setFiles([]);
      return;
    }
    const res = await transport.call("files.list", { app_id: activeAppId, sub_dir: null });
    const leafFiles = res.files.filter((f) => !f.is_dir);
    setFiles(leafFiles);
    setSelectedFile((prev) => {
      if (prev && leafFiles.some((f) => f.path === prev)) return prev;
      return leafFiles[0]?.path ?? null;
    });
  }, [activeAppId, transport]);

  const loadSelectedFile = useCallback(
    async (targetPath: string, preserveDirty: boolean) => {
      if (!activeAppId) return;
      const res = await transport.call("file.read", {
        app_id: activeAppId,
        path: targetPath,
      });
      if (preserveDirty && draftContent !== diskContent && res.content !== diskContent) {
        setDiskContent(res.content);
        setExternalConflict(true);
      } else {
        setDiskContent(res.content);
        setDraftContent(res.content);
        setExternalConflict(false);
      }
    },
    [activeAppId, diskContent, draftContent, transport],
  );

  useEffect(() => {
    loadFiles().catch(() => {});
  }, [loadFiles]);

  useEffect(() => {
    if (focusTarget) {
      setSelectedFile(focusTarget.file);
      setHighlightLine(focusTarget.line);
    }
  }, [focusTarget]);

  useEffect(() => {
    if (selectedFile) {
      loadSelectedFile(selectedFile, false).catch(() => {});
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeAppId, selectedFile]);

  // Sync automatically whenever an external Agent / CLI modifies files on disk (`TS-GUI-02`)!
  useEffect(() => {
    if (externalSyncTick === 0 || !activeAppId) return;
    loadFiles().catch(() => {});
    if (selectedFile) {
      loadSelectedFile(selectedFile, true).catch(() => {});
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [externalSyncTick]);

  useEffect(() => {
    if (!showDiff || !activeAppId) return;
    transport
      .call("version.diff", { app_id: activeAppId, from_rev: null, to_rev: null })
      .then((res) => setWorkingDiff(res.diff))
      .catch(() => setWorkingDiff(""));
  }, [showDiff, activeAppId, externalSyncTick, statusMsg, transport]);

  const handleSave = async () => {
    if (!activeAppId || !selectedFile) return;
    setSaving(true);
    try {
      await transport.call("file.write", {
        app_id: activeAppId,
        path: selectedFile,
        content: draftContent,
      });
      setDiskContent(draftContent);
      setExternalConflict(false);
      setStatusMsg(`已保存 ${selectedFile}（HMR 已触发）`);
      onSavedFile(selectedFile);
    } finally {
      setSaving(false);
    }
  };

  const handleCodeSearch = async () => {
    if (!activeAppId || !searchQuery.trim()) {
      setSearchHits([]);
      return;
    }
    const res = await transport.call("code.search", {
      app_id: activeAppId,
      query: searchQuery.trim(),
      max_results: 30,
    });
    setSearchHits(res.matches);
  };

  const visibleFiles = files.filter(
    (f) => !filterText.trim() || f.path.toLowerCase().includes(filterText.toLowerCase()),
  );
  const lineCount = Math.max(1, draftContent.split("\n").length);

  return (
    <section
      data-testid="editor-pane"
      style={{ display: "grid", gridTemplateColumns: "220px minmax(0, 1fr)", flex: 1, minHeight: 0 }}
    >
      {/* File Tree & Search Column */}
      <div
        style={{
          borderRight: "1px solid var(--border-subtle)",
          background: "var(--bg-panel)",
          display: "flex",
          flexDirection: "column",
          minHeight: 0,
        }}
      >
        <div style={{ padding: 8, borderBottom: "1px solid var(--border-subtle)", display: "flex", flexDirection: "column", gap: 6 }}>
          <input
            aria-label="筛选文件树"
            className="input"
            placeholder="过滤文件名..."
            value={filterText}
            onChange={(e) => setFilterText(e.target.value)}
          />
          <div style={{ display: "flex", gap: 4 }}>
            <input
              aria-label="搜索代码内容"
              className="input"
              style={{ flex: 1 }}
              placeholder="全文搜索代码..."
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
            />
            <button className="btn btn-xs" onClick={handleCodeSearch}>
              搜
            </button>
          </div>
        </div>

        <div style={{ flex: 1, overflowY: "auto", padding: 6 }}>
          {searchHits.length > 0 && (
            <div style={{ marginBottom: 8, paddingBottom: 8, borderBottom: "1px solid var(--border-subtle)" }}>
              <div style={{ fontSize: 11, color: "var(--text-secondary)", marginBottom: 4 }}>
                搜索命中 ({searchHits.length})
              </div>
              {searchHits.map((hit, idx) => (
                <div
                  key={`${hit.file}-${hit.line}-${idx}`}
                  className="code-mono"
                  onClick={() => {
                    setSelectedFile(hit.file);
                    setHighlightLine(hit.line);
                  }}
                  style={{
                    padding: "4px 6px",
                    fontSize: 11,
                    cursor: "pointer",
                    borderRadius: 4,
                  }}
                >
                  {hit.file}:{hit.line}
                </div>
              ))}
            </div>
          )}

          {visibleFiles.map((file) => {
            const active = file.path === selectedFile;
            return (
              <div
                key={file.path}
                data-testid={`file-tree-item-${file.path}`}
                className="code-mono"
                onClick={() => {
                  setSelectedFile(file.path);
                  setHighlightLine(null);
                }}
                style={{
                  padding: "5px 8px",
                  borderRadius: 5,
                  cursor: "pointer",
                  fontSize: 11.5,
                  background: active ? "var(--accent-soft)" : "transparent",
                  color: active ? "var(--accent)" : "var(--text-primary)",
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                {file.path}
              </div>
            );
          })}
        </div>
      </div>

      {/* Code Editor & Split Diff Column */}
      <div style={{ display: "flex", flexDirection: "column", minWidth: 0, minHeight: 0 }}>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            padding: "6px 10px",
            background: "var(--bg-panel)",
            borderBottom: "1px solid var(--border-subtle)",
          }}
        >
          <div className="code-mono" style={{ fontSize: 12 }}>
            {selectedFile ?? "未选择文件"}
            {highlightLine ? ` : 行 ${highlightLine}` : ""}
            {isDirty && (
              <span className="pill pill-warn" style={{ marginLeft: 8 }}>
                未保存修改
              </span>
            )}
          </div>
          <div style={{ display: "flex", gap: 6, alignItems: "center" }}>
            {statusMsg && (
              <span style={{ fontSize: 11, color: "var(--success)" }}>{statusMsg}</span>
            )}
            <button
              className={`btn btn-xs ${showDiff ? "btn-primary" : ""}`}
              onClick={() => setShowDiff((v) => !v)}
            >
              分屏查看 Diff
            </button>
            <button
              className="btn btn-xs btn-primary"
              data-testid="editor-save-btn"
              disabled={!isDirty || saving || !selectedFile}
              onClick={handleSave}
            >
              {saving ? "保存中..." : "保存 (⌘S)"}
            </button>
          </div>
        </div>

        {externalConflict && (
          <div
            data-testid="editor-external-conflict-banner"
            style={{
              padding: "6px 12px",
              background: "var(--warning-soft)",
              borderBottom: "1px solid var(--warning)",
              display: "flex",
              justifyContent: "space-between",
              alignItems: "center",
            }}
          >
            <span>检测到外部 Agent 修改了磁盘上的此文件，是否加载最新磁盘版本？</span>
            <button
              className="btn btn-xs btn-primary"
              onClick={() => {
                setDraftContent(diskContent);
                setExternalConflict(false);
              }}
            >
              加载磁盘新版本
            </button>
          </div>
        )}

        <div
          style={{
            flex: 1,
            minHeight: 0,
            display: "grid",
            gridTemplateColumns: showDiff ? "1fr 1fr" : "1fr",
          }}
        >
          <div style={{ display: "flex", minHeight: 0, overflow: "hidden" }}>
            <div
              aria-hidden="true"
              className="code-mono"
              style={{
                padding: "10px 8px",
                background: "var(--bg-panel)",
                borderRight: "1px solid var(--border-subtle)",
                color: "var(--text-muted)",
                textAlign: "right",
                userSelect: "none",
                overflowY: "hidden",
                fontSize: 12,
                lineHeight: "19px",
              }}
            >
              {Array.from({ length: lineCount }, (_, idx) => (
                <div
                  key={idx + 1}
                  style={{
                    color: highlightLine === idx + 1 ? "var(--accent)" : undefined,
                    fontWeight: highlightLine === idx + 1 ? 700 : undefined,
                  }}
                >
                  {idx + 1}
                </div>
              ))}
            </div>
            <textarea
              aria-label="代码编辑器内容"
              data-testid="code-editor-textarea"
              className="code-mono"
              spellCheck={false}
              value={draftContent}
              onChange={(e) => setDraftContent(e.target.value)}
              onKeyDown={(e) => {
                if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "s") {
                  e.preventDefault();
                  if (isDirty) handleSave();
                }
              }}
              style={{
                flex: 1,
                border: "none",
                outline: "none",
                resize: "none",
                padding: 10,
                background: "var(--bg-input)",
                color: "var(--text-primary)",
                fontSize: 12,
                lineHeight: "19px",
                overflow: "auto",
              }}
            />
          </div>

          {showDiff && (
            <pre
              data-testid="editor-working-diff"
              className="code-mono"
              style={{
                margin: 0,
                padding: 10,
                borderLeft: "1px solid var(--border-subtle)",
                background: "var(--bg-panel)",
                overflow: "auto",
                fontSize: 11.5,
                lineHeight: 1.5,
              }}
            >
              {workingDiff || "（当前工作区无未提交变更）"}
            </pre>
          )}
        </div>
      </div>
    </section>
  );
}
