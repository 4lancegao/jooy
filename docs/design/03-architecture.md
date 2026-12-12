# 03 · 总体架构（Tauri v2 + Rust 引擎）

## 1. 设计原则

1. **One engine, three faces**：所有业务能力只在引擎里实现一次；GUI、CLI、MCP 都是引擎的客户端。**GUI 也不享有特权 API**——这保证“人能做的，Agent 都能做”。
2. **Headless first**：引擎可以在没有窗口的情况下运行（服务器、CI、远程机器、SSH）。
3. **文件即真相**：每个 App 是一个普通 git 仓库 + 一个 `.jooy/` 元数据目录；SQLite 只是索引/缓存和聊天历史。拷走目录、`jooy app import` 就能复原。
4. **Schema 驱动**：每个命令用 Rust 类型定义入参/出参，`schemars` 自动生成 JSON Schema → 同时用于 MCP tool schema、CLI `--json` 输出契约、前端 TS 类型（`ts-rs`/`specta`）。
5. **单一所有者**：dev server、端口、文件锁、git 写操作只能由一个进程持有 → 每个用户一个 daemon。
6. **开箱即用（Zero-Setup OOTB）**：在全新的 macOS / Linux / Windows 机器上（无系统 Node、无 pnpm、无 git、无 Chrome），Jooy 通过托管运行时（`jooy-runtime`）与内嵌 `git2` 自行闭环启动（详见 [07-cross-platform-ootb.md](./07-cross-platform-ootb.md)）。
7. **面向垂直场景可扩展**：核心保持轻量，但在清单（`[[services]]`）、生命周期钩子、连接器 Trait、环境变量分层（`sandbox`/`live`）和本地 Webhook 调试上预留标准扩展缝隙，支撑未来电商平台等复杂多服务应用（详见 [08-ecommerce-extensibility.md](./08-ecommerce-extensibility.md)）。

## 2. 进程与组件

```mermaid
flowchart TB
  subgraph Clients
    GUI["Tauri 桌面应用<br/>(React UI + 薄 Rust 壳)"]
    CLI["jooy CLI"]
    MCPS["jooy mcp<br/>(stdio / streamable HTTP)"]
    EXT["第三方脚本 / SDK"]
  end

  subgraph Daemon["jooy daemon（每用户一个）"]
    API["jooy-api<br/>命令路由 + 事件总线 + 权限策略"]
    RT["jooy-runtime<br/>托管 Node 22 / pnpm store / headless browser / 跨平台抽象"]
    CORE["jooy-core<br/>apps / packs / versions / runner / settings / secrets"]
    PREV["jooy-preview<br/>多服务反向代理 + 脚本注入 + Webhook 调试 + 截图"]
    AGENT["jooy-agent-host<br/>pi 会话管理 (RPC 客户端) + turn↔commit"]
    INTEG["jooy-integrations<br/>Connector Traits: GitHub / Deploy / DB / Commerce / Payment"]
    DB[("SQLite")]
  end

  GUI -- "JSON-RPC over UDS / Named Pipe (特权 GUI Token)" --> API
  CLI -- "JSON-RPC over UDS / Named Pipe" --> API
  MCPS -- "stdio 子进程经 jooy-client 连 UDS / Named Pipe" --> API
  EXT -- "HTTP (/rpc, /events, /mcp @ 127.0.0.1 + token)" --> API
  API --> CORE & PREV & AGENT & INTEG & RT
  CORE --> DB
  CORE -- "spawn / PTY" --> DEV["App dev servers<br/>(Vite / Next, Node)"]
  PREV --> DEV
  GUI -. "iframe" .-> PREV
  AGENT -- "spawn: node pi --mode rpc -e jooy-ext<br/>JSONL stdin/stdout" --> PI["pi 子进程（每个活跃会话一个）<br/>pi-agent-core + pi-ai + jooy 扩展"]
  PI -- "jooy 扩展工具回调 (UDS + 会话 token)" --> API
  PI -- "HTTPS" --> LLM["20+ providers / 订阅 / Ollama / LM Studio"]
  PI -- "MCP client" --> OTHER["外部 MCP servers"]
```

### 2.1 daemon 生命周期

