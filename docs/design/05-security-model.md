# 05 · 安全与权限模型

把一个“能起进程、改文件、花模型钱、能部署”的引擎暴露给 Agent，安全是一等公民。

## 1. 威胁模型

| 威胁 | 例子 | 缓解 |
|---|---|---|
| 本机其他进程/用户调用 daemon | 恶意软件连 socket 删 App | UDS 权限 `0600` 且路径置于受控短路径运行时目录（macOS/Linux）；Windows Named Pipe 显式设置 DACL 仅允许当前用户 SID；HTTP 需随机 bearer token |
| 客户端伪造 `gui` 特权身份（同机提权） | 被注入的外部 MCP 或 `pi` 子进程读取 `~/.jooy/daemon.json` 后自报 `client = "gui"` 绕过限制 | **三级凭证物理隔离**（绝不信任客户端自声明 `gui`）：① **GUI 特权 Token**：由 Tauri 宿主与 daemon 通过进程管道或独立受限通道握手签发，不写入共享 `daemon.json`；② **普通本地客户端 Token**（`daemon.json`）：仅授予 `cli` / `mcp:<name>` 角色，无法升级为 `gui` 或成为审批端（TTY CLI 仅能审批自己发起的当前调用）；③ **`pi` 会话 Token**：仅在内存/环境变量下发给对应 `pi` 子进程，强制绑定单一 `app_id` 与 `parent_turn_id`，且禁止递归调用 `chat.send` / `app.delete` |
| 浏览器网页攻击本地 HTTP（CSRF / DNS rebinding） | 恶意网站 `fetch("http://127.0.0.1:7777/rpc")` 或 `Host: evil.com` | 只绑定 `127.0.0.1`；强制白名单校验 `Host`（仅允许 `127.0.0.1` / `localhost`）与 `Origin`；禁止 `Access-Control-Allow-Origin: *`；token 不放 cookie；默认不开 HTTP |
| Agent 越权（prompt injection 后乱来） | 被注入的 Agent 执行 `app_delete --purge`、往生产环境发请求或改真实支付配置 | 工具风险分级（含 `X-sandbox` vs `X-live` 隔离）+ 按客户端授权 + 破坏性/生产操作强制二次确认 + 默认关闭 `danger`/`integrations` 工具集 |
| 路径穿越与软链逃逸 | `file_read("../../.ssh/id_rsa")`、Windows `\\?\` / 大小写绕过、符号链接逃逸 | `canonicalize` 规范化路径（含 Windows 前缀与大小写不敏感比较）+ 必须位于 App 根目录内 + 拒绝指向根目录外的 symlink / Windows Junction |
| 内置 `pi` 的 `bash` 与文件工具越界 | 内置 `pi` 在执行任务时误删工作区外文件，或被注入后尝试通过脚本读 `~/.jooy/`、`~/.ssh/` | **双层纵深防御**：① **防误操作护栏（Guardrail）**：`pi-extension-jooy` 通过 `pi.on("tool_call")` 校验 `read/write/edit` 边界、固定 `bash` `cwd`、剥离无关密钥并对高危命令弹审批（注：明确将其定位为防误操作护栏而非不可绕过沙箱）；② **OS 级子进程沙箱接口（高敏模式/企业模式）**：预留平台级进程隔离包装器（macOS `sandbox-exec`/Seatbelt、Linux Landlock/`bwrap`、Windows Restricted Token），在内核层禁止 `pi` 与 App dev server 读取 `~/.jooy/` 控制文件与 `~/.ssh/` |
| 密钥泄露与无桌面 Linux 存储悖论 | Agent 读取 API Key / `STRIPE_SECRET_KEY`，或无 D-Bus Linux 下假加密（硬编码口令） | 桌面环境统一存 OS Keychain；**无 D-Bus 的 Headless Linux 采用诚实三档模型**（无虚假加密）：① 优先直接读取进程环境变量（服务器/CI 最佳实践）；② 启用 `~/.jooy/vault.age`（Argon2id + ChaCha20-Poly1305）时，必须通过 `JOOY_VAULT_PASSPHRASE` 或 `jooy vault unlock`（TTY 输入）向常驻 daemon 内存解锁；③ 若用户显式选择免密落盘，则以 `file-unencrypted-0600` 模式存储并在 `jooy doctor` 持续告警。任何 Agent 工具仅可调 `env_schema`，日志流实时脱敏 |
| 供应链与运行时下载篡改 | 社区模板恶意 `postinstall`、托管 Node 下载被劫持 | 托管 Node / 便携 Shell / headless 浏览器强制官方 HTTPS + 编译期硬编码 SHA-256（Windows 附加 Authenticode 校验）；社区模板首次使用弹窗确认，可开启 `--ignore-scripts` |
| 电商/业务代码安全缺陷 | 生成的前端信任客户端价格、把私有密钥打入前端 bundle、未验签或非幂等 Webhook | 静态检查（`bundle-secrets` 私钥扫描、浮点金额告警）+ 动态黑盒对抗测试（篡改结账单价、伪造错误签名 Webhook、重复投递幂等性验证）双重门禁 |

## 2. 授权策略与审批熔断（`ConsentBroker`）

- **策略矩阵**：`(verified_role, client_label, tool, env_profile) → allow | ask | deny`，默认：
  - `R`（只读）：`allow`
  - `W`（App 目录内写 / 本地进程启停 / 本地模拟 Webhook）：`allow`
  - `D`（破坏性，如 `--purge` 删目录）：`ask`（生成新 commit 的无损 `version_revert` 可按客户端设为 `allow`）
  - `X-sandbox`（测试环境外部调用，如 Stripe Test Mode / Preview 部署）：`ask`（支持“本会话允许”）
  - `X-live`（生产部署、真实支付/生产数据库变更）：**硬性上限强制 `ask`**（即使配置文件写通配 `allow` 也自动降级为 `ask`，必须人工在特权 GUI 或当前 CLI TTY 显式确认）
- **统一 `ConsentBroker` 与防挂死超时熔断**：
  - 特权 GUI 在线 → 弹出审批卡片（允许一次 / 本会话 / 永久 / 拒绝），并在 Agent 活动流记录；
  - CLI 在交互式 TTY 下直接发起的操作 → 终端本地确认；
  - **超时与断连熔断**：若当前无在线交互式审批端（或 GUI 在审批途中关闭断连超过 **5 秒**），或人工超过 **120 秒** 未点击，daemon `ConsentBroker` 立即拒绝并返回结构化错误 `PERMISSION_REQUIRED`（含 `hint` 指引），同时向挂起的 `pi` 写回否定响应，**杜绝任何跨进程永久死等**。
- **配置与审计**：规则存于 `~/.jooy/policy.toml`（`jooy policy ls|allow|deny|reset`）；所有 `W/D/X-*` 调用写入 SQLite `audit_logs` 表，GUI 可随时审计。

## 3. 内置 Agent 调用外部 MCP

外部 MCP server（`~/.jooy/pi/mcp.json`）的每个工具独立配置 `ask/allow/deny`，默认 `ask`，统一经 `ConsentBroker` 处理。

## 4. 网络与隐私

- 内置 `pi` 默认启用 `PI_OFFLINE=1`，只访问用户显式配置的模型 Provider 端点，不依赖任何 Jooy 官方云。
- **遥测默认关闭（严格 opt-in）**。
- 自动更新走 GitHub Releases + 公钥签名校验（Tauri Updater）。
