# 04 · Agent 接口规范（MCP + CLI + 本地 API）

> 目标：让任何 Agent（Claude Code、Codex、Cursor、Gemini CLI、OpenClaw、自研编排器）都能**稳定、低 token 成本、安全**地驱动 Jooy。
> 原则：**一个能力 = 一个引擎命令 = 一个 MCP 工具 = 一个 CLI 子命令 = 一个 GUI 操作**，由同一份 Rust 类型生成 schema。

## 1. 能力清单（v1 草案）

风险等级：`R` 只读 · `W` 写本地 · `D` 破坏性 · `X-sandbox` 外部测试环境副作用 · `X-live` 生产环境/真实资金与数据副作用

### 1.1 workspace / apps / packs

| 引擎命令 | MCP 工具 | CLI | 风险 | 说明 |
|---|---|---|---|---|
| `apps.list` | `apps_list` | `jooy app ls` | R | 列出 App（id、name、path、状态、服务列表、预览 URL） |
| `app.create` | `app_create` | `jooy app create <name> -t <template> [--pack <pack>] [--var k=v] [--prompt ...]` | W | 从模板/领域包创建；支持传入参数（如币种/语言）；带 `prompt` 时随即交给内置 pi |
| `app.get` | `app_get` | `jooy app show <app>` | R | 详情：路径、模板/领域包、已装模块、服务状态、git 状态、集成 |
| `app.import` | `app_import` | `jooy app import <path>` | W | 纳管已有目录（自动识别框架生成 `.jooy/app.toml`） |
| `app.delete` | `app_delete` | `jooy app rm <app>` | D | 默认只移出索引，`--purge` 才删文件 |
| `templates.list` | `templates_list` | `jooy template ls [--domain ecommerce\|...]` | R | 列出模板与领域包（含变量 schema 与能力模块） |
| `module.add`（扩展槽） | `module_add` | `jooy module add <app> <module>` | W | 往现有 App 装配能力模块（如 `payments/stripe`、`db/sqlite`，见 [08](./08-ecommerce-extensibility.md)） |
| `runtime.ensure` | `runtime_ensure` | `jooy doctor [--fix]` | W | 检测并自动就绪托管 Node 22 / pnpm / headless 浏览器 / 模型配置 |

### 1.2 runtime

| 引擎命令 | MCP 工具 | CLI | 风险 |
|---|---|---|---|
| `app.run` | `app_run` | `jooy run <app> [--wait-ready]` | W |
| `app.stop` / `app.restart` | `app_stop` / `app_restart` | `jooy stop|restart <app>` | W |
| `app.status` | `app_status` | `jooy status [<app>]` | R |

### 1.3 observe（Agent 的“眼睛”）

| 引擎命令 | MCP 工具 | CLI | 风险 | 说明 |
|---|---|---|---|---|
| `logs.read` | `logs_read` | `jooy logs <app> [--service web] [-f] [--since <cursor>] [--level error]` | R | 来源：server / client(console) / network / build / webhook；支持按服务过滤；返回 `next_cursor` |
| `problems.check` | `problems_check` | `jooy check <app> [--suite typecheck,lint,security,seo]` | R | 可插拔检查器管线：默认 `tsc` + lint，领域包可注册密钥泄漏、SEO、电商安全规则检查 |
| `preview.screenshot` | `preview_screenshot` | `jooy screenshot <app> [--service storefront] [--path /] [--viewport 390x844] -o x.png` | R | MCP 返回 image content；支持指定服务目标与桌面/移动视口 |
| `preview.snapshot` | `preview_snapshot` | `jooy snapshot <app> [--service storefront] [--path /]` | R | 精简 DOM/可访问性树文本，比截图省 token |
| `preview.selection` | `preview_selection_get` | `jooy selection <app>` | R | 人在 GUI 点选的组件（源码位置 + 截图裁剪） |
| `preview.interact`（M6 扩展） | `preview_act` | `jooy act <app> click "text=Add to Cart"` | W | 页面点击/输入与关键交易路径（加购→结账）冒烟验证 |

### 1.4 files（可选工具集，默认对“自带文件工具的 Agent”关闭）

| MCP 工具 | 风险 | 说明 |
|---|---|---|
| `files_list` / `file_read` / `code_search` | R | 路径限定在 App 目录 |
| `file_write` / `file_edit`（search/replace）/ `file_rename` / `file_delete` | W/D | 写后触发 HMR；可选自动 checkpoint |
| `deps_add` | W | 通过包管理器安装，不开放任意 shell |