- `jooy` 是**一个 Rust 二进制**，子命令：`daemon`、`mcp`、`app`、`run`、`chat`……
- 任何客户端启动时：读 `~/.jooy/daemon.json`（socket 路径、可选 HTTP 端口、普通客户端 token、pid、协议版本 `major.minor`）→ 能连上就复用；连不上则先对残留 Unix socket 尝试 `connect()` 探活确认无进程监听后清理死文件，再以 `jooy daemon --detach` 拉起。
- **统一 HTTP 网关（无端口冲突）**：当开启本地 HTTP 模式（`jooy daemon --http 127.0.0.1:7777`）时，`/rpc`（JSON-RPC）、`/events`（SSE）与 `/mcp`（Streamable HTTP MCP 端点）统一挂载在同一端口与同一鉴权中间件下；`jooy mcp` 默认仅作为轻量 stdio 桥接进程通过 UDS/Named Pipe 转发到 daemon。
- 桌面应用把同一个 `jooy` 二进制作为 **Tauri sidecar（`bundle.externalBin`）** 打包；首次运行支持一键安装 `jooy` 到 PATH（Linux AppImage 环境下实体拷贝二进制至 `~/.local/bin/jooy` 并校验版本自更新，避免 `/tmp/.mount_*` 卸载后软链失效）。
- **版本兼容防乒乓重启**：协议遵循 `major` 强一致、`minor` 高版本 daemon 向下兼容低版本客户端——仅当客户端比运行中 daemon 更新（或 `major` 不兼容）时提示平滑升级，**严禁低版本 CLI 将高版本 GUI 拉起的 daemon 降级重启**。
- 空闲策略：无客户端连接且无运行中 App N 分钟后自动退出（可配置为常驻）。

### 2.2 为什么 GUI 不直接内嵌引擎？

内嵌更简单，但会导致：GUI 关了 → Agent 的 dev server 全死；CLI/MCP 要么拉起第二个引擎（端口/锁冲突）要么依赖 GUI 开着。daemon 模式让 GUI 退化为“客户端之一”，对 headless 和多客户端同时在线都是必须的。代价是多一层 IPC，可接受（本机 UDS 延迟 < 1 ms）。

## 3. Cargo workspace 布局（规划）

```
jooy/
├── Cargo.toml                 # Rust workspace
├── package.json               # pnpm workspace（TS 部分）
├── crates/
│   ├── jooy-types/            # 所有命令入参/出参/事件类型 (serde + schemars + specta)
│   ├── jooy-runtime/          # 跨平台抽象 + 托管 Node 22 LTS / pnpm 缓存 / chrome-headless-shell 自动就绪
│   ├── jooy-core/             # 领域逻辑：应用、模板/领域包(packs)、版本(git2)、多服务进程托管、设置、密钥
│   ├── jooy-preview/          # 多服务反向代理(hyper/axum) + HTML 注入 + WS 透传 + Webhook 模拟 + CDP 截图
│   ├── jooy-agent-host/       # 管理 pi 子进程：启动/复用/回收、RPC 客户端、事件转译、turn↔commit
│   ├── jooy-integrations/     # 可插拔 Provider Traits：GitHub / Deploy / DB / Commerce / Payment / Tunnel
│   ├── jooy-api/              # 命令注册表、权限策略(含 sandbox/live 分层)、事件总线、JSON-RPC/HTTP 服务端
│   ├── jooy-client/           # 连接/拉起 daemon 的客户端库（CLI、MCP、Tauri 共用）
│   ├── jooy-mcp/              # rmcp server：tools / resources / prompts → jooy-client
│   └── jooy-cli/              # clap，产出二进制 `jooy`
├── packages/
│   ├── pi-runtime/            # 锁定版本的 @earendil-works/pi-coding-agent（pnpm deploy --prod 裁剪归档，保留动态 import 与静态资产）
│   └── pi-extension-jooy/     # pi 扩展：动态注册 jooy 工具、tool_call 护栏钩子、系统提示词注入
├── apps/
│   └── desktop/
│       ├── src-tauri/         # Tauri v2 壳：窗口、菜单、托盘、deep link、updater、sidecar
│       └── src/               # React 19 + Vite + TanStack Router/Query + Tailwind + shadcn
├── preview-inject/            # 注入预览页的 TS 脚本（组件点选、日志转发、DOM 快照、页内截图）
├── templates/                 # 内置模板（react-vite-shadcn, nextjs ...）
├── evals/                     # 内置 Agent 评测集 + MCP 端到端场景
└── docs/
```

