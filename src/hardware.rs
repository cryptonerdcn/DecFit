use std::path::Path;
use std::process::Command;

use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
pub struct Hardware {
    pub os: &'static str,
    pub arch: &'static str,
    pub os_version: Option<String>,
    pub host_fingerprint: Option<String>,
    pub chip: String,
    pub memory_gib: Option<u64>,
    pub disk_free_gib: Option<u64>,
    pub accelerator: String,
    pub apple_clang_available: Option<bool>,
    pub decider_bundle_error: Option<String>,
    pub onnx_runtime_error: Option<String>,
    pub native_runtime_error: Option<String>,
    pub gpu_devices: Vec<Value>,
}

impl Hardware {
    pub fn is_apple_silicon(&self) -> bool {
        self.os == "macos" && self.arch == "aarch64"
    }
    pub fn is_linux_x64(&self) -> bool {
        self.os == "linux" && self.arch == "x86_64"
    }
    pub fn is_windows_x64(&self) -> bool {
        self.os == "windows" && self.arch == "x86_64"
    }
}

/// A current OS observation. Available memory is not a model's measured peak.
/// This is separate from Hardware so a changing memory load does not change
/// the host identity used to validate benchmark and task evidence.
pub fn memory_snapshot() -> Value {
    #[cfg(target_os = "linux")]
    {
        let mut snapshot = std::fs::read_to_string("/proc/meminfo")
            .map(|text| linux_memory_snapshot(&text))
            .unwrap_or_else(|e| serde_json::json!({"status":"unknown","source":"/proc/meminfo","reason":e.to_string(),"available_bytes":null,"memory_pressure":null}));
        snapshot["pressure_stall_information"] = std::fs::read_to_string("/proc/pressure/memory")
            .ok()
            .map(|text| linux_pressure(&text))
            .unwrap_or(Value::Null);
        return snapshot;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut info: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        info.dwLength = std::mem::size_of_val(&info) as u32;
        if unsafe { GlobalMemoryStatusEx(&mut info) } == 0 {
            return serde_json::json!({"status":"unknown","source":"GlobalMemoryStatusEx","reason":std::io::Error::last_os_error().to_string(),"available_bytes":null,"memory_pressure":null});
        }
        return serde_json::json!({"status":"observed","source":"GlobalMemoryStatusEx","available_bytes":info.ullAvailPhys,"total_bytes":info.ullTotalPhys,"memory_load_percent":info.dwMemoryLoad,"memory_pressure":null,"availability_kind":"OS estimate of available physical memory","scope":"whole host at plan time; changes with other workloads; not exclusive model memory or an allocation guarantee"});
    }
    #[cfg(target_os = "macos")]
    {
        let mut stats: libc::vm_statistics64 = unsafe { std::mem::zeroed() };
        let mut count = libc::HOST_VM_INFO64_COUNT;
        #[allow(deprecated)]
        let host = unsafe { libc::mach_host_self() };
        #[allow(deprecated)]
        let status = unsafe {
            libc::host_statistics64(
                host,
                libc::HOST_VM_INFO64,
                (&mut stats as *mut libc::vm_statistics64).cast(),
                &mut count,
            )
        };
        unsafe extern "C" {
            fn mach_port_deallocate(task: u32, name: u32) -> i32;
        }
        #[allow(deprecated)]
        unsafe {
            mach_port_deallocate(libc::mach_task_self(), host)
        };
        if status != 0 {
            return serde_json::json!({"status":"unknown","source":"host_statistics64","reason":format!("Mach status {status}"),"available_bytes":null,"memory_pressure":null});
        }
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page <= 0 {
            return serde_json::json!({"status":"unknown","source":"host_statistics64","reason":"page size unavailable","available_bytes":null,"memory_pressure":null});
        }
        let page = page as u64;
        let free = stats.free_count as u64 * page;
        let inactive = stats.inactive_count as u64 * page;
        let mut pressure = 0u32;
        let mut len = std::mem::size_of_val(&pressure);
        let pressure = if unsafe {
            libc::sysctlbyname(
                c"kern.memorystatus_vm_pressure_level".as_ptr(),
                (&mut pressure as *mut u32).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        } == 0
            && len == 4
        {
            Some(pressure)
        } else {
            None
        };
        return serde_json::json!({"status":"observed","source":"host_statistics64 HOST_VM_INFO64","available_bytes":free.saturating_add(inactive),"free_bytes":free,"inactive_bytes":inactive,"compressed_page_bytes":stats.compressor_page_count as u64 * page,"purgeable_bytes":stats.purgeable_count as u64 * page,"memory_pressure":pressure.map(|level|serde_json::json!({"source":"kern.memorystatus_vm_pressure_level","raw_level":level,"classification":null})),"availability_kind":"free plus inactive page estimate; not Linux MemAvailable and not an OS allocation promise","scope":"whole host at plan time; inactive pages can require reclamation; compressed/GPU memory is not a model peak"});
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    serde_json::json!({"status":"unknown","source":"unsupported platform","available_bytes":null,"memory_pressure":null})
}

#[cfg(target_os = "linux")]
fn linux_memory_snapshot(text: &str) -> Value {
    let number = |name: &str| -> Option<u64> {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        let mut fields = line.split_whitespace();
        let value = fields.next()?.parse::<u64>().ok()?;
        (fields.next()? == "kB")
            .then(|| value.checked_mul(1024))
            .flatten()
    };
    let available = number("MemAvailable:");
    let swap_used = number("SwapTotal:")
        .zip(number("SwapFree:"))
        .map(|(total, free)| total.saturating_sub(free));
    serde_json::json!({"status":if available.is_some(){"observed"}else{"unknown"},"source":"/proc/meminfo","available_bytes":available,"total_bytes":number("MemTotal:"),"swap_used_bytes":swap_used,"memory_pressure":null,"availability_kind":"Linux MemAvailable kernel estimate","scope":"whole host at plan time; swap use may belong to other applications; not a model peak or allocation guarantee"})
}

#[cfg(target_os = "linux")]
fn linux_pressure(text: &str) -> Value {
    let entries: serde_json::Map<String, Value> = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let name = fields.next()?;
            if !matches!(name, "some" | "full") {
                return None;
            }
            let values: serde_json::Map<String, Value> = fields
                .filter_map(|field| {
                    let (key, value) = field.split_once('=')?;
                    if key == "total" {
                        Some((
                            "total_stall_microseconds".into(),
                            serde_json::json!(value.parse::<u64>().ok()?),
                        ))
                    } else if matches!(key, "avg10" | "avg60" | "avg300") {
                        let number = value.parse::<f64>().ok()?;
                        number
                            .is_finite()
                            .then(|| (format!("{key}_percent"), serde_json::json!(number)))
                    } else {
                        None
                    }
                })
                .collect();
            Some((name.into(), Value::Object(values)))
        })
        .collect();
    serde_json::json!({"source":"/proc/pressure/memory","values":entries,"scope":"whole-host kernel memory-stall percentages; no invented pressure classification"})
}

