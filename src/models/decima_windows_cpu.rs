//! Optional Windows CPU placement for the dedicated Decima service process.
use serde_json::{Value, json};
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
use std::collections::BTreeSet;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
const PARKED: u8 = 1;

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[derive(Clone, Debug)]
struct Cpu {
    id: u32,
    group: u16,
    logical: u8,
    core: u8,
    class: u8,
    flags: u8,
}
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
#[derive(Debug)]
struct Plan {
    mask: usize,
    class: u8,
    physical: usize,
    logical: usize,
}
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
fn select(cpus: &[Cpu], system: usize) -> Result<Plan, &'static str> {
    let (mut ids, mut logical, mut classes) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut coverage = 0;
    for c in cpus {
        if c.group != 0 || c.logical as u32 >= usize::BITS || c.flags & 0xf0 != 0 {
            return Err("unsupported_cpu_set_record");
        }
        if !ids.insert(c.id) || !logical.insert(c.logical) {
            return Err("duplicate_cpu_set");
        }
        let bit = 1usize << c.logical;
        if bit & system != 0 {
            coverage |= bit;
            classes.insert(c.class);
        }
    }
    if system == 0 || coverage != system || classes.len() < 2 {
        return Err("incomplete_or_homogeneous_topology");
    }
    let class = *classes.last().unwrap();
    let mut mask = 0usize;
    let mut cores = BTreeSet::new();
    for c in cpus {
        let bit = 1usize << c.logical;
        // Parking is a changing power-management state. The mask selects the
        // physical class and leaves parking under OS control. Exclude allocated
        // and real-time CPU sets, including allocations to this process.
        if c.class == class && c.flags & !PARKED == 0 && bit & system != 0 {
            mask |= bit;
            cores.insert(c.core);
        }
    }
    if cores.len() < 8 {
        return Err("fewer_than_eight_available_high_class_cores");
    }
    Ok(Plan {
        mask,
        class,
        physical: cores.len(),
        logical: mask.count_ones() as usize,
    })
}
#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
// The Windows x64 SDK uses this fixed header and a variable record size.
fn parse(raw: &[u8]) -> Result<Vec<Cpu>, &'static str> {
    let mut cpus = Vec::new();
    let mut offset = 0;
    while offset < raw.len() {
        let h = raw
            .get(offset..offset + 8)
            .ok_or("truncated_cpu_set_header")?;
        let size = u32::from_le_bytes(h[..4].try_into().unwrap()) as usize;
        let kind = u32::from_le_bytes(h[4..8].try_into().unwrap());
        let end = offset.checked_add(size).ok_or("cpu_set_size_overflow")?;
        if size < 8 || end > raw.len() {
            return Err("invalid_cpu_set_size");
        }
        if kind != 0 || size < 32 {
            return Err("unsupported_cpu_set_type_or_size");
        }
        let c = &raw[offset..end];
        cpus.push(Cpu {
            id: u32::from_le_bytes(c[8..12].try_into().unwrap()),
            group: u16::from_le_bytes(c[12..14].try_into().unwrap()),
            logical: c[14],
            core: c[15],
            class: c[18],
            flags: c[19],
        });
        offset = end;
    }
    Ok(cpus)
}

