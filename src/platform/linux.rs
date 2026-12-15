//! Linux host requirements for the fixed x86_64 CPU packages.
use anyhow::{Result, bail};
use std::ffi::CStr;

pub fn glibc_version() -> Option<String> {
    #[cfg(target_env = "gnu")]
    {
        Some(
            unsafe { CStr::from_ptr(libc::gnu_get_libc_version()) }
                .to_string_lossy()
                .into_owned(),
        )
    }
    #[cfg(not(target_env = "gnu"))]
    {
        None
    }
}

pub fn requirements(minimum_glibc: (u32, u32), openmp: bool) -> Result<()> {
    if std::env::consts::ARCH != "x86_64" {
        bail!("Linux native CPU currently requires x86_64; other architectures are unverified")
    }
    let version = glibc_version().ok_or_else(|| {
        anyhow::anyhow!("the fixed Linux runtime requires glibc; musl is unverified")
    })?;
    let parts: Vec<u32> = version.split('.').filter_map(|v| v.parse().ok()).collect();
    if parts.len() < 2 || (parts[0], parts[1]) < minimum_glibc {
        bail!(
            "runtime requires glibc {}.{}; detected {version}",
            minimum_glibc.0,
            minimum_glibc.1
        )
    }
    #[cfg(target_arch = "x86_64")]
    if !std::is_x86_feature_detected!("avx2") || !std::is_x86_feature_detected!("fma") {
        bail!(
            "this Linux CPU package requires AVX2 and FMA; other CPU configurations are unverified"
        )
    }
    // System ABI libraries are requirements, not development tools. Fail before model download.
    let cpp = unsafe { libloading::Library::new("libstdc++.so.6") }
        .map_err(|e| anyhow::anyhow!("required system libstdc++.so.6 is unavailable: {e}"))?;
    #[cfg(target_env = "gnu")]
    unsafe {
        let required = if openmp {
            "GLIBCXX_3.4.30"
        } else {
            "GLIBCXX_3.4.22"
        };
        let version = std::ffi::CString::new(required)?;
        let symbol = std::ffi::CString::new(if openmp {
            "_ZNSt18condition_variable4waitERSt11unique_lockISt5mutexE"
        } else {
            "_ZNSt6thread6_StateD2Ev"
        })?;
        let handle = libc::dlopen(
            c"libstdc++.so.6".as_ptr(),
            libc::RTLD_LAZY | libc::RTLD_LOCAL,
        );
        if handle.is_null() {
            bail!("required system C++ runtime could not be opened")
        }
        let found = libc::dlvsym(handle, symbol.as_ptr(), version.as_ptr());
        libc::dlclose(handle);
        if found.is_null() {
            bail!("fixed Linux runtime requires system libstdc++ with {required}")
        }
    }
    if openmp {
        unsafe { libloading::Library::new("libgomp.so.1") }
            .map_err(|e| anyhow::anyhow!("required system libgomp.so.1 is unavailable: {e}"))?;
    }
    drop(cpp);
    Ok(())
}

pub fn threads() -> anyhow::Result<usize> {
    let available = std::thread::available_parallelism()?.get();
    let n = match std::env::var("DECFIT_CPU_THREADS") {
        Ok(v) => v.parse::<usize>()?,
        Err(_) => available.min(4),
    };
    if n == 0 || n > available || n > 32 {
        bail!(
            "DECFIT_CPU_THREADS must be between 1 and {}",
            available.min(32)
        )
    }
    Ok(n)
}

/// Kernel start ticks distinguish a service from a later process with the same PID.
pub fn process_start(pid: u32) -> Result<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
    let (_, rest) = stat
        .rsplit_once(") ")
        .ok_or_else(|| anyhow::anyhow!("invalid Linux proc stat"))?;
    Ok(rest
        .split_whitespace()
        .nth(19)
        .ok_or_else(|| anyhow::anyhow!("missing Linux process start time"))?
        .parse()?)
}
