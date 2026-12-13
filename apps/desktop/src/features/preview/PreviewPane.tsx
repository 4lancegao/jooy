import { useEffect, useRef, useState } from "react";
import type { AppStatusResult, ComponentSelectionWire } from "../../generated/bindings";
import { useStudioTransport } from "../../lib/rpc";

export interface PickedComponentAttachment {
  selection: ComponentSelectionWire;
  cropDataUrl?: string;
}

export interface PreviewPaneProps {
  activeAppId: string | null;
  appStatus: AppStatusResult | null;
  runtimeError: string | null;
  onStartApp: () => Promise<void>;
  onDismissError: () => void;
  onAskAiToFixError: (errorMessage: string) => void;
  onComponentPicked: (picked: PickedComponentAttachment) => void;
}

type ViewportPreset = "desktop" | "tablet" | "mobile";

export function PreviewPane({
  activeAppId,
  appStatus,
  runtimeError,
  onStartApp,
  onDismissError,
  onAskAiToFixError,
  onComponentPicked,
}: PreviewPaneProps) {
  const transport = useStudioTransport();
  const iframeRef = useRef<HTMLIFrameElement | null>(null);

  const previewServices = (appStatus?.services ?? []).filter((s) => Boolean(s.preview_url));
  const [selectedServiceName, setSelectedServiceName] = useState<string | null>(null);
  const [viewport, setViewport] = useState<ViewportPreset>("desktop");
  const [routePath, setRoutePath] = useState("/");
  const [pickerActive, setPickerActive] = useState(false);
  const [reloadNonce, setReloadNonce] = useState(0);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    if (previewServices.length === 0) {
      setSelectedServiceName(null);
      return;
    }
    if (!selectedServiceName || !previewServices.some((s) => s.name === selectedServiceName)) {
      setSelectedServiceName(previewServices[0]!.name);
    }
  }, [previewServices, selectedServiceName]);

  const activeService =
    previewServices.find((s) => s.name === selectedServiceName) ?? previewServices[0] ?? null;
  const basePreviewUrl = activeService?.preview_url ?? appStatus?.primary_preview_url ?? null;
  const normalizedRoute = routePath.startsWith("/") ? routePath : `/${routePath}`;
  const fullIframeUrl = basePreviewUrl
    ? `${basePreviewUrl.replace(/\/$/, "")}${normalizedRoute}${
        normalizedRoute.includes("?") ? "&" : "?"
      }__r=${reloadNonce}`
    : null;

  useEffect(() => {
    const onMessage = (ev: MessageEvent) => {
      const data = ev.data;
      if (!data || typeof data !== "object" || !activeAppId) return;

      if (data.type === "jooy:picker:selected") {
        setPickerActive(false);
        const file = typeof data.file === "string" ? data.file : "index.html";
        const line = typeof data.line === "number" ? data.line : 1;
        const column = typeof data.column === "number" ? data.column : 1;
        const tag = typeof data.tag === "string" ? data.tag : "div";
        const snippet = typeof data.snippet === "string" ? data.snippet : "";
        const cropDataUrl =
          typeof data.cropDataUrl === "string" ? data.cropDataUrl : undefined;

        transport
          .call("preview.selection.set", {
            app_id: activeAppId,
            file,
            line,
            column,
            tag,
            snippet,
          })
          .then((res) => {
            const selection: ComponentSelectionWire = res.selection ?? {
              app_id: activeAppId,
              file,
              line,
              column,
              tag,
              snippet,
              updated_at_ms: Date.now(),
            };
            onComponentPicked({ selection, cropDataUrl });
          })
          .catch(() => {});
      }
    };

    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [activeAppId, onComponentPicked, transport]);

  const togglePicker = () => {
    const next = !pickerActive;
    setPickerActive(next);
    iframeRef.current?.contentWindow?.postMessage(
      { type: "jooy:picker:set", enabled: next },
      "*",
    );
  };

  const handleCaptureScreenshot = async () => {
    if (!activeAppId) return;
    try {
      const shot = await transport.call("preview.screenshot", {
        app_id: activeAppId,
        route_path: normalizedRoute,
        width: viewport === "mobile" ? 390 : viewport === "tablet" ? 768 : 1280,
        height: viewport === "mobile" ? 844 : 720,
        output_path: null,
      });
      setNotice(`已保存无头截图：${shot.path} (${shot.width}×${shot.height})`);
    } catch (err) {
      setNotice(`截图失败：${err instanceof Error ? err.message : String(err)}`);
    }
  };

  const frameWidth =
    viewport === "mobile" ? "390px" : viewport === "tablet" ? "768px" : "100%";

  return (
    <section
      style={{ display: "flex", flexDirection: "column", flex: 1, minHeight: 0 }}
      aria-label="多服务实时预览工作台"
    >
      {/* Multi-service tabs + Viewport + Picker toolbar */}
      <div
        style={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          padding: "7px 10px",
          background: "var(--bg-panel)",
          borderBottom: "1px solid var(--border-subtle)",
          gap: 8,
          flexWrap: "wrap",
        }}
      >
        <div style={{ display: "flex", alignItems: "center", gap: 5 }}>
          {previewServices.length > 0 ? (
            previewServices.map((svc) => (
              <button
                key={svc.name}
                data-testid={`preview-service-tab-${svc.name}`}
                className={`btn btn-xs ${svc.name === activeService?.name ? "btn-primary" : ""}`}
                onClick={() => setSelectedServiceName(svc.name)}
              >
                {svc.name}
                {svc.preview_role && svc.preview_role !== "primary" ? ` (${svc.preview_role})` : ""}
              </button>
            ))
          ) : (
            <span className="pill pill-stopped">预览未启动</span>
          )}
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 6, flex: 1, maxWidth: 420 }}>
          <input
            aria-label="预览路由路径"
            className="input code-mono"
            style={{ flex: 1, padding: "4px 8px" }}
            value={routePath}
            onChange={(e) => setRoutePath(e.target.value)}
          />
          <button
            className="btn btn-xs"
            onClick={() => setReloadNonce((n) => n + 1)}
            title="刷新预览"
          >
            刷新
          </button>
        </div>

        <div style={{ display: "flex", alignItems: "center", gap: 5 }}>
          <button
            data-testid="viewport-desktop-btn"
            className={`btn btn-xs ${viewport === "desktop" ? "btn-primary" : ""}`}
            onClick={() => setViewport("desktop")}
          >
            Desktop
          </button>
          <button
            data-testid="viewport-tablet-btn"
            className={`btn btn-xs ${viewport === "tablet" ? "btn-primary" : ""}`}
            onClick={() => setViewport("tablet")}
          >
            Tablet
          </button>
          <button
            data-testid="viewport-mobile-btn"
            className={`btn btn-xs ${viewport === "mobile" ? "btn-primary" : ""}`}
            onClick={() => setViewport("mobile")}
          >
            Mobile
          </button>
          <button
            data-testid="toggle-component-picker-btn"
            className={`btn btn-xs ${pickerActive ? "btn-primary" : ""}`}
            disabled={!fullIframeUrl}
            onClick={togglePicker}
          >
            {pickerActive ? "退出点选" : "点选组件"}
          </button>
          <button
            className="btn btn-xs"
            disabled={!fullIframeUrl}
            onClick={handleCaptureScreenshot}
          >
            截图
          </button>
        </div>
      </div>

      {/* Runtime / Diagnostic Error Banner with 1-Click AI Repair */}
      {runtimeError && (
        <div
          data-testid="preview-error-banner"
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 10,
            padding: "8px 12px",
            background: "var(--danger-soft)",
            borderBottom: "1px solid var(--danger)",
            color: "var(--danger)",
          }}
        >
          <div
            className="code-mono"
            style={{
              fontSize: 11.5,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
          >
            运行时错误：{runtimeError}
          </div>
          <div style={{ display: "flex", gap: 6 }}>
            <button
              className="btn btn-xs btn-primary"
              data-testid="ask-ai-fix-error-btn"
              onClick={() => onAskAiToFixError(runtimeError)}
            >
              一键让 AI 修复
            </button>
            <button className="btn btn-xs" onClick={onDismissError}>
              忽略
            </button>
          </div>
        </div>
      )}

      {notice && (
        <div
          style={{
            padding: "4px 10px",
            fontSize: 11.5,
            background: "var(--bg-elevated)",
            borderBottom: "1px solid var(--border-subtle)",
            color: "var(--text-secondary)",
          }}
        >
          {notice}
        </div>
      )}

      {/* Main iframe stage */}
      <div
        style={{
          flex: 1,
          minHeight: 0,
          display: "flex",
          alignItems: "center",
          justifyContent: "center",
          padding: viewport === "desktop" ? 0 : 12,
          overflow: "auto",
        }}
      >
        {!activeAppId ? (
          <div style={{ color: "var(--text-muted)", textAlign: "center" }}>
            请在左侧选择或新建一个应用以启动实时同源预览。
          </div>
        ) : !fullIframeUrl ? (
          <div
            style={{
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 10,
              color: "var(--text-secondary)",
            }}
          >
            <div>当前应用服务尚未运行</div>
            <button className="btn btn-primary" onClick={onStartApp}>
              立即启动预览服务
            </button>
          </div>
        ) : (
          <iframe
            ref={iframeRef}
            data-testid="preview-iframe"
            title={`Jooy Preview (${activeService?.name ?? "app"})`}
            src={fullIframeUrl}
            style={{
              width: frameWidth,
              height: "100%",
              border: viewport === "desktop" ? "none" : "1px solid var(--border-strong)",
              borderRadius: viewport === "desktop" ? 0 : 12,
              background: "#ffffff",
            }}
          />
        )}
      </div>
    </section>
  );
}
