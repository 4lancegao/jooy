# 12 · 跨模型独立架构评审与收敛记录（Gemini 4 Neon Review Log）

> 为防止单一模型视角盲区，本套规划在定稿前提交给 **Gemini 4 Neon（High Thought Level）** 进行了全量独立架构与工程可执行性挑刺评审。评审共识别出 **9 项 P0 结构性隐患、9 项 P1 工程补强点与 5 项 P2 口径细节**，现已 **100% 收敛合入本 PR 文档**。

---

## 1. P0 必改缺陷及收敛闭环表

| 编号 | Neon 识别的高危缺陷 | 收敛方案与落位文档 |
|---|---|---|
| **P0-1** | **Windows 裸机无 Git = 无 `bash.exe`**，会导致内置 `pi` 的核心 `bash` 工具直接报 `ENOENT` 瘫痪，且原 `TS-OOTB-02` 未覆盖内置 `pi` 对话 | `jooy-runtime` 在 Windows 随托管 Node 同步托管极简便携 **POSIX Shell**（如 `busybox-w32` / 轻量 MSYS2 bash）并注入 `SHELL`/`PATH`；写入 [07-cross-platform-ootb.md](../design/07-cross-platform-ootb.md)、**`M0-T06` Spike**、**`M1-T01a`** 与 **`TS-OOTB-02`** |
| **P0-2** | **`daemon ↔ pi ↔ pi-extension-jooy` 跨进程重入死锁**与双审批通道断连永久挂起 | 采用**双层锁**（`turn_lock` 与 `runtime_op_lock` 解耦，`pi` 内部带 `parent_turn_id` 的回调豁免 `turn_lock` 且白名单禁止递归 `chat.send`/`app.delete`）；所有审批收敛至统一 **`ConsentBroker`**，无在线审批端 **5s 快速熔断**、人工 **120s 超时熔断**；落位 [03-architecture.md](../design/03-architecture.md) §4.5、[05-security-model.md](../design/05-security-model.md) §2、`M3-T02/T04`、`TS-INT-11/12` |
| **P0-3** | **客户端自声明 `client="gui"` + 共享 `daemon.json` 导致策略绕过提权**，以及字符串拦截 `bash` 被误当作硬安全边界 | 改为**三级凭证物理隔离**（Tauri 独立管道握手签发特权 `gui` Token，禁止普通客户端自报 `gui`；`pi` 仅获单 App `session_token`）；诚实界定 `tool_call` 为**防误操作护栏**并预留 OS 级子进程沙箱（Seatbelt / Landlock / Win Restricted Token）禁止读 `~/.jooy` 与 `~/.ssh`；落位 [05-security-model.md](../design/05-security-model.md) §1、`M2-T01`、`TS-INT-01` |
| **P0-4** | **多写入源（内置 `pi` + 外部 Claude Code + GUI 编辑器）并发写**导致吞半成品文件、回滚丢未存代码、混合提交时间线与 `pi` 会话树错位 | `jooy-core/vcs` 增加**写前/回滚前脏工作区自动快照**（`Jooy-Actor: workspace-autosave`）；回退到非 `pi` 创建的外部 commit `C2` 时，自动从最近祖先 `pi` 节点 `C1` 执行会话 `fork` 并注入 `git diff C1..C2` 同步摘要；落位 [03-architecture.md](../design/03-architecture.md) §4.3、`M1-T08`、`M3-T07`、`TS-E2E-05` |
| **P0-5** | **`pi` 单文件 esbuild 打包破坏动态 `import()`**，且 `jooy mcp --http` 与 `jooy daemon --http` 端口职责冲突 | `packages/pi-runtime` 改用 `pnpm deploy --prod` 裁剪目录归档（保留 ESM 动态加载与静态资产）；统一网络拓扑：**Streamable HTTP MCP 直接挂载于 `jooy daemon --http` 的 `/mcp` 路径**（与 `/rpc`、`/events` 同端口鉴权），`jooy mcp` 专职轻量 stdio 桥接；落位 [03-architecture.md](../design/03-architecture.md) §2.1/§3、[04-agent-interfaces.md](../design/04-agent-interfaces.md) §2.1 |
| **P0-6** | **纯净 Linux 容器运行 `chrome-headless-shell` 缺共享库、受 Ubuntu 24.04 AppArmor userns 限制**，且 `ubuntu-24.04` 编译产物无法在 Ubuntu 22.04（`glibc 2.35`）运行 | 独立 CLI 采用 `cargo-zigbuild` 锁定 `glibc 2.35`；`.deb`/`.rpm` 声明无头渲染依赖库；回环 `127.0.0.1` 截图在 userns 受限时自动启用 `--no-sandbox`；极简无图形库容器由 `jooy doctor` 输出精确 `ldd` 诊断并支持纯 DOM 快照优雅降级；落位 [07-cross-platform-ootb.md](../design/07-cross-platform-ootb.md) §3、`M0-T02/T08`、`TS-INT-08` |
| **P0-7** | **无 D-Bus 的 Headless Linux 自动加密库 `vault.age` 存在“无人值守重启无法解密”悖论** | 废除虚假无感加密，明确**诚实三档模型**：① 进程环境变量直读（CI/服务器首选）；② `JOOY_VAULT_PASSPHRASE` 或 `jooy vault unlock` 解锁 `vault.age` 至常驻 daemon 内存；③ 显式 opt-in 的 `0600` 免密文件并在 `jooy doctor` 持续告警；落位 [05-security-model.md](../design/05-security-model.md) §1、[06-decisions.md](../design/06-decisions.md) ADR-008、`TS-INT-09` |
| **P0-8** | **多服务反代路径冲突 & Tauri WebKit 跨站 iframe 丢弃登录/购物车 `Set-Cookie`** | 每个预览服务分配独立本地代理端口（避免 `/_next/*` 冲突），通过 `proxy_routes` 配置同源 `/api/*` 与 `/storage/*` 反代（零 CORS）；`jooy-preview` 实现 **Local Dev Cookie 适配**；将三平台 iframe `HttpOnly` Cookie 持久化列为 **`M0-T05` Spike 必测项**；落位 [03-architecture.md](../design/03-architecture.md) §4.4、[08-ecommerce-extensibility.md](../design/08-ecommerce-extensibility.md) §2、`M1-T09a` |
| **P0-9** | **WBS 跨里程碑依赖倒置打破“M3 与 M4 100% 并行”承诺**，且 M3 提前注册 M6 才实现的 `jooy_webhook_trigger` | 新增 **`M2-T08`** 提前冻结契约并交付 `FakeAgentHost` 协议桩，使 M4 完全解耦 M3 独立并行开发；`pi-extension-jooy` 改为启动时向 daemon **动态查询已激活能力**注册工具；补齐全部依赖边并将签名预演拆分为 **`M4-T11`**；落位 [09-roadmap-and-milestones.md](./09-roadmap-and-milestones.md)、[10-task-breakdown.md](./10-task-breakdown.md) |

