# Jooy

> 开源、本地优先、**Agent-native**、**三平台开箱即用** 的 AI App Builder。
> 一个引擎，三个入口：**桌面 GUI（Tauri v2）· CLI · MCP Server**。

灵感来自 [Dyad](https://dyad.sh)：用自然语言在本地生成、实时预览、一键回滚、安全部署 Web 应用。
不同之处在于：
1. **Agent 一等公民**：所有能力同时暴露为 **GUI / `jooy` CLI / `jooy mcp`**，Claude Code、Codex、Cursor、Gemini CLI 等外部 Agent 可直接调用，也可完全 Headless 运行。
2. **内置开源 `pi`，全模型开放**：内置 MIT 开源编码引擎 [`pi`](https://github.com/earendil-works/pi)（不绑定任何闭源 Agent），原生支持 20+ 云端 Provider、主流订阅登录以及本地 Ollama / LM Studio / vLLM 离线运行。
3. **macOS · Linux · Windows 真开箱即用**：内置托管运行时（`jooy-runtime`）与 `git2`，全新裸机无需手工安装 Node、pnpm、Git 或 Chrome 即可开箱跑通，并提供全离线完整安装包（Full Bundle）。
4. **面向电商与企业级 SaaS 场景开箱可扩展**：官方内置 `ecommerce-starter` 四服务电商 Domain Pack（`storefront` + `admin` + `api` + `worker`，20 个整数分制多规格 SKU 与本地对象存储图片）、代码与数据库快照联动回滚、Stripe/Shopify 加密签名 Webhook 模拟器与幂等压测、SEO/JSON-LD 与价格篡改对抗质量门禁，以及多工作区 Scoped HTTP Token + `@jooy/sdk` TypeScript SDK 与容器化多租户隔离参考模板。

> 🚀 当前状态：**v0.2.0（M0–M6 全里程碑 62 项工程任务全部完成，并通过 macOS / Linux / Windows 三平台 CI、裸机断网 OOTB 验收与电商对抗压测）**。完整文档入口见 [docs/README.md](./docs/README.md)，零漂移生成的 CLI & MCP 命令手册见 [docs/reference/cli-and-mcp.md](./docs/reference/cli-and-mcp.md)，OpenRPC 1.3.2 规范见 [docs/reference/openrpc.json](./docs/reference/openrpc.json)。

## 快速安装 CLI（macOS / Linux / Windows）

```bash
# macOS & Linux
curl -fsSL https://raw.githubusercontent.com/4lancegao/jooy/main/scripts/install.sh | sh
```

```powershell
# Windows PowerShell
irm https://raw.githubusercontent.com/4lancegao/jooy/main/scripts/install.ps1 | iex
```

## 电商 Domain Pack 与多租户 SDK 快速上手（v0.2）

```bash
# 1. 一键创建四服务全栈电商旗舰店（storefront + admin + api + worker + 20 SKU）
jooy app create "Aurora Flagship" --slug aurora-shop --pack ecommerce-starter --param currency=USD

# 2. 按拓扑顺序启动全部服务并执行双视口（桌面 + 移动）购买漏斗与双倍签名 Webhook 幂等压测
jooy run aurora-shop --wait-ready
jooy preview act aurora-shop
jooy webhook trigger aurora-shop checkout.session.completed --provider stripe
jooy check aurora-shop

# 3. 为企业多工作区或外部编排器签发 Scoped HTTP Token（配合 packages/sdk 使用，跨工作区 100% 403 隔离）
jooy token create --label merchant-alpha --workspace ./tenants/alpha --profile sandbox
```

## 文档总览

| 文档 | 内容 |
|---|---|
| [01 · Dyad 拆解调研](./docs/research/01-dyad-teardown.md) | 产品、商业模式、技术栈、架构（基于公开资料与 v0.45.0 官方桌面发行包结构分析）、优缺点 |
| [02 · 竞品格局与产品定位](./docs/research/02-landscape-and-positioning.md) | 竞品矩阵、空白点、人+Agent 三种协作模式、目标用户、成功指标 |
| [03 · 总体架构设计](./docs/design/03-architecture.md) | Daemon + 三客户端、Rust+pnpm 工作区、托管运行时、嵌入式 `pi`、多服务预览代理、Tauri v2 方案 |
| [04 · Agent 接口规范](./docs/design/04-agent-interfaces.md) | 单一能力注册表、MCP tools/resources/prompts、CLI `--json`/NDJSON 契约、本地 JSON-RPC API |
| [05 · 安全与权限模型](./docs/design/05-security-model.md) | 威胁模型、`pi` `tool_call` 沙箱、`sandbox`/`live` 风险分级策略、防私钥泄漏、审计 |
| [06 · 关键技术决策（ADR）](./docs/design/06-decisions.md) | Tauri v2、全新实现、内置 `pi`、不内嵌闭源 Agent、开箱即用运行时、电商留缝等 14 条 ADR |
| [07 · 开箱即用与三平台兼容](./docs/design/07-cross-platform-ootb.md) | `jooy-runtime` 托管 Node 22/pnpm/浏览器、Slim 与 Full 离线包、macOS/Linux/Windows 兼容矩阵、60 秒首启 |
| [08 · 电商平台可扩展架构](./docs/design/08-ecommerce-extensibility.md) | 多服务 `app.toml`、Domain Pack 与模块装配、数据库快照回滚、本地签名 Webhook 模拟、电商安全门禁与白标嵌入 |
| [09 · 路线图与里程碑（M0–M6）](./docs/plan/09-roadmap-and-milestones.md) | M0–M6 演进策略、里程碑准出红线（DoD）、架构预留边界表、风险登记册 |
| [10 · 全量开发任务拆解（WBS）](./docs/plan/10-task-breakdown.md) | 62 个原子化工程任务（ID、模块、依赖、实施要点、验收标准与测试编号绑定） |
| [11 · 测试体系与测试套件规范](./docs/plan/11-test-suite.md) | L1–L5 五层测试金字塔、`mock-pi-rpc`、裸机零依赖开箱套件 `TS-OOTB`、25 题评测集（含电商专项）、CI 流水线 |
| [12 · Neon 独立架构评审与收敛记录](./docs/plan/12-neon-review-log.md) | Gemini 4 Neon 跨模型独立挑刺识别的 9 项 P0 + 9 项 P1 + 5 项 P2 问题及 100% 闭环落位表 |

## 一眼看懂

```text
                       ┌────────────────── jooy daemon (Rust) ──────────────────┐
 Tauri v2 Desktop GUI ─┤ jooy-runtime (managed Node 22 · pnpm store · browser)  │
 jooy CLI             ─┤ apps · packs · multi-service runner · git2 + snapshots │── built-in pi (RPC)
 jooy mcp (stdio/HTTP)─┤ preview proxy · DOM/screenshot · webhook simulator     │     └── 20+ LLMs / Ollama
 SaaS / Custom SDK    ─┤ sandbox/live policy · secret vault · pluggable checks  │
                       └────────────────────────────────────────────────────────┘
```

## License

MITNC-1.0 (`LicenseRef-MITNC-1.0`). See [LICENSE](./LICENSE). This is source-available, not OSI open source.
