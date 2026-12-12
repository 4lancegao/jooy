# 11 · 测试体系与完整测试套件规范（Test Suite Specification）

> **设计原则**：
> 1. **确定性优先（Zero Flake in PR CI）**：所有 PR 门禁测试使用本地假桩（`mock-pi-rpc`、极速 fixture 服务、本地模拟镜像源），不依赖外网大模型 API，单次 PR 矩阵 < 6 分钟完成。
> 2. **三平台真实执行**：关键路径（IPC、进程树销毁、路径沙箱、托管运行时、WebView 预览）必须在 **macOS、Ubuntu Linux、Windows** 三端 CI 全部实跑，禁止“只在 macOS 测完就合并”。
> 3. **真裸机开箱验证**：专门设立剥离系统 `node`/`pnpm`/`git`/`chrome` 的 **OOTB（Out-of-the-Box）裸机测试层**，确保对非开发者与全新电脑的承诺永不退化。

---

## 1. 测试金字塔与分层总览

```mermaid
flowchart TB
  L5["L5 · 真实模型与电商业务评测集 (TS-EVAL-01..04)<br/>Nightly / 发版前 · 25 题端到端自动判分"]
  L4["L4 · 三平台 GUI · 跨平台矩阵 · 裸机开箱套件 (TS-GUI / TS-XPLAT / TS-OOTB)<br/>桌面交互 · WebKit/WebView2 · 无 Node/Git/Chrome 裸环境"]
  L3["L3 · CLI & MCP 协议端到端套件 (TS-E2E-01..08)<br/>真实进程 · NDJSON · rmcp 客户端 · 多端并发 · 电商 Webhook 漏斗"]
  L2["L2 · 子系统集成测试 (TS-INT-01..12)<br/>IPC · 托管运行时 · Job Object/killpg · git2 · 预览代理 · mock-pi"]
  L1["L1 · 单元与属性模糊测试 (TS-UNIT-01..09)<br/>cargo nextest + proptest · Schema 对齐 · 路径逃逸 · 策略矩阵"]
  L1 --> L2 --> L3 --> L4 --> L5
```

---

## 2. 核心测试基建与测试替身（Test Harness & Doubles）

1. **`mock-pi-rpc`（确定性 `pi` 子进程模拟器）**：
   - 一个轻量脚本/二进制，实现与真实 `pi --mode rpc` 完全一致的 stdin/stdout JSONL 协议；
   - 支持按测试剧本回放：正常流式文本、多工具并行调用、向 `pi-extension-jooy` 发起越界文件写、触发 `extension_ui_request` (`confirm`)、故意输出含 `U+2028` 字符串、中途崩溃退出或挂起不读 stdin。
2. **`fixture-apps`（秒级启动测试应用集）**：
   - `minimal-vite`：3 个文件的极简 React 应用，启动 < 400ms，含 `data-jooy-loc` 属性与可控抛错开关（访问 `/?throw=1` 触发运行时异常）；
   - `multi-service-shop`：模拟电商三服务（`api` + `storefront` + `admin` + SQLite 种子文件 + `/webhooks/stripe` 验签端点），用于多服务编排、快照回滚与 Webhook 重放集成测试。
3. **`local-mirror-stub`（本地静态产物服务器）**：
   - 在集成测试内起本地随机端口 HTTP 服务，提供测试用便携运行时归档与正确/篡改 SHA-256 清单，验证断点续传、主源超时切镜像与哈希篡改拒绝。

---

## 3. L1 · 单元与属性测试套件（`TS-UNIT-*`）

工具：`cargo nextest` + `proptest`（Rust）、`vitest`（`preview-inject` 与 `pi-extension-jooy`）。

