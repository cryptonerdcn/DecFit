//! Native libproc samples, scoped to a verified DecFit service and fixed native workers.
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

struct Sample {
    start: u64,
    parent: u32,
    cpu: u64,
    rss: u64,
    footprint: u64,
}
fn read(pid: u32) -> Result<Sample> {
    if pid == 0 || pid > i32::MAX as u32 {
        bail!("invalid resource PID")
    }
    let mut bsd: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of_val(&bsd) as i32;
    if unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            1,
            (&mut bsd as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    } != size
    {
        return Err(std::io::Error::last_os_error().into());
    }
    if bsd.pbi_pid != pid || bsd.pbi_status == libc::SZOMB {
        bail!("resource PID is inactive")
    }
    let mut usage: libc::rusage_info_v0 = unsafe { std::mem::zeroed() };
    if unsafe {
        libc::proc_pid_rusage(
            pid as i32,
            libc::RUSAGE_INFO_V0,
            (&mut usage as *mut libc::rusage_info_v0).cast(),
        )
    } != 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(Sample {
        start: bsd
            .pbi_start_tvsec
            .checked_mul(1_000_000)
            .and_then(|v| v.checked_add(bsd.pbi_start_tvusec))
            .context("resource start time overflow")?,
        parent: bsd.pbi_ppid,
        cpu: usage.ri_user_time.saturating_add(usage.ri_system_time),
        rss: usage.ri_resident_size,
        footprint: usage.ri_phys_footprint,
    })
}
fn executable(pid: u32) -> Result<PathBuf> {
    let mut bytes = vec![0u8; 4096];
    let count =
        unsafe { libc::proc_pidpath(pid as i32, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    if count <= 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    use std::os::unix::ffi::OsStrExt;
    Ok(std::fs::canonicalize(Path::new(
        std::ffi::OsStr::from_bytes(&bytes[..end]),
    ))?)
}
fn children(pid: u32) -> Result<Vec<u32>> {
    let mut ids = [0u32; 256];
    let result = unsafe {
        libc::proc_listchildpids(
            pid as i32,
            ids.as_mut_ptr().cast(),
            std::mem::size_of_val(&ids) as i32,
        )
    };
    if result < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if ids[ids.len() - 1] != 0 {
        bail!("resource child inventory reached its bounded limit")
    }
    // Zero-initialized output avoids depending on the libproc wrapper's count
    // unit. Every returned PID is checked again against its actual parent.
    Ok(ids.into_iter().filter(|pid| *pid != 0).collect())
}
struct Tracked {
    start: u64,
    baseline: u64,
    last: u64,
}
#[derive(Clone, Copy)]
struct CpuClock {
    numer: u32,
    denom: u32,
}
impl CpuClock {
    fn read() -> Result<Self> {
        let mut info: libc::mach_timebase_info = unsafe { std::mem::zeroed() };
        if unsafe { libc::mach_timebase_info(&mut info) } != 0 || info.numer == 0 || info.denom == 0
        {
            bail!("Mach CPU timebase is unavailable; CPU seconds are unknown")
        }
        Ok(Self {
            numer: info.numer,
            denom: info.denom,
        })
    }
    fn seconds(self, ticks: u128) -> f64 {
        ticks as f64 * self.numer as f64 / self.denom as f64 / 1e9
    }
}
pub struct Collector {
    pid: u32,
    exe: PathBuf,
    model: String,
    root: PathBuf,
    service_args: Vec<String>,
    native_server: Option<PathBuf>,
    cpu_clock: CpuClock,
    processes: BTreeMap<u32, Tracked>,
    samples: u64,
    failures: u64,
    rss: u64,
    footprint: u64,
    errors: Vec<String>,
    excluded: u64,
    coverage: bool,
}
impl Collector {
    pub fn start(pid: u32, created: Option<u64>, expected: &Path, model: &str) -> Result<Self> {
        let exe = std::fs::canonicalize(expected)?;
        if executable(pid)? != exe {
            bail!("resource process executable differs from service")
        }
        let sample = read(pid)?;
        if created.is_some_and(|v| v != sample.start) {
            bail!("resource service PID start time differs from its record")
        }
        let args = crate::process_identity::arguments(pid)?;
        if !matches!(args.len(), 13 | 15) || args.get(4).map(String::as_str) != Some(model) {
            bail!("resource process is not the selected managed service")
        }
        let cache = PathBuf::from(&args[2]);
        let port = args[6].parse::<u16>()?;
        if !crate::process_identity::matches(&args, &exe, &cache, model, port, &args[8]) {
            bail!("resource service ownership arguments differ")
        }
        let manifest = crate::cache::ModelManifest::for_id(model)?;
        let root = std::fs::canonicalize(cache.join("models").join(model).join(manifest.revision))?;
        let native_server = if crate::cache::is_native_server(model) {
            let config = crate::config::AppConfig {
                isolation: crate::config::IsolationMode::Managed,
                cache_dir: cache,
                offline: true,
                llama_cpp_home: None,
                device: crate::config::Device::Cpu,
                model: model.into(),
                host: "127.0.0.1".into(),
                port,
            };
            Some(std::fs::canonicalize(
                crate::runtime::native_server::NativeServerRuntimeManager::new(&config)
                    .executable()?,
            )?)
        } else {
            None
        };
        let mut collector = Self {
            pid,
            exe,
            model: model.into(),
            root,
            service_args: args,
            native_server,
            cpu_clock: CpuClock::read()?,
            processes: BTreeMap::from([(
                pid,
                Tracked {
                    start: sample.start,
                    baseline: sample.cpu,
                    last: sample.cpu,
                },
            )]),
            samples: 0,
            failures: 0,
            rss: 0,
            footprint: 0,
            errors: vec![],
            excluded: 0,
            coverage: true,
        };
        collector.sample();
        Ok(collector)
    }
    fn native_worker(&self, pid: u32) -> bool {
        if executable(pid).ok().as_ref() != Some(&self.exe) {
            return false;
        }
        let Ok(args) = crate::process_identity::arguments(pid) else {
            return false;
        };
        args.len() == 10
            && args[1] == "--model"
            && args[2] == self.model
            && args[3] == "--device"
            && matches!(
                args[5].as_str(),
                "native-decider-worker" | "native-gutsy-worker"
            )
            && args[6] == "--model-root"
            && std::fs::canonicalize(&args[7]).ok().as_ref() == Some(&self.root)
            && args[8] == "--library"
            && Path::new(&args[9]).is_absolute()
    }
    fn native_server_child(&self, supervisor: u32) -> Result<Option<u32>> {
        let Some(server) = &self.native_server else {
            return Ok(None);
        };
        if executable(supervisor)? != self.exe {
            return Ok(None);
        }
        let args = crate::process_identity::arguments(supervisor)?;
        if args.len() != 2 || args[1] != "__native-server-worker" {
            return Ok(None);
        }
        let children = children(supervisor)?;
        if children.len() != 1 {
            bail!("fixed native supervisor child count differs")
        }
        let pid = children[0];
        if read(pid)?.parent != supervisor || executable(pid)? != *server {
            bail!("fixed native server executable or parent differs")
        }
        let args = crate::process_identity::arguments(pid)?;
        let flag_value = |flag: &str| {
            args.windows(2)
                .find(|pair| pair[0] == flag)
                .map(|pair| pair[1].as_str())
        };
        let port = flag_value("--port")
            .context("native server port missing")?
            .parse::<u16>()?;
        let threads = flag_value("-t")
            .context("native server threads missing")?
            .parse::<usize>()?;
        if port == 0 || !(1..=32).contains(&threads) {
            bail!("native server port or thread value differs")
        }
        let key_file = std::path::Path::new(
            flag_value("--api-key-file").context("native server API key file missing")?,
        );
        let cache = self
            .root
            .ancestors()
            .nth(3)
            .context("model cache root is missing")?;
        if !crate::models::native_server::valid_key_file(cache, port, key_file) {
            bail!("native API key path differs")
        }
        let mut expected = vec![server.to_string_lossy().into_owned()];
        expected.extend(crate::models::native_server::expected_server_args(
            &self.root.join("Julia-1-Q8_0.gguf"),
            &self.model,
            port,
            threads,
            key_file,
        ));
        if args != expected {
            bail!("fixed native server arguments differ")
        }
        if !children_of_leaf(pid)? {
            bail!("fixed native server has unverified descendants")
        }
        Ok(Some(pid))
    }
    pub fn sample(&mut self) {
        let outcome = (|| -> Result<(u64, u64)> {
            let parent = read(self.pid)?;
            if parent.start != self.processes[&self.pid].start
                || executable(self.pid)? != self.exe
                || crate::process_identity::arguments(self.pid)? != self.service_args
            {
                bail!("resource service identity changed")
            }
            let mut ids = vec![self.pid];
            let descendants = children(self.pid)?;
            for child in descendants {
                let sample = read(child)?;
                if sample.parent != self.pid {
                    bail!("resource child parent differs")
                }
                if let Some(server) = self.native_server_child(child)? {
                    ids.push(child);
                    ids.push(server);
                } else if self.native_worker(child) {
                    if !children(child)?.is_empty() {
                        self.coverage = false;
                    }
                    ids.push(child);
                } else {
                    self.excluded += 1;
                    self.coverage = false;
                }
            }
            // Native/Python worker routes require their model process. A
            // server-only sample must not look like a complete model sample.
            let in_process = crate::cache::is_onnx(&self.model)
                || crate::cache::is_decima(&self.model)
                || matches!(
                    self.model.as_str(),
                    crate::cache::MODEL_ID | crate::cache::TYPED_MODEL_ID
                );
            if !in_process && ids.len() == 1 {
                self.coverage = false;
            }
            let mut rss = 0u64;
            let mut footprint = 0u64;
            for pid in ids {
                let sample = read(pid)?;
                let tracked = self.processes.entry(pid).or_insert(Tracked {
                    start: sample.start,
                    baseline: sample.cpu,
                    last: sample.cpu,
                });
                if tracked.start != sample.start {
                    bail!("resource worker PID was reused")
                }
                tracked.last = sample.cpu;
                rss = rss.saturating_add(sample.rss);
                footprint = footprint.saturating_add(sample.footprint);
            }
            Ok((rss, footprint))
        })();
        match outcome {
            Ok((rss, footprint)) => {
                self.samples += 1;
                self.rss = self.rss.max(rss);
                self.footprint = self.footprint.max(footprint);
            }
            Err(error) => {
                self.failures += 1;
                self.coverage = false;
                if self.errors.len() < 16 {
                    self.errors.push(error.to_string());
                }
            }
        }
    }
    pub fn finish(self) -> Value {
        json!({"status":if self.samples==0 {"unknown"}else if !self.coverage || !self.errors.is_empty(){"partial"}else{"observed"},"coverage_complete":self.coverage && self.errors.is_empty(),
            "source":"native libproc BSD identity and RUSAGE_INFO_V0","successful_samples":self.samples,"failed_samples":self.failures,"errors":self.errors,
            "sampled_peak_rss_sum_bytes":if self.samples>0 {Some(self.rss)}else{None},"sampled_peak_phys_footprint_sum_bytes":if self.samples>0 {Some(self.footprint)}else{None},
            "process_cpu_seconds":if self.samples>0 {Some(self.cpu_clock.seconds(self.processes.values().map(|p|p.last.saturating_sub(p.baseline) as u128).sum()))}else{None},
            "cpu_clock":{"source":"proc_pid_rusage user/system Mach ticks converted through mach_timebase_info","numer":self.cpu_clock.numer,"denom":self.cpu_clock.denom},
            "processes":self.processes.into_iter().map(|(pid,p)|json!({"pid":pid,"created_time_microseconds":p.start})).collect::<Vec<_>>(),"excluded_child_observations":self.excluded,
            "scope":"owned DecFit service plus same-executable native workers with selected model/root arguments; Julia adds the exact fixed server under its owned supervisor with CPU-only model/port/argument checks; unverified workers are excluded and mark coverage partial; RSS can include shared pages",
            "sampling_boundary":"after warmup and around timed requests; new worker CPU baseline starts at discovery; short-lived processes and between-sample peaks can be missed",
            "exclusive_model_peak_bytes":null,"gpu_process_peak_vram_bytes":null,"unified_memory_peak_bytes":null,"gpu_memory_scope":"unknown; process physical footprint is not an exclusive model/GPU allocation peak"})
    }
}

fn children_of_leaf(pid: u32) -> Result<bool> {
    Ok(children(pid)?.is_empty())
}
