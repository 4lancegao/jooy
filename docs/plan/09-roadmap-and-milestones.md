# 09 · 路线图与里程碑规划（M0 – M6）

> **已确认的产品基准**：
> - **项目名称**：`Jooy`，MITNC-1.0 全量公开（source-available，非 OSI 开源）。
> - **演进顺序**：先 **Headless 引擎 + 开箱即用运行时 + CLI（M1）** → **MCP Server（M2）** → **内置 `pi` Agent（M3，全模型开放，不内嵌 Claude Code）与 Tauri v2 桌面 GUI（M4）并行** → **三平台签名打包与 v0.1 发布（M5）** → **电商 Domain Pack 与企业扩展能力落地（M6）**。
> - **两大硬约束贯穿全程**：① **macOS / Linux / Windows 三平台开箱即用**（裸机零手工配环境）；② **核心数据结构在 M1–M2 即预留电商多服务、数据快照、Webhook 模拟与沙箱/生产隔离接口**。

---

## 1. 里程碑依赖总览

```mermaid
flowchart LR
  M0["M0 骨架·三平台CI·技术验证<br/>第 1–2 周"] --> M1["M1 Headless 引擎 · jooy-runtime · CLI<br/>第 3–6 周"]
  M1 --> M2["M2 MCP Server · 权限审计 · Agent 联调<br/>第 7–8 周"]
  M2 --> M3["M3 内置 pi Agent（全模型开放）· 评测集<br/>第 9–12 周"]
  M2 --> M4["M4 Tauri v2 桌面 GUI · 零配置首启<br/>第 9–12 周"]
  M3 --> M5["M5 部署集成 · 三平台安装包 · v0.1 公测<br/>第 13–15 周"]
  M4 --> M5
  M5 --> M6["M6 电商 Domain Pack · Webhook 闭环 · v0.2<br/>第 16–19 周"]
```

> **并行度保障**：M0–M2 合力打穿底座，并在 **M2 结束时冻结 `chat.*`/`turn.*`/`models.*`/`consent.*` 契约且交付 `FakeAgentHost` 协议桩（`M2-T08`）**；第 8 周末外部 Agent（Claude Code / Codex / Cursor）即可通过 Jooy 开箱造应用；第 9 周起 M3（内置 `pi` 宿主与评测）与 M4（Tauri/React 桌面交互，基于协议桩先行开发、W12 联调合流）**真正零阻塞 100% 并行推进**。

---

## 2. 各里程碑范围与准出标准（Exit Gates）

