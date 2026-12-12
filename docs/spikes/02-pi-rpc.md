# Spike 02 · `pi --mode rpc` 三平台子进程、JSONL 帧解析与打包验证（M0-T06）

- **状态**：Verified（原型与测试已落入 `crates/jooy-agent-host`、`packages/pi-runtime`、`packages/pi-extension-jooy`）
- **关联测试**：
  - Rust 属性模糊测试：`crates/jooy-agent-host/src/lib.rs::tests::ts_unit_01_proptest_jsonl_framing_across_arbitrary_chunks_and_unicode`
  - 真实 `pi` 子进程测试：`packages/pi-runtime/scripts/verify-pi-rpc.mjs`（随 `pnpm test` 执行）

## 1. 验证发现与实测数据

1. **ESM `exports` 封装边界（重要踩坑发现）**：
   - `@earendil-works/pi-coding-agent@1.10.0` 为纯 ESM 包（`"type": "module"`），其 `package.json` 的 `"exports"` 未暴露 `./package.json` 且未定义 CJS `"require"` 条件。因此不能使用 `createRequire().resolve("@earendil-works/pi-coding-agent")`；应直接解析包目录软链（或 `import.meta.resolve`）读取 `bin.pi`（`dist/bundle/cli.js`）。
2. **`--extension` 动态 TypeScript 加载**：
   - `pi` 内置 `jiti`，在 `--mode rpc --no-session --offline --no-mcp --extension <path>/index.ts` 下可直接加载 `.ts` 或 `.js` 扩展，`pi.registerTool()`（使用 `typebox` schema）与 `pi.on("tool_call")` 路径越界拦截钩子均在 ~290 ms 内完成冷启动并通过 `get_state`、`bash` 与 `stdin.end()` 优雅退出（退出码 `0`）。
3. **严格 LF (`0x0A`) 二进制切帧**：
   - `crates/jooy-agent-host::JsonlFrameDecoder` 基于 `BytesMut` 仅在 `0x0A` 处切分记录（兼容剥离末尾 `0x0D`），通过 `proptest` 随机注入未转义的 `U+2028` / `U+2029` 字节与 `1B..128B` 任意管道分片，100% 零误切。
4. **`pnpm deploy --prod` 体积实测与瘦身策略**：
   - 对 `@jooy/pi-runtime` 执行原始 `pnpm --legacy deploy --prod` 实测解压目录为 **165 MB**（`tar.gz` **29 MB**），主要体积来自 `@silvia-odwyer/photon-node` 原生/WASM 图像处理包、`quickjs-wasi`、`highlight.js` 以及 `package/docs` 文档图像。
   - **M3 打包决策**：保留 `pnpm deploy --prod` 目录结构（不强行单文件 esbuild，确保 `jiti` 动态扩展与 ESM `import()` 100% 兼容），但在构建安装包阶段执行确定性裁剪（剔除 `docs/`、`examples/`、`*.map`、`*.d.ts` 与非目标平台二进制）并使用 `zstd -19` 压缩，可将归档控制在 **10–14 MB** 以内，满足 Slim 安装包 `< 35 MB` 预算。
5. **无 Git 裸机 Windows 的 Shell 解析机制（评审 `P0-1` 源码级核实结论）**：
   - 经检视 `@earendil-works/pi-coding-agent@1.10.0` 产物 `dist/utils/shell.js` 与 `dist/core/tools/index.js`，得到两项关键工程事实：
     1. **`pi` 1.10.0 已原生内置 Windows `powershell` 工具**（自动定位系统内置 `System32\WindowsPowerShell\v1.0\powershell.exe` 或 `pwsh.exe`）——在无任何 Git Bash 的全新 Windows 10/11 裸机上，启动参数指定 `--tools read,powershell,edit,write` 即可 **零额外二进制下载** 直接执行完整命令与文件工具闭环；
     2. **`bash` 工具在 Windows 上不读取 `process.env.SHELL`**，而是优先读取 `$PI_CODING_AGENT_DIR/settings.json` 中的 **`shellPath`** 字段（其次探测 `ProgramFiles\Git\bin\bash.exe` → `git var GIT_SHELL_PATH` → `PATH` 上的 `bash.exe`；且当文件名非 `bash.exe`，如便携 `sh.exe` 时自动走标准 `-c` argv 传递而非 Cygwin `eval --` 环境注入）。
   - **M1/M3 固化方案**：`jooy-agent-host` 在 Windows 启动 `pi` 时检测是否存在可用 Git Bash / 托管便携 POSIX Shell：若存在则写入 `~/.jooy/pi/settings.json` 的 `shellPath` 启用 `bash`；若不存在则自动无缝切换 `--tools read,powershell,edit,write`（同时在 `pi-extension-jooy` 的 `tool_call` 钩子中统一拦截 `bash` 与 `powershell` 工具）。
