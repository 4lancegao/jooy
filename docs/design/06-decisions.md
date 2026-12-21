# 06 · 关键技术决策（ADR 汇总）

格式：背景 → 选项 → 决策 → 代价。状态：全部 **Accepted**（经跨模型架构评审定稿，作为 M0 实施基线）。

---

## ADR-001 桌面框架：Tauri v2（Accepted）

- **理由**：安装包与内存远小于 Electron（Dyad 安装后 512 MB）；Rust 后端天然适合做常驻 daemon、跨平台进程托管、反向代理与托管运行时；Tauri v2 的 capabilities/permissions 模型适合严格收紧前端 IPC；原生覆盖 **macOS、Linux、Windows** 三大桌面平台。
- **代价**：系统 WebView 存在平台差异（macOS WKWebView、Linux WebKitGTK、Windows WebView2）——预览 iframe、Monaco、剪贴板、Wayland 渲染等需三平台 CI 矩阵测试（见 [07-cross-platform-ootb.md](./07-cross-platform-ootb.md)）。

## ADR-002 Fork Dyad 换壳 vs 全新实现（Accepted）

| 选项 | 优点 | 缺点 |
|---|---|---|
| A. Fork Dyad，把 Electron 主进程跑在 Node sidecar 里，Tauri 只当壳 | 初期功能追平快 | 主进程与 Electron `ipcMain` 深度耦合；混有 FSL 授权的 `src/pro`；无法自然得到 headless / CLI / MCP 一体化架构；长期维护包袱重 |
| **B. 以 Dyad 为产品参照，全新设计并用 Rust 实现核心引擎** | 第一天就是 API-first / headless；单引擎三入口；许可证 100% 干净；跨平台进程与运行时管控更稳 | 需要系统化拆分里程碑与验收测试 |

- **决策**：**B**。绝不使用 Dyad `src/pro`（FSL）代码与提示词；Apache-2.0 部分仅做产品能力对标，不直接拷贝代码。

## ADR-003 引擎形态：独立常驻 daemon，GUI 也是客户端（Accepted）

- **选项**：A. 引擎内嵌在 Tauri 进程；B. 每用户一个独立 `jooy daemon`。
- **决策**：**B**（详见 [03-architecture §2.2](./03-architecture.md)）。同一个 `jooy` 二进制既可作为 CLI / MCP / daemon 独立运行，也作为 Tauri sidecar 随桌面安装包分发。
- **代价**：多一层本地 IPC（UDS / Windows Named Pipe，延迟 < 1 ms）及版本握手、空闲退出管理。

## ADR-004 内置 Agent：嵌入开源 `pi`（RPC 子进程 + 扩展），对所有模型开放（Accepted）

| 选项 | 优点 | 缺点 |
|---|---|---|
| A. Rust 从零自研 LLM 网关与 Agent Loop | 纯单二进制 | 需自行维护 20+ 模型协议差异、prompt caching、thinking、会话树压缩、OAuth/订阅登录，极易在模型兼容上掉队 |
| **B. 嵌入开源 `pi`（`@earendil-works/pi-coding-agent`，MIT）** | `pi-ai` 原生支持 20+ 云端 provider、Ollama/LM Studio/vLLM/llama.cpp 本地模型及主流订阅登录；自带 JSONL 分支会话树、上下文压缩、MCP 客户端与完善 RPC 协议；不锁定任何单一厂商 | 需要 Node ≥ 22.19 运行时（与运行 Vite/Next 应用所需 Node 完美复用，由 `jooy-runtime` 统一托管） |

- **决策**：**B**。以 `pi --mode rpc` 子进程方式运行，配合 `pi-extension-jooy` 扩展注入 Jooy 预览/日志/检查工具与 `tool_call` 安全沙箱钩子；**不 fork `pi` 上游**，锁定经过测试的 bundle 版本随安装包分发。

## ADR-005 与外部编码 Agent 的边界：不内嵌闭源 Agent，双向开放标准协议（Accepted）

- **决策**：Jooy **不内嵌 Claude Code、Codex 等专有/闭源 Agent** 作为内置大脑。
  - **对内**：唯一内置 Agent 是开源、全模型开放的 `pi`。
  - **对外**：Claude Code、Codex、Cursor、Gemini CLI、OpenClaw 等任何外部 Agent 都是 Jooy 的**一等公民调用方**，通过 `jooy mcp` 或 `jooy` CLI 驱动 Jooy 的全部环境、预览、截图、日志和版本能力。

## ADR-006 MCP Server SDK：`rmcp`（官方 Rust SDK）（Accepted）

- 支持 stdio 与 Streamable HTTP、tools / resources（含订阅）/ prompts、progress notifications。
- 工具 JSON Schema 由 `jooy-types` 的 `schemars` 自动生成，与 CLI `--json` 契约、前端 `specta` TS 类型同源，杜绝接口漂移。

## ADR-007 Git 策略：`git2` 负责本地零依赖版本库，系统 `git` 优先负责远程（Accepted）

- 本地 init / status / checkpoint(commit) / diff / revert / log 全部走 **`git2`（vendored libgit2）**——用户电脑没装 `git` 也能开箱使用完整版本时间线与回滚。
- 远程 push / pull / clone 优先调用系统 `git`（无缝复用用户 SSH key 与 credential helper）；若系统未装 `git`，回退 `git2` HTTPS + OS keychain token。

## ADR-008 存储与密钥：SQLite（`sqlx`）+ OS Keychain（含 Linux 无桌面加密回退）（Accepted）

