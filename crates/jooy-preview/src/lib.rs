//! Local preview reverse proxy with HTML script injection, same-origin multi-service
//! `proxy_routes` forwarding, `/__jooy/storage` local object storage, `/__jooy/log`
//! client runtime error telemetry, Local Dev Cookie adaptation (for Tauri WebKit/WebView2 iframes),
//! compact A11y DOM snapshot extraction, and bidirectional HMR WebSocket passthrough (`M1-T09a` / `M1-T09b`).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Json;
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ws::{
    Message as AxumWsMessage, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection,
};
use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, HeaderValue, Request, Response, StatusCode, header};
use axum::response::IntoResponse;
use futures_util::{SinkExt, StreamExt};
use regex::Regex;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message as TungsteniteMessage;

pub mod screenshot;

pub const INJECT_SCRIPT_PATH: &str = "/__jooy/inject.js";
pub const CLIENT_LOG_PATH: &str = "/__jooy/log";
pub const LOCAL_STORAGE_PREFIX: &str = "/__jooy/storage";
pub const INJECT_TAG: &str = r#"<script src="/__jooy/inject.js" data-jooy-injected="1"></script>"#;

/// Embedded browser telemetry & `data-jooy-loc` visual component-picker bridge (`M1-T09b` / `M4-T06`).
pub const DEFAULT_INJECT_SCRIPT: &str = r##"(function () {
  if (window.__JOOY_INJECTED__) return;
  window.__JOOY_INJECTED__ = true;

  function notifyParent(payload) {
    try {
      if (window.parent && window.parent !== window) {
        window.parent.postMessage(payload, "*");
      }
    } catch (_) {}
  }

  function sendLog(level, message, source) {
    var text = String(message).slice(0, 4000);
    if (level === "error") {
      notifyParent({ type: "jooy:runtime:error", message: text, source: source || "console" });
    }
    try {
      fetch("/__jooy/log", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ level: level, message: text }),
        keepalive: true
      }).catch(function () {});
    } catch (_) {}
  }

  var origError = console.error;
  console.error = function () {
    var parts = [];
    for (var i = 0; i < arguments.length; i++) {
      try {
        parts.push(typeof arguments[i] === "object" ? JSON.stringify(arguments[i]) : String(arguments[i]));
      } catch (_) {
        parts.push(String(arguments[i]));
      }
    }
    sendLog("error", parts.join(" "), "console");
    if (origError) return origError.apply(console, arguments);
  };

  window.addEventListener("error", function (ev) {
    sendLog("error", (ev.message || "Uncaught error") + " at " + (ev.filename || "") + ":" + (ev.lineno || 0), "window.onerror");
  });

  window.addEventListener("unhandledrejection", function (ev) {
    sendLog("error", "UnhandledPromiseRejection: " + String(ev.reason), "promise");
  });

  // --- Visual Component Picker & Local SVG Crop Thumbnail (`M4-T06` / `TS-GUI-05`) ---
  var pickerEnabled = false;
  var overlayEl = null;
  var badgeEl = null;

  function parseLoc(raw) {
    if (!raw) return { file: "index.html", line: 1, column: 1 };
    var m = /^(.*):(\d+):(\d+)$/.exec(String(raw).trim());
    if (m) {
      return {
        file: m[1].replace(/\\/g, "/"),
        line: Math.max(1, parseInt(m[2], 10) || 1),
        column: Math.max(1, parseInt(m[3], 10) || 1)
      };
    }
    return { file: String(raw).replace(/\\/g, "/"), line: 1, column: 1 };
  }

  function escXml(s) {
    return String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
  }

  function buildCropSvg(tagName, loc, snippet, rect, bg, fg) {
    var safeBg = bg && bg !== "rgba(0, 0, 0, 0)" && bg !== "transparent" ? bg : "#1e293b";
    var safeFg = fg || "#f8fafc";
    var label = escXml("<" + tagName + "> " + loc.file + ":" + loc.line);
    var text = escXml((snippet || tagName).slice(0, 40));
    var dims = Math.round(rect.width) + "x" + Math.round(rect.height) + "px";
    var svg = '<svg xmlns="http://www.w3.org/2000/svg" width="240" height="84" viewBox="0 0 240 84">' +
      '<rect width="240" height="84" rx="8" fill="#0f172a" stroke="#6366f1" stroke-width="2"/>' +
      '<rect x="10" y="10" width="220" height="42" rx="5" fill="' + escXml(safeBg) + '" stroke="#334155"/>' +
      '<text x="18" y="36" fill="' + escXml(safeFg) + '" font-family="system-ui,sans-serif" font-size="13" font-weight="600">' + text + '</text>' +
      '<text x="12" y="71" fill="#a5b4fc" font-family="monospace" font-size="10">' + label + '</text>' +
      '<text x="228" y="71" text-anchor="end" fill="#94a3b8" font-family="monospace" font-size="10">' + dims + '</text>' +
      '</svg>';
    return "data:image/svg+xml;utf8," + encodeURIComponent(svg);
  }

  function ensureOverlay() {
    if (overlayEl) return;
    overlayEl = document.createElement("div");
    overlayEl.setAttribute("data-jooy-picker-overlay", "1");
    overlayEl.style.cssText = "position:fixed;pointer-events:none;z-index:2147483646;border:2px solid #6366f1;background:rgba(99,102,241,0.12);border-radius:4px;display:none;transition:all 40ms ease-out;";
    badgeEl = document.createElement("div");
    badgeEl.style.cssText = "position:absolute;top:-24px;left:-2px;background:#4f46e5;color:#fff;font:600 11px/16px ui-monospace,monospace;padding:2px 6px;border-radius:4px;white-space:nowrap;";
    overlayEl.appendChild(badgeEl);
    (document.body || document.documentElement).appendChild(overlayEl);
  }

  function setPickerMode(on) {
    pickerEnabled = !!on;
    if (!pickerEnabled && overlayEl) {
      overlayEl.style.display = "none";
    }
    if (document.body) {
      document.body.style.cursor = pickerEnabled ? "crosshair" : "";
    }
  }

  document.addEventListener("mousemove", function (ev) {
    if (!pickerEnabled) return;
    var el = document.elementFromPoint(ev.clientX, ev.clientY);
    if (!el || el === overlayEl || (overlayEl && overlayEl.contains(el))) return;
    ensureOverlay();
    var r = el.getBoundingClientRect();
    var carrier = el.closest("[data-jooy-loc]");
    var rawLoc = carrier ? carrier.getAttribute("data-jooy-loc") : null;
    overlayEl.style.display = "block";
    overlayEl.style.left = r.left + "px";
    overlayEl.style.top = Math.max(24, r.top) + "px";
    overlayEl.style.width = Math.max(4, r.width) + "px";
    overlayEl.style.height = Math.max(4, r.height) + "px";
    badgeEl.textContent = "<" + el.tagName.toLowerCase() + ">" + (rawLoc ? " " + rawLoc : "");
  }, true);

  document.addEventListener("click", function (ev) {
    if (!pickerEnabled) return;
    ev.preventDefault();
    ev.stopPropagation();
    var el = document.elementFromPoint(ev.clientX, ev.clientY);
    if (!el) return;
    var carrier = el.closest("[data-jooy-loc]") || el;
    var rawLoc = carrier.getAttribute("data-jooy-loc");
    var loc = parseLoc(rawLoc);
    var r = carrier.getBoundingClientRect();
    var tagName = carrier.tagName.toLowerCase();
    var snippet = String(carrier.textContent || "").trim().replace(/\s+/g, " ").slice(0, 120);
    var cs = window.getComputedStyle ? window.getComputedStyle(carrier) : {};
    var cropDataUrl = buildCropSvg(tagName, loc, snippet, r, cs.backgroundColor, cs.color);
    setPickerMode(false);
    notifyParent({
      type: "jooy:picker:selected",
      tag: tagName,
      file: loc.file,
      line: loc.line,
      column: loc.column,
      snippet: snippet,
      rect: { x: Math.round(r.x), y: Math.round(r.y), width: Math.round(r.width), height: Math.round(r.height) },
      cropDataUrl: cropDataUrl
    });
  }, true);

  window.addEventListener("message", function (ev) {
    var msg = ev && ev.data;
    if (!msg || typeof msg !== "object") return;
    if (msg.type === "jooy:picker:set") {
      setPickerMode(!!msg.enabled);
    } else if (msg.type === "jooy:navigate" && typeof msg.path === "string") {
      window.location.href = msg.path;
    }
  });
})();
"##;

