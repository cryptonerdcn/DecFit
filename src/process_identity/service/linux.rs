//! Linux control uses live pidfds from the managed service.
#[cfg(target_os = "linux")]
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "linux")]
use std::{
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    time::{Duration, Instant},
};

#[cfg(target_os = "linux")]
pub struct Process {
    fd: OwnedFd,
}

#[cfg(target_os = "linux")]
fn pidfd(pid: u32) -> Result<OwnedFd> {
    ensure!(
        pid > 0 && pid <= i32::MAX as u32,
        "invalid saved service PID"
    );
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0u32) };
    if fd < 0 {
        return Err(io::Error::last_os_error()).context("opening the exact service handle");
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

#[cfg(target_os = "linux")]
fn boot_digest() -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open("/proc/sys/kernel/random/boot_id")?
        .take(65)
        .read_to_end(&mut bytes)?;
    ensure!(
        valid_boot_uuid(&bytes),
        "Linux boot identity is unavailable; state and assets were preserved"
    );
    Ok(hex::encode(Sha256::digest(bytes)))
}
fn valid_boot_uuid(bytes: &[u8]) -> bool {
    let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}
#[cfg(target_os = "linux")]
impl Process {
    pub(super) fn exited(&self, timeout: Duration) -> Result<bool> {
        let deadline = Instant::now() + timeout;
        loop {
            let mut event = libc::pollfd {
                fd: self.fd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            let millis = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(i32::MAX as u128) as i32;
            let rc = unsafe { libc::poll(&mut event, 1, millis) };
            if rc < 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::EINTR) && Instant::now() < deadline {
                    continue;
                }
                return Err(error).context("waiting for exact service exit");
            }
            ensure!(
                event.revents & (libc::POLLERR | libc::POLLNVAL) == 0,
                "service handle wait failed"
            );
            return Ok(event.revents & (libc::POLLIN | libc::POLLHUP) != 0);
        }
    }
    pub(super) fn send(&self, number: i32) -> Result<bool> {
        ensure!(
            matches!(number, libc::SIGTERM | libc::SIGKILL),
            "unsupported service signal"
        );
        if unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                self.fd.as_raw_fd(),
                number,
                std::ptr::null::<libc::siginfo_t>(),
                0u32,
            )
        } == 0
        {
            return Ok(true);
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(false);
        }
        Err(error).context("signaling the exact service handle; state and assets were preserved")
    }
}

