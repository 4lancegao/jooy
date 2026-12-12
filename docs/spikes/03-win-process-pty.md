# Spike 03 · 跨平台进程树彻底销毁（Win32 Job Object / Unix `setsid`）与 PTY 验证（M0-T07）

- **状态**：Verified（生产级封装与测试已落入 `crates/jooy-runtime`）
- **关联测试**：
  - `crates/jooy-runtime/src/lib.rs::tests::m0_t07_process_tree_kill_allows_immediate_dir_deletion`
  - `crates/jooy-runtime/src/lib.rs::tests::m0_t07_portable_pty_spawn_and_resize`

## 1. 验证目标

1. 解决 `pnpm dev` -> `node` -> `vite` / `next` 多层孙进程在停止应用或 daemon 异常退出时残留孤儿进程、占住端口或锁死 Windows NTFS 目录（导致回滚/删除报 `EBUSY` / `Access Denied`）的问题。
2. 验证 `portable-pty`（`v0.9`）在 Unix PTY（macOS / Linux）与 Windows ConPTY 下的统一启动、动态 `resize` 与输出读取。

## 2. 实现规范与实测结论

1. **Unix（macOS + Linux）双保险机制**：
   - 在 `Command::pre_exec` 中调用 `libc::setsid()` 创建独立会话与进程组（`pgid == child_pid`）；
   - Linux 额外调用 `libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM)`，确保即使 `jooy daemon` 被 `SIGKILL` 强杀，内核也会向子进程发送终止信号；
   - 正常停止时对负进程组 ID `kill(-pgid, SIGTERM)`，超时未退则升级 `kill(-pgid, SIGKILL)`，`Drop` 实现兜底清理。
2. **Windows Win32 Job Object + 指数退避删目录**：
   - 使用 `windows-sys` 调用 `CreateJobObjectW` + `SetInformationJobObject(JobObjectExtendedLimitInformation)` 设置 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`，将子进程句柄通过 `AssignProcessToJobObject` 绑定到 Job；
   - 停止时调用 `TerminateJobObject`（且当 `ManagedProcessTree` 句柄关闭或 daemon 崩溃时，Windows 内核自动清理整棵进程树）；
   - 配合 `remove_dir_all_resilient`（25ms 起步、上限 500ms 的 7 次指数退避重试），消除 Windows Defender / Search Indexer 瞬时句柄占用造成的偶发删目录失败；
   - `apps/desktop/src-tauri/windows-app.manifest` 已默认嵌入 `<longPathAware>true</longPathAware>`，解除深层 `node_modules` 的 260 字符 `MAX_PATH` 限制。
3. **跨平台终端 PTY**：
   - `portable-pty` `0.9.0` 在 macOS/Linux（Unix PTY）与 Windows（ConPTY）下均能稳定完成 `openpty` -> `spawn_command` -> 动态 `resize(40x120)` -> 流式读取与退出回收，耗时约 300ms。