### 1.5 versions

| 引擎命令 | MCP 工具 | CLI | 风险 |
|---|---|---|---|
| `versions.list` | `versions_list` | `jooy versions <app>` | R |
| `version.checkpoint` | `version_checkpoint` | `jooy checkpoint <app> -m "msg"` | W |
| `version.diff` | `version_diff` | `jooy diff <app> [<from>..<to>]` | R |
| `version.revert` | `version_revert` | `jooy revert <app> <sha>` | D（生成新 commit，可再撤销） |

### 1.6 agent（委托内置 pi Agent，全模型开放）

| 引擎命令 | MCP 工具 | CLI | 风险 | 说明 |
|---|---|---|---|---|
| `chat.send` | `chat_send` | `jooy chat <app> "加暗色模式" [--mode build\|ask\|plan] [--provider ... --model ...] [--wait]` | W（+模型费用） | 由内置 **pi** 执行；返回 `turn_id`；`wait=true` 时阻塞到完成并返回摘要/diff/commit/截图 |
| `turn.status` | `turn_status` | `jooy turn <turn_id>` | R | 进度、当前步骤、工具调用、已改文件 |
| `turn.cancel` | `turn_cancel` | `jooy turn cancel <id>` | W | 发送 RPC `abort` 中止当前 pi 回合 |
| `chats.list` / `chat.get` | `chats_list` / `chat_get` | `jooy chats <app>` | R | 读取会话列表与分支历史 |
| `models.list` | `models_list` | `jooy models ls` | R | 列出当前可用模型（云端 BYOK、订阅登录、本地 Ollama / LM Studio / vLLM） |

### 1.7 env / integrations / commerce hooks（契约预留，M5–M6 渐进实现）

| 引擎命令 | MCP 工具 | CLI | 风险 | 说明 |
|---|---|---|---|---|
| `env.schema` | `env_schema` | `jooy env ls <app>` | R | Agent 仅可调 `env_schema` 查看必需变量与绑定状态，绝不返回密钥明文 |
| `env.set_secret` | `—`（安全豁免：仅 CLI/GUI） | `jooy env set <app> <KEY> [--profile sandbox\|live]` | W | 写入密钥至 OS Keychain / Vault，校验前缀（防 `sk_live_` 误填 `sandbox`） |
| `webhook.trigger` / `webhook.logs` | `webhook_trigger` / `webhook_logs` | `jooy webhook trigger <app> <event>` | W / R | 本地签名模拟支付/订单 Webhook（如 `stripe:checkout.session.completed`）并校验回调处理（M6 激活） |
| `db.seed` / `db.migrate` | `db_seed` / `db_migrate` | `jooy db seed\|migrate <app>` | W | M1 底层实现通用 `hooks` 执行器；M6 开放高层命令触发迁移与示例商品种子数据 |
| `github.push` / `deploy.run` | `github_push` / `deploy_run` | `jooy deploy <app> [--target vercel\|docker\|cloudflare] [--env sandbox\|live]` | `X-sandbox` / `X-live` | 可插拔部署器：静态/SSR（Vercel/CF）或全栈容器化（Docker Compose/Fly/Railway） |

## 2. MCP Server 设计

### 2.1 传输与启动

```bash
jooy mcp                                       # stdio 桥接进程（给 Claude Code / Cursor / Codex 本地用，连 daemon UDS/Named Pipe）
jooy daemon --http 127.0.0.1:7777              # 统一在 http://127.0.0.1:7777/mcp 挂载 Streamable HTTP MCP（与 /rpc, /events 同端口鉴权，零端口冲突）
jooy mcp --toolsets apps,runtime,observe,versions   # 按需裁剪工具，控制上下文体积
jooy mcp --read-only                           # 只暴露 R 级工具
```

一键写入客户端配置：

```bash
jooy mcp install --client claude-code|cursor|codex|gemini|vscode [--scope user|project]
```

### 2.2 工具集（toolsets）

| toolset | 默认 | 包含 |
|---|---|---|
| `apps` | ✓ | apps_list, app_create, app_get, app_import, templates_list |
| `runtime` | ✓ | app_run, app_stop, app_restart, app_status |
| `observe` | ✓ | logs_read, problems_check, preview_screenshot, preview_snapshot, preview_selection_get |
| `versions` | ✓ | versions_list, version_checkpoint, version_diff, version_revert |
| `agent` | ✓ | chat_send, turn_status, turn_cancel, chats_list |
| `files` | ✗ | 给没有文件工具的 Agent（如纯聊天客户端）使用 |
| `integrations` | ✗ | github / vercel / db |
| `danger` | ✗ | app_delete --purge 等 |

