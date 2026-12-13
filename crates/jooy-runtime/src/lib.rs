//! Cross-platform runtime helpers for Jooy:
//! - Unified `JOOY_HOME` (`~/.jooy`) and short-path IPC endpoint resolution (< 64 bytes on Unix).
//! - Process-tree isolation & destruction (`setsid`/`killpg` + `PR_SET_PDEATHSIG` on Unix, Win32 Job Objects on Windows).
//! - Resilient directory removal with exponential backoff (mitigating transient Windows Defender / AV file locks).
//! - Cross-platform PTY wrapper (`portable-pty` for Unix PTY & Windows ConPTY).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

pub mod bootstrap;
pub mod pnpm;
pub mod secrets;

use anyhow::{Context, Result, bail};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tokio::process::{Child, Command};

/// Resolves `JOOY_HOME` (defaults to `~/.jooy` across macOS, Linux, and Windows).
pub fn jooy_home() -> Result<PathBuf> {
    if let Ok(custom) = std::env::var("JOOY_HOME")
        && !custom.trim().is_empty()
    {
        return Ok(PathBuf::from(custom));
    }
    #[cfg(windows)]
    {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            return Ok(PathBuf::from(profile).join(".jooy"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return Ok(PathBuf::from(home).join(".jooy"));
    }
    bail!("unable to resolve JOOY_HOME (neither JOOY_HOME nor HOME/USERPROFILE is set)")
}

/// Resolves the short-path local IPC endpoint:
/// - Explicit `JOOY_IPC_ENDPOINT` override if set (used by parallel tests).
/// - Linux: `$XDG_RUNTIME_DIR/jooy/d.sock` (fallback `/tmp/jooy-<uid>/d.sock`).
/// - macOS / other Unix: `$TMPDIR/jooy-<uid>/d.sock` (short path avoiding 104-byte `SUN_LEN` overflow).
/// - Windows: `\\.\pipe\jooy-daemon-<username>`.
pub fn default_ipc_endpoint() -> Result<String> {
    if let Ok(custom) = std::env::var("JOOY_IPC_ENDPOINT")
        && !custom.trim().is_empty()
    {
        return Ok(custom);
    }

    #[cfg(unix)]
    {
        // SAFETY: `geteuid` is a thread-safe POSIX syscall taking no arguments.
        let uid = unsafe { libc::geteuid() };
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR")
            && !xdg.trim().is_empty()
        {
            let candidate = PathBuf::from(xdg).join("jooy").join("d.sock");
            if candidate.as_os_str().len() < 96 {
                return Ok(candidate.to_string_lossy().into_owned());
            }
        }
        let base = std::env::temp_dir();
        let candidate = base.join(format!("jooy-{uid}")).join("d.sock");
        if candidate.as_os_str().len() < 96 {
            return Ok(candidate.to_string_lossy().into_owned());
        }
        Ok(format!("/tmp/jooy-{uid}/d.sock"))
    }

    #[cfg(windows)]
    {
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".to_owned());
        let sanitized: String = user
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        Ok(format!(r"\\.\pipe\jooy-daemon-{sanitized}"))
    }
}

/// Ensures a directory exists with owner-only (`0700`) permissions on Unix.
pub fn ensure_private_dir(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("failed to create directory {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed to chmod 0700 {}", dir.display()))?;
    }
    Ok(())
}

/// Removes a directory tree with exponential backoff retries to tolerate transient
/// Windows Defender / indexer file handle locks (`M0-T07` / `P1-2`).
pub async fn remove_dir_all_resilient(path: &Path) -> Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let mut delay = Duration::from_millis(25);
    for attempt in 1..=7 {
        match tokio::fs::remove_dir_all(path).await {
            Ok(()) => return Ok(()),
            Err(_err) if !path.exists() => return Ok(()),
            Err(err) if attempt < 7 => {
                tracing::debug!(
                    attempt,
                    path = %path.display(),
                    error = %err,
                    "transient error removing directory, retrying"
                );
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_millis(500));
            }
            Err(err) => {
                return Err(err).with_context(|| {
                    format!(
                        "failed to remove directory {} after retries",
                        path.display()
                    )
                });
            }
        }
    }
    Ok(())
}

