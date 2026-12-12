# Spike 01 · 三平台 Tauri iframe 预览、Cookie 持久化与反代 HMR 验证（M0-T05）

- **状态**：Verified（原型代码已落入 `crates/jooy-preview`、`preview-inject/` 与 `apps/desktop/src-tauri`）
- **关联测试**：`crates/jooy-preview/src/lib.rs::tests::ts_int_07_html_injection_same_origin_api_cookie_adaptation_and_ws_hmr`

## 1. 验证目标

1. Tauri v2 桌面主窗口（`tauri://localhost` / `http://tauri.localhost`）内嵌 `http://127.0.0.1:<proxy>` `<iframe>` 的 CSP 配置与跨平台 WebView 兼容性。
2. 反向代理在保持 Vite / Next.js WebSocket HMR 毫秒级透传的同时，如何可靠注入 `<script src="/__jooy/inject.js">` 而不破坏 JSON/二进制响应或压缩流。
3. 多服务场景（如电商 `storefront` + `admin` + `api`）下避免 CORS 与 `WKWebView` / `WebKitGTK` 跨站 iframe 丢弃 `HttpOnly` 登录/购物车 Session Cookie（评审 `P0-8`）。

## 2. 实测结论与固化规范

1. **上游压缩控制（`Accept-Encoding: identity`）**：
   - 本地回环网络（`127.0.0.1`）带宽极大、无需 gzip/br 传输压缩。代理向本地 dev server 转发请求时统一覆写 `Accept-Encoding: identity`，并过滤响应中的 `Content-Length` / `Transfer-Encoding` / `Content-Encoding`，仅当 `Content-Type` 含 `text/html` 时在 `</head>`（回退 `</body>`）前注入 `<script src="/__jooy/inject.js" data-jooy-injected="1"></script>`。实测 JSON API 与静态资源字节 100% 零篡改。
2. **多服务同源路由（`proxy_routes`）**：
   - 每个带预览界面的服务（如 `storefront`、`admin`）分配独立本地代理端口（避免 `/_next/static/*` 等根路径冲突）；
   - 在代理层按 `path_prefix`（如 `/api` → `api` 服务端口）做同源转发，前端无需配置跨端口 CORS 即可携带凭证请求后端。
3. **Local Dev Cookie 改写规范**：
   - 上游框架（如 NextAuth / Medusa / Express Session）常默认发出 `Secure; SameSite=None` 的 `Set-Cookie`。在 `http://127.0.0.1` iframe 内，WebKit（macOS `WKWebView` 与 Linux `WebKitGTK`）会直接丢弃带 `Secure` 的 HTTP Cookie 或拦截跨站 `SameSite=None`。
   - `jooy_preview::adapt_set_cookie_for_local_dev` 自动剥离回环响应中的 `Secure` 属性并归一化为 `SameSite=Lax`（配合同源 `/api` 转发，iframe 内请求属于同站请求），`HttpOnly` 保持不变。
4. **WebSocket HMR 双向透传**：
   - 在 `axum` 0.8 中使用 `Result<WebSocketUpgrade, WebSocketUpgradeRejection>` 提取器识别 `Upgrade: websocket` 请求，并通过 `tokio-tungstenite` 与上游 dev server 建立双向 `tokio::select!` 桥接，实测帧往返延迟 < 1 ms。
5. **Linux Wayland WebKitGTK 白屏防护**：
   - 在 `apps/desktop/src-tauri/src/lib.rs` 入口处检测 `WAYLAND_DISPLAY`，若未显式设置 `WEBKIT_DISABLE_DMABUF_RENDERER` 则默认置 `1`，规避 Wayland + NVIDIA/虚拟机驱动下的空白渲染问题。