| 里程碑 | 周期 | 核心目标 | 关键交付物 | 准出红线（Definition of Done） |
|---|---|---|---|---|
| **M0**<br/>骨架与技术验证 | W1–W2<br/>（2 周） | 打通三平台编译/CI、本地 IPC 与类型生成链，实测证伪跨平台高危假设 | Rust+pnpm workspace、Tauri v2 空壳、UDS/Named Pipe JSON-RPC、`schemars`→`specta` 类型链、4 份核心 Spike 验证报告 | macOS/Ubuntu/Windows 三平台 GitHub Actions 全绿；**无 Git 裸机 Windows 下 `pi` `bash` 工具可用性**、**三平台 WebView iframe Cookie 持久化**、**极简 Ubuntu `chrome-headless-shell` 依赖与 AppArmor 行为**全部验证闭环 |
| **M1**<br/>Headless 引擎、开箱运行时与 CLI | W3–W6<br/>（4 周） | 裸机无需预装 Node/git/Chrome 即可通过 `jooy` CLI 创建、运行、预览、截图、检查、回滚应用；核心预留电商扩展契约 | `jooy-runtime`（托管 Node 22 + Win 便携 POSIX Shell + 按卷共享 pnpm-store + `chrome-headless-shell`）、多服务 `.jooy/app.toml`、`git2` 版本库 + `state_snapshot_ref`、多服务同源反向代理 + Cookie 适配、可插拔 `problems_check`、`jooy` CLI + `jooy doctor --fix` | **裸机容器/VM 测试（无系统 Node/git/Chrome）** 一条命令跑通创建→启动→非空白截图/快照→注入错误→读错误日志→回滚恢复（`TS-OOTB-01/02`） |
| **M2**<br/>MCP Server 与权限体系 | W7–W8<br/>（2 周） | 任何支持 MCP 或 Shell 的外部 Agent 都能安全驱动 Jooy，并冻结 M3/M4 并行接口桩 | `jooy-mcp`（stdio 桥接 + daemon `/mcp` HTTP）、toolsets 裁剪、resources 订阅、三级凭证隔离 + `ConsentBroker` 超时熔断、`jooy mcp install`、`jooy skill print`、`FakeAgentHost` 协议桩（`M2-T08`） | 注册表 100% 命令对齐测试通过；Claude Code / Codex 仅靠 Jooy MCP 在 10 分钟内从零做出可交互应用并自动截图验收 |
| **M3**<br/>内置 `pi` Agent 与评测体系 | W9–W12<br/>（4 周） | 内置开源 `pi`，对 20+ 云端模型、本地 Ollama/LM Studio 与订阅登录全部开放，与多写入源版本库安全联动 | `jooy-agent-host`（双层锁防重入）、`pi-extension-jooy`（动态工具注册 + `tool_call` 护栏）、`build`/`ask`/`plan` 三模式、写前脏区自动快照 + 混合时间线 `fork` 同步、`pnpm deploy` 版 `pi-runtime`、25 题评测集 | 云端主流编码模型评测通过率 ≥ 80%；本地 Ollama 模型与**无 Git 裸机 Windows** 均可离线完成应用构建与修改 |
| **M4**<br/>Tauri v2 桌面 GUI MVP | W9–W12<br/>（4 周） | 提供对标并超越 Dyad 的轻量桌面体验，具备“零配置 60 秒首启”、“人-Agent 实时协作桥”及签名流水线预演 | 首启向导、App 列表/新建、流式聊天+审批卡片、多服务独立代理预览切换+组件点选（含裁剪图）、Monaco 代码视图、版本时间线、外部 Agent 活动流、ConPTY/Unix 终端、双端代码签名预演（`M4-T11`） | 三平台打开 60 秒内跑出首个应用；人在 GUI 点选组件后外部 MCP 客户端即时收到 `selection` 事件；Slim 包体积 < 35 MB |
| **M5**<br/>集成、签名分发与 v0.1 发布 | W13–W15<br/>（3 周） | 打通代码托管与一键部署，完成三平台签名公证及 Slim / Full 离线双版本发布 | GitHub 同步、可插拔 `DeploymentProvider`（首发 Vercel + Docker Compose 导出）、`bundle-secrets` 私钥泄露扫描、Tauri 自动更新、macOS 公证 / Win 签名 / Linux 多格式包、自动生成文档站 | 全新 macOS / Windows 11 / Ubuntu 24.04 裸机安装测试全绿（含 Full 离线包断网建站测试 `TS-OOTB-04`）；发布 `v0.1.0` |
| **M6**<br/>电商 Domain Pack 与企业能力 | W16–W19<br/>（4 周） | 验证并交付开箱可用的电商建站闭环，开放企业白标嵌入接口 | `jooy.pack.toml` 加载器与 `module add`、官方开源电商 Pack（前台+后台+内嵌库+20 SKU 种子数据）、本地签名 Webhook 模拟器（`webhook_trigger`）、SEO/JSON-LD 与电商安全检查器、交易漏斗冒烟测试、多工作区 Scoped HTTP Token | Agent 在本地无外部云依赖下生成带规格购物车与沙箱结账的网店，通过模拟 Stripe Webhook 完成订单状态流转并通过全部电商安全门禁（`TS-EVAL-04`） |

---

## 3. 架构预留与渐进落地的边界表（防范围蔓延）

为了保证 v0.1 按期高质量交付，同时不给 v0.2 电商扩展留技术债，明确区分**“M1–M2 必落契约”**与**“M5–M6 填充实现”**：