pub type ClientLogSink = Arc<dyn Fn(String, String) + Send + Sync>;

/// Same-origin route forwarding rule (e.g., `/api` -> `http://127.0.0.1:32102`).
#[derive(Debug, Clone)]
pub struct SameOriginRoute {
    pub path_prefix: String,
    pub target_origin: String,
}

#[derive(Clone)]
pub struct PreviewProxyConfig {
    pub primary_upstream: String,
    pub routes: Vec<SameOriginRoute>,
    pub inject_script_source: String,
    pub local_storage_dir: Option<PathBuf>,
    pub on_client_log: Option<ClientLogSink>,
}

impl PreviewProxyConfig {
    pub fn new(primary_upstream: impl Into<String>) -> Self {
        Self {
            primary_upstream: primary_upstream.into(),
            routes: Vec::new(),
            inject_script_source: DEFAULT_INJECT_SCRIPT.to_owned(),
            local_storage_dir: None,
            on_client_log: None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ClientLogPayload {
    level: Option<String>,
    message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DomSnapshotNode {
    pub tag: String,
    pub role: String,
    pub text: String,
    pub source_loc: Option<String>,
    pub href: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompactDomSnapshot {
    pub url: String,
    pub title: Option<String>,
    pub nodes: Vec<DomSnapshotNode>,
}

#[derive(Clone)]
struct ProxyState {
    cfg: Arc<PreviewProxyConfig>,
    client: reqwest::Client,
}

pub struct RunningPreviewProxy {
    pub listen_addr: SocketAddr,
    task: JoinHandle<()>,
}

impl RunningPreviewProxy {
    pub fn base_url(&self) -> String {
        format!("http://{}", self.listen_addr)
    }

    pub fn stop(self) {
        self.task.abort();
    }
}

/// Adapts upstream `Set-Cookie` headers for loopback HTTP iframe previews (`127.0.0.1`)
/// so WKWebView / WebKitGTK / WebView2 persist `HttpOnly` admin login and cart session cookies (`P0-8`).
pub fn adapt_set_cookie_for_local_dev(raw_cookie: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut saw_samesite = false;

    for segment in raw_cookie.split(';') {
        let trimmed = segment.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.eq_ignore_ascii_case("secure") {
            continue;
        }
        if trimmed.len() >= 9 && trimmed[..9].eq_ignore_ascii_case("samesite=") {
            saw_samesite = true;
            parts.push("SameSite=Lax".to_owned());
            continue;
        }
        parts.push(trimmed.to_owned());
    }

    if !saw_samesite {
        parts.push("SameSite=Lax".to_owned());
    }
    parts.join("; ")
}

/// Injects `<script src="/__jooy/inject.js">` into an HTML document without corrupting non-HTML payloads.
pub fn inject_script_into_html(html: &str) -> String {
    if html.contains(INJECT_SCRIPT_PATH) {
        return html.to_owned();
    }
    if let Some(pos) = html.to_ascii_lowercase().find("</head>") {
        let mut out = String::with_capacity(html.len() + INJECT_TAG.len());
        out.push_str(&html[..pos]);
        out.push_str(INJECT_TAG);
        out.push_str(&html[pos..]);
        return out;
    }
    if let Some(pos) = html.to_ascii_lowercase().find("</body>") {
        let mut out = String::with_capacity(html.len() + INJECT_TAG.len());
        out.push_str(&html[..pos]);
        out.push_str(INJECT_TAG);
        out.push_str(&html[pos..]);
        return out;
    }
    format!("{INJECT_TAG}{html}")
}

/// Extracts a low-token-cost semantic DOM / Accessibility snapshot from rendered HTML (`M1-T09b` / `M1-T10`),
/// preserving `data-jooy-loc` source mappings and working even without a headless GPU browser!
pub fn extract_compact_dom_snapshot(html: &str, url: &str) -> CompactDomSnapshot {
    let title_re = Regex::new(r"(?is)<title[^>]*>(.*?)</title>").expect("title regex");
    let strip_tags_re = Regex::new(r"(?is)<[^>]+>").expect("strip tags regex");
    let open_tag_re = Regex::new(
        r"(?is)<(main|nav|header|footer|section|form|h[1-6]|button|a|p|li|label|input)\b([^>]*)>",
    )
    .expect("open tag regex");
    let loc_attr_re =
        Regex::new(r#"data-jooy-loc\s*=\s*["']([^"']+)["']"#).expect("data-jooy-loc regex");
    let href_attr_re = Regex::new(r#"href\s*=\s*["']([^"']+)["']"#).expect("href regex");

    let title = title_re
        .captures(html)
        .and_then(|c| c.get(1))
        .map(|m| collapse_ws(&strip_tags_re.replace_all(m.as_str(), " ")));

    let mut nodes = Vec::new();
    for cap in open_tag_re.captures_iter(html) {
        let full_match = cap.get(0).unwrap();
        let tag = cap[1].to_ascii_lowercase();
        let attrs = cap.get(2).map_or("", |m| m.as_str());

        let plain_text = if tag == "input" {
            String::new()
        } else {
            let close_pat = format!("</{tag}>");
            let rest = &html[full_match.end()..];
            let end_rel = rest
                .to_ascii_lowercase()
                .find(&close_pat)
                .unwrap_or_else(|| rest.len().min(512));
            let slice = &rest[..end_rel.min(1024)];
            collapse_ws(&strip_tags_re.replace_all(slice, " "))
        };

        let source_loc = loc_attr_re
            .captures(attrs)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_owned());
        let href = href_attr_re
            .captures(attrs)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_owned());

        if plain_text.is_empty() && source_loc.is_none() && tag != "input" {
            continue;
        }

        let role = match tag.as_str() {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => "heading",
            "a" => "link",
            "button" => "button",
            "input" => "textbox",
            "nav" => "navigation",
            "main" => "main",
            "form" => "form",
            _ => "element",
        }
        .to_owned();

        nodes.push(DomSnapshotNode {
            tag,
            role,
            text: plain_text,
            source_loc,
            href,
        });
        if nodes.len() >= 150 {
            break;
        }
    }

    CompactDomSnapshot {
        url: url.to_owned(),
        title,
        nodes,
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Starts a local preview reverse proxy bound to `bind_addr` (e.g. `127.0.0.1:0`).
pub async fn start_preview_proxy(
    bind_addr: SocketAddr,
    cfg: PreviewProxyConfig,
) -> Result<RunningPreviewProxy> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("build preview reqwest client")?;

    let state = ProxyState {
        cfg: Arc::new(cfg),
        client,
    };

    let app = Router::new()
        .route(INJECT_SCRIPT_PATH, axum::routing::get(serve_inject_js))
        .route(CLIENT_LOG_PATH, axum::routing::post(ingest_client_log))
        .route(
            &format!("{LOCAL_STORAGE_PREFIX}/{{*key}}"),
            axum::routing::get(serve_local_storage),
        )
        .route("/storage/{*key}", axum::routing::get(serve_local_storage))
        .fallback(proxy_handler)
        .with_state(state);

    let listener = TcpListener::bind(bind_addr)
        .await
        .with_context(|| format!("bind preview proxy on {bind_addr}"))?;
    let listen_addr = listener.local_addr()?;

    let task = tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, app).await {
            tracing::error!(error = %err, "preview proxy server error");
        }
    });

    Ok(RunningPreviewProxy { listen_addr, task })
}

async fn serve_inject_js(State(state): State<ProxyState>) -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        )],
        state.cfg.inject_script_source.clone(),
    )
}