/// Handle owning an isolated child process tree (`setsid` group on Unix, Win32 Job Object on Windows).
/// Dropping or calling `terminate_tree()` guarantees zero orphan grandchildren (`M0-T07`).
pub struct ManagedProcessTree {
    child: Child,
    #[cfg(unix)]
    pgid: i32,
    #[cfg(windows)]
    job_handle: WinJobHandle,
}

#[cfg(windows)]
struct WinJobHandle(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
// SAFETY: Win32 Job Object HANDLE is kernel-synchronized and safe to move across threads.
unsafe impl Send for WinJobHandle {}
#[cfg(windows)]
unsafe impl Sync for WinJobHandle {}

#[cfg(windows)]
impl Drop for WinJobHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Valid HANDLE created by CreateJobObjectW; KILL_ON_JOB_CLOSE terminates remaining processes.
            unsafe {
                windows_sys::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

impl ManagedProcessTree {
    /// Spawns a command inside its own process group (Unix) or `KILL_ON_JOB_CLOSE` Job Object (Windows)
    /// with `stdin` redirected from `/dev/null` (`NUL`).
    pub fn spawn(cmd: Command) -> Result<Self> {
        Self::spawn_inner(cmd, false)
    }

    /// Spawns a command inside its own process group / Job Object with `stdin` piped to the caller
    /// (used by long-lived JSONL RPC subprocesses such as `pi --mode rpc`).
    pub fn spawn_piped_stdin(cmd: Command) -> Result<Self> {
        Self::spawn_inner(cmd, true)
    }

    fn spawn_inner(mut cmd: Command, pipe_stdin: bool) -> Result<Self> {
        disable_std_handle_inheritance();
        if pipe_stdin {
            cmd.stdin(Stdio::piped());
        } else {
            cmd.stdin(Stdio::null());
        }

        #[cfg(unix)]
        {
            // Put child in its own session / process group so `-pgid` kills the entire tree.
            // SAFETY: Only async-signal-safe syscalls (`setsid`, `prctl`) are invoked in `pre_exec`.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setsid() == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    #[cfg(target_os = "linux")]
                    {
                        let _ = libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                    }
                    Ok(())
                });
            }
        }

        let child = cmd
            .spawn()
            .context("failed to spawn managed child process")?;

        #[cfg(unix)]
        {
            let pid = child
                .id()
                .context("managed child exited before PID could be read")?
                as i32;
            Ok(Self { child, pgid: pid })
        }

        #[cfg(windows)]
        {
            use windows_sys::Win32::System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            };

            // SAFETY: Creating an anonymous Win32 Job Object and configuring KILL_ON_JOB_CLOSE.
            let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if job.is_null() {
                bail!(
                    "CreateJobObjectW failed: {}",
                    std::io::Error::last_os_error()
                );
            }
            let job_handle = WinJobHandle(job);

            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let ok = unsafe {
                SetInformationJobObject(
                    job_handle.0,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                )
            };
            if ok == 0 {
                bail!(
                    "SetInformationJobObject failed: {}",
                    std::io::Error::last_os_error()
                );
            }

            if let Some(raw_proc) = child.raw_handle() {
                let assigned = unsafe { AssignProcessToJobObject(job_handle.0, raw_proc as _) };
                if assigned == 0 {
                    // On older Windows nested job setups, log warning if process already exited.
                    tracing::warn!(
                        "AssignProcessToJobObject returned 0: {}",
                        std::io::Error::last_os_error()
                    );
                }
            } else {
                let _ = raw_handle_marker(&child);
            }

            Ok(Self { child, job_handle })
        }
    }

    pub fn id(&self) -> Option<u32> {
        self.child.id()
    }

    pub fn take_stdin(&mut self) -> Option<tokio::process::ChildStdin> {
        self.child.stdin.take()
    }

    pub fn take_stdout(&mut self) -> Option<tokio::process::ChildStdout> {
        self.child.stdout.take()
    }

    pub fn take_stderr(&mut self) -> Option<tokio::process::ChildStderr> {
        self.child.stderr.take()
    }

    pub fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        self.child.try_wait()
    }

    pub async fn wait(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child.wait().await
    }

    /// Terminates the entire process tree and awaits root child exit.
    pub async fn terminate_tree(&mut self, grace: Duration) -> Result<()> {
        #[cfg(unix)]
        {
            // SAFETY: Sending SIGTERM to negative PGID targets the isolated process group.
            unsafe {
                let _ = libc::kill(-self.pgid, libc::SIGTERM);
            }
            if tokio::time::timeout(grace, self.child.wait())
                .await
                .is_err()
            {
                unsafe {
                    let _ = libc::kill(-self.pgid, libc::SIGKILL);
                }
                let _ = self.child.wait().await;
            }
        }

        #[cfg(windows)]
        {
            let _ = grace;
            // SAFETY: TerminateJobObject kills every process and grandchild assigned to the job immediately.
            unsafe {
                let _ = windows_sys::Win32::System::JobObjects::TerminateJobObject(
                    self.job_handle.0,
                    1,
                );
            }
            // Fallback tree kill (`taskkill /F /T`) in case an outer CI runner Job Object restricted `AssignProcessToJobObject`.
            if let Some(pid) = self.child.id() {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let mut tk = std::process::Command::new("taskkill.exe");
                tk.args(["/F", "/T", "/PID", &pid.to_string()])
                    .creation_flags(CREATE_NO_WINDOW)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());
                let _ = tokio::task::spawn_blocking(move || tk.status()).await;
            }
            let _ = self.child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(3), self.child.wait()).await;
        }

        Ok(())
    }
}

