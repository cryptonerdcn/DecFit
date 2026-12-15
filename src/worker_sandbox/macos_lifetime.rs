//! Trusted Mac worker lifetime guard. No model or third-party runtime runs here.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const HELLO: &str = ".lifetime-worker";
const ACK: &str = ".lifetime-ready";
const START_LIMIT: Duration = Duration::from_secs(15);
const EXIT_LIMIT: Duration = Duration::from_secs(3);
const TICK: Duration = Duration::from_millis(10);
const MESSAGE_LIMIT: usize = 2048;

#[repr(C)]
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct AuditToken {
    val: [u32; 8],
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
struct Target {
    pid: u32,
    unique: u64,
    start_seconds: u64,
    start_microseconds: u64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct UniqueInfo {
    uuid: [u8; 16],
    unique: u64,
    parent_unique: u64,
    idversion: i32,
    reserved2: u32,
    reserved3: u64,
    reserved4: u64,
}
#[repr(C)]
struct BsdUnique {
    bsd: libc::proc_bsdinfo,
    unique: UniqueInfo,
}
type SignalFn = unsafe extern "C" fn(*const AuditToken, libc::c_int) -> libc::c_int;
fn signal_interface() -> Option<SignalFn> {
    static API: std::sync::OnceLock<Option<SignalFn>> = std::sync::OnceLock::new();
    *API.get_or_init(|| unsafe {
        // Resolve this private API at runtime. A missing interface must refuse
        // workers, not prevent --version or doctor from starting on older hosts.
        let mut symbol = libc::dlsym(libc::RTLD_DEFAULT, c"proc_signal_with_audittoken".as_ptr());
        if symbol.is_null() {
            let library = libc::dlopen(
                c"/usr/lib/libproc.dylib".as_ptr(),
                libc::RTLD_LAZY | libc::RTLD_LOCAL,
            );
            if !library.is_null() {
                symbol = libc::dlsym(library, c"proc_signal_with_audittoken".as_ptr());
                if symbol.is_null() {
                    libc::dlclose(library);
                }
                // A successful handle stays mapped for the function lifetime.
            }
        }
        if symbol.is_null() {
            None
        } else {
            Some(std::mem::transmute::<*mut libc::c_void, SignalFn>(symbol))
        }
    })
}
pub(super) fn available() -> bool {
    signal_interface().is_some() && information(std::process::id()).is_ok()
}

fn information(pid: u32) -> Result<BsdUnique> {
    // XNU PROC_PIDT_BSDINFOWITHUNIQID returns both identities in one query.
    // Do not combine a PID lookup and a later, potentially reused PID version.
    let mut info: BsdUnique = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<BsdUnique>();
    let count = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            18,
            0,
            (&mut info as *mut BsdUnique).cast(),
            size as i32,
        )
    };
    ensure!(
        count as usize == size,
        "cannot capture worker process identity"
    );
    ensure!(info.bsd.pbi_pid == pid, "worker process identity differs");
    Ok(info)
}
fn capture(pid: u32, parent: u32) -> Result<Target> {
    let info = information(pid)?;
    ensure!(
        info.bsd.pbi_ppid == parent,
        "worker process does not belong to its launch parent"
    );
    ensure!(
        info.bsd.pbi_uid == unsafe { libc::geteuid() }
            && info.bsd.pbi_ruid == unsafe { libc::getuid() },
        "worker process user differs from its launch parent"
    );
    let expected = std::env::current_exe()?.canonicalize()?;
    let mut path = vec![0u8; 4096];
    let count =
        unsafe { libc::proc_pidpath(pid as i32, path.as_mut_ptr().cast(), path.len() as u32) };
    ensure!(
        count > 0 && (count as usize) < path.len(),
        "cannot verify the trusted worker launcher"
    );
    path.truncate(count as usize);
    let actual = PathBuf::from(std::ffi::OsString::from_vec(path));
    ensure!(
        actual.canonicalize()? == expected,
        "worker has not entered the trusted launcher"
    );
    Ok(Target {
        pid,
        unique: info.unique.unique,
        start_seconds: info.bsd.pbi_start_tvsec,
        start_microseconds: info.bsd.pbi_start_tvusec,
    })
}
impl Target {
    fn current_token(&self) -> Result<Option<AuditToken>> {
        let info = information(self.pid)?;
        if info.unique.unique != self.unique
            || info.bsd.pbi_start_tvsec != self.start_seconds
            || info.bsd.pbi_start_tvusec != self.start_microseconds
        {
            return Ok(None);
        }
        // Exec can change idversion without changing process incarnation.
        // Refresh only after matching the retained, atomic unique identity.
        let mut val = [0u32; 8];
        val[5] = self.pid;
        val[7] = info.unique.idversion as u32;
        Ok(Some(AuditToken { val }))
    }
}

