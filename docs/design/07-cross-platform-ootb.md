# 07 · 开箱即用与三平台兼容设计（macOS · Linux · Windows）

> **核心承诺**：一台**全新的** macOS、Windows 10/11 或主流 Linux 桌面/服务器（**未安装 Node.js、未安装 pnpm、未安装 Git、未配置 PATH**），用户下载安装 Jooy（或执行一条 CLI 安装命令）后，**无需手工装任何开发工具链**即可完成“选模型/自动连本地模型 → 新建应用 → 实时预览 → 截图/日志自检 → 版本回滚”。

---

## 1. 为什么传统本地开发工具做不到“开箱即用”？

| 常见绊脚石 | 用户真实遭遇 | Jooy 的根治方案 |
|---|---|---|
| 系统没装 Node 或版本太低（< 22.19） | 生成的 Vite/Next 跑不起来，内置 `pi` 也无法启动 | **`jooy-runtime` 托管便携版 Node 22 LTS + pnpm**（按需自动拉取或使用离线完整包） |
| macOS/Linux 桌面应用拿不到终端 PATH | 用户用 `nvm`/`fnm`/`volta` 装了 Node，但双击打开 GUI 时 `PATH=/usr/bin:/bin` 找不到；部分用户的 `.zshrc` 还会阻塞交互式子进程 | 启动时以 **2 秒硬超时 + `/dev/null` stdin + 哨兵标记** 执行 login shell 探测真实 PATH，**且始终有托管 Node 兜底** |
| 系统没装 Git（全新 Windows / 未装 Xcode CLT 的 Mac） | `git init` 失败；**更致命的是 Windows 无 Git 即无 `bash.exe`，导致内置 `pi` 的 `bash` 工具直接报 `ENOENT` 瘫痪** | 本地版本控制 100% 使用内嵌 **`git2`（vendored libgit2）**；Windows 额外随 `jooy-runtime` **托管极简便携 POSIX Shell**（如 `busybox-w32` / 轻量 MSYS2 bash 并注入 `SHELL`），保证裸机 `pi` 工具 100% 可用 |
| 新建项目 `npm install` 慢、跨盘符拷贝退化 | 每次建项目下几百 MB；Windows `C:` 缓存与 `D:` 工作区跨卷硬链接失效 | 按磁盘卷就近分配硬链接共享 `pnpm-store` + 内置核心模板预热锁文件 + 可配置国内/企业 npm 镜像 |
| Windows 停止应用后端口仍被占、Defender 锁文件 | `taskkill` 漏杀 `node.exe` 子树；Windows Defender / EDR 实时扫描造成解压或安装偶发 `EBUSY`/`EPERM` | Windows 强制绑定 **Win32 Job Object**（`KILL_ON_JOB_CLOSE`）+ Application Manifest 开启 `<longPathAware>true</longPathAware>` + 文件操作指数退避重试 + 官方签名二进制校验 |
| Headless Linux / WSL 缺图形钥匙串、共享库或受 AppArmor 限制 | `keyring` 报 D-Bus 错误；Ubuntu 24.04 AppArmor 限制 userns 或极简容器缺 `libnss3`/`libgbm1` 导致无头浏览器崩溃 | 密钥采用诚实三档模型（环境变量 / 口令解锁 `vault.age` / 显式警告的 `0600` 文件）；本地 `127.0.0.1` 截图自动检测 userns 附加 `--no-sandbox`，`jooy doctor` 自动 `ldd` 检查缺失库并在极简无图形库容器优雅降级为 DOM 快照验收 |
| Linux Wayland + NVIDIA 打开 Tauri 白屏 | WebKitGTK DMABUF 渲染兼容问题 | 启动器自动检测会话与显卡，异常时自动注入 `WEBKIT_DISABLE_DMABUF_RENDERER=1` 回退 |

---

## 2. 托管运行时层（`crates/jooy-runtime`）

```mermaid
flowchart LR
  START["jooy daemon / GUI 首次执行任务"] --> CHECK["Runtime Supervisor 自检"]
  CHECK --> NODE{"可用 Node >= 22.19?"}
  NODE -- "系统已有且健康" --> PM["启用内置/托管 pnpm + 共享 store"]
  NODE -- "缺失或过旧" --> DL_NODE["下载官方 Node 22 LTS 便携包<br/>(主源 nodejs.org + 镜像自动回退)<br/>校验硬编码 SHA-256"]
  DL_NODE --> UNPACK["解压至 ~/.jooy/runtimes/node-v22.x/<os>-<arch>/"]
  UNPACK --> PM
  PM --> PI["就绪内置 pi bundle + pi-extension-jooy"]
  CHECK --> BR{"Headless 截图请求?"}
  BR -- "发现 Chrome/Edge/Chromium" --> READY["Runtime Ready"]
  BR -- "均未发现" --> DL_CHS["按需下载 chrome-headless-shell<br/>SHA-256 校验 → ~/.jooy/runtimes/browser/"] --> READY
```