pub(crate) struct Placement {
    threads: usize,
    info: Value,
    applied: bool,
}
impl Placement {
    pub(crate) fn untouched(threads: usize, reason: &'static str) -> Self {
        Self {
            threads,
            applied: false,
            info: json!({"status":"not_applied","reason":reason,"set_api_returned_success":false,"effective_threads":threads}),
        }
    }
    pub(crate) fn for_owned_managed_up(default_threads: usize, explicit_threads: bool) -> Self {
        // cpu_threads() was already called: invalid explicit values keep their
        // existing error, while every valid explicit value bypasses all Win APIs.
        if explicit_threads {
            return Self::untouched(default_threads, "explicit_cpu_threads");
        }
        if default_threads != 4 {
            return Self::untouched(default_threads, "default_thread_scope");
        }
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        {
            match native::apply() {
                Ok((original, p)) => Self {
                    threads: 6,
                    applied: true,
                    info: json!({
                        "status": "set_returned_success",
                        "mechanism": "current_process_affinity",
                        "set_api_returned_success": true,
                        "original_mask": format!("0x{original:x}"),
                        "requested_mask": format!("0x{:x}", p.mask),
                        "high_efficiency_class": p.class,
                        "available_high_physical_cores": p.physical,
                        "available_high_logical_processors": p.logical,
                        "effective_threads": 6,
                    }),
                },
                Err(reason) => Self::untouched(default_threads, reason),
            }
        }
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64")))]
        {
            Self::untouched(default_threads, "platform_not_selected")
        }
    }
    pub(crate) fn threads(&self) -> usize {
        self.threads
    }
    pub(crate) fn selected_six(&self) -> bool {
        self.applied
    }
    pub(crate) fn settings(&self) -> Value {
        self.info.clone()
    }
}

#[cfg(all(target_os = "windows", target_arch = "x86_64"))]
mod native {
    use super::*;
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, GetLastError},
        System::{
            SystemInformation::GetSystemCpuSetInformation,
            Threading::{
                GetActiveProcessorGroupCount, GetCurrentProcess, GetPriorityClass,
                GetProcessAffinityMask, GetProcessDefaultCpuSets, GetProcessGroupAffinity,
                REALTIME_PRIORITY_CLASS, SetProcessAffinityMask,
            },
        },
    };
    fn unrestricted_limits() -> Result<(usize, usize), &'static str> {
        unsafe {
            let p = GetCurrentProcess();
            let (mut mask, mut system) = (0, 0);
            if GetProcessAffinityMask(p, &mut mask, &mut system) == 0 {
                return Err("affinity_query_unavailable");
            }
            if mask == 0 || mask != system {
                return Err("existing_process_affinity");
            }
            let mut count = 0;
            let ok = GetProcessDefaultCpuSets(p, std::ptr::null_mut(), 0, &mut count);
            if count != 0 {
                return Err("explicit_process_cpu_sets");
            }
            if ok == 0 {
                return Err("default_cpu_set_query_unavailable");
            }
            Ok((mask, system))
        }
    }
    pub(super) fn apply() -> Result<(usize, Plan), &'static str> {
        unsafe {
            let p = GetCurrentProcess();
            let mut count = 1;
            let mut group = 0;
            if GetActiveProcessorGroupCount() != 1
                || GetProcessGroupAffinity(p, &mut count, &mut group) == 0
                || count != 1
                || group != 0
            {
                return Err("multiple_or_unknown_processor_groups");
            }
            let priority = GetPriorityClass(p);
            if priority == 0 || priority == REALTIME_PRIORITY_CLASS {
                return Err("realtime_or_unknown_priority");
            }
            let original = unrestricted_limits()?;
            let mut size = 0;
            if GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut size, p, 0) != 0
                || GetLastError() != ERROR_INSUFFICIENT_BUFFER
                || size == 0
                || size > 1024 * 1024
            {
                return Err("cpu_set_size_query_failed");
            }
            let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
            let capacity = (buffer.len() * 8) as u32;
            if GetSystemCpuSetInformation(buffer.as_mut_ptr().cast(), capacity, &mut size, p, 0)
                == 0
                || size > capacity
            {
                return Err("cpu_set_query_failed");
            }
            let raw = std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), size as usize);
            let plan = select(&parse(raw)?, original.1)?;
            // Exactly one recheck of existing process policies, then one setter.
            // An external concurrent update is never pursued with retry loops.
            if unrestricted_limits()? != original {
                return Err("process_policy_changed_before_set");
            }
            if SetProcessAffinityMask(GetCurrentProcess(), plan.mask) == 0 {
                return Err("affinity_set_rejected");
            }
            Ok((original.0, plan))
        }
    }
}