- 结构化索引与审计用 `sqlx` + SQLite（内嵌迁移，WAL 模式）；对话正文直接采用 `pi` 的 JSONL 会话树文件；App 核心配置写入仓库 `.jooy/app.toml`（目录拷走即可 `jooy app import`）。
- 密钥优先存 OS 原生凭据库（macOS Keychain、Windows Credential Manager、Linux Secret Service）；在无 D-Bus 桌面钥匙串的 Linux/WSL/服务器环境采用**诚实三档策略**（① 环境变量直读；② `JOOY_VAULT_PASSPHRASE` 或 `jooy vault unlock` 解锁 Argon2id + ChaCha20-Poly1305 加密文件 `~/.jooy/vault.age` 至 daemon 内存；③ 显式 opt-in 的 `0600` 免密文件并由 `jooy doctor` 告警，绝不做硬编码口令的虚假加密）。

## ADR-009 预览代理与双通道截图（Accepted）

- `jooy-preview` 在本地反向代理层对 HTML 注入监控与点选脚本，原样透传 WebSocket（Vite/Next HMR），并支持多服务路径/标签路由。
- 截图双通道：GUI 打开时优先页内快速截图；Headless / CLI / MCP 无窗口时走 `chromiumoxide`（CDP）驱动本机 Chrome / Edge（Windows 预装）/ Chromium，均未安装时由 `jooy-runtime` 自动拉取 `chrome-headless-shell`。

## ADR-010 开箱即用策略：托管运行时 `jooy-runtime` + 共享依赖缓存（Accepted）

- **背景**：普通用户或全新 Windows/macOS/Linux 环境往往未安装 Node ≥ 22.19、pnpm、git 或 Chrome，传统开发工具在此直接报错退出。
- **决策**：内置 `jooy-runtime` 模块：
  1. 自动识别系统合格 Node（含登录态 PATH 解析），缺失或版本过低时自动下载校验便携版 **Node 22 LTS + pnpm** 到 `~/.jooy/runtimes/`（支持镜像配置与完整离线安装包变体）；
  2. 全局共享内容寻址 `~/.jooy/pnpm-store` + 内置模板预热包，避免每次新建项目重复下载几百 MB `node_modules`；
  3. 首次启动自动探测本地 Ollama / LM Studio 与环境变量 API Key，实现“装完即跑”。

## ADR-011 电商及复杂业务可扩展架构：核心留缝 + Domain Pack 机制（Accepted）

- **背景**：后续客户会直接用 Jooy 构建真实电商平台（多端服务、商品/库存数据库、支付网关、异步 Webhook、测试/生产严格隔离、容器化部署）。
- **决策**：不在 `jooy-core` 硬编码电商业务逻辑，而是在 M1–M2 核心数据结构中**一次性预留六大扩展接口**（详见 [08-ecommerce-extensibility.md](./08-ecommerce-extensibility.md)）：
  1. `.jooy/app.toml` 原生采用 `[[services]]` 多服务清单与生命周期钩子（`db_migrate` / `db_seed` / `db_snapshot` / `db_restore`）；
  2. 版本表预留 `state_snapshot_ref`，支持“代码 commit + 数据库快照”同步回滚；
  3. 环境变量与权限引擎内置 `sandbox` vs `live` 隔离（`X-sandbox` 与 `X-live` 风险分级）；
  4. `jooy-preview` 预留本地 Webhook 录制与签名模拟重放网关（`/__jooy/webhooks`）；
  5. `jooy-integrations` 定义标准化 Trait（`DatabaseProvider`、`ObjectStorageProvider`、`WebhookSimulator`、`DeploymentProvider`、`TunnelProvider`、`CheckProvider`）；
  6. 模板升级为可参数化的 **Domain Pack + Feature Module** 规范（附带领域 `AGENTS.md`、pi Skills、安全检查器与推荐 MCP 预设）。

## ADR-012 桌面前端技术栈（Accepted）

- React 19 + Vite + TanStack Router / TanStack Query + Tailwind CSS v4 + shadcn/ui + Monaco Editor + xterm.js；Rust ↔ TS 类型由 `specta` 自动生成。

## ADR-013 许可证与仓库策略：MITNC-1.0，全量公开（Accepted）

- **全部自有源码采用 MITNC-1.0**（`LicenseRef-MITNC-1.0`）：对除 Anthropic, PBC 及其关联方以外的使用者授予 MIT 风格权利。该许可证是 source-available，不是 OSI 开源或 FSF 自由软件。
- 第三方依赖继续保留其原有许可证（例如 `pi` 的 MIT），不把上游代码改写成 MITNC-1.0。
- 无任何 `pro/` 闭源或 FSL 目录。GitHub 仓库**直接公开**开发，所有架构设计、评测集与路线图透明演进。

## ADR-014 项目名称：`Jooy`（Accepted）

- 正式定名 **Jooy**（CLI / 二进制：`jooy`，数据与配置根目录统一由 `JOOY_HOME` 控制，默认三平台均为 `~/.jooy` / `%USERPROFILE%\.jooy`，仅 Unix IPC socket 置于短路径 `$XDG_RUNTIME_DIR` 或 `$TMPDIR`；应用工作区默认：`~/jooy-apps`，项目元数据：`.jooy/app.toml`，MCP URI scheme：`jooy://`）。
- M0 启动时同步锁定 GitHub 仓库、crates.io（`jooy-*`）、npm scope（`@jooy/*`）与 Homebrew tap 名称。