#[cfg(windows)]
fn raw_handle_marker(_child: &Child) -> usize {
    0
}

#[cfg(unix)]
impl Drop for ManagedProcessTree {
    fn drop(&mut self) {
        // Best-effort cleanup if dropped without explicit `terminate_tree`.
        // SAFETY: `self.pgid` was created via `setsid()` for this child tree.
        unsafe {
            let _ = libc::kill(-self.pgid, libc::SIGKILL);
        }
    }
}

#[cfg(windows)]
impl Drop for ManagedProcessTree {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// Clears `HANDLE_FLAG_INHERIT` on the current process's stdin/stdout/stderr handles on Windows
/// before spawning a detached background daemon so `CreateProcessW(..., bInheritHandles = TRUE, ...)`
/// never leaks caller pipe handles (e.g., `Command::output()` or Agent `execSync`) into the daemon.
pub fn disable_std_handle_inheritance() {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{
            HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
        };
        use windows_sys::Win32::System::Console::{
            GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        };

        for kind in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // SAFETY: Clearing HANDLE_FLAG_INHERIT on standard handles only affects handle duplication into future child processes.
            unsafe {
                let h = GetStdHandle(kind);
                if !h.is_null() && h != INVALID_HANDLE_VALUE {
                    let _ = SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                }
            }
        }
    }
}

