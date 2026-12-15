//! Bounded child-process JSONL IO, health failure and confirmed cleanup.
//! Model envelopes and platform lifetime guards stay with callers.
use crate::diagnostics::Fault;
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::Serialize;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, ChildStdin},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub struct RuntimeUnavailable(pub String);
impl std::fmt::Display for RuntimeUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for RuntimeUnavailable {}
impl RuntimeUnavailable {
    pub fn error(fault: Fault, message: impl Into<String>) -> anyhow::Error {
        let message = message.into();
        // Keep RuntimeUnavailable in the chain for the existing API contract.
        anyhow::Error::new(Self(message.clone()))
            .context(fault)
            .context(message)
    }
}

pub(crate) const WORKER_RESPONSE_LIMIT: usize = 8 * 1024 * 1024;
pub(crate) const WORKER_REQUEST_LIMIT: usize = 32 * 1024 * 1024;
const WORKER_STDERR_LIMIT: usize = 64 * 1024;
pub(crate) const WORKER_ERROR_LIMIT: usize = 16 * 1024;
pub(crate) const WORKER_FAILURE_LIMIT: usize = 64 * 1024;

pub(crate) struct WorkerIo {
    pub(crate) child: Arc<Mutex<Child>>,
    #[cfg(not(windows))]
    stdin: ChildStdin,
    #[cfg(windows)]
    writer: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    #[cfg(windows)]
    written: std::sync::mpsc::Receiver<std::io::Result<()>>,
    #[cfg(windows)]
    writer_thread: Option<std::thread::JoinHandle<()>>,
    lines: Option<std::sync::mpsc::Receiver<std::io::Result<String>>>,
    reader: Option<std::thread::JoinHandle<()>>,
    stderr_reader: Option<std::thread::JoinHandle<()>>,
    #[allow(dead_code)]
    stderr_bytes: Arc<std::sync::atomic::AtomicUsize>,
    stderr_capture: Arc<Mutex<Vec<u8>>>,
    pub(crate) failure: Arc<Mutex<Option<String>>>,
    lifetime: Option<Box<dyn Send>>,
}
impl WorkerIo {
    pub(crate) fn new(mut child: Child) -> Result<Self> {
        let stdin = child.stdin.take().context("worker has no stdin")?;
        #[cfg(windows)]
        let (writer, written, writer_thread) = {
            let (send, requests) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
            let (results, receive) = std::sync::mpsc::channel();
            let thread = std::thread::spawn(move || {
                let mut pipe = stdin;
                while let Ok(bytes) = requests.recv() {
                    let result = pipe.write_all(&bytes).and_then(|()| pipe.flush());
                    let failed = result.is_err();
                    if results.send(result).is_err() || failed {
                        break;
                    }
                }
            });
            (send, receive, thread)
        };
        let stderr_bytes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = stderr_bytes.clone();
        let stderr_capture = Arc::new(Mutex::new(Vec::new()));
        let captured = stderr_capture.clone();
        let stderr_reader = child.stderr.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let mut forwarded = 0;
                let mut buffer = [0u8; 4096];
                loop {
                    let n = match pipe.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    let keep = n.min(WORKER_STDERR_LIMIT.saturating_sub(forwarded));
                    if keep > 0 {
                        forwarded += keep;
                        counted.store(forwarded, std::sync::atomic::Ordering::Relaxed);
                        captured.lock().extend_from_slice(&buffer[..keep]);
                    }
                    // Continue draining after the log budget; never grow memory or
                    // hold the worker blocked on a full stderr pipe.
                }
            })
        });
        let stdout = child.stdout.take().context("worker has no stdout")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let fd = stdin.as_raw_fd();
            if unsafe { libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) } < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        let (send, lines) = std::sync::mpsc::sync_channel(1);
        let reader = std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match std::io::Read::take(&mut reader, WORKER_RESPONSE_LIMIT as u64 + 1)
                    .read_line(&mut line)
                {
                    Ok(0) => {
                        let _ = send.send(Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "worker exited",
                        )));
                        break;
                    }
                    Ok(n) => {
                        if n > WORKER_RESPONSE_LIMIT || !line.ends_with('\n') {
                            let _ = send.send(Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "worker response exceeds frame limit",
                            )));
                            break;
                        }
                        if send.send(Ok(line)).is_err() {
                            break;
                        }
                    }
                    Err(error) => {
                        let _ = send.send(Err(error));
                        break;
                    }
                }
            }
        });
        Ok(Self {
            child: Arc::new(Mutex::new(child)),
            #[cfg(not(windows))]
            stdin,
            #[cfg(windows)]
            writer: Some(writer),
            #[cfg(windows)]
            written,
            #[cfg(windows)]
            writer_thread: Some(writer_thread),
            lines: Some(lines),
            reader: Some(reader),
            stderr_reader,
            stderr_bytes,
            stderr_capture,
            failure: Arc::new(Mutex::new(None)),
            lifetime: None,
        })
    }
    pub(crate) fn with_lifetime(child: Child, lifetime: impl Send + 'static) -> Result<Self> {
        let mut worker = Self::new(child)?;
        worker.lifetime = Some(Box::new(lifetime));
        Ok(worker)
    }
    pub(crate) fn unavailable(&mut self, error: String) -> anyhow::Error {
        let error = crate::diagnostics::bounded_worker_diagnostic(&error, WORKER_ERROR_LIMIT);
        // Mark health before waiting for cleanup. Reader finalization can still
        // append the last diagnostic bytes after the child has exited.
        *self.failure.lock() = Some(error.clone());
        let exit = {
            let mut child = self.child.lock();
            match child.try_wait() {
                Ok(Some(status)) => format!("worker had already exited before cleanup ({status})"),
                observed => {
                    let before = match observed {
                        Ok(None) => "worker was still running at the cleanup check".to_owned(),
                        Err(error) => format!("worker exit state could not be observed: {error}"),
                        Ok(Some(_)) => unreachable!(),
                    };
                    let requested = child.kill();
                    let status = match child.wait() {
                        Ok(status) => status.to_string(),
                        Err(error) => format!("exit status unavailable: {error}"),
                    };
                    let termination = match requested {
                        Ok(()) => "parent requested termination during cleanup".to_owned(),
                        Err(error) => format!("parent cleanup termination request failed: {error}"),
                    };
                    format!(
                        "{before}; {termination}; final worker status ({status}); original exit cause was not observed"
                    )
                }
            }
        };
        #[cfg(windows)]
        {
            self.writer.take();
            if let Some(writer) = self.writer_thread.take() {
                let _ = writer.join();
            }
        }
        self.lines.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
        let exit = crate::diagnostics::bounded_worker_diagnostic(&exit, 2048);
        let base = format!("{error}; {exit}");
        let diagnostic_prefix = "; worker diagnostic (at most 64 KiB): ";
        let diagnostic_budget = WORKER_FAILURE_LIMIT
            .saturating_sub(base.len())
            .saturating_sub(diagnostic_prefix.len());
        let diagnostic = {
            let bytes = self.stderr_capture.lock();
            crate::diagnostics::bounded_worker_diagnostic(
                &String::from_utf8_lossy(&bytes[..bytes.len().min(WORKER_STDERR_LIMIT)]),
                diagnostic_budget,
            )
        };
        let error = if diagnostic.is_empty() {
            base
        } else {
            format!("{base}{diagnostic_prefix}{diagnostic}")
        };
        let error = crate::diagnostics::bounded_worker_diagnostic(&error, WORKER_FAILURE_LIMIT);
        *self.failure.lock() = Some(error.clone());
        RuntimeUnavailable::error(Fault::ServiceDegraded, error)
    }
    pub(crate) fn health_error(&self) -> Option<String> {
        self.failure
            .lock()
            .clone()
            .or_else(|| match self.child.lock().try_wait() {
                Ok(None) => None,
                Ok(Some(status)) => {
                    Some(format!("worker exited ({status}); restart with decfit up"))
                }
                Err(error) => Some(format!("worker disconnected: {error}")),
            })
    }
    pub(crate) fn read(&mut self, timeout: Duration) -> Result<String> {
        match self
            .lines
            .as_ref()
            .context("worker response channel closed")?
            .recv_timeout(timeout)
        {
            Ok(Ok(line)) => Ok(line),
            Ok(Err(error)) => Err(self.unavailable(format!("worker transport failed: {error}"))),
            Err(error) => {
                Err(self.unavailable(format!("worker response deadline/disconnection: {error}")))
            }
        }
    }
    pub(crate) fn read_ready(
        &mut self,
        phase: &str,
        timeout: Duration,
    ) -> Result<serde_json::Value> {
        let line = self.read(timeout)?;
        serde_json::from_str(&line).map_err(|error| {
            self.unavailable(format!("invalid {phase} worker ready message: {error}"))
        })
    }
    pub(crate) fn send<T: Serialize>(&mut self, request: &T) -> Result<()> {
        if let Some(error) = self.failure.lock().clone() {
            return Err(RuntimeUnavailable::error(Fault::ServiceDegraded, error));
        }
        let mut bytes = serde_json::to_vec(request)?;
        bytes.push(b'\n');
        if bytes.len() > WORKER_REQUEST_LIMIT {
            bail!("worker request exceeds frame limit");
        }
        #[cfg(windows)]
        {
            if self
                .writer
                .as_ref()
                .context("worker writer closed")?
                .try_send(bytes)
                .is_err()
            {
                return Err(self.unavailable("worker request writer is unavailable".into()));
            }
            return match self.written.recv_timeout(Duration::from_secs(10)) {
                Ok(Ok(())) => Ok(()),
                result => Err(self.unavailable(format!(
                    "worker request write failed or timed out: {result:?}"
                ))),
            };
        }
        #[cfg(not(windows))]
        {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut offset = 0;
            while offset < bytes.len() {
                match self.stdin.write(&bytes[offset..]) {
                    Ok(0) => return Err(self.unavailable("worker pipe closed".into())),
                    Ok(n) => offset += n,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::WouldBlock
                            && Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(10))
                    }
                    Err(error) => {
                        return Err(self.unavailable(format!(
                            "worker request write failed or timed out: {error}"
                        )));
                    }
                }
            }
            Ok(())
        }
    }
}
impl Drop for WorkerIo {
    fn drop(&mut self) {
        let mut child = self.child.lock();
        let _ = child.kill();
        let _ = child.wait();
        drop(child);
        #[cfg(windows)]
        {
            self.writer.take();
            if let Some(writer) = self.writer_thread.take() {
                let _ = writer.join();
            }
        }
        self.lines.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
        if let Some(reader) = self.stderr_reader.take() {
            let _ = reader.join();
        }
    }
}
