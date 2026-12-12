# Spike 04 · 三平台 Headless 截图回退链与 Linux 受限环境验证（M0-T08）

- **状态**：Verified（原型与实测用例已落入 `crates/jooy-preview/src/screenshot.rs`）
- **关联测试**：`crates/jooy-preview/src/screenshot.rs::tests::m0_t08_headless_screenshot_produces_valid_png_when_browser_present`

## 1. 验证目标

1. 在无桌面 GUI 在线（CLI / MCP Headless 模式）时，在 macOS、Windows、Linux 三端可靠获取本地预览页面的 PNG 截图并校验非空白图像尺寸。
2. 明确纯净 Linux（Ubuntu 24.04 AppArmor 非特权 userns 限制与极简容器缺失图形共享库，评审 `P0-6`）的安全处理与降级规范。

## 2. 实测结论与固化策略

1. **三平台浏览器自动探测顺序**：
   - 最高优先级：`JOOY_HEADLESS_BROWSER` 或 `~/.jooy/runtimes/browser/chrome-headless-shell`；
   - Windows：优先探测系统预装 **Microsoft Edge（`msedge.exe`）** → Google Chrome（零额外下载即可在全新 Windows 10/11 裸机完成无头截图）；
   - macOS：Google Chrome → Microsoft Edge → Chromium → Brave；
   - Linux：`chrome-headless-shell` → `google-chrome` → `chromium` → `microsoft-edge`。
2. **冷启动与常驻池性能对比**：
   - 单次冷启动 `--headless=new --screenshot` 经过 `jooy-preview` 反向代理渲染并完成 `IHDR` 尺寸校验，实测冷启动耗时约 **1.5s**（产出 1280×720 PNG ~13 KB）；
   - **M1-T10 优化**：在 `jooy-preview` 中使用 `chromiumoxide`（CDP）复用单个常驻无头浏览器进程、每次截图仅新建/关闭 Target Tab，可将单次截图延迟降至 **100–200 ms**。
3. **Linux 安全边界与极简容器依赖清单（`P0-6` 固化）**：
   - **严格回环校验**：`capture_loopback_screenshot_png` 强制校验目标 URL host 必须为 `127.0.0.1` / `localhost` / `[::1]`，拒绝一切外网 URL；仅在回环校验通过的前提下，Linux 端附加 `--no-sandbox --disable-dev-shm-usage` 以兼容 Ubuntu 24.04 AppArmor `apparmor_restrict_unprivileged_userns=1` 与容器窄 `/dev/shm`；
   - **共享库清单**：`.deb` 包 `Recommends` 与 `jooy doctor` `ldd` 检查表锁定 Chromium Headless 必需共享库：`libnss3`, `libnspr4`, `libatk1.0-0t64` (`libatk1.0-0`), `libatk-bridge2.0-0t64`, `libcups2t64`, `libdrm2`, `libxkbcommon0`, `libxcomposite1`, `libxdamage1`, `libxfixes3`, `libxrandr2`, `libgbm1`, `libpango-1.0-0`, `libcairo2`, `libasound2t64` (`libasound2`)。缺失时 `jooy doctor` 输出精确 `apt/dnf` 安装命令，Agent 可退回零依赖的 `preview.snapshot`（DOM 快照）。
