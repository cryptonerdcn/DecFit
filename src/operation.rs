//! One event stream for CLI and TUI, and one OS-released lock per managed cache.
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::diagnostics::{self, Diagnostic, Fault};
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diagnostic: Option<Diagnostic>,
    pub stage: String,
    pub message: String,
    pub asset: Option<String>,
    pub received: Option<u64>,
    pub total: Option<u64>,
    pub elapsed_ms: u64,
    pub log_path: PathBuf,
    pub outcome: Option<String>,
    #[serde(default)]
    pub stage_elapsed_ms: u64,
    #[serde(default)]
    pub stage_durations_ms: BTreeMap<String, u64>,
}

struct StageTimings {
    current: String,
    entered_ms: u64,
    completed: BTreeMap<String, u64>,
}
impl StageTimings {
    fn new(stage: &str) -> Self {
        Self {
            current: stage.into(),
            entered_ms: 0,
            completed: BTreeMap::new(),
        }
    }
    fn finish(&mut self, elapsed_ms: u64) {
        *self.completed.entry(self.current.clone()).or_default() +=
            elapsed_ms.saturating_sub(self.entered_ms);
        self.entered_ms = elapsed_ms;
    }
    fn enter(&mut self, stage: &str, elapsed_ms: u64) {
        if self.current != stage {
            self.finish(elapsed_ms);
            self.current = stage.into();
        }
    }
}

fn log_model(model: &str) -> &str {
    if !model.is_empty()
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        model
    } else {
        "unknown"
    }
}

struct Session {
    model: String,
    start: Instant,
    event: Event,
    log: File,
    last_progress: Instant,
    timings: StageTimings,
    stderr_progress: bool,
}
static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();
fn session() -> &'static Mutex<Option<Session>> {
    SESSION.get_or_init(|| Mutex::new(None))
}

pub struct OperationLock {
    _file: File,
}
impl OperationLock {
    pub fn acquire(root: &Path) -> Result<Self> {
        crate::cache::reject_symlink(root)?;
        crate::safe_fs::create_private_dir_all(root)
            .context("cache directory is not writable")
            .map_err(|e| e.context(Fault::CacheNotWritable))?;
        let path = root.join(".operation.lock");
        crate::cache::reject_symlink(&path)?;
        let file = crate::safe_fs::open_private_lock(&path)
            .context("cache directory is not writable")
            .map_err(|e| e.context(Fault::CacheNotWritable))?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                let error = std::io::Error::last_os_error();
                if error
                    .raw_os_error()
                    .is_some_and(|code| code == libc::EWOULDBLOCK || code == libc::EAGAIN)
                {
                    return Err(anyhow::Error::from(error).context(Fault::OperationBusy));
                }
                return Err(error).context("locking the DecFit operation cache");
            }
        }
        #[cfg(windows)]
        crate::platform::windows::lock(&file).map_err(|error| {
            if error
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::raw_os_error)
                == Some(33)
            {
                error.context(Fault::OperationBusy)
            } else {
                error
            }
        })?;
        Ok(Self { _file: file })
    }
}

impl Drop for OperationLock {
    fn drop(&mut self) {
        // A concurrent fork can keep the descriptor alive until exec. Release
        // the lock at the guard boundary, before the descriptor is closed.
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            unsafe {
                libc::flock(self._file.as_raw_fd(), libc::LOCK_UN);
            }
        }
        #[cfg(windows)]
        crate::platform::windows::unlock(&self._file);
    }
}

pub fn begin(root: &Path, model: &str) -> Result<()> {
    begin_with_output(root, model, false)
}

/// Keep composed CLI JSON output separate from deployment progress.
pub fn begin_stderr(root: &Path, model: &str) -> Result<()> {
    begin_with_output(root, model, true)
}