fn signal(token: &AuditToken, number: i32) -> Result<bool> {
    let api =
        signal_interface().context("required Mac worker lifetime interface is unavailable")?;
    let error = unsafe { api(token, number) };
    if error == libc::ESRCH {
        return Ok(false);
    }
    ensure!(
        error == 0,
        "cannot signal the exact worker incarnation: {}",
        std::io::Error::from_raw_os_error(error)
    );
    Ok(true)
}

struct ExitWatch {
    fd: OwnedFd,
    observed: std::cell::Cell<bool>,
}

/// A saved API service incarnation, captured while its launch parent still
/// owns the unreaped Child. It does not convey numeric PID/group authority.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct ServiceIdentity(Target);

pub(crate) struct ServiceProcess {
    target: Target,
    watch: ExitWatch,
}
impl ServiceIdentity {
    pub(crate) fn capture_child(pid: u32) -> Result<Self> {
        ensure!(
            signal_interface().is_some(),
            "exact Mac service signaling is unavailable"
        );
        let info = information(pid)?;
        ensure!(
            info.bsd.pbi_ppid == std::process::id(),
            "service is not the owned launch child"
        );
        ensure!(
            info.bsd.pbi_uid == unsafe { libc::geteuid() }
                && info.bsd.pbi_ruid == unsafe { libc::getuid() },
            "service user differs"
        );
        Ok(Self(Target {
            pid,
            unique: info.unique.unique,
            start_seconds: info.bsd.pbi_start_tvsec,
            start_microseconds: info.bsd.pbi_start_tvusec,
        }))
    }
    pub(crate) fn open(&self, pid: u32) -> Result<Option<ServiceProcess>> {
        ensure!(
            pid > 0 && pid <= i32::MAX as u32 && self.0.pid == pid,
            "saved Mac service PID identity differs; state and assets were preserved"
        );
        ensure!(
            self.0.unique != 0
                && self.0.start_seconds != 0
                && self.0.start_microseconds < 1_000_000,
            "saved Mac service identity is invalid; state and assets were preserved"
        );
        ensure!(
            signal_interface().is_some(),
            "exact Mac service signaling is unavailable; state and assets were preserved"
        );
        if !crate::process_identity::is_active(pid) {
            return Ok(None);
        }
        if self.0.current_token()?.is_none() {
            return Ok(None);
        }
        // This registration issues no SIGCONT. Both the event and each actual
        // signal must bind to the retained generation, never just a group ID.
        let watch = ExitWatch::register(&self.0, false)?;
        Ok(Some(ServiceProcess {
            target: self.0,
            watch,
        }))
    }
}
impl ServiceProcess {
    pub(crate) fn exited(&self, timeout: Duration) -> Result<bool> {
        if self.watch.exited(timeout)? {
            return Ok(true);
        }
        // A replacement unique identity proves this saved incarnation exited.
        // A failed metadata query or stale exec token does not prove exit.
        Ok(self
            .target
            .current_token()
            .is_ok_and(|token| token.is_none()))
    }
    pub(crate) fn send(&self, number: i32) -> Result<bool> {
        ensure!(
            matches!(number, libc::SIGTERM | libc::SIGKILL),
            "unsupported service signal"
        );
        match self.target.current_token() {
            Ok(Some(token)) => signal(&token, number),
            // Exit/exec can race this query. Retain the registered exit watch
            // and let the bounded caller confirm exit or refuse the stop.
            Ok(None) | Err(_) => Ok(false),
        }
    }
}
impl ExitWatch {
    fn new(target: &Target) -> Result<Self> {
        Self::register(target, true)
    }
    fn register(target: &Target, check_signal: bool) -> Result<Self> {
        let fd = unsafe { libc::kqueue() };
        ensure!(fd >= 0, "cannot create worker exit monitor");
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        ensure!(
            unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } == 0,
            "cannot protect worker exit monitor descriptor"
        );
        let change = libc::kevent {
            ident: target.pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ENABLE | libc::EV_ONESHOT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        let result = unsafe {
            libc::kevent(
                fd.as_raw_fd(),
                &change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        ensure!(result == 0, "cannot attach worker exit monitor");
        // Registration alone is numeric. Check the retained generation again
        // before any untrusted exec, and never signal by numeric PID.
        let token = target
            .current_token()?
            .context("worker incarnation changed before registration")?;
        // This SPI rejects signal zero. SIGCONT is harmless for the running,
        // trusted launcher and checks the kernel generation before either ACK.
        if check_signal {
            ensure!(
                signal(&token, libc::SIGCONT)?,
                "worker exited before lifetime registration"
            );
        }
        Ok(Self {
            fd,
            observed: std::cell::Cell::new(false),
        })
    }
    fn exited(&self, timeout: Duration) -> Result<bool> {
        if self.observed.get() {
            return Ok(true);
        }
        let mut event: libc::kevent = unsafe { std::mem::zeroed() };
        let limit = libc::timespec {
            tv_sec: timeout.as_secs() as _,
            tv_nsec: timeout.subsec_nanos() as _,
        };
        let result = unsafe {
            libc::kevent(
                self.fd.as_raw_fd(),
                std::ptr::null(),
                0,
                &mut event,
                1,
                &limit,
            )
        };
        if result < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            return Ok(false);
        }
        ensure!(result >= 0, "worker exit monitor failed");
        if result == 0 {
            return Ok(false);
        }
        ensure!(
            event.filter == libc::EVFILT_PROC
                && event.fflags & libc::NOTE_EXIT != 0
                && event.flags & libc::EV_ERROR == 0,
            "invalid worker exit event"
        );
        self.observed.set(true);
        Ok(true)
    }
    fn kill_and_confirm(&self, target: &Target) -> Result<()> {
        let deadline = Instant::now() + EXIT_LIMIT;
        while Instant::now() < deadline {
            if self.exited(TICK)? {
                return Ok(());
            }
            match target.current_token() {
                Ok(Some(token)) => {
                    let _ = signal(&token, libc::SIGKILL)?;
                }
                Ok(None) => return Ok(()), // A changed unique identity proves the old process exited.
                Err(_) => {} // A metadata error or exec-race ESRCH is not exit evidence.
            }
        }
        bail!("worker exit was not confirmed; private scratch is retained")
    }
}

fn fifo(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)?;
    ensure!(
        file.metadata()?.mode() & libc::S_IFMT as u32 == libc::S_IFIFO as u32,
        "invalid lifetime channel"
    );
    Ok(file)
}
fn create_fifo(path: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    ensure!(
        unsafe { libc::mkfifo(name.as_ptr(), 0o600) } == 0,
        "cannot create private lifetime channel"
    );
    Ok(())
}
fn read_line(input: &mut impl Read, bytes: &mut Vec<u8>) -> Result<Option<String>> {
    let mut buffer = [0u8; 256];
    match input.read(&mut buffer) {
        Ok(0) => bail!("worker lifetime peer closed"),
        Ok(count) => bytes.extend_from_slice(&buffer[..count]),
        Err(error)
            if error.kind() == std::io::ErrorKind::WouldBlock
                || error.kind() == std::io::ErrorKind::Interrupted => {}
        Err(error) => return Err(error.into()),
    }
    ensure!(
        bytes.len() <= MESSAGE_LIMIT,
        "worker lifetime message is too large"
    );
    if let Some(end) = bytes.iter().position(|byte| *byte == b'\n') {
        ensure!(
            end + 1 == bytes.len(),
            "worker lifetime message has trailing data"
        );
        let line = String::from_utf8(bytes[..end].to_vec())?;
        bytes.clear();
        return Ok(Some(line));
    }
    Ok(None)
}
fn send(output: &mut impl Write, value: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    ensure!(
        bytes.len() <= MESSAGE_LIMIT,
        "worker lifetime message is too large"
    );
    output.write_all(&bytes)?;
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Hello {
    pid: u32,
    nonce: String,
}
#[derive(Serialize, Deserialize)]
struct Ready {
    target: Target,
    nonce: String,
}

/// One blocking event set covers control pipes and retained process exits.
/// There is no periodic wake-up in a healthy, idle lifetime chain.
struct WakeSet(OwnedFd);
impl WakeSet {
    fn new(readers: &[RawFd], processes: &[u32]) -> Result<Self> {
        let fd = unsafe { libc::kqueue() };
        ensure!(fd >= 0, "cannot create lifetime event set");
        let this = Self(unsafe { OwnedFd::from_raw_fd(fd) });
        ensure!(
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == 0,
            "cannot protect lifetime event set"
        );
        for fd in readers {
            this.add(*fd as usize, libc::EVFILT_READ, 0, false)?;
        }
        for pid in processes {
            this.process(*pid)?;
        }
        Ok(this)
    }
    fn add(&self, ident: usize, filter: i16, fflags: u32, once: bool) -> Result<()> {
        let change = libc::kevent {
            ident,
            filter,
            flags: libc::EV_ADD | libc::EV_ENABLE | if once { libc::EV_ONESHOT } else { 0 },
            fflags,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        ensure!(
            unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    &change,
                    1,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null(),
                )
            } == 0,
            "cannot register lifetime event"
        );
        Ok(())
    }
    fn process(&self, pid: u32) -> Result<()> {
        self.add(pid as usize, libc::EVFILT_PROC, libc::NOTE_EXIT, true)
    }
    fn wait(&self, deadline: Option<Instant>) -> Result<()> {
        loop {
            let remaining = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            let timeout = remaining.map(|d| libc::timespec {
                tv_sec: d.as_secs() as _,
                tv_nsec: d.subsec_nanos() as _,
            });
            let mut event: libc::kevent = unsafe { std::mem::zeroed() };
            let count = unsafe {
                libc::kevent(
                    self.0.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    &mut event,
                    1,
                    timeout.as_ref().map_or(std::ptr::null(), |t| t as *const _),
                )
            };
            if count < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            ensure!(
                count >= 0 && (count == 0 || event.flags & libc::EV_ERROR == 0),
                "lifetime event wait failed"
            );
            return Ok(());
        }
    }
}

