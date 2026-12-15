//! Saved service control. No signal uses a numeric PID or process group.
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod linux;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub enum ServiceIdentity {
    #[cfg(target_os = "macos")]
    #[serde(rename = "macos-incarnation-v1")]
    Mac(crate::worker_sandbox::ServiceIdentity),
    #[cfg(target_os = "linux")]
    #[serde(rename = "linux-control-v1")]
    LinuxControl(linux::ControlIdentity),
    // Keep an inhabitable type on other Unix targets; capture always refuses.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    Unsupported,
}

pub struct ServiceProcess {
    #[cfg(target_os = "macos")]
    inner: crate::worker_sandbox::ServiceProcess,
    #[cfg(target_os = "linux")]
    inner: linux::Process,
}
impl ServiceIdentity {
    /// Caller must still own its newly spawned, unreaped service Child.
    #[cfg(not(target_os = "linux"))]
    pub fn capture_child(pid: u32) -> Result<Self> {
        #[cfg(target_os = "macos")]
        return Ok(Self::Mac(
            crate::worker_sandbox::ServiceIdentity::capture_child(pid)?,
        ));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        bail!("exact service identity is unavailable on this platform")
    }

    #[cfg(target_os = "linux")]
    pub fn capture_control_child(pid: u32, nonce: &str) -> Result<Self> {
        Ok(Self::LinuxControl(linux::ControlIdentity::capture_child(
            pid, nonce,
        )?))
    }
    pub fn open(&self, pid: u32) -> Result<Option<ServiceProcess>> {
        #[cfg(target_os = "macos")]
        let Self::Mac(identity) = self;
        #[cfg(target_os = "linux")]
        {
            let Self::LinuxControl(identity) = self;
            return identity
                .open(pid)
                .map(|process| process.map(|inner| ServiceProcess { inner }));
        }
        #[cfg(target_os = "macos")]
        return identity
            .open(pid)
            .map(|process| process.map(|inner| ServiceProcess { inner }));
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        bail!("exact service identity is unavailable on this platform")
    }
}

trait ExactProcess {
    fn exited(&self, timeout: Duration) -> Result<bool>;
    fn send(&self, number: i32) -> Result<bool>;
}
impl ExactProcess for ServiceProcess {
    fn exited(&self, timeout: Duration) -> Result<bool> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return self.inner.exited(timeout);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        bail!("exact service identity is unavailable on this platform")
    }
    fn send(&self, number: i32) -> Result<bool> {
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return self.inner.send(number);
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        bail!("exact service identity is unavailable on this platform")
    }
}
impl ServiceProcess {
    pub fn active(&self) -> Result<bool> {
        Ok(!self.exited(Duration::ZERO)?)
    }
    pub fn stop(&self) -> Result<()> {
        stop_exact(self, Duration::from_secs(4), Duration::from_secs(3))
    }
}

fn stop_exact(process: &impl ExactProcess, grace: Duration, force: Duration) -> Result<()> {
    if process.exited(Duration::ZERO)? {
        return Ok(());
    }
    // An exec can make a Mac audit token stale. Retry only the same retained
    // incarnation; an ESRCH response alone never confirms exit.
    let term_deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if process.send(libc::SIGTERM)? || process.exited(Duration::ZERO)? {
            break;
        }
        ensure!(
            Instant::now() < term_deadline,
            "could not signal the exact service; state and assets were preserved"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    if wait_exact(process, grace)? {
        return Ok(());
    }
    let force_deadline = Instant::now() + force;
    while Instant::now() < force_deadline {
        let _ = process.send(libc::SIGKILL)?;
        if process.exited(Duration::from_millis(10))? {
            return Ok(());
        }
    }
    bail!("exact service exit was not confirmed; state and assets were preserved")
}

fn wait_exact(process: &impl ExactProcess, timeout: Duration) -> Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        if process.exited(deadline.saturating_duration_since(Instant::now()))? {
            return Ok(true);
        }
        // An interrupted kernel wait is not expiration of the grace period.
        if Instant::now() >= deadline {
            return Ok(false);
        }
    }
}

#[cfg(target_os = "linux")]
pub struct ServiceControl(linux::Control);
#[cfg(target_os = "linux")]
impl ServiceControl {
    pub fn start(nonce: String) -> Result<Self> {
        Ok(Self(linux::Control::start(nonce)?))
    }
}
