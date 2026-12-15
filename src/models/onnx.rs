//! Shared CPU graph construction and bounded execution for typed decision adapters.
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use ort::{
    environment::Environment,
    memory::DeviceType,
    session::{RunOptions, Session, builder::SessionBuilder},
};

#[derive(Debug)]
pub struct DeadlineExceeded;
impl std::fmt::Display for DeadlineExceeded {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("ONNX decision inference deadline exceeded")
    }
}
impl std::error::Error for DeadlineExceeded {}

pub fn cpu_threads() -> Result<usize> {
    cpu_threads_with_default_limit(4)
}

pub fn cpu_threads_with_default_limit(default_limit: usize) -> Result<usize> {
    if let Some(value) = std::env::var_os("DECFIT_CPU_THREADS") {
        let threads: usize = value.to_str().unwrap_or("").parse()?;
        anyhow::ensure!(
            (1..=64).contains(&threads),
            "DECFIT_CPU_THREADS must be 1..64"
        );
        return Ok(threads);
    }
    Ok(std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(default_limit))
}

pub fn cpu_session(
    path: &Path,
    threads: usize,
    inputs: &[&str],
    outputs: &[&str],
) -> Result<Session> {
    cpu_session_with_spinning(path, threads, inputs, outputs, None)
}

/// None keeps the runtime default. Existing callers do not change this setting.
pub fn cpu_session_with_spinning(
    path: &Path,
    threads: usize,
    inputs: &[&str],
    outputs: &[&str],
    intra_op_spinning: Option<bool>,
) -> Result<Session> {
    cpu_session_with_spinning_and_arena(path, threads, inputs, outputs, intra_op_spinning, false)
}

/// The caller must select arena use; existing shared callers keep it disabled.
pub fn cpu_session_with_spinning_and_arena(
    path: &Path,
    threads: usize,
    inputs: &[&str],
    outputs: &[&str],
    intra_op_spinning: Option<bool>,
    cpu_arena: bool,
) -> Result<Session> {
    let session = cpu_session_builder(threads, intra_op_spinning, cpu_arena)?
        .commit_from_file(path)
        .map_err(builder_error)?;
    check_graph_session(session, inputs, outputs)
}

pub(crate) fn cpu_session_builder(
    threads: usize,
    intra_op_spinning: Option<bool>,
    cpu_arena: bool,
) -> Result<SessionBuilder> {
    let environment = Environment::current()?;
    let cpu = environment
        .devices()
        .find(|device| {
            matches!(device.ep(), Ok("CPUExecutionProvider"))
                && device.hardware_device().ty() == DeviceType::CPU
        })
        .context("the fixed ONNX Runtime did not provide a CPU device")?;
    // CPU device selection and CPU arena configuration use separate inputs.
    let mut builder = Session::builder()?
        .with_no_environment_execution_providers()
        .map_err(builder_error)?
        .with_devices([cpu], None)
        .map_err(builder_error)?
        .with_config_entry(
            "session.enable_cpu_mem_arena",
            if cpu_arena { "1" } else { "0" },
        )
        .map_err(builder_error)?
        .with_intra_threads(threads)
        .map_err(builder_error)?
        .with_parallel_execution(false)
        .map_err(builder_error)?;
    if let Some(allow) = intra_op_spinning {
        builder = builder
            .with_intra_op_spinning(allow)
            .map_err(builder_error)?;
    }
    Ok(builder)
}

fn check_graph_session(session: Session, inputs: &[&str], outputs: &[&str]) -> Result<Session> {
    if session
        .inputs()
        .iter()
        .map(|x| x.name())
        .collect::<Vec<_>>()
        != inputs
        || session
            .outputs()
            .iter()
            .map(|x| x.name())
            .collect::<Vec<_>>()
            != outputs
    {
        bail!("ONNX graph inputs or outputs differ from the fixed decision adapter")
    }
    Ok(session)
}

fn builder_error<T: std::fmt::Display>(error: T) -> anyhow::Error {
    anyhow::anyhow!(error.to_string())
}

/// One deadline covers all graphs in the request. CPU is the only registered EP.
pub fn with_deadline<T>(
    timeout: Duration,
    execute: impl FnOnce(&RunOptions) -> Result<T>,
) -> Result<T> {
    let options = Arc::new(RunOptions::new()?);
    let signal = options.clone();
    let expired = Arc::new(AtomicBool::new(false));
    let timer_expired = expired.clone();
    let (finish, wait) = std::sync::mpsc::channel();
    let watchdog = std::thread::spawn(move || {
        if matches!(
            wait.recv_timeout(timeout),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            timer_expired.store(true, Ordering::Release);
            let _ = signal.terminate();
        }
    });
    let result = execute(&options);
    let _ = finish.send(());
    watchdog
        .join()
        .map_err(|_| anyhow::anyhow!("ONNX deadline monitor failed"))?;
    if expired.load(Ordering::Acquire) {
        return Err(DeadlineExceeded.into());
    }
    result
}