fn begin_with_output(root: &Path, model: &str, stderr_progress: bool) -> Result<()> {
    let directory = root.join("logs");
    crate::cache::reject_symlink(&directory)?;
    crate::safe_fs::create_private_dir_all(&directory)?;
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let model = log_model(model);
    let path = directory.join(format!("{model}-{}-{timestamp}.log", std::process::id()));
    let log = crate::safe_fs::create_new_private(&path)?;
    let now = Instant::now();
    *session().lock().unwrap() = Some(Session {
        model: model.into(),
        start: now,
        log,
        last_progress: now,
        timings: StageTimings::new("preflight"),
        stderr_progress,
        event: Event {
            diagnostic: None,
            stage: "preflight".into(),
            message: "Checking environment".into(),
            asset: None,
            received: None,
            total: None,
            elapsed_ms: 0,
            log_path: path,
            outcome: None,
            stage_elapsed_ms: 0,
            stage_durations_ms: BTreeMap::new(),
        },
    });
    stage(
        "preflight",
        "Checking environment, writable cache, space and port",
    );
    Ok(())
}

fn emit(s: &mut Session) {
    s.event.elapsed_ms = s.start.elapsed().as_millis() as u64;
    s.event.stage_elapsed_ms = s.event.elapsed_ms.saturating_sub(s.timings.entered_ms);
    if s.event.outcome.is_some() {
        s.timings.finish(s.event.elapsed_ms);
    }
    s.event.stage_durations_ms = s.timings.completed.clone();
    let _ = writeln!(s.log, "{}", serde_json::to_string(&s.event).unwrap());
    if s.stderr_progress {
        if let (Some(asset), Some(received), Some(total)) =
            (&s.event.asset, s.event.received, s.event.total)
        {
            eprintln!(
                "[{}] {asset}: {received}/{total} bytes ({:.1}s)",
                s.event.stage,
                s.event.elapsed_ms as f64 / 1000.0
            );
        } else {
            eprintln!(
                "[{}] {} ({:.1}s)",
                s.event.stage,
                s.event.message,
                s.event.elapsed_ms as f64 / 1000.0
            );
        }
    } else if std::env::var_os("DECFIT_PROGRESS").is_some() {
        println!("{}", serde_json::to_string(&s.event).unwrap());
    } else if let (Some(asset), Some(received), Some(total)) =
        (&s.event.asset, s.event.received, s.event.total)
    {
        println!(
            "[{}] {asset}: {received}/{total} bytes ({:.1}s)",
            s.event.stage,
            s.event.elapsed_ms as f64 / 1000.0
        );
    } else {
        println!(
            "[{}] {} ({:.1}s)",
            s.event.stage,
            s.event.message,
            s.event.elapsed_ms as f64 / 1000.0
        );
    }
    if !s.stderr_progress && std::env::var_os("DECFIT_PROGRESS").is_none() {
        if let Some(diagnostic) = &s.event.diagnostic {
            println!(
                "Code: {}\nNext: {}",
                diagnostic.code, diagnostic.next_action
            );
        }
    }
    let _ = std::io::stdout().flush();
}
pub fn stage(name: &str, message: &str) {
    if let Some(s) = session().lock().unwrap().as_mut() {
        s.timings.enter(name, s.start.elapsed().as_millis() as u64);
        s.event.stage = name.into();
        s.event.message = message.into();
        s.event.asset = None;
        s.event.received = None;
        s.event.total = None;
        emit(s);
    }
}
pub fn message(message: String) {
    if let Some(s) = session().lock().unwrap().as_mut() {
        s.event.message = message;
        s.event.asset = None;
        s.event.received = None;
        s.event.total = None;
        emit(s);
    } else {
        println!("{message}");
    }
}
pub fn progress(asset: &str, received: u64, total: u64) {
    if let Some(s) = session().lock().unwrap().as_mut() {
        if s.event.asset.as_deref() == Some(asset)
            && received != total
            && s.last_progress.elapsed() < Duration::from_millis(200)
        {
            return;
        }
        s.last_progress = Instant::now();
        s.event.asset = Some(asset.into());
        s.event.received = Some(received);
        s.event.total = Some(total);
        emit(s);
    }
}
pub fn finish(result: &Result<()>) {
    if let Some(s) = session().lock().unwrap().as_mut() {
        match result {
            Ok(()) => {
                s.event.stage = "complete".into();
                s.event.message = "Operation complete".into();
                s.event.outcome = Some("success".into());
            }
            Err(error) => {
                let diagnostic = diagnostics::from_error(error, &s.event.stage, Some(&s.model));
                s.event.message = diagnostic.message.clone();
                s.event.outcome = Some(
                    if diagnostic.code == "cancelled" {
                        "cancelled"
                    } else {
                        "failed"
                    }
                    .into(),
                );
                s.event.diagnostic = Some(diagnostic);
            }
        }
        s.event.asset = None;
        s.event.received = None;
        s.event.total = None;
        emit(s);
    }
    *session().lock().unwrap() = None;
}
/// The active operation's last emitted event, for an explicit evidence link.
pub fn current_event() -> Option<Event> {
    session().lock().unwrap().as_ref().map(|s| s.event.clone())
}