## 4. 关键子系统设计

### 4.1 应用、模板与领域包（jooy-core）

- App 目录：`<workspace>/<slug>/`，默认 workspace `~/jooy-apps`（可配置，支持导入任意已有目录）。
- `.jooy/app.toml`（入库，**第一天支持多服务与扩展钩子**，单服务应用只需极简简写）：
  - 基础信息：`schema_version = 1`、`id`、`template`、`pack`（可选领域包，如 `ecommerce-storefront`）、`modules = [...]`（已装配的能力模块，如 `payments-stripe`、`catalog-medusa`）。
  - 服务拓扑 `[[services]]`：默认单服务 `web`；复杂应用（如电商：前台 `storefront` + 后台 `admin` + 接口 `api` + 异步 `worker`）声明多个服务、依赖顺序、健康检查路径与路由前缀。
  - 生命周期钩子 `[hooks]`：`post_create`、`db_migrate`、`db_seed`、`db_snapshot`、`db_restore`（保证开箱就有示例数据，且回滚代码时可同步恢复数据快照）。
  - 环境变量契约 `[env]`：区分公开配置与密钥引用（`secret_ref` + `profile = "sandbox" | "live"`），Agent 只见变量名与说明，不见明文密钥。
- 模板与领域包清单 `jooy.template.toml` / `jooy.pack.toml`：名称、参数变量 schema（币种、语言、支付渠道等）、内置技能 `.jooy/skills/*.md`、推荐 MCP 预设、检查器列表。
- **规则文件**：生成 `AGENTS.md`（兼容软链/同步 `CLAUDE.md`），这样**内置 pi 与外部 Agent 进入目录时都自动遵守同一套架构与安全约束**。

### 4.2 进程托管与开箱即用运行时（runner + jooy-runtime）

- **跨平台进程树管理**：Unix 使用 `setsid`/`killpg`（SIGTERM → 超时 SIGKILL）；Windows 使用 **Win32 Job Object**（`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`），彻底杜绝 `node.exe`/Vite 孤儿进程锁文件或占端口。
- **多服务编排与端口**：按 `[[services]]` 依赖拓扑启动，从 32100 起分配空闲端口，通过 `PORT` 及 `JOOY_SERVICE_<NAME>_URL` 注入服务间地址。
- **零前置依赖（`jooy-runtime`）**：
  - 自动探测或按需静默下载便携版 **Node 22 LTS + pnpm** 到 `~/.jooy/runtimes/`（SHA-256 校验，支持国内/企业镜像源回退，另有含运行时的离线完整安装包）。
  - 所有 App 共享同一个硬链接内容寻址缓存 `~/.jooy/pnpm-store`，第二个应用秒级完成依赖装配。
- 日志：每 App（按 `service` 标记）一个环形缓冲（stdout/stderr/client console/network/build/webhook），带单调递增 cursor，支持 `since=cursor` 增量读取与订阅。
- 终端面板：`portable-pty` 提供跨平台 PTY（macOS/Linux Unix PTY，Windows ConPTY），前端 xterm.js。

### 4.3 版本与状态快照（git2）

- 本地版本操作（init / status / commit / diff / checkout / revert / log）用 **`git2`（vendored libgit2）**，**不依赖用户机器安装 git**；初始化仓库时默认写入 `.gitattributes`（`* text=auto eol=lf`）并固定 `core.autocrlf = false`，杜绝 Windows CRLF 换行符撕裂。
- 远程操作（push/pull/clone）优先调用系统 `git`（复用凭证助手与 SSH）；无系统 git 时回退 `git2` HTTPS + OS keychain token。
- 约定：**每个“回合”（内置 pi 一轮 / 外部 Agent 调用 `version_checkpoint`）一个 commit**，commit trailer 记录 `Jooy-Turn: <id>`、`Jooy-Actor: pi|claude-code|gui|workspace-autosave`。
- **多写入源防冲突与混合时间线回滚**：
  1. **写前/回滚前脏工作区自动快照**：当用户在 Monaco 或外部 Claude Code 留有未提交修改时，启动内置 `pi` 回合或执行 `version.revert` 前，引擎先自动生成一个 `Jooy-Actor: workspace-autosave` 快照 commit，确保永不吞改半成品、永不丢未保存代码；
  2. **混合时间线上下文对齐**：若用户回退到一个由外部 Agent/手工创建的 commit `C2`（无直接关联的 `pi` 会话节点），`jooy-agent-host` 自动定位 `C2` 最近的祖先 `pi` 节点 `C1` 执行会话 `fork`，并注入一条包含 `git diff C1..C2` 摘要的系统同步通知，保证 `pi` 记忆与磁盘代码严格一致。