pub fn detect(cache_dir: &Path) -> Hardware {
    let mut result = Hardware {
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
        os_version: None,
        host_fingerprint: None,
        chip: "unknown".to_owned(),
        memory_gib: None,
        disk_free_gib: None,
        accelerator: "unknown".to_owned(),
        apple_clang_available: None,
        // Decider now shares the fixed native distribution, not the old wheel.
        decider_bundle_error: None,
        onnx_runtime_error: crate::runtime::onnx::OnnxRuntimeManager::new()
            .and_then(|manager| manager.check_presence())
            .err()
            .map(|e| e.to_string()),
        native_runtime_error: {
            #[cfg(windows)]
            {
                crate::runtime::windows::bundle()
                    .err()
                    .map(|e| format!("{e:#}"))
            }
            #[cfg(not(windows))]
            {
                None
            }
        },
        gpu_devices: Vec::new(),
    };
    if result.is_apple_silicon() {
        result.os_version = Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
        // Cache evidence belongs to this physical host. Never expose the raw UUID.
        result.host_fingerprint = Command::new("ioreg")
            .args(["-rd1", "-c", "IOPlatformExpertDevice"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                use sha2::{Digest, Sha256};
                String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .find(|l| l.contains("\"IOPlatformUUID\""))
                    .and_then(|l| l.split('=').nth(1))
                    .map(|id| hex::encode(Sha256::digest(id.trim().as_bytes())))
            });
        let fast = Command::new("sysctl")
            .args(["-n", "machdep.cpu.brand_string", "hw.memsize"])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| parse_mac_sysctl(&String::from_utf8_lossy(&output.stdout)));
        if let Some((chip, memory_gib)) = fast {
            result.chip = chip;
            result.memory_gib = Some(memory_gib);
        } else if let Ok(output) = Command::new("system_profiler")
            .args(["SPHardwareDataType", "-json"])
            .output()
        {
            if let Ok(value) = serde_json::from_slice::<Value>(&output.stdout) {
                if let Some(item) = value["SPHardwareDataType"]
                    .as_array()
                    .and_then(|a| a.first())
                {
                    if let Some(chip) = item["chip_type"].as_str() {
                        result.chip = chip.to_owned();
                    }
                    if let Some(memory) = item["physical_memory"].as_str() {
                        result.memory_gib = memory
                            .split_whitespace()
                            .next()
                            .and_then(|s| s.parse().ok());
                    }
                }
            }
        }
        result.accelerator =
            "Apple Metal available; DecFit supports CPU and verified Metal offload".to_owned();
        // Installation consumes precompiled assets; compiler discovery is no longer a gate.
    } else if cfg!(windows) {
        #[cfg(windows)]
        {
            use crate::platform::windows;
            result.os_version = windows::os_version().ok();
            result.chip = windows::registry_string(
                "HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0",
                "ProcessorNameString",
            )
            .unwrap_or_else(|_| "unknown".into());
            result.memory_gib = windows::memory_gib().ok();
            result.host_fingerprint =
                windows::registry_string("SOFTWARE\\Microsoft\\Cryptography", "MachineGuid")
                    .ok()
                    .map(|value| {
                        use sha2::{Digest, Sha256};
                        hex::encode(Sha256::digest(value.as_bytes()))
                    });
            result.accelerator = "CPU detected; GPU inference must be verified separately".into();
            if let Ok(gpus) = windows::nvidia_gpus() {
                result.accelerator = gpus
                    .iter()
                    .map(|g| {
                        format!(
                            "{} / {:.1} GiB VRAM / driver {}; CUDA inference checked at deployment",
                            g.name,
                            g.total_vram_bytes as f64 / 1073741824.0,
                            g.driver
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                result.gpu_devices = gpus
                    .into_iter()
                    .filter_map(|g| serde_json::to_value(g).ok())
                    .collect();
            }
        }
    } else if result.is_linux_x64() {
        #[cfg(target_os = "linux")]
        {
            result.os_version = std::fs::read_to_string("/etc/os-release")
                .ok()
                .and_then(|s| {
                    s.lines().find_map(|l| {
                        l.strip_prefix("PRETTY_NAME=")
                            .map(|v| v.trim_matches('"').to_owned())
                    })
                });
            result.chip = std::fs::read_to_string("/proc/cpuinfo")
                .ok()
                .and_then(|s| {
                    s.lines().find_map(|l| {
                        l.strip_prefix("model name")
                            .and_then(|v| v.split_once(':'))
                            .map(|(_, v)| v.trim().to_owned())
                    })
                })
                .unwrap_or_else(|| "unknown".into());
            result.memory_gib = std::fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|s| {
                    s.lines().find_map(|l| {
                        l.strip_prefix("MemTotal:")
                            .and_then(|v| v.split_whitespace().next())
                            .and_then(|v| v.parse::<u64>().ok())
                    })
                })
                .map(|k| k / 1024 / 1024);
            result.host_fingerprint = std::fs::read("/etc/machine-id").ok().map(|id| {
                use sha2::{Digest, Sha256};
                hex::encode(Sha256::digest(id))
            });
            result.accelerator =
                "Linux native CPU; Intel/NVIDIA GPU routes require separate validation".into();
            if let Ok(entries) = std::fs::read_dir("/sys/class/drm") {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if !name
                        .strip_prefix("card")
                        .is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
                    {
                        continue;
                    }
                    let device = entry.path().join("device");
                    let read = |field: &str| {
                        std::fs::read_to_string(device.join(field))
                            .ok()
                            .map(|s| s.trim().to_owned())
                    };
                    result.gpu_devices.push(serde_json::json!({
                        "drm_card": name, "pci_vendor": read("vendor"), "pci_device": read("device"),
                        "driver": std::fs::read_link(device.join("driver")).ok().and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned())),
                        "inference_verified": false, "memory_bytes": null,
                        "scope": "sysfs discovery only; access, backend and GPU inference unverified"
                    }));
                }
            }
            result.native_runtime_error = crate::platform::linux::requirements((2, 34), true)
                .err()
                .map(|e| e.to_string());
        }
    } else {
        result.accelerator =
            "mock: device detection is not implemented on this platform".to_owned();
    }
    let disk_path = cache_dir
        .ancestors()
        .find(|p| p.exists())
        .unwrap_or(Path::new("/"));
    result.disk_free_gib = crate::operation::disk_available(disk_path)
        .ok()
        .map(|bytes| bytes / (1024 * 1024 * 1024));
    result
}

fn parse_mac_sysctl(output: &str) -> Option<(String, u64)> {
    let mut lines = output.lines();
    let chip = lines.next()?.trim();
    let bytes: u64 = lines.next()?.trim().parse().ok()?;
    if chip.is_empty() || bytes == 0 {
        return None;
    }
    Some((chip.to_owned(), bytes / 1024 / 1024 / 1024))
}
