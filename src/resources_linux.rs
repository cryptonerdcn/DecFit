//! /proc observations, bounded to the service and its same-executable children.
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

struct Sample {
    start: u64,
    ticks: u64,
    rss: u64,
    hwm: u64,
    swap: u64,
    parent: u32,
}
fn read(pid: u32) -> Result<Sample> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let (_, rest) = stat.rsplit_once(") ").context("invalid proc stat")?;
    let fields: Vec<_> = rest.split_whitespace().collect();
    if fields.len() < 20 || fields[0] == "Z" || fields[0] == "X" {
        bail!("process is inactive or stat is incomplete")
    }
    let status = fs::read_to_string(format!("/proc/{pid}/status"))?;
    let kb = |name: &str| -> Result<u64> {
        Ok(status
            .lines()
            .find_map(|s| {
                s.strip_prefix(name)
                    .and_then(|v| v.split_whitespace().next())
            })
            .context("missing proc memory field")?
            .parse::<u64>()?
            * 1024)
    };
    Ok(Sample {
        start: fields[19].parse()?,
        ticks: fields[11].parse::<u64>()? + fields[12].parse::<u64>()?,
        parent: fields[1].parse()?,
        rss: kb("VmRSS:")?,
        hwm: kb("VmHWM:")?,
        swap: kb("VmSwap:")?,
    })
}
struct Tracked {
    start: u64,
    baseline: u64,
    last: u64,
    hwm: u64,
}
pub struct Collector {
    pid: u32,
    executable: PathBuf,
    processes: BTreeMap<u32, Tracked>,
    samples: u64,
    rss: u64,
    swap: u64,
    errors: Vec<String>,
    ticks_per_second: u64,
    managed_python: Option<(PathBuf, Vec<Vec<u8>>)>,
}
impl Collector {
    pub fn start(pid: u32, created: Option<u64>, executable: &Path, model: &str) -> Result<Self> {
        if crate::cache::is_native_server(model) {
            bail!(
                "native worker resource identity for the supervisor and fixed server is not integrated on Linux; model process memory and CPU remain unknown"
            );
        }
        let executable = fs::canonicalize(executable)?;
        if fs::canonicalize(format!("/proc/{pid}/exe"))? != executable {
            bail!("resource process executable differs from service")
        }
        let s = read(pid)?;
        if created.is_some_and(|start| start != s.start) {
            bail!("resource service PID start time differs from its record")
        }
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        if ticks <= 0 {
            bail!("cannot determine process CPU clock")
        }
        let collector = Self {
            pid,
            executable,
            processes: BTreeMap::from([(
                pid,
                Tracked {
                    start: s.start,
                    baseline: s.ticks,
                    last: s.ticks,
                    hwm: s.hwm,
                },
            )]),
            samples: 0,
            rss: 0,
            swap: 0,
            errors: vec![],
            ticks_per_second: ticks as u64,
            managed_python: None,
        };
        Ok(collector)
    }
    pub fn include_managed_python(
        &mut self,
        python: &Path,
        worker: &Path,
        root: &Path,
        model: &str,
    ) -> Result<()> {
        self.managed_python = Some((
            fs::canonicalize(python)?,
            vec![
                python.as_os_str().as_encoded_bytes().to_vec(),
                worker.as_os_str().as_encoded_bytes().to_vec(),
                b"--model-root".to_vec(),
                root.as_os_str().as_encoded_bytes().to_vec(),
                b"--model-id".to_vec(),
                model.as_bytes().to_vec(),
            ],
        ));
        self.sample();
        Ok(())
    }
    pub fn sample(&mut self) {
        let outcome = (|| -> Result<(u64, u64)> {
            let parent = read(self.pid)?;
            if self.processes[&self.pid].start != parent.start {
                bail!("service PID was reused")
            }
            if fs::canonicalize(format!("/proc/{}/exe", self.pid))? != self.executable {
                bail!("service executable changed")
            }
            let mut children = String::new();
            for thread in fs::read_dir(format!("/proc/{}/task", self.pid))? {
                if let Ok(text) = fs::read_to_string(thread?.path().join("children")) {
                    children.push_str(&text);
                    children.push(' ');
                }
            }
            let mut ids = vec![self.pid];
            ids.extend(
                children
                    .split_whitespace()
                    .filter_map(|v| v.parse::<u32>().ok()),
            );
            ids.sort_unstable();
            ids.dedup();
            let mut rss = 0;
            let mut swap = 0;
            for pid in ids {
                let s = read(pid)?;
                let executable = fs::canonicalize(format!("/proc/{pid}/exe"))?;
                let ours = executable == self.executable
                    || self.managed_python.as_ref().is_some_and(|(python, args)| {
                        executable == *python
                            && fs::read(format!("/proc/{pid}/cmdline"))
                                .ok()
                                .is_some_and(|bytes| {
                                    bytes
                                        .split(|b| *b == 0)
                                        .filter(|s| !s.is_empty())
                                        .eq(args.iter().map(Vec::as_slice))
                                })
                    });
                if pid != self.pid && (s.parent != self.pid || !ours) {
                    bail!("unverified child process resource scope")
                }
                let t = self.processes.entry(pid).or_insert(Tracked {
                    start: s.start,
                    baseline: s.ticks,
                    last: s.ticks,
                    hwm: s.hwm,
                });
                if t.start != s.start {
                    bail!("worker PID was reused")
                }
                t.last = s.ticks;
                t.hwm = t.hwm.max(s.hwm);
                rss += s.rss;
                swap += s.swap;
            }
            Ok((rss, swap))
        })();
        match outcome {
            Ok((rss, swap)) => {
                self.samples += 1;
                self.rss = self.rss.max(rss);
                self.swap = self.swap.max(swap);
            }
            Err(e) => {
                if self.errors.len() < 16 {
                    self.errors.push(e.to_string());
                }
            }
        }
    }
    pub fn finish(mut self) -> Value {
        self.sample();
        json!({"status":if self.samples==0 {"unknown"} else if self.errors.is_empty() {"observed"} else {"partial"},"scope":"service and direct owned Rust or managed Python workers; verified by PID start time, executable and fixed worker arguments; sampled at request boundaries", "sampled_peak_rss_sum_bytes":self.rss,"sampled_peak_swap_sum_bytes":self.swap,"sum_process_lifetime_vmhwm_bytes":self.processes.values().map(|p|p.hwm).sum::<u64>(),"observed_cpu_ms":self.processes.values().map(|p|p.last.saturating_sub(p.baseline)).sum::<u64>() as f64*1000.0/self.ticks_per_second as f64,"successful_samples":self.samples,"errors":self.errors,"limitation":"RSS sums can count shared pages more than once; VmHWM sums are not a simultaneous or exclusive peak; short-lived children between samples are not captured; CPU includes each process only after its first observation, with clock-tick granularity"})
    }
}