- **代码 + 数据联动回滚**：版本记录预留 `state_snapshot_ref`（调用 `[hooks].db_snapshot` 生成快照存入 `.jooy/snapshots/` 并设 LRU 上限；恢复前由 runner 自动暂停依赖数据库的服务），回滚生成新 commit 的同时可选恢复配套测试数据。

### 4.4 预览与本地 Webhook 网关（jooy-preview）

- 每个运行中且带预览角色的服务拥有独立本地反向代理端口（`hyper`/`axum`）：
  - **多服务同源路由**：`storefront` 与 `admin` 各自独立代理端口（避免 Next/Vite 根绝对静态路径 `/_next/*` 冲突），同时支持在 `[[services]]` 中声明 `proxy_routes`（如将 `storefront` 下的 `/api/*`、`/storage/*` 同源反代至后端服务，彻底消除开发态 CORS 报错）；
  - **Local Dev Cookie 适配**：针对 `127.0.0.1` 回环预览响应中的 `Set-Cookie` 自动剥离 `Secure` 并适配 `SameSite`，解决 macOS `WKWebView` / Linux `WebKitGTK` 跨站 iframe 丢弃后台登录态与购物车 Session Cookie 的顽疾；
  - 请求上游时规范化 `Accept-Encoding: identity`，对 `text/html` 响应流式注入 `<script src="/__jooy/inject.js">`，WebSocket（Vite/Next HMR）原样透传；
  - 预留 `/__jooy/webhooks/*` 本地 Webhook 录制与签名模拟重放入口，以及 `/__jooy/storage/*` 本地对象存储开发代理。
- 注入脚本（`preview-inject/`，TS 编写、构建后嵌入二进制）：
  - 组件点选：基于构建期插件给 JSX 加 `data-jooy-loc="file:line:col"`（Vite 插件 / SWC 插件，模板内置），点选后回传源码位置；
  - console / error / unhandledrejection / fetch 失败转发到 daemon 日志；
  - DOM 快照（可读文本 + 精简可访问性树，供 Agent 低成本“看”页面）；
  - 页内截图（`html-to-image`，GUI 在线时最快）。
- **headless 截图**：GUI 不在线时，用 `chromiumoxide`（CDP）驱动本机 Chrome/Edge（Windows 自带）/Chromium；均不存在时由 `jooy-runtime` 自动拉取轻量 `chrome-headless-shell`。
- GUI 中预览用 `<iframe>` 指向代理地址；Tauri CSP 放行 `frame-src http://127.0.0.1:*`。

### 4.5 内置 Agent：嵌入 pi（jooy-agent-host + pi-extension-jooy）