> 默认约 20 个工具。工具描述要短、参数少、返回结构化 JSON + 一行人类可读摘要。

### 2.3 Resources 与订阅

- `jooy://apps` — App 列表
- `jooy://apps/{id}` — 详情（含 URL、状态）
- `jooy://apps/{id}/rules` — `AGENTS.md`
- `jooy://apps/{id}/logs` — 最近日志（支持 `resources/subscribe`，有新错误时通知）
- `jooy://apps/{id}/selection` — 人在 GUI 点选的组件（订阅后，人一点选 Agent 就收到通知）

### 2.4 Prompts（给支持 MCP prompts 的客户端）

- `new-app`：引导 Agent 用模板创建 → 运行 → 截图自检 → checkpoint 的标准流程
- `fix-errors`：读取 errors → 修 → 复查 → checkpoint
- `polish-ui`：截图 → 对照规则 → 修改 → 多视口截图

### 2.5 长任务

- `app_run`（装依赖可能 1 分钟+）与 `chat_send` 支持 MCP **progress notifications**；
- 同时总是返回可轮询的 id（`turn_id` / `app_status`），兼容不支持进度通知的客户端；
- MCP 规范中的 tasks 能力成熟后再接入。

### 2.6 错误约定

错误统一返回 `isError: true` + `{code, message, hint}`，`hint` 写给 Agent 看，例如：
`{"code":"PERMISSION_REQUIRED","message":"version_revert needs approval","hint":"Ask the user to approve in Jooy GUI, or run: jooy policy allow --client claude-code version_revert"}`

## 3. CLI 设计约定

- **人机两用**：TTY 下彩色表格；`--json` 输出稳定 schema（随版本号演进，破坏性变更走大版本）；流式命令（`logs -f`、`chat --wait`）在 `--json` 下输出 **NDJSON 事件流**。
- **非交互默认**：非 TTY 时绝不弹交互；破坏性操作需 `--yes`。
- **App 引用**：`<app>` 可以是 id、slug，或省略（在 App 目录内时自动识别 `.jooy/app.toml`）。
- **退出码**：0 成功；1 一般错误；2 用法错误；3 需要授权；4 App 未运行；5 daemon 不可用；124 超时。
- **Agent Skill 文件**：随 CLI 附带 `jooy skill print`，输出一份精简的 `SKILL.md`/`AGENTS.md` 片段，教 Agent 用 CLI（对“偏好 shell 而非 MCP”的 Agent 更省 token）。

示例：

```bash
$ jooy app create todo -t react-vite --json
{"app_id":"app_7f3k","slug":"todo","path":"/Users/me/jooy-apps/todo","rules":"AGENTS.md"}

$ jooy run todo --wait-ready --json
{"app_id":"app_7f3k","status":"ready","url":"http://127.0.0.1:32101","port":32101}

$ jooy chat todo "add a dark mode toggle in header" --wait --json
{"type":"turn.started","turn_id":"t_91"}
{"type":"tool.call","name":"file_edit","path":"src/components/Header.tsx"}
{"type":"turn.completed","turn_id":"t_91","commit":"a1b2c3d","files_changed":3,"summary":"Added ThemeToggle..."}
```

## 4. 本地 API（给 SDK / 第三方）

- 传输：daemon 在 UDS（Windows named pipe）上提供 **JSON-RPC 2.0**；可选在 `127.0.0.1` 开 HTTP（`POST /rpc` + `GET /events` SSE）。
- 方法名即引擎命令名（`app.create`、`logs.read`……），schema 由 `jooy-types` 生成并通过 `jooy api schema` 导出（OpenRPC）。
- 事件：`app.*`、`run.*`、`log.appended`、`turn.*`、`version.created`、`selection.changed`、`consent.requested`。
- 后续可生成 TS / Python SDK。

## 5. 一致性保障

- 能力清单在代码里是**单一注册表**（命令名、风险等级、schema、所属 toolset、CLI 映射）。
- CI 测试：注册表中每个命令必须有 MCP 工具与 CLI 映射（或显式标注豁免），GUI 调用的命令必须在注册表中。
- MCP 端到端测试：用脚本化 MCP 客户端跑“建 App → 运行 → 截图 → checkpoint → 回滚”场景。