### 2.1 运行时解析优先级

1. **显式固定模式（默认推荐给非技术用户）**：优先使用 `~/.jooy/runtimes/node-<ver>/` 托管运行时，确保所有机器行为 100% 一致，不受用户乱改全局 npm 配置污染。
2. **开发者系统优先模式（可在设置切换）**：解析 login shell PATH → 校验 `node -v >= 22.19.0` → 不满足则无缝切回托管 Node。
3. **离线完整包（Full Bundle）与轻量包（Slim Bundle）双构建产物**：
   - **Slim 安装包（默认，< 35 MB）**：包含 Tauri GUI + `jooy` daemon + 内置 `pi-runtime` 裁剪归档（压缩后约 3–5 MB）+ 内置模板源码；首次建应用时流式下载便携 Node 22（及 Windows 便携 POSIX Shell，共约 30–42 MB，GUI 显示进度条，断点续传）。
   - **Full 离线安装包（约 180–260 MB，面向政企内网/客户交付/弱网环境/企业 EDR 白名单部署）**：安装包内直接预置对应平台的**便携 Node 22 LTS + Windows 便携 POSIX Shell + `chrome-headless-shell` + 核心模板离线 `pnpm-store` 预热缓存**，**100% 断网状态也能秒级创建、运行、用本地模型修改并截图验收应用**。

### 2.2 网络与镜像自适应（国内 / 企业网络友好）

- 支持配置项与环境变量：`JOOY_NODE_MIRROR`、`JOOY_NPM_REGISTRY`。
- 自动竞速/回退策略（可关闭）：官方源连接超时（> 5s）或吞吐极低时，提示或按策略自动回退至高速镜像（如 `npmmirror.com`），**但 SHA-256 校验值始终以 Jooy 二进制内编译进的官方发布清单为准**，绝不降低安全性。

### 2.3 `jooy doctor` 一键诊断与自愈

`jooy doctor [--fix] [--json]` 检查并输出结构化健康报告（GUI 设置页直接复用同一接口）：
- Daemon 连接与协议版本
- Node 运行时（路径、版本、来源：托管/系统）
- 包管理器与 `~/.jooy/pnpm-store` 可写性及磁盘空间
- Git 状态（内嵌 `git2` 状态 + 系统 `git` 可选凭证状态）
- 截图引擎（GUI WebView / 系统 Chrome·Edge·Chromium / 托管 `chrome-headless-shell`）
- 模型可用性（已配置 API Key / 已登录 `pi` 订阅 / 本机在线 Ollama `11434` 或 LM Studio `1234`）

---

## 3. 三平台差异与工程矩阵（macOS · Linux · Windows）