pub fn log_stdio() -> Result<(Stdio, Stdio)> {
    let guard = session().lock().unwrap();
    if let Some(s) = guard.as_ref() {
        Ok((
            Stdio::from(s.log.try_clone()?),
            Stdio::from(s.log.try_clone()?),
        ))
    } else {
        Ok((Stdio::inherit(), Stdio::inherit()))
    }
}

// Unix group numbers are safe only while the direct child remains unreaped.
// Keep their constructor private; GroupChild owns both that child and cleanup.
// Windows callers can also own a job separately, since it is a kernel handle.
pub struct ProcessGroup {
    #[cfg(unix)]
    pid: u32,
    armed: bool,
    #[cfg(windows)]
    job: crate::platform::windows_process::Job,
}
impl ProcessGroup {
    #[cfg(windows)]
    pub fn new(pid: u32) -> Result<Self> {
        Self::for_child(pid)
    }
    fn for_child(pid: u32) -> Result<Self> {
        Ok(Self {
            #[cfg(unix)]
            pid,
            armed: true,
            #[cfg(windows)]
            job: crate::platform::windows_process::Job::for_process(pid)?,
        })
    }
    pub fn disarm(&mut self) -> Result<()> {
        #[cfg(windows)]
        self.job.preserve()?;
        self.armed = false;
        Ok(())
    }
}
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.armed {
            unsafe {
                libc::kill(-(self.pid as i32), libc::SIGKILL);
            }
        }
    }
}

/// Owns a newly created group and its direct, unreaped child together.
/// No mutable Child handle can escape and reap it before group cleanup ends.
pub struct GroupChild {
    child: std::process::Child,
    group: Option<ProcessGroup>,
}
impl GroupChild {
    /// Spawn here so a caller cannot supply an already reaped Child.
    pub fn spawn(command: &mut std::process::Command) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        Self::new(command.spawn()?)
    }
    /// A background service needs a new session as well as its own group.
    pub fn spawn_background(command: &mut std::process::Command) -> Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // Override any group configured by the caller. Becoming a group
            // leader before setsid would prevent creation of the new session.
            command.process_group(unsafe { libc::getpgrp() });
            unsafe {
                command.pre_exec(|| {
                    let session = libc::setsid();
                    if session < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if session != libc::getpid() || libc::getpgrp() != session {
                        return Err(std::io::Error::from_raw_os_error(libc::EPERM));
                    }
                    Ok(())
                });
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::{
                CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
            };
            command.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        }
        Self::new(command.spawn()?)
    }
    fn new(mut child: std::process::Child) -> Result<Self> {
        let group = match ProcessGroup::for_child(child.id()) {
            Ok(group) => group,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        };
        Ok(Self {
            child,
            group: Some(group),
        })
    }
    pub fn id(&self) -> u32 {
        self.child.id()
    }
    /// Preserve the child after a successful background service launch.
    pub fn preserve(&mut self) -> Result<()> {
        if let Some(group) = &mut self.group {
            group.disarm()?;
        }
        self.group.take();
        Ok(())
    }
    pub fn try_wait(&mut self) -> Result<Option<std::process::ExitStatus>> {
        #[cfg(unix)]
        if self.group.is_some() {
            let success = match unreaped_exit(self.child.id()) {
                Ok(None) => return Ok(None),
                Ok(Some(success)) => success,
                Err(error) => {
                    // A failed ownership query, including ECHILD from an
                    // external reaper, cannot authorize a numeric group kill.
                    self.preserve()?;
                    return Err(error.into());
                }
            };
            if success {
                self.preserve()?;
            } else {
                // WNOWAIT left the exited child in place. Its PID still pins
                // this group number until cleanup has sent its last signal.
                drop(self.group.take());
            }
            return self.child.wait().map(Some).map_err(Into::into);
        }
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.preserve()?;
        }
        Ok(status)
    }
    fn stop(&mut self) {
        if self.group.is_some() {
            // This path never reaps first. A live child or its zombie keeps
            // its PID reserved throughout the final numeric group signal.
            drop(self.group.take());
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
impl Drop for GroupChild {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(unix)]
fn unreaped_exit(pid: u32) -> std::io::Result<Option<bool>> {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            return Ok((unsafe { info.si_pid() } != 0)
                .then(|| info.si_code == libc::CLD_EXITED && unsafe { info.si_status() } == 0));
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

pub async fn run(command: &mut Command, description: &str) -> Result<()> {
    run_with_timeout(command, description, Duration::from_secs(1200)).await
}
async fn run_with_timeout(
    command: &mut Command,
    description: &str,
    timeout: Duration,
) -> Result<()> {
    let (out, err) = log_stdio()?;
    command.stdout(out).stderr(err).stdin(Stdio::null());
    let child = GroupChild::spawn(command.as_std_mut())
        .with_context(|| format!("starting {description}"))?;
    wait_for_group_child(child, description, timeout).await
}
async fn wait_for_group_child(
    mut child: GroupChild,
    description: &str,
    timeout: Duration,
) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                bail!("{description} failed ({status}); inspect the operation log")
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("{description} timed out; inspect the operation log and retry")
        }
        tokio::time::sleep(CONFINED_POLL).await;
    }
}