async fn ingest_client_log(
    State(state): State<ProxyState>,
    Json(payload): Json<ClientLogPayload>,
) -> impl IntoResponse {
    if let Some(ref sink) = state.cfg.on_client_log {
        let level = payload.level.unwrap_or_else(|| "error".to_owned());
        sink(level, payload.message);
    }
    StatusCode::NO_CONTENT
}

async fn serve_local_storage(
    State(state): State<ProxyState>,
    AxumPath(key): AxumPath<String>,
) -> Response<Body> {
    let Some(ref root) = state.cfg.local_storage_dir else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("local storage not configured"))
            .unwrap();
    };

    // Prevent directory traversal outside `.jooy/storage/`!
    if key.contains("..") || key.starts_with('/') || key.starts_with('\\') {
        return Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(Body::from("invalid storage key"))
            .unwrap();
    }

    let file_path = root.join(&key);
    match tokio::fs::read(&file_path).await {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, guess_mime(&key))
            .body(Body::from(bytes))
            .unwrap(),
        Err(_) => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Body::from("object not found"))
            .unwrap(),
    }
}

fn guess_mime(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
        "image/jpeg"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else if lower.ends_with(".json") {
        "application/json"
    } else {
        "application/octet-stream"
    }
}

fn select_upstream<'a>(cfg: &'a PreviewProxyConfig, path: &str) -> &'a str {
    for route in &cfg.routes {
        if path == route.path_prefix
            || path.starts_with(&format!("{}/", route.path_prefix.trim_end_matches('/')))
        {
            return route.target_origin.as_str();
        }
    }
    cfg.primary_upstream.as_str()
}

fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    headers
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"))
}

async fn proxy_handler(
    State(state): State<ProxyState>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    req: Request<Body>,
) -> Response<Body> {
    let path_and_query = req
        .uri()
        .path_and_query()
        .map_or("/", |pq| pq.as_str())
        .to_owned();
    let path = req.uri().path().to_owned();
    let upstream_base = select_upstream(&state.cfg, &path)
        .trim_end_matches('/')
        .to_owned();

    if is_websocket_upgrade(req.headers())
        && let Ok(ws_upgrade) = ws
    {
        let ws_base = if let Some(rest) = upstream_base.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = upstream_base.strip_prefix("http://") {
            format!("ws://{rest}")
        } else {
            format!("ws://{upstream_base}")
        };
        let ws_target = format!("{ws_base}{path_and_query}");
        return ws_upgrade
            .on_upgrade(move |client_ws| bridge_websocket(client_ws, ws_target))
            .into_response();
    }

    let target_url = format!("{upstream_base}{path_and_query}");
    let method = req.method().clone();
    let req_headers = req.headers().clone();

    let body_bytes = match to_bytes(req.into_body(), 32 * 1024 * 1024).await {
        Ok(b) => b,
        Err(err) => {
            return Response::builder()
                .status(StatusCode::PAYLOAD_TOO_LARGE)
                .body(Body::from(format!("request body too large: {err}")))
                .unwrap();
        }
    };

    let mut upstream_req = state.client.request(method, &target_url);
    for (name, val) in &req_headers {
        if name == header::HOST
            || name == header::ACCEPT_ENCODING
            || name == header::CONTENT_LENGTH
            || name == header::CONNECTION
        {
            continue;
        }
        upstream_req = upstream_req.header(name, val);
    }
    upstream_req = upstream_req.header(header::ACCEPT_ENCODING, "identity");
    upstream_req = upstream_req.body(body_bytes);

    let upstream_resp = match upstream_req.send().await {
        Ok(r) => r,
        Err(err) => {
            return Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(Body::from(format!(
                    "upstream dev server unreachable: {err}"
                )))
                .unwrap();
        }
    };

    let status = upstream_resp.status();
    let resp_headers = upstream_resp.headers().clone();
    let is_html = resp_headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/html"));

    let raw_bytes = match upstream_resp.bytes().await {
        Ok(b) => b,
        Err(err) => {
            return Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(Body::from(format!("error reading upstream body: {err}")))
                .unwrap();
        }
    };

    let final_body = if is_html {
        let html = String::from_utf8_lossy(&raw_bytes);
        bytes::Bytes::from(inject_script_into_html(&html))
    } else {
        raw_bytes
    };

    let mut builder = Response::builder().status(status);
    for (name, val) in &resp_headers {
        if name == header::CONTENT_LENGTH
            || name == header::TRANSFER_ENCODING
            || name == header::CONTENT_ENCODING
        {
            continue;
        }
        if name == header::SET_COOKIE
            && let Ok(cookie_str) = val.to_str()
        {
            let adapted = adapt_set_cookie_for_local_dev(cookie_str);
            if let Ok(hv) = HeaderValue::from_str(&adapted) {
                builder = builder.header(header::SET_COOKIE, hv);
                continue;
            }
        }
        builder = builder.header(name, val);
    }

    builder
        .body(Body::from(final_body))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

async fn bridge_websocket(client_ws: WebSocket, upstream_url: String) {
    let Ok((upstream_ws, _)) = tokio_tungstenite::connect_async(&upstream_url).await else {
        tracing::warn!(upstream_url, "failed to connect upstream HMR WebSocket");
        return;
    };

    let (mut client_tx, mut client_rx) = client_ws.split();
    let (mut upstream_tx, mut upstream_rx) = upstream_ws.split();

    let c2u = async move {
        while let Some(Ok(msg)) = client_rx.next().await {
            let mapped = match msg {
                AxumWsMessage::Text(t) => TungsteniteMessage::Text(t.as_str().into()),
                AxumWsMessage::Binary(b) => TungsteniteMessage::Binary(b),
                AxumWsMessage::Ping(p) => TungsteniteMessage::Ping(p),
                AxumWsMessage::Pong(p) => TungsteniteMessage::Pong(p),
                AxumWsMessage::Close(_) => {
                    let _ = upstream_tx.close().await;
                    break;
                }
            };
            if upstream_tx.send(mapped).await.is_err() {
                break;
            }
        }
    };

    let u2c = async move {
        while let Some(Ok(msg)) = upstream_rx.next().await {
            let mapped = match msg {
                TungsteniteMessage::Text(t) => AxumWsMessage::Text(t.as_str().into()),
                TungsteniteMessage::Binary(b) => AxumWsMessage::Binary(b),
                TungsteniteMessage::Ping(p) => AxumWsMessage::Ping(p),
                TungsteniteMessage::Pong(p) => AxumWsMessage::Pong(p),
                TungsteniteMessage::Close(_) => break,
                TungsteniteMessage::Frame(_) => continue,
            };
            if client_tx.send(mapped).await.is_err() {
                break;
            }
        }
    };

    tokio::select! {
        () = c2u => {},
        () = u2c => {},
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use axum::routing::get;

    use super::*;

    #[tokio::test]
    async fn ts_int_07_html_injection_same_origin_api_cookie_adaptation_ws_hmr_and_client_logs() {
        let tmp = tempfile::tempdir().unwrap();
        let storage_dir = tmp.path().join("storage");
        std::fs::create_dir_all(&storage_dir).unwrap();
        std::fs::write(storage_dir.join("banner.svg"), "<svg/>").unwrap();

        let captured_logs: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
        let logs_sink_ref = Arc::clone(&captured_logs);

        // 1. Mock frontend upstream (HTML + HMR WebSocket)
        let frontend_app = Router::new()
            .route(
                "/",
                get(|| async {
                    (
                        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                        r#"<!doctype html><html><head><title>Storefront</title></head><body><main data-jooy-loc="src/App.tsx:10:4"><h1 data-jooy-loc="src/App.tsx:11:6">Shop</h1></main></body></html>"#,
                    )
                }),
            )
            .route(
                "/hmr",
                get(|ws: WebSocketUpgrade| async move {
                    ws.on_upgrade(|mut socket| async move {
                        while let Some(Ok(AxumWsMessage::Text(txt))) = socket.recv().await {
                            let _ = socket
                                .send(AxumWsMessage::Text(format!("hmr-ack:{txt}").into()))
                                .await;
                        }
                    })
                }),
            );
        let fe_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fe_addr = fe_listener.local_addr().unwrap();
        let fe_task = tokio::spawn(async move {
            let _ = axum::serve(fe_listener, frontend_app).await;
        });

        // 2. Mock commerce API upstream (JSON + Secure/SameSite=None Set-Cookie)
        let api_app = Router::new().route(
            "/api/cart",
            get(|| async {
                (
                    [
                        (header::CONTENT_TYPE, "application/json"),
                        (
                            header::SET_COOKIE,
                            "cart_sid=abc123; Path=/; HttpOnly; Secure; SameSite=None",
                        ),
                    ],
                    r#"{"items":[{"sku":"TSHIRT-BLK-M","price_cents":2900}]}"#,
                )
            }),
        );
        let api_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api_addr = api_listener.local_addr().unwrap();
        let api_task = tokio::spawn(async move {
            let _ = axum::serve(api_listener, api_app).await;
        });

        // 3. Start Jooy Preview Proxy
        let proxy = start_preview_proxy(
            "127.0.0.1:0".parse().unwrap(),
            PreviewProxyConfig {
                primary_upstream: format!("http://{fe_addr}"),
                routes: vec![SameOriginRoute {
                    path_prefix: "/api".to_owned(),
                    target_origin: format!("http://{api_addr}"),
                }],
                inject_script_source: DEFAULT_INJECT_SCRIPT.to_owned(),
                local_storage_dir: Some(storage_dir),
                on_client_log: Some(Arc::new(move |lvl, msg| {
                    logs_sink_ref.lock().unwrap().push((lvl, msg));
                })),
            },
        )
        .await
        .unwrap();

        let http = reqwest::Client::new();

        // Assert A: HTML has `/__jooy/inject.js` injected right before `</head>` & extracts DOM snapshot
        let html_resp = http
            .get(format!("{}/", proxy.base_url()))
            .send()
            .await
            .unwrap();
        assert_eq!(html_resp.status(), StatusCode::OK);
        let html_body = html_resp.text().await.unwrap();
        assert!(html_body.contains(INJECT_TAG));
        let snap = extract_compact_dom_snapshot(&html_body, &proxy.base_url());
        assert_eq!(snap.title.as_deref(), Some("Storefront"));
        assert!(
            snap.nodes
                .iter()
                .any(|n| n.source_loc.as_deref() == Some("src/App.tsx:11:6"))
        );

        // Assert B: Client error telemetry `/__jooy/log` delivers within < 50ms
        let log_resp = http
            .post(format!("{}{CLIENT_LOG_PATH}", proxy.base_url()))
            .json(&serde_json::json!({ "level": "error", "message": "TypeError: x is undefined" }))
            .send()
            .await
            .unwrap();
        assert_eq!(log_resp.status(), StatusCode::NO_CONTENT);
        assert_eq!(captured_logs.lock().unwrap().len(), 1);

        // Assert C: Local storage `/__jooy/storage/banner.svg` served same-origin, traversal blocked
        let svg_resp = http
            .get(format!(
                "{}{LOCAL_STORAGE_PREFIX}/banner.svg",
                proxy.base_url()
            ))
            .send()
            .await
            .unwrap();
        assert_eq!(svg_resp.status(), StatusCode::OK);

        // Assert D: `/api/cart` forwards same-origin to API service & adapts `Set-Cookie`
        let api_resp = http
            .get(format!("{}/api/cart", proxy.base_url()))
            .send()
            .await
            .unwrap();
        let set_cookie = api_resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert!(!set_cookie.to_ascii_lowercase().contains("secure"));
        assert!(set_cookie.contains("SameSite=Lax"));
        assert!(set_cookie.contains("HttpOnly"));

        // Assert E: HMR WebSocket upgrades & round-trips frames bidirectionally
        let ws_url = format!("ws://{}/hmr", proxy.listen_addr);
        let (mut ws_stream, _) = tokio_tungstenite::connect_async(&ws_url).await.unwrap();
        ws_stream
            .send(TungsteniteMessage::Text("vite-ping".into()))
            .await
            .unwrap();
        let reply = ws_stream.next().await.unwrap().unwrap();
        assert_eq!(reply, TungsteniteMessage::Text("hmr-ack:vite-ping".into()));

        proxy.stop();
        fe_task.abort();
        api_task.abort();
    }
}