---

## 2. P1 重要补强与 P2 口径统一收敛摘要

- **跨平台工程细节补强**：
  - Daemon `major.minor` 向下兼容握手（防低版本 CLI 重启高版本 GUI daemon）、Unix 残留 `d.sock` 先 `connect()` 探活再清理、Linux AppImage 安装 PATH 采用实体二进制拷贝；
  - macOS login-shell PATH 探测加 **2 秒硬超时 + `/dev/null` stdin** 防 `.zshrc` 卡死；macOS UDS 改用短路径 `$TMPDIR/jooy-<uid>/d.sock`；
  - Windows 开启 `longPathAware`、按磁盘卷就近分配 `pnpm-store`（防 `C:`/`D:` 跨盘硬链接失效）、Defender 文件锁指数退避重试、`git2` 初始化默认写入 `.gitattributes` (`eol=lf`)；
  - Full 离线安装包体积预算修正为务实的 **180–260 MB**，明确纳入 `chrome-headless-shell` 与 Windows 便携 POSIX Shell，保障 `TS-OOTB-04` 100% 断网截图闭环。
- **电商扩展架构补强**：
  - 增补 **`ObjectStorageProvider`**（开发态 `/__jooy/storage/*` 本地持久化并随快照回滚，生产态切 S3/R2/OSS）、**`TunnelProvider`**、无端口后台队列 **`kind = "worker"`** 及本地 **`mail` outbox** 通知捕获；
  - 消除数据库方言撕裂：全栈电商开发态默认采用零依赖嵌入式 **PGlite**（与生产 Postgres 100% 方言一致）；SQLite 快照强制走 `VACUUM INTO` 在线备份并在 `db_restore` 前自动暂停服务；
  - 划清多租户白标红线：Scoped Token 仅限单组织项目隔离；**公有 SaaS 多租户必须采用“每租户独立容器/microVM + 容器内 Headless `jooy daemon`”**；
  - 电商门禁增加**动态黑盒对抗测试**（篡改结账单价 `price: 1`、伪造错误签名 Webhook、重复投递 Webhook 幂等扣库存）。
- **任务拆分、测试与口径统一**：
  - 拆分重型任务为 `M1-T01a/b`、`M1-T09a/b`、`M2-T08`、`M4-T11`（共 **62 项** 0.5–2 人日原子任务）；
  - 新增极端路径与跨卷套件 **`TS-XPLAT-06`**，并将 PR CI 拆分为 `ci-pr-fast.yml`（≤ 7 分钟）与 `ci-pr-e2e.yml`（≤ 15 分钟）；
  - 全仓统一 Slim 包 `< 35 MB`、`JOOY_HOME` 默认 `~/.jooy`、`env.set_secret` 安全豁免标注、25 题基准评测集及“遥测默认关闭（严格 opt-in）”表述。
