//! Resource observations with explicit scope and missing-data boundaries.

use serde_json::{Value, json};

#[derive(Default)]
struct Observations {
    samples: u64,
    failures: u64,
    working_set: Option<u64>,
    private_commit: Option<u64>,
    errors: Vec<String>,
}
impl Observations {
    fn record(&mut self, sample: Result<(u64, u64), String>) {
        match sample {
            Ok((working_set, private_commit)) => {
                self.samples += 1;
                self.working_set = Some(self.working_set.unwrap_or(0).max(working_set));
                self.private_commit = Some(self.private_commit.unwrap_or(0).max(private_commit));
            }
            Err(error) => {
                self.failures += 1;
                if self.errors.len() < 16 && !self.errors.contains(&error) {
                    self.errors.push(error);
                }
            }
        }
    }
    fn report(&self) -> Value {
        json!({"status": if self.samples == 0 {"unknown"} else if self.failures > 0 {"partial"} else {"observed"},
            "sampled_peak_working_set_sum_bytes":self.working_set,
            "sampled_peak_private_commit_sum_bytes":self.private_commit,
            "successful_samples":self.samples,"failed_samples":self.failures,"errors":self.errors})
    }
}

#[cfg(windows)]
pub use windows::Collector;

#[cfg(target_os = "linux")]
#[path = "resources_linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::Collector;
#[cfg(target_os = "macos")]
#[path = "resources_macos.rs"]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Collector;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub struct Collector;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl Collector {
    pub fn start(_: u32, _: Option<u64>, _: &std::path::Path, _: &str) -> anyhow::Result<Self> {
        Ok(Self)
    }
    pub fn sample(&mut self) {}
    pub fn finish(self) -> Value {
        json!({"status":"unknown","scope":"Windows resource observation only"})
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::platform::windows_process::{self, Handle};
    use anyhow::{Context, Result, bail};
    use std::{path::Path, time::Instant};
    use windows_sys::Win32::{
        Foundation::{FILETIME, INVALID_HANDLE_VALUE},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
            Threading::{GetExitCodeProcess, GetProcessTimes, PROCESS_QUERY_LIMITED_INFORMATION},
        },
    };

    struct Process {
        pid: u32,
        created: u64,
        handle: Handle,
        initial_cpu: u64,
        lifetime_peak: u64,
    }
    fn cpu_time(handle: &Handle) -> Result<u64> {
        let mut times: [FILETIME; 4] = unsafe { std::mem::zeroed() };
        let [created, exit, kernel, user] = &mut times;
        if unsafe { GetProcessTimes(handle.0, created, exit, kernel, user) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let ticks =
            |value: &FILETIME| ((value.dwHighDateTime as u64) << 32) | value.dwLowDateTime as u64;
        Ok(ticks(&times[2]) + ticks(&times[3]))
    }
    impl Process {
        fn open(pid: u32, created: u64) -> Result<Self> {
            let handle = windows_process::open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
            if windows_process::creation(&handle)? != created {
                bail!("resource process identity changed");
            }
            Ok(Self {
                pid,
                created,
                handle,
                initial_cpu: 0,
                lifetime_peak: 0,
            })
        }
        fn sample(&mut self) -> Result<(u64, u64)> {
            let mut exit = 0;
            if unsafe { GetExitCodeProcess(self.handle.0, &mut exit) } == 0 || exit != 259 {
                bail!("resource process {} exited", self.pid);
            }
            let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
            counters.cb = std::mem::size_of_val(&counters) as u32;
            if unsafe {
                K32GetProcessMemoryInfo(
                    self.handle.0,
                    (&mut counters as *mut PROCESS_MEMORY_COUNTERS_EX).cast(),
                    counters.cb,
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error()).context("reading service memory");
            }
            self.lifetime_peak = self.lifetime_peak.max(counters.PeakWorkingSetSize as u64);
            Ok((counters.WorkingSetSize as u64, counters.PrivateUsage as u64))
        }
    }
    pub struct Collector {
        processes: Vec<Process>,
        observations: Observations,
        start: Instant,
        gpu_before: Option<Value>,
    }
    fn gpu_snapshot() -> Option<Value> {
        crate::platform::windows::nvidia_gpus().ok().map(|devices| json!(devices.into_iter().map(|gpu| json!({"name":gpu.name,"total_bytes":gpu.total_vram_bytes,"global_used_bytes":gpu.total_vram_bytes.saturating_sub(gpu.free_vram_bytes)})).collect::<Vec<_>>()))
    }
    impl Collector {
        pub fn start(
            pid: u32,
            created: Option<u64>,
            executable: &Path,
            model: &str,
        ) -> Result<Self> {
            let expected = created.context("missing service birth time")?;
            let identity =
                windows_process::identity(pid)?.context("resource service is not running")?;
            if identity.created != expected
                || identity.executable.canonicalize()? != executable.canonicalize()?
            {
                bail!("resource service identity does not match");
            }
            // The nested fixed server is not a direct DecFit worker. Never let
            // its missing residency become a server-only model memory result.
            if crate::cache::is_native_server(model) {
                bail!(
                    "native worker resource identity for the supervisor and fixed server is not integrated on Windows; model process memory and CPU remain unknown"
                );
            }
            let native_worker = if model == crate::cache::GUTSY_CPU_ID {
                Some("native-gutsy-worker")
            } else if crate::cache::is_decider(model) {
                Some("native-decider-worker")
            } else {
                None
            };
            let mut processes = vec![Process::open(pid, expected)?];
            let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
            if raw == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error().into());
            }
            let snapshot = Handle(raw);
            let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
            entry.dwSize = std::mem::size_of_val(&entry) as u32;
            let mut found = unsafe { Process32FirstW(snapshot.0, &mut entry) };
            while found != 0 {
                if entry.th32ParentProcessID == pid {
                    if let Ok(Some(child)) = windows_process::identity(entry.th32ProcessID) {
                        if child.created >= expected
                            && child.executable.canonicalize()? == executable.canonicalize()?
                            && child
                                .arguments
                                .iter()
                                .any(|arg| Some(arg.as_str()) == native_worker)
                            && child
                                .arguments
                                .windows(2)
                                .any(|args| args[0] == "--model" && args[1] == model)
                        {
                            processes.push(Process::open(entry.th32ProcessID, child.created)?);
                        }
                    }
                }
                found = unsafe { Process32NextW(snapshot.0, &mut entry) };
            }
            if native_worker.is_some() && processes.len() != 2 {
                bail!("native worker resource identity is unavailable");
            }
            let gpu_before = gpu_snapshot();
            for process in &mut processes {
                process.initial_cpu = cpu_time(&process.handle)?;
            }
            Ok(Self {
                processes,
                observations: Observations::default(),
                start: Instant::now(),
                gpu_before,
            })
        }
        pub fn sample(&mut self) {
            let result = (|| -> Result<(u64, u64)> {
                let mut totals = (0u64, 0u64);
                for process in &mut self.processes {
                    let sample = process.sample()?;
                    totals.0 += sample.0;
                    totals.1 += sample.1;
                }
                Ok(totals)
            })();
            self.observations
                .record(result.map_err(|error| format!("{error:#}")));
        }
        pub fn finish(self) -> Value {
            let cpu = self
                .processes
                .iter()
                .map(|process| {
                    cpu_time(&process.handle).map(|ticks| ticks.saturating_sub(process.initial_cpu))
                })
                .collect::<Result<Vec<_>>>()
                .ok()
                .map(|values| values.into_iter().sum::<u64>() as f64 / 10_000.0);
            let window_ms = self.start.elapsed().as_secs_f64() * 1000.0;
            let mut report = self.observations.report();
            report["scope"] = json!(
                "service and direct native DecFit worker; working-set sums can count shared pages more than once"
            );
            report["sampling_boundary"] = json!(
                "before and after each warm HTTP request; short-lived allocation peaks can be missed"
            );
            report["window_ms"] = json!(window_ms);
            report["cpu_time_ms"] = json!(cpu);
            report["process_lifetime_peak_working_set_sum_bytes"] =
                json!((self.observations.samples > 0).then(|| {
                    self.processes
                        .iter()
                        .map(|process| process.lifetime_peak)
                        .sum::<u64>()
                }));
            report["lifetime_peak_scope"] = json!(
                "sum of individual process peaks since creation, including model loading; not simultaneous or exclusive physical RSS"
            );
            report["processes"] = json!(
                self.processes
                    .iter()
                    .map(|process| json!({"pid":process.pid,"created_time":process.created}))
                    .collect::<Vec<_>>()
            );
            report["gpu_process_peak_vram_bytes"] = Value::Null;
            report["gpu_memory_scope"] = json!(
                "per-process peak unknown; device snapshots include every application and are not model memory"
            );
            report["gpu_device_before"] = json!(self.gpu_before);
            report["gpu_device_after"] = json!(gpu_snapshot());
            report
        }
    }
}