pub(crate) struct Scope {
    cancel: Option<UnixStream>,
    monitor: Option<JoinHandle<bool>>,
    done: std::sync::Mutex<mpsc::Receiver<bool>>,
    pub nonce: String,
}
struct ChildOwner(Child);
impl std::ops::Deref for ChildOwner {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.0
    }
}
impl std::ops::DerefMut for ChildOwner {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.0
    }
}
impl Drop for ChildOwner {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Scope {
    pub fn start(scratch: &Path) -> Result<Self> {
        create_fifo(&scratch.join(HELLO))?;
        create_fifo(&scratch.join(ACK))?;
        let nonce = crate::auth::random_token()?;
        let (parent, guardian) = UnixStream::pair()?;
        for fd in [parent.as_raw_fd(), guardian.as_raw_fd()] {
            ensure!(
                unsafe { libc::fcntl(fd, libc::F_GETFD) } & libc::FD_CLOEXEC != 0,
                "lifetime endpoint must be close-on-exec"
            );
        }
        parent.set_nonblocking(true)?;
        let mut command = Command::new(std::env::current_exe()?);
        crate::process_env::apply(&mut command);
        command
            .arg("__macos-worker-guardian")
            .arg(scratch)
            .arg(std::process::id().to_string())
            .arg(&nonce)
            .stdin(Stdio::from(OwnedFd::from(guardian)))
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .current_dir(scratch)
            .process_group(0);
        let child = ChildOwner(
            command
                .spawn()
                .context("starting the trusted worker lifetime guard")?,
        );
        let (cancel, receiver) = UnixStream::pair()?;
        receiver.set_nonblocking(true)?;
        let (completed, done) = mpsc::channel();
        let monitor_nonce = nonce.clone();
        let monitor_scratch = scratch.to_owned();
        let monitor = std::thread::Builder::new()
            .name("decfit-worker-lifetime".into())
            .spawn(move || {
                let result =
                    parent_monitor(child, parent, receiver, &monitor_nonce, &monitor_scratch);
                let _ = completed.send(result);
                result
            })?;
        Ok(Self {
            cancel: Some(cancel),
            monitor: Some(monitor),
            done: std::sync::Mutex::new(done),
            nonce,
        })
    }
    pub fn finish(mut self) -> bool {
        if let Some(mut cancel) = self.cancel.take() {
            let _ = cancel.write_all(&[1]);
        }
        match self
            .done
            .get_mut()
            .expect("private lifetime receiver")
            .recv_timeout(EXIT_LIMIT + Duration::from_secs(1))
        {
            Ok(result) => {
                self.monitor
                    .take()
                    .is_none_or(|monitor| monitor.join().unwrap_or(false))
                    && result
            }
            Err(_) => {
                self.monitor.take();
                false
            } // The trusted monitor keeps its guard and retries.
        }
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        if let Some(mut cancel) = self.cancel.take() {
            let _ = cancel.write_all(&[1]);
        }
        if self.monitor.is_some() {
            if self
                .done
                .get_mut()
                .expect("private lifetime receiver")
                .recv_timeout(EXIT_LIMIT + Duration::from_secs(1))
                .is_ok()
            {
                if let Some(monitor) = self.monitor.take() {
                    let _ = monitor.join();
                }
            } else {
                self.monitor.take();
            }
        }
    }
}

fn parent_monitor(
    mut child: ChildOwner,
    mut peer: UnixStream,
    mut cancel: UnixStream,
    nonce: &str,
    scratch: &Path,
) -> bool {
    let mut target: Option<(Target, ExitWatch)> = None;
    let mut bytes = Vec::new();
    let started = Instant::now();
    let mut known_exit = false;
    let wake = match WakeSet::new(&[peer.as_raw_fd(), cancel.as_raw_fd()], &[child.id()]) {
        Ok(wake) => wake,
        Err(_) => return false,
    };
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<bool> {
        loop {
            let mut cancellation = [0u8; 1];
            match cancel.read(&mut cancellation) {
                Ok(_) => break,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error.into()),
            }
            if target.is_none() {
                if let Some(line) = read_line(&mut peer, &mut bytes)? {
                    let ready: Ready = serde_json::from_str(&line)?;
                    ensure!(ready.nonce == nonce, "invalid worker lifetime readiness");
                    let watch = ExitWatch::new(&ready.target)?;
                    wake.process(ready.target.pid)?;
                    target = Some((ready.target, watch));
                    send(&mut peer, &"parent-ready")?;
                }
                ensure!(
                    started.elapsed() < START_LIMIT,
                    "worker lifetime registration timed out"
                );
            }
            if let Some(status) = child.try_wait()? {
                anyhow::bail!("trusted lifetime guard exited before scope release: {status}");
            }
            if let Some((_, watch)) = &target {
                if watch.exited(Duration::ZERO)? {
                    known_exit = true;
                    // Keep the guardian until the owner releases this scope.
                    // The API can die after the worker but before Scope::drop.
                }
            }
            if target.is_some() {
                let mut byte = [0u8; 1];
                let count = unsafe {
                    libc::recv(
                        peer.as_raw_fd(),
                        byte.as_mut_ptr().cast(),
                        1,
                        libc::MSG_PEEK | libc::MSG_DONTWAIT,
                    )
                };
                ensure!(
                    count < 0
                        && std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock,
                    "trusted lifetime guard control channel closed or sent unexpected data"
                );
            }
            wake.wait(if target.is_none() {
                Some(started + START_LIMIT)
            } else {
                None
            })?;
        }
        Ok(true)
    }))
    .unwrap_or_else(|_| Err(anyhow::anyhow!("trusted lifetime monitor panicked")));
    // The parent owns this child handle. The actual worker Child is unchanged.
    // If the guardian dies unexpectedly, kill the same registered incarnation.
    let _ = peer.shutdown(std::net::Shutdown::Both);
    let confirmed = if known_exit {
        true
    } else if let Some((target, watch)) = &target {
        while watch.kill_and_confirm(target).is_err() {
            std::thread::sleep(TICK);
        }
        true
    } else {
        // Without both ACKs only the trusted early launcher can be running.
        true
    };
    if result.is_err() && confirmed && target.is_some() {
        // A failed guardian cannot clean up if the API dies later. Only remove
        // this owned directory after the registered worker's exit is certain.
        let _ = crate::safe_fs::remove_owned_dir_all(scratch);
    }
    let deadline = Instant::now() + EXIT_LIMIT;
    let child_exit = WakeSet::new(&[], &[child.id()]);
    while Instant::now() < deadline {
        if child.try_wait().ok().flatten().is_some() {
            guard_diagnostic(&mut child, result.as_ref().err());
            return confirmed;
        }
        match &child_exit {
            Ok(events) => {
                if events.wait(Some(deadline)).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    guard_diagnostic(&mut child, result.as_ref().err());
    confirmed
}

fn guard_diagnostic(child: &mut Child, error: Option<&anyhow::Error>) {
    if error.is_none() {
        return;
    }
    if let Some(stderr) = child.stderr.take() {
        let mut bytes = Vec::new();
        let _ = stderr.take(16 * 1024).read_to_end(&mut bytes);
        let text: String = String::from_utf8_lossy(&bytes)
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        eprintln!(
            "DecFit trusted lifetime guard: {}; {}",
            error.unwrap(),
            text
        );
    }
}

pub(super) fn join_launcher(scratch: &Path, nonce: &str) -> Result<()> {
    let mut hello = fifo(&scratch.join(HELLO))?;
    let mut ready = fifo(&scratch.join(ACK))?;
    send(
        &mut hello,
        &Hello {
            pid: std::process::id(),
            nonce: nonce.into(),
        },
    )?;
    let deadline = Instant::now() + START_LIMIT;
    let mut bytes = Vec::new();
    let wake = WakeSet::new(&[ready.as_raw_fd()], &[])?;
    while Instant::now() < deadline {
        if let Some(line) = read_line(&mut ready, &mut bytes)? {
            let reply: String = serde_json::from_str(&line)?;
            ensure!(reply == nonce, "invalid worker lifetime acknowledgement");
            return Ok(());
        }
        wake.wait(Some(deadline))?;
    }
    bail!("trusted worker lifetime guard did not become ready")
}

pub(super) fn run_guardian() -> Result<()> {
    super::close_inherited_descriptors()?;
    let mut args = std::env::args_os().skip(2);
    let scratch = PathBuf::from(args.next().context("lifetime guard has no scratch")?);
    let parent: u32 = args
        .next()
        .context("lifetime guard has no parent")?
        .to_str()
        .context("invalid parent")?
        .parse()?;
    let nonce = args
        .next()
        .context("lifetime guard has no nonce")?
        .into_string()
        .map_err(|_| anyhow::anyhow!("invalid nonce"))?;
    ensure!(
        args.next().is_none()
            && nonce.len() == 64
            && nonce.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "invalid lifetime guard specification"
    );
    ensure!(
        unsafe { libc::getppid() } as u32 == parent,
        "lifetime launch parent exited"
    );
    let parent_info = information(parent)?;
    let parent_identity = Target {
        pid: parent,
        unique: parent_info.unique.unique,
        start_seconds: parent_info.bsd.pbi_start_tvsec,
        start_microseconds: parent_info.bsd.pbi_start_tvusec,
    };
    // Scope EOF handles ordinary cancellation. Kernel parent exit also covers
    // an accidentally retained lifetime endpoint in a different process.
    let parent_watch = ExitWatch::register(&parent_identity, false)?;
    let metadata = std::fs::symlink_metadata(&scratch)?;
    ensure!(
        metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o777 == 0o700,
        "lifetime scratch is not private"
    );
    let mut peer = unsafe { UnixStream::from_raw_fd(0) };
    peer.set_nonblocking(true)?;
    let mut hello = fifo(&scratch.join(HELLO))?;
    let mut ready = fifo(&scratch.join(ACK))?;
    let wake = WakeSet::new(&[peer.as_raw_fd(), hello.as_raw_fd()], &[parent])?;
    let deadline = Instant::now() + START_LIMIT;
    let mut bytes = Vec::new();
    let (target, watch) = loop {
        ensure!(
            !parent_watch.exited(Duration::ZERO)?,
            "lifetime owner exited before registration"
        );
        let mut test = [0u8; 1];
        let received = unsafe {
            libc::recv(
                peer.as_raw_fd(),
                test.as_mut_ptr().cast(),
                1,
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        match received {
            0 => bail!("lifetime owner exited before worker registration"),
            n if n > 0 => bail!("invalid early lifetime message"),
            _ if std::io::Error::last_os_error().kind() == std::io::ErrorKind::WouldBlock => {}
            _ => return Err(std::io::Error::last_os_error().into()),
        }
        if let Some(line) = read_line(&mut hello, &mut bytes)? {
            let hello: Hello = serde_json::from_str(&line)?;
            ensure!(hello.nonce == nonce, "invalid lifetime launch nonce");
            let target = capture(hello.pid, parent)?;
            let watch = ExitWatch::new(&target)?;
            break (target, watch);
        }
        ensure!(
            Instant::now() < deadline,
            "lifetime worker registration timed out"
        );
        wake.wait(Some(deadline))?;
    };
    wake.process(target.pid)?;
    // Every error after identifying a target must kill that incarnation.
    let result = (|| -> Result<()> {
        send(
            &mut peer,
            &Ready {
                target,
                nonce: nonce.clone(),
            },
        )?;
        let mut bytes = Vec::new();
        loop {
            ensure!(
                !parent_watch.exited(Duration::ZERO)?,
                "lifetime owner exited before acknowledgement"
            );
            if let Some(line) = read_line(&mut peer, &mut bytes)? {
                ensure!(
                    serde_json::from_str::<String>(&line)? == "parent-ready",
                    "invalid lifetime owner acknowledgement"
                );
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "lifetime owner acknowledgement timed out"
            );
            wake.wait(Some(deadline))?;
        }
        send(&mut ready, &nonce)?;
        drop(hello);
        drop(ready);
        let _ = std::fs::remove_file(scratch.join(HELLO));
        let _ = std::fs::remove_file(scratch.join(ACK));
        let mut bytes = Vec::new();
        let mut worker_exited = false;
        loop {
            if !worker_exited && watch.exited(Duration::ZERO)? {
                worker_exited = true;
            }
            if parent_watch.exited(Duration::ZERO)? {
                break;
            }
            match read_line(&mut peer, &mut bytes) {
                Ok(None) => {}
                Ok(Some(_)) => bail!("unexpected lifetime owner data"),
                Err(_) => break,
            }
            wake.wait(None)?;
        }
        if !worker_exited {
            while watch.kill_and_confirm(&target).is_err() {
                std::thread::sleep(TICK);
            }
        }
        // The normal parent removes scratch after reader cleanup. After owner
        // death this guard can remove it only once kernel exit is confirmed.
        let _ = crate::safe_fs::remove_owned_dir_all(&scratch);
        Ok(())
    })();
    if result.is_err() {
        while watch.kill_and_confirm(&target).is_err() {
            std::thread::sleep(TICK);
        }
        let _ = crate::safe_fs::remove_owned_dir_all(&scratch);
    }
    result
}