/// Runs a short-lived interactive command inside a real OS PTY (Unix PTY / Windows ConPTY)
/// to verify terminal resize and output streaming (`M0-T07` / `TS-XPLAT-03`).
pub fn run_pty_smoke_command(program: &str, args: &[&str]) -> Result<String> {
    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("failed to open native PTY")?;

    // Resize BEFORE spawning the child so Windows ConPTY's resize redraw (`\x1b[2J`) never wipes child stdout!
    pair.master
        .resize(PtySize {
            rows: 40,
            cols: 120,
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("failed to resize PTY")?;

    let mut cmd = CommandBuilder::new(program);
    for arg in args {
        cmd.arg(arg);
    }

    let mut child = pair
        .slave
        .spawn_command(cmd)
        .context("failed to spawn command in PTY")?;
    drop(pair.slave);

    let mut writer = pair.master.take_writer().context("take PTY writer")?;
    #[cfg(windows)]
    {
        // Answer Windows ConPTY's initial `\x1b[6n` cursor-position query so conhost flushes immediately.
        let _ = writer.write_all(b"\x1b[1;1R");
    }
    let _ = writer.flush();

    let mut reader = pair.master.try_clone_reader().context("clone PTY reader")?;
    let collected = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let collected_clone = std::sync::Arc::clone(&collected);
    let reader_thread = std::thread::spawn(move || {
        let mut buf = [0u8; 1024];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let chunk = String::from_utf8_lossy(&buf[..n]);
                    collected_clone.lock().unwrap().push_str(&chunk);
                }
            }
        }
    });

    let _ = child.wait();
    // Wait briefly for Windows ConPTY conhost pipeline to emit the child's output bytes before ClosePseudoConsole.
    for _ in 0..40 {
        if !collected.lock().unwrap().trim().is_empty()
            && !collected.lock().unwrap().ends_with("\x1b[6n")
        {
            std::thread::sleep(Duration::from_millis(25));
            if collected.lock().unwrap().contains("JOOY_PTY_OK") {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    drop(writer);
    drop(pair.master);
    let _ = reader_thread.join();
    let _ = std::io::sink().flush();

    let output = collected.lock().unwrap().clone();
    Ok(output)
}

/// Out-of-band privileged GUI token file name (`0600`, NEVER embedded inside `daemon.json`).
pub const GUI_HOST_TOKEN_FILENAME: &str = "gui.host.token";

/// Resolves or atomically initializes the Tier-1 privileged GUI host token (`M4-T01` / `TS-GUI-01`).
///
/// - Honors explicit `JOOY_PRIVILEGED_GUI_TOKEN` environment variable if set.
/// - Otherwise reads or atomically creates `<jooy_home>/gui.host.token` (`0600` on Unix) so a
///   detached `jooy daemon` survives GUI window closes and accepts instant `ClientRole::Gui`
///   reconnections while ordinary CLI/MCP clients reading `daemon.json` remain Tier-2 restricted.
pub fn ensure_or_load_privileged_gui_token(jooy_home: &Path) -> Result<String> {
    if let Ok(explicit) = std::env::var("JOOY_PRIVILEGED_GUI_TOKEN")
        && !explicit.trim().is_empty()
    {
        return Ok(explicit.trim().to_owned());
    }
    ensure_private_dir(jooy_home)?;
    let token_path = jooy_home.join(GUI_HOST_TOKEN_FILENAME);
    if let Ok(existing) = std::fs::read_to_string(&token_path) {
        let trimmed = existing.trim();
        if trimmed.len() >= 32 {
            return Ok(trimmed.to_owned());
        }
    }

    use rand::Rng;
    let bytes: [u8; 24] = rand::rng().random();
    let token = hex::encode(bytes);
    let tmp_path = jooy_home.join(format!(".gui.host.token.{}.tmp", std::process::id()));
    std::fs::write(&tmp_path, &token).with_context(|| format!("write {}", tmp_path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600))?;
    }
    match std::fs::rename(&tmp_path, &token_path) {
        Ok(()) => Ok(token),
        Err(_) if token_path.is_file() => {
            let _ = std::fs::remove_file(&tmp_path);
            Ok(std::fs::read_to_string(&token_path)?.trim().to_owned())
        }
        Err(err) => Err(err).with_context(|| format!("persist {}", token_path.display())),
    }
}

/// Long-lived interactive cross-platform PTY session (Unix PTY + Windows ConPTY)
/// for Jooy Studio's built-in terminal drawer (`M4-T09` / `TS-XPLAT-03`).
pub struct InteractivePtySession {
    master: std::sync::Mutex<Box<dyn portable_pty::MasterPty + Send>>,
    writer: std::sync::Mutex<Box<dyn Write + Send>>,
    child: std::sync::Mutex<Box<dyn portable_pty::Child + Send + Sync>>,
}

impl InteractivePtySession {
    pub fn spawn_default_shell<F>(
        cwd: Option<&Path>,
        cols: u16,
        rows: u16,
        on_output: F,
    ) -> Result<Self>
    where
        F: Fn(String) + Send + 'static,
    {
        #[cfg(unix)]
        let (program, args): (String, Vec<String>) = {
            let shell = std::env::var("SHELL")
                .ok()
                .filter(|s| !s.trim().is_empty() && Path::new(s).is_file())
                .unwrap_or_else(|| {
                    if Path::new("/bin/bash").is_file() {
                        "/bin/bash".to_owned()
                    } else {
                        "/bin/sh".to_owned()
                    }
                });
            (shell, Vec::new())
        };

        #[cfg(windows)]
        let (program, args): (String, Vec<String>) =
            { ("cmd.exe".to_owned(), vec!["/Q".to_owned()]) };

        Self::spawn_program(&program, &args, cwd, cols, rows, on_output)
    }

    pub fn spawn_program<F>(
        program: &str,
        args: &[String],
        cwd: Option<&Path>,
        cols: u16,
        rows: u16,
        on_output: F,
    ) -> Result<Self>
    where
        F: Fn(String) + Send + 'static,
    {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows: rows.max(8),
                cols: cols.max(20),
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("open interactive PTY")?;

        let mut cmd = CommandBuilder::new(program);
        for arg in args {
            cmd.arg(arg);
        }
        if let Some(dir) = cwd
            && dir.is_dir()
        {
            cmd.cwd(dir);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");

        let child = pair
            .slave
            .spawn_command(cmd)
            .with_context(|| format!("spawn interactive PTY program '{program}'"))?;
        drop(pair.slave);

        #[cfg_attr(not(windows), allow(unused_mut))]
        let mut writer = pair.master.take_writer().context("take PTY writer")?;
        #[cfg(windows)]
        {
            let _ = writer.write_all(b"\x1b[1;1R");
            let _ = writer.flush();
        }
        let writer_arc = std::sync::Arc::new(std::sync::Mutex::new(writer));
        let writer_for_reader = std::sync::Arc::clone(&writer_arc);

        let mut reader = pair.master.try_clone_reader().context("clone PTY reader")?;
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                        #[cfg(windows)]
                        if chunk.contains("\x1b[6n")
                            && let Ok(mut w) = writer_for_reader.lock()
                        {
                            let _ = w.write_all(b"\x1b[1;1R");
                            let _ = w.flush();
                        }
                        #[cfg(not(windows))]
                        let _ = &writer_for_reader;
                        on_output(chunk);
                    }
                }
            }
        });

        // Wrap shared writer cleanly so `write_input` uses the same synchronized handle.
        struct SharedPtyWriter(std::sync::Arc<std::sync::Mutex<Box<dyn Write + Send>>>);
        impl Write for SharedPtyWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0
                    .lock()
                    .map_err(|_| std::io::Error::other("PTY writer lock poisoned"))?
                    .write(buf)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.0
                    .lock()
                    .map_err(|_| std::io::Error::other("PTY writer lock poisoned"))?
                    .flush()
            }
        }

        Ok(Self {
            master: std::sync::Mutex::new(pair.master),
            writer: std::sync::Mutex::new(Box::new(SharedPtyWriter(writer_arc))),
            child: std::sync::Mutex::new(child),
        })
    }

    pub fn write_input(&self, data: &str) -> Result<()> {
        let mut w = self
            .writer
            .lock()
            .map_err(|_| anyhow::anyhow!("PTY writer poisoned"))?;
        w.write_all(data.as_bytes()).context("write PTY input")?;
        w.flush().context("flush PTY input")?;
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<()> {
        let m = self
            .master
            .lock()
            .map_err(|_| anyhow::anyhow!("PTY master poisoned"))?;
        m.resize(PtySize {
            rows: rows.max(8),
            cols: cols.max(20),
            pixel_width: 0,
            pixel_height: 0,
        })
        .context("resize interactive PTY")?;
        Ok(())
    }

    pub fn close(&self) {
        if let Ok(mut c) = self.child.lock() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for InteractivePtySession {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_ipc_endpoint_stays_under_sun_len_budget() {
        let ep = default_ipc_endpoint().expect("resolve default IPC endpoint");
        #[cfg(unix)]
        assert!(
            ep.len() < 96,
            "Unix socket path must stay well below 104-byte SUN_LEN limit, got: {ep}"
        );
        #[cfg(windows)]
        assert!(ep.starts_with(r"\\.\pipe\jooy-daemon-"));
    }

    #[tokio::test]
    async fn m0_t07_process_tree_kill_allows_immediate_dir_deletion() {
        // Repeat spawn -> nested child holding cwd inside temp dir -> kill tree -> immediate delete.
        for _ in 0..5 {
            let dir = tempfile::tempdir().expect("tempdir");
            let work_path = dir.path().join("nested-app");
            std::fs::create_dir_all(&work_path).expect("create nested-app");
            std::fs::write(work_path.join("marker.txt"), "active").expect("write marker");

            #[cfg(unix)]
            let cmd = {
                let mut c = Command::new("sh");
                c.arg("-c")
                    .arg("sh -c 'sleep 30' & wait")
                    .current_dir(&work_path);
                c
            };

            #[cfg(windows)]
            let cmd = {
                let mut c = Command::new("cmd");
                c.args(["/C", "ping -n 30 127.0.0.1 >NUL"])
                    .current_dir(&work_path);
                c
            };

            let mut tree = ManagedProcessTree::spawn(cmd).expect("spawn process tree");
            tokio::time::sleep(Duration::from_millis(60)).await;
            tree.terminate_tree(Duration::from_millis(500))
                .await
                .expect("terminate process tree");

            remove_dir_all_resilient(&work_path)
                .await
                .expect("directory must be immediately removable with zero locked handles");
            assert!(!work_path.exists());
        }
    }

    #[test]
    fn m0_t07_portable_pty_spawn_and_resize() {
        #[cfg(unix)]
        let out = run_pty_smoke_command("sh", &["-c", "printf 'JOOY_PTY_OK\\n'"])
            .expect("Unix PTY smoke command");
        #[cfg(windows)]
        let out = run_pty_smoke_command("cmd.exe", &["/C", "echo JOOY_PTY_OK"])
            .expect("Windows ConPTY smoke command");

        assert!(
            out.contains("JOOY_PTY_OK"),
            "expected PTY output to contain JOOY_PTY_OK, got: {out:?}"
        );
    }

    #[test]
    fn ts_xplat_03_interactive_pty_ansi_resize_cjk_and_ctrl_c() {
        let out_buf = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let out_clone = std::sync::Arc::clone(&out_buf);

        #[cfg(unix)]
        let pty = InteractivePtySession::spawn_program("sh", &[], None, 80, 24, move |chunk| {
            out_clone.lock().unwrap().push_str(&chunk)
        })
        .expect("spawn interactive Unix PTY");

        #[cfg(windows)]
        let pty = InteractivePtySession::spawn_program(
            "cmd.exe",
            &["/Q".to_owned()],
            None,
            80,
            24,
            move |chunk| out_clone.lock().unwrap().push_str(&chunk),
        )
        .expect("spawn interactive Windows ConPTY");

        // Dynamic window resize + ANSI color + CJK wide characters + Ctrl+C (\x03) signal
        pty.resize(132, 42).expect("dynamic PTY resize");
        #[cfg(unix)]
        pty.write_input("printf '\\033[32mJOOY_ANSI_你好\\033[0m\\n'\n")
            .expect("write ANSI + CJK command");
        #[cfg(windows)]
        pty.write_input("echo \x1b[32mJOOY_ANSI_你好\x1b[0m\r\n")
            .expect("write ANSI + CJK command");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if out_buf.lock().unwrap().contains("JOOY_ANSI_你好") {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let captured = out_buf.lock().unwrap().clone();
        assert!(
            captured.contains("JOOY_ANSI_你好"),
            "expected interactive PTY output with ANSI + CJK, got: {captured:?}"
        );

        // Send Ctrl+C (\x03) and ensure session remains alive for a subsequent command!
        pty.write_input("\x03").expect("send Ctrl+C");
        #[cfg(unix)]
        pty.write_input("\nprintf 'AFTER_CTRL_C_OK\\n'\n")
            .expect("write post-Ctrl+C command");
        #[cfg(windows)]
        pty.write_input("\r\necho AFTER_CTRL_C_OK\r\n")
            .expect("write post-Ctrl+C command");

        let deadline2 = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline2 {
            if out_buf.lock().unwrap().contains("AFTER_CTRL_C_OK") {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(
            out_buf.lock().unwrap().contains("AFTER_CTRL_C_OK"),
            "interactive PTY must remain responsive after Ctrl+C, got: {:?}",
            out_buf.lock().unwrap()
        );
        pty.close();
    }
}
