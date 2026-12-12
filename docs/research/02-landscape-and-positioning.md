# 02 · 竞品格局与产品定位

## 1. 竞品矩阵

| 产品 | 形态 | 开源 | 本地 | BYOK | 可被 Agent 调用 | 备注 |
|---|---|---|---|---|---|---|
| Lovable / v0 / Bolt.new / Replit Agent | 云端 Web | ✗ | ✗ | ✗ | 部分有 API，但都是云端 | 体验标杆，按量付费，锁定平台 |
| **Dyad** | Electron 桌面 | open-core（Apache-2.0 + FSL） | ✓ | ✓ | **✗** | 本项目的参照物 |
| bolt.diy | 浏览器内 IDE | MIT | 自托管 | ✓ | ✗ | 依赖 StackBlitz WebContainers（商用授权需注意） |
| Onlook | 可视化编辑器 | Apache-2.0 | ✓ | ✓ | ✗ | 偏设计/可视化，Agent 能力弱 |
| open-lovable 等 | Next.js Web 模板 | 多为 MIT | 自托管 | ✓ | ✗ | 原型级 |
| pi（earendil-works/pi，原 badlogic/pi-mono） | 极简终端编码 Agent + SDK/RPC | MIT | ✓ | ✓（20+ provider、本地模型、订阅登录） | 有 RPC/SDK，但不是 App Builder | **Jooy 的内置 Agent 引擎**（见 ADR-004） |
| Claude Code / Codex / Cursor / Gemini CLI | 通用编码 Agent | 部分 | ✓ | 部分 | 本身就是 Agent | **缺**：模板、受管 dev server、预览截图、版本时间线、给人看的 GUI |

## 2. 空白点

通用编码 Agent 越来越强，但它们在“从零做一个能看的 Web App”这件事上缺一个**环境层**：

- 不知道该用哪个模板、怎么起 dev server、端口被谁占了；
- 看不到页面（没有截图/DOM 快照），也拿不到浏览器 console 错误；
- 改坏了只能自己 `git` 回滚，人类也看不到“第几轮改了什么”；
- 人类想“指着页面某个按钮说改这个”，没有通道传给 Agent；
- 部署、数据库、GitHub 要各自配。

Dyad 把这些做成了 GUI，但只给人用。**我们把它做成“Agent 的 App 工作台”，同时保留给人用的 GUI。**

## 3. 定位

> **Jooy：开源、本地优先、Agent-native 的 AI App Builder。**
> 一个引擎，三个入口：**桌面 GUI（Tauri）· CLI · MCP Server**。

### 三种使用方式

```mermaid
flowchart TB
  subgraph Engine["Jooy Engine (daemon)"]
    T["模板 / 应用管理"]
    RN["dev server 托管 + 预览代理"]
    OB["日志 / 截图 / DOM 快照 / 类型检查"]
    V["版本时间线 (git)"]
    AG["内置 Agent: pi（全模型开放）"]
    INT["集成: GitHub / Vercel / DB"]
  end
  H["① 人：桌面 GUI"] --> Engine
  A1["② 外部 Agent 当工具用<br/>Claude Code / Codex / Cursor via MCP 或 CLI"] --> Engine
  A2["③ 外部 Agent 委托建造<br/>chat_send → 内置 Agent 干活"] --> Engine
  AG -- "pi-ai 统一模型层" --> X["Anthropic / OpenAI / Gemini / DeepSeek / Qwen / OpenRouter<br/>Ollama / LM Studio / vLLM / 订阅登录 ..."]
```

1. **人用（Dyad 等价体验）**：聊天 → 生成 → 预览 → 回滚 → 部署。
2. **Agent 把 Jooy 当工具（BYOA, Bring Your Own Agent）**：外部 Agent 自己写代码，用 Jooy 的 `app_create / app_run / preview_screenshot / logs_read / version_checkpoint / deploy` 补齐环境能力。
3. **Agent 把建造委托给 Jooy**：外部编排 Agent（如一个“产品经理”Agent）调用 `chat_send(app, "加一个登录页")`，由 Jooy 内置的 **pi** Agent 用用户选择的任意模型完成，返回 diff + commit + 截图。

> 方向说明：Claude Code / Codex 等外部 Agent 是**调用 Jooy** 的一方（通过 MCP/CLI），Jooy **不内嵌** 任何闭源 Agent。内置 Agent 只有一个：开源、模型中立的 pi。

并且三者**同时在线、共享状态**：Claude Code 通过 MCP 改了代码，桌面 GUI 里的预览、版本时间线、活动流实时刷新；人在 GUI 里点选一个组件，Agent 可以通过 `preview_selection_get` 读到。这个**“人-Agent 协作桥”是 Dyad 没有的差异化点**。

## 4. 目标用户

| 用户 | 场景 | 主要入口 |
|---|---|---|
| 独立开发者 / 产品经理 | 快速做原型、内部工具 | GUI |
| 重度 Claude Code / Codex 用户 | 让 Agent 做 Web App 时能“看到”页面、可回滚 | MCP / CLI |
| Agent 平台 / 自动化工作流开发者 | 把“做一个 App”作为工作流中的一步 | MCP / CLI（headless） |
| 团队 / 教育 | 无私有云依赖、可审计、可自托管 | 全部 |

## 5. 非目标（至少在 1.0 前）

- 不做云端托管平台 / 多租户 SaaS；
- 不做通用 IDE（不跟 Cursor 拼编辑器）；
- 不追求在 v0.1/v0.2 覆盖可视化 AST 回写 JSX（Post-v0.2 规划，首发聚焦组件点选定位与对话修改）、Capacitor 移动端打包、AI 主题生成等边缘特性；
- 不复制 Dyad 的 `src/pro`（FSL）代码与提示词。

## 6. 成功指标（建议）

- **Agent 可用性**：Claude Code 仅凭 Jooy MCP + 自带文件工具，能在 10 分钟内从零完成一个 TODO App 并给出截图（端到端脚本化验收）。
- **体积**：macOS Slim 安装包 < 35 MB（Dyad 512 MB）；空闲内存 < 150 MB（不含 dev server）。
- **一致性**：GUI 的每个操作都有对应 CLI 命令和 MCP 工具（用自动化测试校验“能力清单”一致）。
- **内置 Agent 质量**：25 题基准评测集（含 5 题电商平台专项）构建成功率 ≥ 80%（`tsc` + `build` 通过、截图非空白、0 运行时错误）。
