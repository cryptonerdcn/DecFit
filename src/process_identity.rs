//! Process identity helpers. Saved Unix services use generation-bound handles.
pub(crate) mod connection_owner;
#[cfg(unix)]
mod service;
use anyhow::{Context, Result, bail};
#[cfg(target_os = "linux")]
pub use service::ServiceControl;
#[cfg(unix)]
pub use service::{ServiceIdentity, ServiceProcess};
use std::{io, path::Path};

/// A zombie has exited even though kill(pid, 0) still finds its unreaped PID.
/// If the state query is denied or incomplete, preserve the active-PID guard.
#[cfg(unix)]
pub fn is_active(pid: u32) -> bool {
    if pid == 0 || pid > i32::MAX as u32 {
        return true;
    }
    if unsafe { libc::kill(pid as i32, 0) } != 0
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of_val(&info) as i32;
        let received = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                // XNU includes zombies for BSDINFO only when arg is nonzero.
                1,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        if received == size && info.pbi_pid == pid && info.pbi_status == libc::SZOMB {
            return false;
        }
        if received == 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            // With arg=1 this lookup includes zombies. No record means the PID
            // disappeared after kill(pid, 0), not a denied ownership query.
            return false;
        }
    }
    #[cfg(target_os = "linux")]
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        if stat
            .rsplit_once(") ")
            .and_then(|(_, rest)| rest.split_whitespace().next())
            .is_some_and(|state| state == "Z" || state == "X")
        {
            return false;
        }
    }
    true
}

#[cfg(any(unix, windows))]
pub fn active_arguments(pid: u32) -> Result<Option<Vec<String>>> {
    for attempt in 0..=20 {
        if !is_active(pid) {
            return Ok(None);
        }
        match arguments(pid) {
            Ok(args) => return Ok(Some(args)),
            Err(error) => {
                if !is_active(pid) {
                    return Ok(None);
                }
                // During exit macOS can discard argv before removing the live
                // process record. Retry briefly; a live unreadable PID remains
                // an error and is never eligible for termination or uninstall.
                if cfg!(target_os = "macos")
                    && attempt < 20
                    && error
                        .downcast_ref::<io::Error>()
                        .is_some_and(|e| e.raw_os_error() == Some(libc::EINVAL))
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
                return Err(error);
            }
        }
    }
    unreachable!()
}

pub fn matches(
    args: &[String],
    executable: &Path,
    cache: &Path,
    model: &str,
    port: u16,
    device: &str,
) -> bool {
    let tail = match args.len() {
        13 => 9, // Legacy service launch.
        15 if args[9] == "--isolation" && matches!(args[10].as_str(), "managed" | "require") => 11,
        _ => return false,
    };
    let same_path = |value: &str, expected: &Path| {
        std::fs::canonicalize(value)
            .ok()
            .zip(std::fs::canonicalize(expected).ok())
            .is_some_and(|(actual, expected)| actual == expected)
    };
    same_path(&args[0], executable)
        && args[1] == "--cache-dir"
        && same_path(&args[2], cache)
        && args[3] == "--model"
        && args[4] == model
        && args[5] == "--port"
        && args[6] == port.to_string()
        && args[7] == "--device"
        && args[8] == device
        && args[tail] == "--offline"
        && args[tail + 1] == "serve"
        && args[tail + 2] == "--verified-token"
        && args[tail + 3].len() == 32
        && args[tail + 3].bytes().all(|b| b.is_ascii_hexdigit())
}

#[cfg(target_os = "macos")]
pub fn arguments(pid: u32) -> Result<Vec<String>> {
    // CTL_KERN / KERN_PROCARGS2 includes argc, the executable, padding, argv and env.
    let mut mib = [libc::CTL_KERN, 49, pid as i32];
    let mut bytes = vec![0u8; 1024 * 1024];
    let mut size = bytes.len();
    let result = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            bytes.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error())
            .context("reading managed process arguments via sysctl");
    }
    bytes.truncate(size);
    parse_macos(&bytes)
}

#[cfg(target_os = "macos")]
fn parse_macos(bytes: &[u8]) -> Result<Vec<String>> {
    if bytes.len() < 4 {
        bail!("truncated process argument header");
    }
    let count = i32::from_ne_bytes(bytes[..4].try_into().unwrap());
    if !(1..=4096).contains(&count) {
        bail!("invalid process argument count");
    }
    let executable_end = bytes[4..]
        .iter()
        .position(|b| *b == 0)
        .context("missing executable terminator")?
        + 4;
    let mut cursor = executable_end + 1;
    while bytes.get(cursor) == Some(&0) {
        cursor += 1;
    }
    let mut args = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let end = bytes
            .get(cursor..)
            .context("truncated process arguments")?
            .iter()
            .position(|b| *b == 0)
            .context("missing argument terminator")?
            + cursor;
        args.push(
            String::from_utf8(bytes[cursor..end].to_vec()).context("non UTF-8 process argument")?,
        );
        cursor = end + 1;
    }
    Ok(args)
}

#[cfg(target_os = "linux")]
pub fn arguments(pid: u32) -> Result<Vec<String>> {
    std::fs::read(format!("/proc/{pid}/cmdline"))?
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8(s.to_vec()).map_err(Into::into))
        .collect()
}

#[cfg(windows)]
pub fn is_active(pid: u32) -> bool {
    crate::platform::windows_process::is_active(pid)
}

#[cfg(windows)]
pub fn arguments(pid: u32) -> Result<Vec<String>> {
    crate::platform::windows_process::arguments(pid)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub fn arguments(_pid: u32) -> Result<Vec<String>> {
    bail!("process ownership is not implemented on this platform")
}