> 决策见 ADR-004：内置 Agent **只用开源的 [pi](https://github.com/earendil-works/pi)**（MIT，`@earendil-works/pi-coding-agent`），不内嵌 Claude Code 等闭源 Agent。pi 的 `pi-ai` 统一模型层已经覆盖 Anthropic、OpenAI、Gemini、DeepSeek、Mistral、Groq、xAI、OpenRouter、Bedrock、Vertex、Azure、Hugging Face 等 20+ provider，本地 Ollama / LM Studio / llama.cpp / vLLM，以及 ChatGPT、GitHub Copilot、Kimi、GLM、Qwen 等**订阅登录**——对所有模型开放。

**集成方式：RPC 子进程 + jooy 扩展（不 fork pi）**

```
node <resources>/pi/cli.js --mode rpc \
     --session-dir ~/.jooy/sessions/<app_id> \
     -e <resources>/pi-extension-jooy.js \
     --provider <p> --model <m>
# cwd = App 目录；PI_CODING_AGENT_DIR=~/.jooy/pi（与用户自己的 ~/.pi 隔离）
```

- **jooy-agent-host（Rust）**：每个活跃会话一个 pi 进程；严格按 LF 切分 JSONL（pi 文档要求，不能在 U+2028 处切分）；用 `id` 关联命令与响应；把 pi 事件（`message_update`、`tool_execution_*`、`agent_settled`…）转译成 jooy 事件总线的 `turn.*`；空闲 N 分钟关闭 stdin 优雅退出，下次用会话文件恢复。
- **turn ↔ commit**：收到 `agent_settled` 后由 daemon 提交一个 commit（trailer `Jooy-Turn` / `Jooy-Actor: pi`），并把 commit 记入 SQLite，支持“回到某条消息之前”（代码用 git 回滚，对话用 pi 的 `fork` / 会话树）。
- **双层锁防重入死锁 + 统一审批超时熔断**：
  1. **锁粒度分离**：`turn_lock`（仅互斥同一 App 的并发 `chat.send` / `version.revert`）与 `runtime_op_lock`（依赖安装/进程重启）严格解耦；`pi-extension-jooy` 持有携带 `parent_turn_id` 且仅限单 `app_id` 的受限 `session_token` 回调 daemon——豁免当前回合的 `turn_lock`，同时在服务端白名单层**硬性禁止递归调用 `chat.send` / `app.delete`**，彻底消除 `MCP → daemon → pi → daemon` 跨进程重入死锁。
  2. **统一 `ConsentBroker` 与熔断**：内置 `pi` 的 `extension_ui_request` (`confirm`) 与外部工具审批统一收敛至 daemon `ConsentBroker`；若当前无在线交互式审批端（如 GUI 未打开或中途关闭超过 5s）或人工超过 120s 未响应，broker 立即向 `pi` 写回 `{ approved: false, reason: "NO_INTERACTIVE_APPROVER_OR_TIMEOUT" }`，**绝不让 `pi` 子进程无限挂起**。
- **pi-extension-jooy（TS）**，通过 pi 扩展 API：
  - 启动时向 daemon 查询当前已激活的能力列表，通过 `pi.registerTool()` **动态注册**环境工具（如 M1–M3 阶段的 `jooy_preview_screenshot`、`jooy_preview_snapshot`、`jooy_logs_read`、`jooy_problems_check`、`jooy_selection_get`、`jooy_deps_add`、`jooy_app_restart`，以及 M6 激活后的 `jooy_webhook_trigger`），确保任何阶段不暴露空指针工具；
  - `pi.on("tool_call")` 钩子作为**防误操作护栏**（路径限定在 App 目录、危险命令走审批）；Windows 下由 `jooy-runtime` 注入托管便携 POSIX shell（解决裸机无 Git Bash 问题）。
  - `before_agent_start` 注入 jooy 系统提示词（模板规则、预览 URL、“改完先检查与截图自检”工作流）；App 内 `AGENTS.md` pi 会自动读取。
- **模式**由 jooy 在 pi 之上实现：`build` = 默认工具（read/edit/write/bash + jooy 工具）；`ask` = `--tools read,grep,find,ls` + 只读 jooy 工具；`plan` = 只读工具 + 计划提示词模板。
- **MCP client**：直接用 pi 内置的 MCP 支持（`~/.jooy/pi/mcp.json`，GUI 设置页管理），授权同样走 `tool_call` 钩子。
- **模型与凭证**：API Key 存 OS keychain，启动 pi 时以环境变量注入（`ANTHROPIC_API_KEY` 等）；订阅登录复用 pi 的 `/login` 流程（在 GUI 内置终端或 `jooy agent login` 中运行，凭证落在 `~/.jooy/pi/auth.json`）；模型列表来自 RPC `get_available_models`。
- **离线优先**：默认设置 `PI_OFFLINE=1`（不访问 pi.dev 做版本检查/模型目录刷新），设置页可打开。
- **运行时与打包**：pi 需要 Node ≥ 22.19（以及在 Windows 上执行 `bash` 工具所需的 POSIX shell），全部由 `jooy-runtime` 统一托管。`pi-runtime` 采用 `pnpm deploy --prod` 裁剪归档（保留动态 `import()`、扩展加载与静态资产，不强行单文件 esbuild）随安装包分发并**锁定版本**，升级走 jooy 发版流程。
- **外部 Agent 的关系**：Claude Code / Codex / Cursor 通过 MCP/CLI **调用** jooy；jooy 不反向内嵌它们。

### 4.6 权限与安全

见 [05-security-model.md](./05-security-model.md)。要点：本地 socket 0600、HTTP 仅 127.0.0.1 + 随机 token + Origin 校验、工具按风险分级、按客户端授权、文件操作限定在 App 目录内。

### 4.7 存储

- SQLite（`sqlx` + 内嵌迁移）：apps 索引、chats（→ pi 会话文件路径）、turns（→ commit、模型、token/费用）、consents、审计日志、settings。
- 对话正文与工具调用以 **pi 的 JSONL 会话格式**保存在 `~/.jooy/sessions/<app_id>/`（不重复造轮子，天然支持分叉/压缩）。
- 密钥（API key / OAuth token）：桌面环境走 OS keychain（`keyring` crate）；无 D-Bus 的 Headless Linux 支持环境变量直读、`JOOY_VAULT_PASSPHRASE` / `jooy vault unlock` 内存解锁加密库 `~/.jooy/vault.age`，或显式警告的 `0600` 明文模式（详见 [05-security-model.md](./05-security-model.md)）。
- **统一目录规范**：数据与配置统一位于 `JOOY_HOME`（默认 `~/.jooy`，Windows 为 `%USERPROFILE%\.jooy`），仅 Unix Domain Socket 置于短路径运行时目录（Linux `$XDG_RUNTIME_DIR/jooy/d.sock`，macOS `$TMPDIR/jooy-<uid>/d.sock`）以彻底规避 `SUN_LEN` 104 字节溢出。

## 5. Tauri 桌面端

| 关注点 | 方案 |
|---|---|
| 版本 | Tauri **v2**（capabilities/permissions 权限模型） |
| 插件 | `shell`（sidecar）、`dialog`、`opener`、`deep-link`（`jooy://`）、`single-instance`、`updater`、`window-state`、`log`、`process` |
| Rust 壳职责 | 窗口/菜单/托盘、原生对话框、sidecar 拉起 daemon、通过 `jooy-client` 转发命令、把 daemon 事件用 Tauri `Channel` 推给前端 |
| 前端 | React 19 + Vite + TanStack Router/Query + Tailwind v4 + shadcn/ui + Monaco + xterm.js |
| 类型 | `specta` / `tauri-specta` 从 `jooy-types` 生成 TS 类型，前后端共享 |
| 主要视图 | App 列表 · 聊天 · 预览（含组件点选、设备尺寸）· 代码（Monaco 只读 + 轻编辑）· 版本时间线 · **Agent 活动流**（展示外部 Agent 通过 MCP/CLI 做了什么）· 授权弹窗 · 设置（模型/Key/MCP/模板） |
| 平台差异 | macOS/Linux 用 WebKit（WKWebView / WebKitGTK），Windows 用 WebView2 —— 预览 iframe、Monaco、剪贴板等需三平台矩阵测试（M0 spike） |
| 分发 | macOS 签名+公证（dmg）、Windows（msi/nsis，签名）、Linux（AppImage/deb/rpm）；`brew`/`winget`/`cargo install jooy-cli` 单独分发 CLI |

## 6. 一次典型调用的时序（外部 Agent 通过 MCP 建 App）

```mermaid
sequenceDiagram
  participant CC as Claude Code
  participant M as jooy mcp (stdio)
  participant D as jooy daemon
  participant G as 桌面 GUI (可选在线)
  CC->>M: tools/call app_create {name, template:"react-vite"}
  M->>D: app.create
  D-->>G: event app.created
  D-->>M: {app_id, path, rules:"AGENTS.md"}
  CC->>CC: 用自带文件工具在 path 下写代码
  CC->>M: app_run {app_id}
  M->>D: app.run → 安装依赖 + 起 dev server + 代理
  D-->>M: {url, status:"ready"}
  CC->>M: preview_screenshot {app_id, path:"/"}
  D->>D: GUI 在线→页内截图；否则 CDP headless
  D-->>M: image/png
  CC->>M: logs_read {app_id, levels:["error"]}
  CC->>M: version_checkpoint {app_id, message:"Add todo list"}
  D-->>G: event version.created（时间线刷新）
```