// A private Unix control exchange transfers this service's own pidfd. The saved
// nonce binds later controllers to the launch instance without PIDFS inodes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ControlIdentity {
    pid: u32,
    nonce: String,
    boot: String,
    start: u64,
}
#[cfg(target_os = "linux")]
fn control_address(nonce: &str) -> Result<std::os::unix::net::SocketAddr> {
    use sha2::{Digest, Sha256};
    use std::os::linux::net::SocketAddrExt;
    ensure!(
        nonce.len() == 64 && nonce.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid service control identity"
    );
    std::os::unix::net::SocketAddr::from_abstract_name(format!(
        "decfit-{}",
        hex::encode(Sha256::digest(nonce.as_bytes()))
    ))
    .map_err(Into::into)
}
#[cfg(target_os = "linux")]
fn peer_pid(stream: &std::os::unix::net::UnixStream) -> Result<u32> {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut size = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    ensure!(
        unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PEERCRED,
                (&mut credentials as *mut libc::ucred).cast(),
                &mut size,
            )
        } == 0
            && size as usize == std::mem::size_of::<libc::ucred>()
            && credentials.uid == unsafe { libc::geteuid() }
            && credentials.pid > 0,
        "service control peer user differs"
    );
    Ok(credentials.pid as u32)
}
#[cfg(target_os = "linux")]
fn transfer(stream: &std::os::unix::net::UnixStream, fd: &OwnedFd) -> Result<()> {
    let mut byte = [1u8];
    let mut io = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    // usize storage provides cmsghdr alignment on both supported word sizes.
    let mut control = [0usize; 8];
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut io;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = unsafe { libc::CMSG_SPACE(std::mem::size_of::<i32>() as _) } as usize;
    unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(std::mem::size_of::<i32>() as _) as usize;
        std::ptr::write_unaligned(libc::CMSG_DATA(header).cast::<i32>(), fd.as_raw_fd());
        ensure!(
            libc::sendmsg(stream.as_raw_fd(), &message, libc::MSG_NOSIGNAL) == 1,
            "service control handle transfer failed"
        );
    }
    Ok(())
}
#[cfg(target_os = "linux")]
fn receive(stream: &std::os::unix::net::UnixStream) -> Result<OwnedFd> {
    let mut byte = [0u8];
    let mut io = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control = [0usize; 8];
    let mut message: libc::msghdr = unsafe { std::mem::zeroed() };
    message.msg_iov = &mut io;
    message.msg_iovlen = 1;
    message.msg_control = control.as_mut_ptr().cast();
    message.msg_controllen = std::mem::size_of_val(&control);
    let count = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut message, libc::MSG_CMSG_CLOEXEC) };
    ensure!(
        count == 1 && byte[0] == 1 && message.msg_flags & libc::MSG_CTRUNC == 0,
        "invalid service control handle reply"
    );
    let mut received = Vec::new();
    unsafe {
        let mut header = libc::CMSG_FIRSTHDR(&message);
        while !header.is_null() {
            if (*header).cmsg_level == libc::SOL_SOCKET && (*header).cmsg_type == libc::SCM_RIGHTS {
                let bytes = (*header)
                    .cmsg_len
                    .saturating_sub(libc::CMSG_LEN(0) as usize);
                for i in 0..bytes / std::mem::size_of::<i32>() {
                    let fd = std::ptr::read_unaligned(libc::CMSG_DATA(header).cast::<i32>().add(i));
                    received.push(OwnedFd::from_raw_fd(fd));
                }
            }
            header = libc::CMSG_NXTHDR(&message, header);
        }
    }
    ensure!(
        received.len() == 1,
        "service control did not return one handle"
    );
    Ok(received.pop().unwrap())
}
#[cfg(target_os = "linux")]
pub(super) struct Control {
    nonce: String,
    stopped: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
#[cfg(target_os = "linux")]
impl Control {
    pub(super) fn start(nonce: String) -> Result<Self> {
        use std::io::Read;
        use std::os::unix::net::UnixListener;
        let listener = UnixListener::bind_addr(&control_address(&nonce)?)?;
        let own = pidfd(std::process::id())?;
        let stopped = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = stopped.clone();
        let secret = nonce.clone();
        let thread = std::thread::Builder::new()
            .name("decfit-service-control".into())
            .spawn(move || {
                // accept blocks until a controller connects or Drop wakes it.
                for stream in listener.incoming() {
                    if stop.load(std::sync::atomic::Ordering::Acquire) {
                        break;
                    }
                    let Ok(mut stream) = stream else {
                        break;
                    };
                    let result = (|| -> Result<()> {
                        peer_pid(&stream)?;
                        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
                        let mut token = [0u8; 64];
                        stream.read_exact(&mut token)?;
                        ensure!(
                            token.as_slice() == secret.as_bytes(),
                            "service control authentication failed"
                        );
                        transfer(&stream, &own)
                    })();
                    let _ = result;
                }
            })?;
        Ok(Self {
            nonce,
            stopped,
            thread: Some(thread),
        })
    }
}
#[cfg(target_os = "linux")]
impl Drop for Control {
    fn drop(&mut self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
        if let Ok(address) = control_address(&self.nonce) {
            let _ = std::os::unix::net::UnixStream::connect_addr(&address);
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
#[cfg(target_os = "linux")]
impl ControlIdentity {
    pub(super) fn capture_child(pid: u32, nonce: &str) -> Result<Self> {
        // The launch parent retains the unreaped Child throughout this check.
        let fd = pidfd(pid)?;
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        ensure!(
            unsafe {
                libc::waitid(
                    libc::P_PIDFD,
                    fd.as_raw_fd() as _,
                    &mut info,
                    libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
                )
            } == 0,
            "service is not an owned launch child"
        );
        control_address(nonce)?;
        let start = start_ticks(pid)?;
        ensure!(
            start > 0 && !Process { fd }.exited(Duration::ZERO)?,
            "service exited during control registration"
        );
        Ok(Self {
            pid,
            nonce: nonce.into(),
            boot: boot_digest()?,
            start,
        })
    }
    pub(super) fn open(&self, pid: u32) -> Result<Option<Process>> {
        use std::io::Write;
        ensure!(self.pid == pid, "saved service control PID differs");
        if !crate::process_identity::is_active(pid) {
            return Ok(None);
        }
        ensure!(
            self.boot.len() == 64
                && self.boot.bytes().all(|b| b.is_ascii_hexdigit())
                && self.start > 0,
            "saved service birth identity is invalid"
        );
        if self.boot != boot_digest()? || start_ticks(pid)? != self.start {
            return Ok(None);
        }
        let mut stream =
            match std::os::unix::net::UnixStream::connect_addr(&control_address(&self.nonce)?) {
                Ok(stream) => stream,
                Err(error)
                    if matches!(
                        error.raw_os_error(),
                        Some(libc::ECONNREFUSED) | Some(libc::ENOENT)
                    ) && !crate::process_identity::is_active(pid) =>
                {
                    return Ok(None);
                }
                Err(error) => {
                    return Err(error).context(
                        "service control is unavailable; state and assets were preserved",
                    );
                }
            };
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;
        ensure!(peer_pid(&stream)? == pid, "service control process differs");
        stream.write_all(self.nonce.as_bytes())?;
        let fd = receive(&stream)?;
        // signal zero checks that the transferred object is a usable pidfd.
        ensure!(
            unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    fd.as_raw_fd(),
                    0,
                    std::ptr::null::<libc::siginfo_t>(),
                    0u32,
                )
            } == 0,
            "service control returned an invalid or exited process handle"
        );
        Ok(Some(Process { fd }))
    }
}

#[cfg(target_os = "linux")]
fn start_ticks(pid: u32) -> Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let (_, fields) = stat
        .rsplit_once(") ")
        .context("recorded process stat is invalid")?;
    fields
        .split_whitespace()
        .nth(19)
        .context("recorded process start is missing")?
        .parse()
        .context("recorded process start is invalid")
}