| 能力项 | M1–M2 落地深度（契约与底座） | M5–M6 落地深度（丰富实现） |
|---|---|---|
| 多服务应用 | `.jooy/app.toml` 原生解析 `[[services]]`，runner 支持按 `depends_on` 启动多个本地服务，预览代理支持按 `service` 路由 | GUI 多服务标签栏打磨、电商 `storefront + admin + api` 三服务联动模板 |
| 数据库与回滚快照 | `versions` 表含 `state_snapshot_ref` 字段；runner 支持执行 `[hooks]` 中的 `db_seed` / `db_snapshot` / `db_restore` 脚本 | 内置 SQLite / PGlite / Postgres / Supabase / Neon `DatabaseProvider` 实现 |
| 环境变量与支付安全 | `[env]` schema 区分 `public` / `secret` 与 `sandbox` / `live`；`env_schema` 工具只暴露结构不暴露明文；策略引擎内置 `X-sandbox` / `X-live` | `validator_prefix`（拦截 `sk_live_` 误填测试环境）、`bundle-secrets` 产物扫描、Stripe/PayPal/支付宝沙箱模块 |
| Webhook 闭环 | `jooy-preview` 路由表预留 `/__jooy/webhooks/*` 与日志分类 `webhook` | `WebhookSimulator` Trait 与 Stripe / Shopify / 通用 HMAC 签名重放工具 `webhook_trigger` |
| 质量检查管线 | `problems_check` 采用 `Vec<Box<dyn CheckProvider>>` 插件注册表，首发内置 `tsc` + `eslint` | 新增 `bundle-secrets`、`seo-jsonld`、`commerce-security` 检查器与双视口交易旅程冒烟 |

---

## 4. 核心风险登记册与缓解措施

| 编号 | 风险描述 | 等级 | 缓解与兜底预案 |
|---|---|---|---|
| **R1** | 全新 Windows / Linux 用户机器缺运行时或网络受限拉不下 Node/依赖 | 高 | M1 即实现 `jooy-runtime`（镜像自动回退 + 断点续传 + SHA-256 校验），并在 M5 同步构建预置 Node 22 与核心模板缓存的 **Full 离线安装包** |
| **R2** | Windows 文件锁与孤儿进程导致回滚/删目录报 `EBUSY` / `Access Denied` | 高 | M0 Spike 专项验证 Win32 Job Object；回滚或重装依赖前由 runner 先排空句柄并校验进程树归零 |
| **R3** | Linux 发行版碎片化（Wayland + NVIDIA 白屏、无 D-Bus Keyring、极简系统缺无头浏览器共享库或受 AppArmor userns 限制） | 中 | 启动器检测异常组合自动设 `WEBKIT_DISABLE_DMABUF_RENDERER=1`；无 D-Bus 凭据采用环境变量 / 口令解锁 `vault.age` / 显式警告 `0600` 文件诚实三档；本地回环截图按需启用 `--no-sandbox` 并由 `jooy doctor` 提供 `ldd` 诊断与 DOM 快照降级 |
| **R4** | 内置 `pi` 随上游升级出现 RPC 协议细节变化或内置 `bash` 越界操作 | 中 | 随安装包锁定经完整测试套件验证的 `@earendil-works/pi-coding-agent` 版本；通过 `pi-extension-jooy` 的 `tool_call` 钩子强制拦截越界路径与高危命令 |
| **R5** | 不同大模型（尤其小参数本地模型）生成全栈/电商代码质量参差不齐 | 中 | 模板预置高约束 `AGENTS.md` + 预装好组件库与种子数据；`pi-extension-jooy` 在回合结束前自动跑 `problems_check` 与错误日志回喂，驱动模型自修复 |
| **R6** | macOS 公证（Notarization）与 Windows 代码签名流程卡阻塞发版 | 低 | 在 M4 中期提前接入 CI 签名流水线（Apple Developer ID + Azure Trusted Signing），不拖到 M5 最后一周 |

---

## 5. 已决事项记录（Resolved Decisions）

| 问题 | 已确认结论 |
|---|---|
| 项目名称 | **Jooy**（二进制 `jooy`，配置目录 `~/.jooy`，默认工作区 `~/jooy-apps`） |
| 仓库可见性与许可证 | **直接公开**，全仓库自有代码 **MITNC-1.0**（source-available），无闭源 Pro 目录 |
| 里程碑推进顺序 | **先 CLI / Headless 引擎（M1）→ MCP（M2）→ 内置 Agent（M3）与 GUI（M4）并行** |
| 内置 Agent 选型 | **不直接内置 Claude Code**；内置开源 **`pi`**，对所有云端与本地模型开放 |
| 平台与易用性要求 | **macOS / Linux / Windows 三平台开箱即用**（含托管运行时与离线包方案） |
| 垂直行业扩展 | 核心层预留多服务、Domain Pack、数据快照、Webhook 模拟与沙箱/生产隔离接口，支撑后续客户构建**电商平台** |