// A confined executable must not inherit an operation log or a terminal as
// stdout/stderr: those handles carry access that its path policy cannot revoke.
const CONFINED_DIAGNOSTIC_LIMIT: usize = 64 * 1024;
const CONFINED_POLL: Duration = Duration::from_millis(5);

#[derive(Default)]
struct CapturedDiagnostic {
    bytes: Vec<u8>,
    truncated: bool,
}
struct ConfinedOutput {
    status: Result<std::process::ExitStatus>,
    stdout: CapturedDiagnostic,
    stderr: CapturedDiagnostic,
}

trait DiagnosticPipe: std::io::Read + Send + 'static {
    fn prepare(&self) -> std::io::Result<()>;
    fn available(&self) -> std::io::Result<usize>;
}
#[cfg(unix)]
impl<T: std::io::Read + std::os::fd::AsRawFd + Send + 'static> DiagnosticPipe for T {
    fn prepare(&self) -> std::io::Result<()> {
        let flags = unsafe { libc::fcntl(self.as_raw_fd(), libc::F_GETFL) };
        if flags < 0
            || unsafe { libc::fcntl(self.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    fn available(&self) -> std::io::Result<usize> {
        Ok(4096)
    }
}
#[cfg(windows)]
impl<T: std::io::Read + std::os::windows::io::AsRawHandle + Send + 'static> DiagnosticPipe for T {
    fn prepare(&self) -> std::io::Result<()> {
        Ok(())
    }
    fn available(&self) -> std::io::Result<usize> {
        use windows_sys::Win32::System::Pipes::PeekNamedPipe;
        let mut available = 0;
        // This thread exclusively owns the read handle. Read only the bytes
        // already available; never queue a synchronous read for an empty pipe.
        let ok = unsafe {
            PeekNamedPipe(
                self.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(available as usize)
    }
}
#[cfg(not(any(unix, windows)))]
impl<T: std::io::Read + Send + 'static> DiagnosticPipe for T {
    fn prepare(&self) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
    fn available(&self) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

fn drain_diagnostics(
    mut pipe: impl DiagnosticPipe,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<CapturedDiagnostic> {
    use std::sync::atomic::Ordering;
    let mut output = CapturedDiagnostic::default();
    let mut buffer = [0u8; 4096];
    loop {
        if done.load(Ordering::Acquire) && output.bytes.len() == CONFINED_DIAGNOSTIC_LIMIT {
            break;
        }
        let available = match pipe.available() {
            Ok(0) => {
                if done.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(CONFINED_POLL);
                continue;
            }
            Ok(n) => n.min(buffer.len()),
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => break,
            Err(e) => return Err(e.into()),
        };
        match pipe.read(&mut buffer[..available]) {
            Ok(0) => break,
            Ok(n) => {
                let keep = n.min(CONFINED_DIAGNOSTIC_LIMIT - output.bytes.len());
                output.bytes.extend_from_slice(&buffer[..keep]);
                output.truncated |= keep != n;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if done.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(CONFINED_POLL);
            }
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => break,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(output)
}

struct DiagnosticReaders {
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stdout: Option<std::thread::JoinHandle<Result<CapturedDiagnostic>>>,
    stderr: Option<std::thread::JoinHandle<Result<CapturedDiagnostic>>>,
}
impl DiagnosticReaders {
    fn finish(&mut self) -> Result<(CapturedDiagnostic, CapturedDiagnostic)> {
        self.done.store(true, std::sync::atomic::Ordering::Release);
        let out = self
            .stdout
            .take()
            .context("missing stdout drainer")?
            .join()
            .map_err(|_| anyhow::anyhow!("stdout drainer failed"))??;
        let err = self
            .stderr
            .take()
            .context("missing stderr drainer")?
            .join()
            .map_err(|_| anyhow::anyhow!("stderr drainer failed"))??;
        Ok((out, err))
    }
}
impl Drop for DiagnosticReaders {
    fn drop(&mut self) {
        self.done.store(true, std::sync::atomic::Ordering::Release);
        if let Some(reader) = self.stdout.take() {
            let _ = reader.join();
        }
        if let Some(reader) = self.stderr.take() {
            let _ = reader.join();
        }
    }
}
fn supervise_confined(
    mut child: GroupChild,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    timeout: Duration,
) -> Result<ConfinedOutput> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let stdout = child
        .child
        .stdout
        .take()
        .context("confined command has no stdout pipe")?;
    let stderr = child
        .child
        .stderr
        .take()
        .context("confined command has no stderr pipe")?;
    stdout.prepare()?;
    stderr.prepare()?;
    let done = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let mut readers = DiagnosticReaders {
        done: done.clone(),
        stdout: None,
        stderr: None,
    };
    let out_done = done.clone();
    let out_failed = failed.clone();
    readers.stdout = Some(
        std::thread::Builder::new()
            .name("decfit-confined-stdout".into())
            .spawn(move || {
                let result = drain_diagnostics(stdout, out_done);
                if result.is_err() {
                    out_failed.store(true, Ordering::Release);
                }
                result
            })?,
    );
    let err_failed = failed.clone();
    readers.stderr = Some(
        std::thread::Builder::new()
            .name("decfit-confined-stderr".into())
            .spawn(move || {
                let result = drain_diagnostics(stderr, done);
                if result.is_err() {
                    err_failed.store(true, Ordering::Release);
                }
                result
            })?,
    );
    let start = Instant::now();
    let status = loop {
        if failed.load(Ordering::Acquire) {
            break Err(anyhow::anyhow!("confined diagnostic pipe failed"));
        }
        if cancel.load(Ordering::Acquire) {
            break Err(anyhow::anyhow!("confined command cancelled"));
        }
        if start.elapsed() >= timeout {
            break Err(anyhow::anyhow!("confined command timed out"));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                break Ok(status);
            }
            Ok(None) => std::thread::sleep(CONFINED_POLL),
            Err(e) => break Err(e),
        }
    };
    child.stop();
    let (stdout, stderr) = readers.finish()?;
    Ok(ConfinedOutput {
        status,
        stdout,
        stderr,
    })
}
struct ConfinedTask {
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    owner: Option<std::thread::JoinHandle<()>>,
}
impl Drop for ConfinedTask {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
        // The owner stops/reaps the process and joins both nonblocking pipe
        // drainers before a caller can drop its sandbox scratch scope.
        if let Some(owner) = self.owner.take() {
            let _ = owner.join();
        }
    }
}
async fn confined_output(command: &mut Command, timeout: Duration) -> Result<ConfinedOutput> {
    use std::sync::{Arc, atomic::AtomicBool};
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // std::Child stays owned by a synchronous supervisor. Cancellation does
    // not depend on detached Tokio tasks or a runtime that may be shutting down.
    let child = GroupChild::spawn(command.as_std_mut())?;
    let cancel = Arc::new(AtomicBool::new(false));
    let child_cancel = cancel.clone();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let _task = ConfinedTask {
        cancel,
        owner: Some(
            std::thread::Builder::new()
                .name("decfit-confined-operation".into())
                .spawn(move || {
                    let _ = sender.send(supervise_confined(child, child_cancel, timeout));
                })?,
        ),
    };
    receiver
        .await
        .context("confined command supervisor failed")?
}
fn log_confined_diagnostic(stream: &str, diagnostic: &CapturedDiagnostic) -> Result<()> {
    if diagnostic.bytes.is_empty() && !diagnostic.truncated {
        return Ok(());
    }
    let mut text = String::with_capacity(diagnostic.bytes.len());
    let prefix = format!("[confined {stream}] ");
    let mut line_start = true;
    let mut truncated = diagnostic.truncated;
    for character in String::from_utf8_lossy(&diagnostic.bytes).chars() {
        if character.is_control() && !matches!(character, '\n' | '\t') {
            continue;
        }
        // Invalid UTF-8 can expand to three replacement bytes. Bound the
        // forwarded text as well as the original captured byte prefix.
        let label_size = if line_start { prefix.len() } else { 0 };
        if text.len() + label_size + character.len_utf8() > CONFINED_DIAGNOSTIC_LIMIT {
            truncated = true;
            break;
        }
        if line_start {
            text.push_str(&prefix);
        }
        text.push(character);
        line_start = character == '\n';
    }
    let mut guard = session().lock().unwrap();
    let mut fallback;
    let writer: &mut dyn Write = if let Some(s) = guard.as_mut() {
        &mut s.log
    } else {
        fallback = std::io::stderr().lock();
        &mut fallback
    };
    // Prefix every line, so diagnostic JSON cannot impersonate an operation
    // Event when the TUI or benchmark code reads the mixed private log.
    writer.write_all(text.as_bytes())?;
    if !text.ends_with('\n') {
        writeln!(writer)?;
    }
    if truncated {
        writeln!(writer, "[additional {stream} diagnostics discarded]")?;
    }
    Ok(())
}
/// For OS-confined import/ABI checks only. Trusted provisioning keeps `run`.
pub async fn run_confined(command: &mut Command, description: &str) -> Result<()> {
    let output = confined_output(command, Duration::from_secs(1200))
        .await
        .with_context(|| format!("starting {description}"))?;
    log_confined_diagnostic("stdout", &output.stdout)?;
    log_confined_diagnostic("stderr", &output.stderr)?;
    let status = output
        .status
        .with_context(|| format!("{description}; inspect the operation log and retry"))?;
    if !status.success() {
        bail!("{description} failed ({status}); inspect the operation log");
    }
    Ok(())
}

pub fn require_space(available: u64, required: u64) -> Result<()> {
    if available < required {
        return Err(diagnostics::error(
            Fault::InsufficientDisk,
            format!(
                "insufficient free space: need {required} bytes including runtime installation and temporary copies, available {available}; free space and retry"
            ),
        ));
    }
    Ok(())
}

/// The TUI can cancel a hidden Windows launcher without depending on a console
/// signal. Only its per-operation file inside this cache is accepted.
pub async fn wait_for_cancel(root: &Path) {
    let path = std::env::var_os("DECFIT_CANCEL_FILE").map(PathBuf::from);
    let Some(path) = path.filter(|path| {
        path.parent() == Some(root)
            && path
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|name| {
                    name.strip_prefix(".cancel-").is_some_and(|suffix| {
                        suffix.len() == 32 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
                    })
                })
    }) else {
        std::future::pending::<()>().await;
        return;
    };
    loop {
        if root.join(path.file_name().unwrap()).is_file() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
pub fn disk_available(root: &Path) -> Result<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(root.as_os_str().as_bytes())?;
        let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        if unsafe { libc::statvfs(path.as_ptr(), info.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let info = unsafe { info.assume_init() };
        Ok(info.f_bavail as u64 * info.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        crate::platform::windows::disk_available(root)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = root;
        bail!("free-space check is unavailable on this mock platform")
    }
}