| 维度 | macOS (`aarch64`, `x86_64`) | Windows (`x86_64`, `aarch64`) | Linux (`x86_64`, `aarch64`) |
|---|---|---|---|
| **系统与构建基准** | macOS 12+ | Windows 10 (1809+) / Windows 11 | **CLI**：`cargo-zigbuild` 锁定 `glibc ≥ 2.35`（或 `musl`），兼容 Ubuntu 22.04+ / Debian 12+ / RHEL 9+；**桌面 GUI**：依赖 `webkit2gtk-4.1`（Ubuntu 24.04+ / Debian 12+ / Fedora 39+ / Arch） |
| **本地 IPC（防 `SUN_LEN` 104B 溢出）** | UDS：`$TMPDIR/jooy-<uid>/d.sock`（固定短路径 < 64 字节，目录 `0700`、socket `0600`，启动前 `connect()` 探活清死锁） | Named Pipe：`\\.\pipe\jooy-<sid_hash>`（显式 Win32 `SECURITY_ATTRIBUTES` DACL 仅授权当前用户 SID） | UDS：`$XDG_RUNTIME_DIR/jooy/d.sock`（回退 `/tmp/jooy-<uid>/d.sock`，目录 `0700`、socket `0600`） |
| **进程树销毁** | `setsid` 独立进程组；停止时 `killpg(SIGTERM)` → 3s 后 `killpg(SIGKILL)` | 创建匿名 **Job Object**，设 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，停止时发 Ctrl-Break / 关闭句柄调用 `TerminateJobObject` | `setsid` + `PR_SET_PDEATHSIG(SIGTERM)` 双保险，防止 daemon 崩溃留下孤儿 dev server |
| **内置 `pi` Shell 与终端 PTY** | Unix PTY + 系统 `bash`/`zsh` | `portable-pty` **Windows ConPTY** + **`jooy-runtime` 托管便携 POSIX Shell**（保障无 Git 裸机下 `pi` 的 `bash` 工具开箱可用） | Unix PTY + 系统 `bash`/`sh` |
| **路径、长路径与跨卷缓存** | APFS；FSEvents 文件监听；配置统一 `~/.jooy` | NTFS；Manifest 开启 `longPathAware`；处理 `\\?\` 与大小写不敏感；**按盘符就近创建 `.jooy-pnpm-store` 防跨卷硬链接退化**；文件操作带指数退避对抗 Defender 瞬时锁；仓库强制 `.gitattributes` `eol=lf` | ext4/btrfs/xfs（严格大小写敏感）；inotify 监听（检查 `max_user_watches` 并在 `jooy doctor` 提示） |
| **`pi` RPC 行尾与编码** | UTF-8 + LF (`\n`) | 强制子进程 stdio 二进制管道 UTF-8，写入严格 `\n`，读取兼容剥离 `\r\n`，绝不使用按 `U+2028` 切分的通用行读取器 | UTF-8 + LF (`\n`) |
| **凭据存储** | macOS Keychain | Windows Credential Manager | 桌面优先 D-Bus Secret Service；**无 D-Bus Headless 环境诚实三档**：环境变量直读 / `JOOY_VAULT_PASSPHRASE` 或 `jooy vault unlock` 解锁 `vault.age` / 显式警告的 `0600` 文件 |
| **Tauri WebView** | WKWebView（系统内置，预览代理做 Local Dev Cookie 适配防 ITP 丢登录态） | WebView2（Win11 与现代 Win10 内置；安装包配 evergreen bootstrapper 兜底） | WebKitGTK 4.1（`.deb`/`.rpm` 声明依赖；AppImage 安装 CLI 到 PATH 时采用实体拷贝至 `~/.local/bin/jooy` 防 `/tmp/.mount_*` 死链；支持 DMABUF 自动回退） |
| **Headless 截图默认浏览器** | 探测 Chrome/Edge/Brave → 回退下载 `chrome-headless-shell` | **优先复用系统自带 Microsoft Edge（Chromium 内核，几乎 100% 预装）** → 回退 `chrome-headless-shell` | 探测 `chromium`/`google-chrome` → 回退 `chrome-headless-shell`（本地 `127.0.0.1` 受 AppArmor userns 限制时启用 `--no-sandbox`；`.deb`/`.rpm` 声明 `libnss3`/`libgbm1` 等依赖，`jooy doctor` 提供 `ldd` 诊断与纯 DOM 快照优雅降级） |
| **桌面安装包与签名** | `.dmg` + `.app`（Apple Developer ID 签名 + Notarization 公证） | `.exe`（NSIS，支持按用户免管理员安装）+ `.msi`（企业部署），Authenticode / Azure Trusted Signing 签名 | `.AppImage` + `.deb` + `.rpm`（+ Flatpak 社区包） |
| **CLI 独立安装** | `brew install jooy` / 官方安装脚本 | `winget install Jooy.Jooy` / `scoop` / PowerShell 安装脚本 | 官方 `curl \| sh` 静态/便携包 / `.deb` / `.rpm` / `cargo install` |

---

## 4. 首次启动“零配置”引导流（60 秒跑出第一个应用）

1. **打开 Jooy（或执行 `jooy init`）**：
   - 后台自动拉起 `jooy daemon`，并发执行环境自检与本地模型扫描（探测 `http://127.0.0.1:11434` Ollama、`127.0.0.1:1234` LM Studio，以及环境变量中已有的 `ANTHROPIC_API_KEY` / `OPENAI_API_KEY` / `GEMINI_API_KEY` / `DEEPSEEK_API_KEY` 等）。
2. **三选一接入模型（零门槛）**：
   - 若本机已跑 Ollama / LM Studio：**直接高亮“已发现本地模型，立即可用”**；
   - 粘贴任意一家 API Key（OpenRouter / DeepSeek / Anthropic / OpenAI / Gemini / Qwen 等 20+ 家）；
   - 或点击“使用已有订阅登录”（调用 `pi` 的账号登录流，如 ChatGPT / GitHub Copilot / Kimi / GLM 等）。
   - *甚至不配模型也能用*：跳过模型配置，直接把 Jooy 一键注册到用户本机的 Claude Code / Cursor / Codex（点击“一键配置 MCP”，底层调 `jooy mcp install`）。
3. **一键创建示例或输入第一句话**：
   - 若托管 Node 尚未就绪，界面展示轻量进度条完成一次性初始化（Full 离线包则 0 等待）；
   - 应用自动创建、启动预览、展示实时画面。
