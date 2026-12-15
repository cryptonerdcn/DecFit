//! A small inherited environment for managed tools and model workers.
//!
//! This removes ambient credentials, package-manager configuration and library
//! injection variables. It is not an operating-system sandbox.
use std::ffi::{OsStr, OsString};
use std::process::Command;

fn retained(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false;
    };
    matches!(
        name.to_ascii_uppercase().as_str(),
        "HOME"
            | "USERPROFILE"
            | "LOCALAPPDATA"
            | "APPDATA"
            | "SYSTEMROOT"
            | "WINDIR"
            | "SYSTEMDRIVE"
            | "TEMP"
            | "TMP"
            | "TMPDIR"
            | "LANG"
            | "LC_ALL"
            | "LC_CTYPE"
            | "TZ"
            | "CUDA_VISIBLE_DEVICES"
            | "CUDA_DEVICE_ORDER"
            | "HIP_VISIBLE_DEVICES"
            | "ROCR_VISIBLE_DEVICES"
            | "OMP_NUM_THREADS"
            | "MKL_NUM_THREADS"
            | "OPENBLAS_NUM_THREADS"
            | "VECLIB_MAXIMUM_THREADS"
            | "NUMEXPR_NUM_THREADS"
            | "DECFIT_CPU_THREADS"
    )
}

fn system_path() -> OsString {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot")
            .or_else(|| std::env::var_os("SYSTEMROOT"))
            .unwrap_or_else(|| OsString::from(r"C:\Windows"));
        let root = std::path::PathBuf::from(root);
        std::env::join_paths([
            root.join("System32"),
            root.clone(),
            root.join("System32/Wbem"),
        ])
        .unwrap_or_else(|_| OsString::from(r"C:\Windows\System32;C:\Windows"))
    }
    #[cfg(not(windows))]
    {
        OsString::from("/usr/bin:/bin:/usr/sbin:/sbin")
    }
}

/// Call before setting the tool's explicit, DecFit-controlled variables.
pub fn apply(command: &mut Command) {
    let inherited: Vec<_> = std::env::vars_os()
        .filter(|(name, _)| retained(name))
        .collect();
    command
        .env_clear()
        .envs(inherited)
        .env("PATH", system_path())
        .env("PYTHONNOUSERSITE", "1")
        .env("PYTHONSAFEPATH", "1")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PYTHONIOENCODING", "utf-8")
        // ORT constructs its telemetry object before its C API can disable
        // events. Set the fixed upstream opt-out before any native loading.
        // Do not retain an ambient value or mutate a running process's env.
        .env("ORT_DISABLE_TELEMETRY", "1");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Managed tools create private runtime data even with a shared user umask.
        // Change only the forked child; keep the caller's process mask intact.
        unsafe {
            command.pre_exec(|| {
                libc::umask(0o077);
                Ok(())
            });
        }
    }
}

pub fn apply_tokio(command: &mut tokio::process::Command) {
    apply(command.as_std_mut());
}