| 测试编号 | 测试对象 | 核心用例与断言 |
|---|---|---|
| **TS-UNIT-01** | `pi` RPC JSONL 帧解析器 | `proptest` 随机生成含 `\r\n`、`U+2028`、`U+2029`、内嵌换行转义、任意字节分片（1 byte chunk 到 2MB chunk）的字节流，断言解析结果与原始对象序列 100% 一致，绝不在 `U+2028` 处误切帧 |
| **TS-UNIT-02** | 跨平台路径沙箱 `fs_sandbox` | 覆盖 `../../etc/passwd`、指向工作区外的软链接/目录联接点（Windows Junction）、Windows `\\?\` 前缀、盘符大小写混写（`c:\` vs `C:\`）、结尾空格/点号文件名；断言越界访问 100% 返回 `PATH_OUT_OF_BOUNDS` |
| **TS-UNIT-03** | 单一能力注册表一致性校验 | 遍历所有注册的 `CommandSpec`：断言 ① JSON Schema 合法且含描述；② 每个非显式豁免命令均存在唯一 MCP 工具名与 CLI 子命令映射；③ `specta` 生成的 `bindings.ts` 与工作区现有文件 `git diff` 为空 |
| **TS-UNIT-04** | 命令包名与参数注入防御 | 对 `deps_add` 输入 `--eval=...`、`; rm -rf /`、换行符、非法 scope 包名、Git URL 变体进行模糊测试，断言仅合法包规范（如 `@scope/pkg@^1.2.0`）通过且只生成纯参数数组 |
| **TS-UNIT-05** | `.jooy/app.toml` 单/多服务清单解析 | 测试极简三行单服务配置自动归一化为 `services=[{name:"web"}]`；测试完整电商三服务 `depends_on` 循环依赖检测（有环必报错）、`[hooks]`、`[env]` `validator_prefix`（如拦截把 `sk_live_` 填进 `sandbox`）与 `[[webhooks]]` 解析 |
| **TS-UNIT-06** | 环形日志缓冲与单调 Cursor | 高并发写入 50,000 条多服务日志触发环形覆盖：断言 `since=cursor` 增量读取无丢包（未覆盖区间）、已被覆盖的旧 cursor 返回明确 `truncated: true` 标记 |
| **TS-UNIT-07** | 敏感信息实时脱敏器 | 输入包含已注册 Secret 值、`sk_live_*`、`sk_test_*`、`ghp_*`、`Bearer xxx`、Postgres URI 密码的日志与错误堆栈，断言输出均被替换为 `[REDACTED]` |
| **TS-UNIT-08** | 分级权限引擎 `(client, risk, profile)` | 遍历 `R / W / D / X-sandbox / X-live` × `allow / ask / deny` 规则组合；断言 `X-live` 即使配置文件尝试写通配 `allow` 也会被安全上限强制降级为 `ask` |
| **TS-UNIT-09** | `jooy mcp install` 配置合并器 | 对 Claude Code / Cursor / Codex / Gemini / VS Code 的空配置、已有其他 MCP 的配置、带格式瑕疵的配置执行安装与重复安装，断言原有第三方配置零丢失且幂等 |

---

## 4. L2 · 子系统集成测试套件（`TS-INT-*`）

| 测试编号 | 子系统 | 核心用例与跨平台断言 |
|---|---|---|
| **TS-INT-01** | 本地 IPC 传输、三级凭证隔离与防重绑定 | macOS/Linux 校验短路径 socket 权限 `0600` 及残留死 `d.sock` 自动清理；Windows 校验 Named Pipe DACL 仅授权当前用户 SID；**普通客户端读 `daemon.json` 尝试自报 `client="gui"` 提权 100% 拒绝**；HTTP 模式校验无 Token / 错误 `Origin` / `Host: evil.com`（DNS Rebinding）全部返回 `401/403` |
| **TS-INT-02** | Daemon 自动拉起、并发锁与单向兼容握手 | 空环境下 10 个并发客户端同时发起 `apps.list` 仅生成 1 个 daemon；模拟低版本 CLI 连接高版本运行中 daemon 时**向下兼容复用而不触发乒乓重启**；高版本客户端连接旧 daemon 时平滑升级 |
| **TS-INT-03** | `jooy-runtime` 托管运行时自举与断点续传 | 指向 `local-mirror-stub`：① 下载到 50% 强行断开后自动断点续传；② 主源超时自动切备用镜像解压；③ 篡改 1 字节触发 `SHA256_MISMATCH`；④ 预置离线 `resources/runtimes/` 时零网络请求就绪 Node 22 与 Windows 便携 POSIX Shell |
| **TS-INT-04** | SQLite 并发事务与崩溃恢复 | 20 个并发任务混合写入 turns、versions、audit_logs，断言 0 次 `SQLITE_BUSY`；模拟未完成迁移或 WAL 残留重启自动恢复 |
| **TS-INT-05** | 多服务编排、中途失败清理与进程树销毁 | 启动四服务（含 `worker`）：断言按依赖顺序就绪，**模拟第 2 个服务启动失败时第 1 个服务自动回滚清理**；调用 `app.stop`（及 `SIGKILL` daemon 测孤儿回收）后，断言三平台所有孙进程 3 秒内 100% 归零，Windows 下立即删除应用目录无 `EBUSY` |
| **TS-INT-06** | `git2` 零系统 Git、脏区自动快照与 WAL 安全快照联动 | 在 `PATH=""` 下执行 `init → 修改代码与活跃 WAL 模式 SQLite 库 → checkpoint（VACUUM INTO 快照） → 留下未提交脏文件 → revert`：断言回滚前先自动生成 `workspace-autosave` commit 零丢码，Runner 自动暂停服务完成无损 DB 恢复后重新拉起 |
| **TS-INT-07** | 多服务独立代理、同源路由、Cookie 适配与 HMR | 验证 `storefront` 与 `admin` 独立代理端口及 `proxy_routes`（`/api/*` 同源转发零 CORS）；验证回环 `Set-Cookie` 适配后 `HttpOnly` 会话在 WebKit/WebView2 iframe 中跨刷新持久保持；验证 HTML 注入与 HMR WebSocket 透传 |
| **TS-INT-08** | Headless 截图回退链与 Linux 受限环境处理 | 分别测试系统浏览器（含 Windows 预装 Edge）与 `chrome-headless-shell`（含 Ubuntu 24.04 userns 受限下回环 `--no-sandbox`）输出非空白 PNG；模拟缺失图形共享库时 `jooy doctor` 准确报出缺失 `.so` 列表并允许 DOM 快照降级 |
| **TS-INT-09** | 跨平台密钥保险箱与无 D-Bus 诚实三档模型 | 桌面环境验证 OS Keychain；无 D-Bus Linux 容器验证：① 环境变量直读；② `JOOY_VAULT_PASSPHRASE` 解锁 `vault.age`（无口令重启拒绝明文读取，绝不硬编码口令）；③ `file-unencrypted-0600` 模式触发 `jooy doctor` 明确安全警告 |
| **TS-INT-10** | 六大扩展 Traits 契约（DB / Storage / Webhook / Deploy / Tunnel） | 对 `SqliteLocalProvider`、本地 `/__jooy/storage` 对象存储、`StripeWebhookSimulator`（官方 Stripe 验签算法反向校验 100% 合法）、`DockerComposeExporter` 执行契约测试 |
| **TS-INT-11** | `jooy-agent-host` 双层锁防重入与进程池 | 验证 `MCP chat_send(wait) → daemon → pi → daemon 工具回调` **零重入死锁**，且递归回调 `chat_send` 被白名单硬性拦截；验证请求 ID 乱序匹配、`abort`、空闲回收及本地 Ollama `11434` 自动发现 |
| **TS-INT-12** | `pi-extension-jooy` 护栏拦截与审批断连熔断 | 真实启动 `pi` 加载扩展：① 动态工具注册仅暴露当前已激活命令；② `write("../hack.txt")` 被 `tool_call` 拦截；③ **触发 `ask` 审批后模拟 GUI 突然关闭断连，断言 `ConsentBroker` 在 5s 内自动返回拒绝解封 `pi`，绝不永久挂起** |

---

## 5. L3 · CLI 与 MCP 端到端测试套件（`TS-E2E-*`）

| 测试编号 | 场景名称 | 验收流程与断言 |
|---|---|---|
| **TS-E2E-01** | CLI 全生命周期与退出码契约 | 用 `assert_cmd` 跑通 `jooy app create → run --wait-ready → snapshot → screenshot → 注入 TS 语法错误 → check (断言非零诊断) → checkpoint → revert → stop → rm --purge --yes`；校验每条 `--json` 输出符合 JSON Schema，校验退出码 `0/2/3/4/124` 精确对应 |
| **TS-E2E-02** | MCP Server 全工具链（stdio + HTTP） | 使用真实 `rmcp` 客户端分别通过 stdio 和 Streamable HTTP 连接 `jooy mcp`：完成 `tools/list`（校验默认 toolsets 数量与体积 < 阈值）、创建并运行应用、接收 `notifications/progress`、获取 PNG 图片内容、做版本回滚 |
| **TS-E2E-03** | MCP 资源实时订阅与 `--read-only` 门禁 | 订阅 `jooy://apps/{id}/logs` 与 `selection`，模拟页面报错与 GUI 点选，断言客户端收到实时更新通知；在 `--read-only` 模式下断言所有 `W/D/X` 工具不在列表中且强行调用返回拒绝 |
| **TS-E2E-04** | 人 + 外部 Agent + CLI 三端实时并发协作 | 同时保持 GUI 事件通道、MCP 客户端、CLI 在线：MCP 改代码并 `version_checkpoint` → 断言 GUI 通道在 300ms 内收到 `version.created` 与活动流事件；GUI 上报组件点选 `Button.tsx:18` → 断言 MCP `preview_selection_get` 立即读出该位置 |
| **TS-E2E-05** | 委托内置 `pi` 构建与“混合时间线（`pi` + 外部 Agent）”回滚 | `pi` 完成第 1 轮修改 `C1` → 外部 CLI/Claude Code 修改并提交 `C2` → `pi` 完成第 3 轮 `C3` → 执行回退到外部提交 `C2` 并继续向 `pi` 追问：断言 `pi` 自动从 `C1` `fork` 并收到 `diff C1..C2` 同步摘要，磁盘代码与模型上下文 100% 一致 |
| **TS-E2E-06** | 多工作区 Scoped HTTP Token 隔离（企业白标接口） | 启动 `jooy daemon --http`，签发分别绑定 `workspace_a` 与 `workspace_b` 的两个 Scoped Token：断言 Token A 无法枚举、读取、运行或触发 Token B 下的任何应用（100% 返回 `403`） |
| **TS-E2E-07** | 安全红线阻断（前端私钥泄露与生产密钥误填） | ① 尝试向 `sandbox` 环境写入 `sk_live_123` 被立即拒绝；② 在前端页面代码中写入模拟 `sk_test_secret` 后执行 `jooy check` 与 `jooy deploy`，断言 `bundle-secrets` 精准报出文件路径与行号并阻断部署 |
| **TS-E2E-08** | 电商全链路与黑盒防篡改对抗验收 | 从电商 Pack 创建四服务网店（内嵌 PGlite + 20 SKU + 本地对象存储商品图）→ 验证商家后台登录 Cookie 持久与买家加购 → **黑盒对抗 ①：结账请求注入 `price: 1` 断言后端忽略并按原价计费** → **黑盒对抗 ②：发送错误签名/过期 Webhook 断言返回 `400/401`** → 调用合法 `webhook_trigger` **连续重放 2 次相同 `event_id`** → 断言订单变 `Paid`、**幂等控制库存仅减 1**、本地 `mail` outbox 收到通知、`SeoJsonLdChecker` 零错误 |

---

## 6. L4 · 桌面 GUI、跨平台矩阵与全新裸机开箱套件（`TS-GUI-*` / `TS-XPLAT-*` / `TS-OOTB-*`）

### 6.1 桌面 GUI 交互套件（Vitest + Playwright / Tauri WebDriver）

| 测试编号 | 覆盖视图与核心断言 |
|---|---|
| **TS-GUI-01** | **窗口与守护进程解耦**：在 GUI 启动应用预览 → 关闭桌面窗口 → 验证预览端口依然存活响应 → 重新打开桌面应用 → 验证应用运行状态与日志无缝恢复 |
| **TS-GUI-02** | **应用列表、新建向导与代码编辑器**：通过向导创建项目、在 Monaco 中修改文本保存触发预览更新、外部修改磁盘文件后代码树即时同步 |
| **TS-GUI-03** | **60 秒零配置首启向导**：清空 `~/.jooy` 启动 GUI → 验证自动发现本地模拟 Ollama 服务并高亮“一键启用” → 验证点击“一键接入 Claude Code MCP”写入配置成功 |
| **TS-GUI-04** | **流式聊天与权限审批弹窗**：发起对话渲染流式工具卡片；当后台触发 `ask` 级操作（如回滚或 `X-live` 部署）时弹出审批卡片，测试“允许一次”与“拒绝”两条分支 |
| **TS-GUI-05** | **多服务预览切换与组件点选器**：在 `Storefront` 与 `Admin` 预览标签间切换、切换 Mobile 视口、开启组件点选器点击页面标题并验证聊天输入框自动挂载组件源码芯片 |
| **TS-GUI-06** | **版本时间线与外部 Agent 活动流**：回放外部 MCP 调用序列，验证活动流实时展示调用方名称（如 `claude-code`）、工具名与耗时，点击历史版本可查看 diff 并一键回滚 |
| **TS-GUI-07** | **设置中心与图形化 `jooy doctor`**：添加/删除 API Key（验证回显打码）、配置 `sandbox`/`live` 环境变量、运行图形化健康自检并触发一键修复 |

### 6.2 三平台兼容性专项矩阵（`TS-XPLAT-*`）

| 测试编号 | 平台专项验证点 |
|---|---|
| **TS-XPLAT-01** | **六目标交叉编译与架构构建**：`macos-aarch64`, `macos-x86_64`, `windows-x86_64`, `windows-aarch64`, `linux-x86_64`, `linux-aarch64` 编译与打包产物完整性 |
| **TS-XPLAT-02** | **三大系统 WebView 渲染一致性**：在 macOS `WKWebView`、Windows `WebView2`、Linux `WebKitGTK` 下分别验证预览 iframe 加载、HMR WebSocket 重连、剪贴板复制粘贴与 Monaco 快捷键 |
| **TS-XPLAT-03** | **跨平台 PTY 终端**：验证 Unix PTY（macOS/Linux）与 Windows `ConPTY` 下的彩色 ANSI 输出、窗口拖拽 `resize` 信号、中文宽字符显示与 `Ctrl+C` 中断 |
| **TS-XPLAT-04** | **Linux Wayland / X11 自适应**：在 Xvfb（X11）与 Weston/Cage（Wayland）环境下启动 Linux 包，验证 Wayland + 软件/受限渲染下 DMABUF 回退环境变量自动生效不白屏 |
| **TS-XPLAT-05** | **安装包体积、签名、AppImage PATH 与覆盖升级**：校验 Slim 安装包 < 35 MB；校验 macOS `codesign`/`spctl`、Windows `signtool` 签名；验证 Linux AppImage 安装 PATH 为实体二进制拷贝（关闭 AppImage 后终端 `jooy` 仍可用）；验证 Tauri Updater 升级零丢数 |
| **TS-XPLAT-06** | **极端路径、跨盘符与编码兼容性**：在包含**中文用户名 + 空格目录**、**Windows > 260 字符超长路径**、**Windows `C:` 缓存 + `D:` 工作区跨卷** 及 CRLF 输入环境下跑通建站、运行、`pi` 编辑与 `git2` 提交回滚 |

### 6.3 裸机“开箱即用”零依赖验收套件（`TS-OOTB-*`，核心红线）

> 在 **完全干净的隔离环境**（全新容器或快照还原的干净 VM：`which node git pnpm google-chrome` 均为空！）中执行：

| 测试编号 | 裸机环境 | 测试方式 | 通过标准 |
|---|---|---|---|
| **TS-OOTB-01** | **纯净 Ubuntu 24.04 Minimal & Ubuntu 22.04**（无 Node / 无 Git / 无桌面 / 无 Chrome） | 拷入 `glibc 2.35` 兼容单文件 `jooy` CLI，验证 `jooy doctor` 共享库诊断、自动拉取托管 Node 22、创建运行应用、DOM 快照与安装轻量依赖库后的 `chrome-headless-shell`（含 userns `--no-sandbox`）截图及 `git2` 提交 | 兼容 22.04/24.04 双发行版；全程无需手工装 Node/Git，产出有效快照/PNG |
| **TS-OOTB-02** | **纯净 Windows Server / Win11 裸环境**（**无 Node / 无 Git (无 Git Bash) / 无 WSL**，仅系统自带 Edge） | 执行 `jooy.exe` 完成建站 → 运行 → **驱动内置 `pi`（通过托管便携 POSIX Shell 执行 `bash` 工具与文件编辑）** → 复用系统 Edge 截图 → 版本回滚 → 停止并删除项目 | **无 Git 的纯净 Windows 上内置 `pi` 的 `bash` 工具 100% 正常执行**，删除项目零文件锁残留 |
| **TS-OOTB-03** | **纯净 macOS 环境**（移除 Homebrew/NVM PATH，模拟非开发者新 Mac + 慢速 `.zshrc` 干扰） | 从 `.dmg` 双击启动桌面 GUI（验证 2s login-shell PATH 超时保护不卡死），完成首启向导并生成首个应用预览 | 双击图标到看见首个运行中网页预览流畅无卡顿，运行时初始化进度清晰无报错 |
| **TS-OOTB-04** | **100% 断网隔离环境（Air-Gapped）** | 在禁用外网网卡（仅保留 `127.0.0.1` 回环）的机器上安装 **Jooy Full 离线完整包**（内含 Node 22 + Win POSIX Shell + `chrome-headless-shell` + 模板预热 `pnpm-store`）+ 本机 Ollama，完成创建、运行、AI 修改、headless 截图与版本回滚 | **全程 0 外网请求**完成从建站到无头截图验收的全闭环 |

---

## 7. L5 · Agent 建站与电商基准评测套件（`TS-EVAL-*`）

用于量化追踪内置 `pi` 在不同模型下的真实建站成功率，防止提示词或工具改动引发能力倒退：

| 评测集编号 | 难度分层 | 题目数 | 典型题目示例 | 自动判分指标（全部通过才计 Pass） |
|---|---|---|---|---|
| **TS-EVAL-01** | Tier 1 · 单页交互组件 | 6 题 | 番茄钟、Markdown 实时预览器、汇率换算卡片、响应式定价页 | `tsc` 0 错误 + `build` 成功 + 桌面/移动截图非空白 + 0 `console.error` + 目标交互文本存在 |
| **TS-EVAL-02** | Tier 2 · 多路由与本地持久化 | 7 题 | 带看板拖拽的 Todo、多步骤注册向导（表单校验）、习惯打卡日历、支持导入导出的记账本 | 上述全部 + 多路由路径截图与 DOM 可访问性树关键节点校验 |
| **TS-EVAL-03** | Tier 3 · 全栈 API 与数据可视化 | 7 题 | 带筛选排序的销售仪表盘图表、本地 SQLite 博客与后台编辑器、工单管理系统 | 上述全部 + 多服务 API 健康 + `db_seed` 数据成功渲染到前端列表 |
| **TS-EVAL-04** | **Tier 4 · 电商平台专项基准** | 5 题 | ① 20 SKU 服装独立站（多规格尺码/颜色库存联动 + 购物车抽屉）；② 数字商品网店 + Stripe Sandbox 结账与模拟 Webhook 完单；③ 买家前台 + 商家订单发货管理后台联动；④ 多币种切换与优惠码抵扣；⑤ 在已有网店上由 AI 新增“限时秒杀倒计时与库存锁”模块 | 上述全部 + **`bundle-secrets` 0 泄露 + 金额整数精度无浮点误差 + `webhook_trigger` 后订单状态变为 `Paid` + 商品页含合法 JSON-LD `Product` 结构** |

---

## 8. CI/CD 流水线调度策略

| 流水线 | 触发条件 | 运行平台 | 执行套件 | 目标耗时 |
|---|---|---|---|---|
| `ci-pr-fast.yml` | 每次 Push / PR（必过门禁） | `ubuntu-24.04`, `macos-latest`, `windows-latest` | `TS-UNIT-01..09` + 轻量 `TS-INT`（`fixture-apps` + `mock-pi-rpc`，不含真实浏览器下载）+ `TS-GUI-02`（Vitest） | ≤ 7 分钟 |
| `ci-pr-e2e.yml` | PR 合并队列（Merge Queue）或涉及核心引擎/运行时改动 | 三平台矩阵 | 完整 `TS-INT-01..12` + `TS-E2E-01..07` + `TS-XPLAT-06` | ≤ 15 分钟 |
| `ci-xplat-ootb.yml` | 每日定时 + 涉及 `jooy-runtime` / `desktop` / `packs` 的 PR + 发版 Tag | 三平台干净 Runner / 裸容器 | `TS-GUI-01..07` + `TS-XPLAT-01..05` + **`TS-OOTB-01..04`** + `TS-E2E-08` | ≤ 25 分钟 |
| `ci-nightly-evals.yml` | 每晚定时 / 手动指定模型对比 | Linux Runner | `TS-EVAL-01..04`（对比主流云端模型 + 本地开源编码模型基线） | 30–45 分钟 |
| `release.yml` | 推送 `v*` Tag | 三平台签名环境 | 全量门禁复核 → Slim & Full 安装包构建 → 签名与公证 → 发布 GitHub Release & CLI 渠道 | 约 35 分钟 |
