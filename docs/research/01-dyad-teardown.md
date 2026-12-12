# 01 · Dyad 拆解调研

> 调研对象：[dyad.sh](https://dyad.sh) / [github.com/dyad-sh/dyad](https://github.com/dyad-sh/dyad)
> 证据来源：
> 1. 公开资料（官网、GitHub README、社区评测）；
> 2. **官方桌面发行包结构分析**：基于 Dyad v0.45.0 桌面发行包（`app.asar`）公开打包产物，查看 `package.json`、`drizzle/*.sql`（数据库迁移）、`preload.js`（IPC 通道白名单）、`worker/`（注入预览页的脚本）与 `scaffold/`（默认脚手架）。
>
> ⚠️ 所分析的桌面包版本为 0.45.0（公开资料显示上游已演进至 v1.2x，新增了内置终端、插件配置、worktree 等），下文中“实现细节”以 0.45.0 产物为准，“产品功能”结合了新版公开文档。

---

## 1. 一句话定位

**Dyad = 本地运行、BYOK（自带 API Key）、开源的 Lovable / v0 / Bolt 替代品。**
用户在桌面应用里用自然语言描述需求，AI 生成一个完整的 React/Next.js 项目，存在本地磁盘（默认 `~/dyad-apps/<app>`），实时预览、一键回滚、可推 GitHub / 部署 Vercel。

## 2. 商业模式与许可证

| 项 | 内容 |
|---|---|
| 免费版 | 核心应用 + BYOK（OpenAI / Anthropic / Gemini / OpenRouter / Ollama / LM Studio 等） |
| Pro（约 $20/月） | 附带 AI credits、Smart Context（大代码库上下文检索）、Turbo Edits、Web Search 等 |
| Max（约 $79/月） | 更多 credits |
| 许可证 | 公开信息：`src/pro/` 以外为 Apache-2.0，`src/pro/` 为 FSL-1.1（Fair Source，禁止竞争性商用）。**注意**：0.45.0 安装包内 `package.json` 写的是 `MIT`，与仓库声明不一致——任何借鉴前都要以仓库 `LICENSE` 文件为准。 |
| 云端依赖 | `api.dyad.sh`（模型目录、模板列表、桌面配置、更新）、`engine.dyad.sh/v1`（Pro 模型网关 “dyad-engine”）、`oauth.dyad.sh`（Supabase / Neon OAuth 中转） |

**启示**：Dyad 的“开源”是 open-core，Pro 功能和云服务是收入来源；我们要做的是**完全开源、无私有云依赖**的版本。

## 3. 技术栈（来自 `package.json`）

| 层 | 选型 |
|---|---|
| 桌面壳 | **Electron**（安装后 **512 MB**，其中 Frameworks 260 MB、app.asar 38 MB） |
| 前端 | React + Vite + TanStack Router / Query + Jotai + Tailwind + shadcn/base-ui + Monaco + Lexical（输入框 @mention）+ Konva（标注/画图） |
| LLM | Vercel **AI SDK**（`ai` + `@ai-sdk/openai|anthropic|google|google-vertex|azure|amazon-bedrock|xai|openai-compatible`） |
| MCP | `@modelcontextprotocol/sdk` + `@ai-sdk/mcp` —— **只作为 MCP 客户端**（给内部 Agent 接外部工具） |
| 存储 | SQLite（`better-sqlite3` + `drizzle-orm`，28 个迁移） |
| Git | `isomorphic-git` + `dugite`（内置 git 二进制） |
| 进程/终端 | `node-pty`、`tree-kill`、`kill-port`、`fix-path`/`shell-env` |
| 代码分析 | `@babel/parser`、`recast`（可视化编辑回写 JSX）、`@vscode/ripgrep`（grep 工具）、TS worker（类型检查） |
| 集成 | Supabase Management API、Neon API、Vercel SDK、GitHub |
| 遥测 | PostHog |

## 4. 核心架构

```mermaid
flowchart LR
  subgraph Electron
    R["Renderer: React UI<br/>聊天 / 预览 iframe / 代码 / 版本"]
    P["preload.js<br/>229 个 IPC 通道白名单"]
    M["Main process (Node)<br/>IPC handlers + Agent + Git + 进程管理"]
  end
  R -- "ipcRenderer.invoke" --> P --> M
  M -- "spawn: pnpm install && pnpm dev --port 32100+id" --> DS["App dev server (Vite/Next)"]
  M -- "proxy_server.js 注入脚本" --> PX["Preview proxy"]
  PX --> DS
  R -- "iframe" --> PX
  M --> DB[("SQLite<br/>apps/chats/messages/versions...")]
  M --> FS[("~/dyad-apps/&lt;app&gt;<br/>每个 app 是一个 git 仓库")]
  M -- "AI SDK" --> LLM["LLM providers / dyad-engine"]
  M -- "MCP client" --> MCP["外部 MCP servers"]
```

### 4.1 数据模型（drizzle 迁移还原）

- `apps`：name、path、github_org/repo、supabase_project_id、neon…、vercel_deployment_url、theme_id、is_favorite
- `chats`：app_id、title、initial_commit_hash
- `messages`：role、content、**commit_hash / source_commit_hash**（每轮 AI 修改对应一个 git commit）、approval_state、request_id、model、max_tokens_used、ai_messages_json（完整的工具调用历史）
- `versions`：app_id、commit_hash、neon_db_timestamp（**代码版本和数据库分支时间点绑定**，回滚时一起回滚）
- `language_model_providers` / `language_models`：自定义 provider 与模型
- `mcp_servers`（stdio/http transport、command、args、env、url）+ `mcp_tool_consents`（每个工具 ask/allow/deny）
- `prompts`（提示词库）、`custom_themes`

### 4.2 应用运行与预览

- 端口分配：`32100 + appId % 10000`。
- 启动命令：`(pnpm install && pnpm run dev --port N) || (npm install --legacy-peer-deps && npm run dev -- --port N)`，可被用户覆盖（`update-app-commands`）。
- **预览代理**（`worker/proxy_server.js`）：在 dev server 前面加一层代理，往 HTML 注入：
  - `dyad-component-selector-client.js`：点选页面元素 → 定位到源码组件，作为下一轮对话上下文；
  - `dyad-visual-editor-client.js`：可视化改样式/文本，主进程用 babel/recast 回写 JSX；
  - `dyad-screenshot-client.js`（html-to-image）：截图；
  - `dyad-shim.js` / `dyad_logs.js` / `dyad-sw.js`：转发 console 日志、网络请求、运行时错误到主进程（供 Agent 的 `read_logs` 工具与“自动修复”使用）。
- 还有一个 **Cloud Sandbox**（`create-cloud-sandbox-share-link`）用于云端分享预览（Pro）。

### 4.3 AI 交互：三种（新版四种）模式

| 模式 | 机制 |
|---|---|
| **Build**（经典） | 模型以**文本内 XML 标签**输出改动，客户端流式解析执行：`<dyad-write>` `<dyad-search-replace>` `<dyad-rename>` `<dyad-delete>` `<dyad-add-dependency>` `<dyad-execute-sql>` `<dyad-command>` `<dyad-chat-summary>` …。优点：**任何模型都能用（包括不支持 tool calling 的本地模型）**。 |
| **Ask** | 只读问答，不改代码 |
| **Local Agent** | 标准 tool calling 循环，内置工具包括：`read_file` `list_files` `grep`/`code_search` `write_file` `search_replace` `delete_file` `rename_file` `copy_file` `add_dependency` `run_type_checks` `read_logs` `execute_sql` `get_database_table_schema` `get_supabase_project_info` `get_neon_project_info` `add_integration` `web_search` `web_fetch` `web_crawl` `generate_image` `update_todos` `set_chat_summary` `read_guide` `tool_search_tool_regex` … |
| **Plan** | `write_plan` / `planning_questionnaire` / `exit_plan`，先澄清需求、产出计划再动手 |

另外有 Security Review（`<dyad-security-finding>`）、上下文压缩（`<dyad-compaction>`）、步数上限（`<dyad-step-limit>`）。工具调用有**用户授权**流程（`agent-tool:consent-request` / `mcp:tool-consent-request`）。

### 4.4 每个 App 的规则文件

模板自带 `AI_RULES.md`（技术栈约束：React Router、`src/pages`、shadcn/ui、Tailwind…），每次对话注入系统提示词。这本质上就是 `AGENTS.md` 的前身。

### 4.5 版本管理

每轮 AI 修改自动 commit；`list-versions` / `checkout-version` / `revert-version`；聊天消息记录 commit hash，可以“从某条消息之前重来”。GitHub 侧支持 clone/push/pull/branch/merge/rebase/冲突处理，甚至协作者管理。

### 4.6 IPC 面（229 个通道，按域归类）

`app:*`/`create-app`/`run-app`/`stop-app`/`restart-app` · `chat:*` · `plan:*` · `git:*`/`github:*`（40+）· `supabase:*` · `neon:*` · `vercel:*` · `mcp:*` · `agent-tool:*` · `local-models:list-ollama|list-lmstudio` · `prompts:*` · `*-theme*` · `generate-image` · `take-screenshot` · `open-ios|open-android|sync-capacitor`（Capacitor 移动端）· `help:chat:*` …

**关键观察：这 229 个能力全部锁在 Electron IPC 里，只有 GUI 能调用。**

## 5. Dyad 做得好的地方（要继承）

1. **本地优先 + 文件即真相**：产出就是普通 git 仓库，可随时切到 Cursor / Claude Code。
2. **BYOK + 本地模型**，没有 token 加价。
3. **每轮一个 commit**，回滚体验极佳；代码版本与数据库分支（Neon）绑定。
4. **预览注入层**：组件点选、可视化编辑、日志回传 → Agent 自动修错的闭环。
5. **XML 标签协议**让弱模型也能干活；tool-calling Agent 给强模型。
6. **工具授权 / consent** 机制。
7. 模板 + `AI_RULES.md` 约束输出质量。

## 6. Dyad 的短板（我们的机会）

| 短板 | 说明 | 我们的机会 |
|---|---|---|
| **不可被 Agent 调用** | 没有 CLI、没有 MCP Server、没有本地 API。外部 Agent（Claude Code / Codex / Cursor / OpenClaw）只能把它当普通目录操作，拿不到预览、日志、截图、版本、部署这些能力 | **Agent-native**：同一套能力同时暴露为 GUI / CLI / MCP |
| 体积与资源 | Electron 512 MB | Tauri + Rust，目标 Slim 安装包 < 35 MB（含内置 `pi` 运行时归档与模板） |
| 无法 headless | 必须开 GUI；无法在服务器/CI/远程机器上跑 | 引擎是独立 daemon，GUI 只是客户端之一 |
| Open-core | Pro 功能（Smart Context 等）在 FSL 下，且依赖 dyad 云 | 全部 Apache-2.0，零私有云依赖 |
| Linux 支持弱 | 官方主推 macOS / Windows | Tauri 三平台一致 |
| 内部 Agent 自研、Pro 能力收费 | 内置 Agent 能力受 Pro 分层影响，模型接入需逐个适配 | 内置 Agent 直接用开源的 **pi**（MIT）：20+ provider、本地模型、订阅登录全部开放，不分付费层 |

## 7. 对我们最关键的结论

> Dyad 已经验证了“本地 AI 建站器”的产品形态；**真正的空白是“让 Agent 来用的建站器”**。
> Dyad 的核心资产（模板、预览注入、版本、授权）都可以重新设计为**与界面无关的 API**，然后 GUI、CLI、MCP 三个“脸”共用同一个引擎。
