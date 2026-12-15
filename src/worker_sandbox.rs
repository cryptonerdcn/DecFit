//! OS restrictions for inference processes. Provisioning stays in the parent.
//!
//! On macOS a custom, deny-default Seatbelt policy is applied by a fresh Rust
//! launcher before the worker executable starts. There is no unconfined retry.
use crate::config::IsolationMode;
use anyhow::{Result, ensure};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "worker_sandbox/inference.rs"]
pub mod inference;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::lifetime::{ServiceIdentity, ServiceProcess};
#[cfg(windows)]
mod windows;

pub struct SandboxScope {
    path: PathBuf,
    #[cfg(target_os = "macos")]
    platform: Option<macos::Scope>,
    #[cfg(windows)]
    platform: Option<windows::Scope>,
}
impl SandboxScope {
    fn from_path(path: PathBuf) -> Self {
        Self {
            path,
            #[cfg(target_os = "macos")]
            platform: None,
            #[cfg(windows)]
            platform: None,
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
}
impl Drop for SandboxScope {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(guard) = self.platform.take() {
            if !guard.finish() {
                // Keep owned files if kernel exit is uncertain. The trusted
                // monitor remains alive and continues incarnation-bound cleanup.
                eprintln!(
                    "DecFit worker exit is not confirmed; its private scratch is retained while the trusted monitor continues cleanup."
                );
                return;
            }
        }
        #[cfg(windows)]
        drop(self.platform.take());
        #[cfg(target_os = "linux")]
        linux::cleanup(self.path());
        // Only this parent's random, private scratch directory is removed.
        let _ = crate::safe_fs::remove_owned_dir_all(&self.path);
    }
}

#[derive(Clone, Copy, Default)]
pub struct Access {
    pub listen_port: Option<u16>,
    pub metal: bool,
    pub coreml: bool,
}

pub fn support() -> serde_json::Value {
    #[cfg(target_os = "macos")]
    {
        let qualified = macos::host_qualified();
        let launcher = launcher_available_for_host();
        let lifetime = lifetime_available_for_host();
        let reason = macos_review_reason(qualified, launcher, lifetime);
        json!({"policy":"macos-seatbelt-v2", "mandatory":true,
            "implemented":true, "qualified":qualified,
            "qualified_scope":macos::QUALIFIED_SCOPE,
            "available":reason.is_none(),
            "reason":reason,
            "lifetime_guard":"macos-pid-incarnation-v1",
            "boundary":"selected model/runtime read-only; private scratch writes; restricted exec and networking",
            "limit":"Apple deprecated this custom policy interface; GPU/system IPC remains an OS attack surface"})
    }
    #[cfg(target_os = "linux")]
    {
        json!({"policy":"linux-landlock-seccomp-v1", "mandatory":true,
            "implemented":true,"qualified":false,"available":false,
            "kernel_abi":linux::kernel_abi().ok(),
            "reason":"Native Linux isolation qualification has not passed; deployment is blocked"})
    }
    #[cfg(windows)]
    {
        json!({"policy":"windows-appcontainer-v1", "mandatory":true,
            "implemented":true,"qualified":false,"available":false,
            "reason":"Native Windows isolation qualification has not passed; deployment is blocked"})
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        json!({"policy":"unavailable", "mandatory":true,"available":false,
            "reason":"This build has no qualified OS worker isolation for this platform; inference is refused"})
    }
}

/// The selected policy; lack of enhanced qualification does not block managed mode.
pub fn support_for(mode: IsolationMode) -> serde_json::Value {
    if mode == IsolationMode::Require {
        let mut value = support();
        value["mode"] = json!(mode.as_str());
        return value;
    }
    json!({"mode":mode.as_str(),"policy":"managed-compatibility-v1","mandatory":false,
        "available":true,"qualified":false,
        "boundary":"fixed assets, private files, clean environment, owned service and workers, authenticated loopback TLS",
        "limit":"workers run with current-user runtime permissions; this mode does not provide strong OS isolation against a malicious official runtime"})
}
pub fn require_supported_for(mode: IsolationMode) -> Result<()> {
    if mode == IsolationMode::Require {
        require_supported()?;
    }
    Ok(())
}
pub fn require_confined_for(mode: IsolationMode) -> Result<()> {
    if mode == IsolationMode::Require {
        require_confined()?;
    }
    Ok(())
}

pub fn require_supported() -> Result<()> {
    ensure!(
        cfg!(target_os = "macos"),
        "OS worker isolation is unavailable on this platform; inference is refused"
    );
    #[cfg(target_os = "macos")]
    if let Some(reason) = macos_review_reason(
        macos::host_qualified(),
        launcher_available_for_host(),
        lifetime_available_for_host(),
    ) {
        anyhow::bail!("{reason}");
    }
    Ok(())
}

/// Runs before Tokio or model libraries. The platform launch specification is
/// supplied by the parent, not by a model worker or an editable integrity receipt.
pub fn early_entry() -> Option<Result<()>> {
    let role = std::env::args_os().nth(1)?;
    #[cfg(target_os = "macos")]
    if role == "__macos-worker-guardian" {
        return Some(macos::run_guardian());
    }
    #[cfg(target_os = "macos")]
    if role == "__macos-sandbox-launch" {
        return Some(macos::run_launcher());
    }
    #[cfg(target_os = "linux")]
    if role == "__linux-sandbox-launch" {
        return Some(linux::run_launcher());
    }
    #[cfg(windows)]
    if role == "__windows-sandbox-launch" {
        return Some(windows::run_launcher());
    }
    None
}

/// A managed worker must prove that the OS policy is active before model work.
pub fn require_confined() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        macos::require_confined()?;
    }
    #[cfg(target_os = "linux")]
    {
        linux::require_confined()?;
    }
    #[cfg(windows)]
    {
        windows::require_confined()?;
    }
    Ok(())
}

pub fn review_reason_for_platform(os: &str) -> Option<&'static str> {
    if os != "macos" {
        return Some(
            "OS worker isolation is not qualified for this platform; deployment is blocked",
        );
    }
    #[cfg(target_os = "macos")]
    {
        macos_review_reason(
            macos::host_qualified(),
            launcher_available_for_host(),
            lifetime_available_for_host(),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some(macos_scope_reason())
    }
}

#[cfg(target_os = "macos")]
fn macos_review_reason(qualified: bool, launcher: bool, lifetime: bool) -> Option<&'static str> {
    if !qualified {
        Some(macos::PROCESS_METADATA_REASON)
    } else if !launcher {
        Some(
            "required OS worker isolation launcher is unavailable or already confined; deployment is blocked",
        )
    } else if !lifetime {
        Some("required Mac worker lifetime interface is unavailable; deployment is blocked")
    } else {
        None
    }
}

#[cfg(not(target_os = "macos"))]
fn macos_scope_reason() -> &'static str {
    "Mac worker isolation is qualified only for aarch64 on macOS 27.0 build 26A428; deployment is blocked on this host"
}

fn launcher_available_for_host() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::launcher_available()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

fn lifetime_available_for_host() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::lifetime_available()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Call after setting explicit arguments/environment and before stdin/out/err.
/// Keep the returned scope until the child has stopped.
pub fn wrap(
    command: Command,
    read_paths: &[PathBuf],
    loopback_port: Option<u16>,
) -> Result<(Command, SandboxScope)> {
    wrap_with_access(
        command,
        read_paths,
        Access {
            listen_port: loopback_port,
            ..Access::default()
        },
    )
}

pub fn wrap_for(
    mode: IsolationMode,
    command: Command,
    read_paths: &[PathBuf],
    loopback_port: Option<u16>,
) -> Result<(Command, SandboxScope)> {
    wrap_with_access_for(
        mode,
        command,
        read_paths,
        Access {
            listen_port: loopback_port,
            ..Access::default()
        },
    )
}

pub fn wrap_with_access_for(
    mode: IsolationMode,
    command: Command,
    read_paths: &[PathBuf],
    access: Access,
) -> Result<(Command, SandboxScope)> {
    require_supported_for(mode)?;
    prepare_platform(command, read_paths, access, mode)
}

pub fn wrap_with_access(
    command: Command,
    read_paths: &[PathBuf],
    access: Access,
) -> Result<(Command, SandboxScope)> {
    require_supported()?;
    wrap_platform(command, read_paths, access)
}

fn wrap_platform(
    command: Command,
    read_paths: &[PathBuf],
    access: Access,
) -> Result<(Command, SandboxScope)> {
    prepare_platform(command, read_paths, access, IsolationMode::Require)
}
fn prepare_platform(
    command: Command,
    read_paths: &[PathBuf],
    access: Access,
    mode: IsolationMode,
) -> Result<(Command, SandboxScope)> {
    let scratch = std::env::temp_dir().join(format!(
        "decfit-worker-{}-{}",
        std::process::id(),
        crate::auth::random_token()?
    ));
    crate::safe_fs::create_private_dir_all(&scratch)?;
    #[allow(unused_mut)]
    let mut scope = SandboxScope::from_path(scratch.canonicalize()?);
    let mut wrapped = if mode == IsolationMode::Managed {
        // The provisioner supplies the fixed executable. Managed mode does not
        // apply an OS confinement profile or change the requested device.
        command
    } else {
        #[cfg(target_os = "macos")]
        let wrapped = {
            let (command, guard) = macos::wrap(&command, read_paths, scope.path(), access)?;
            scope.platform = Some(guard);
            command
        };
        #[cfg(target_os = "linux")]
        let wrapped = linux::wrap(&command, read_paths, scope.path(), access)?;
        #[cfg(windows)]
        let wrapped = {
            let (command, guard) = windows::wrap(&command, read_paths, scope.path(), access)?;
            scope.platform = Some(guard);
            command
        };
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        let wrapped = {
            let _ = (read_paths, access);
            command
        };
        wrapped
    };
    wrapped.current_dir(scope.path());
    for name in [
        "HOME",
        "TMPDIR",
        "TMP",
        "TEMP",
        "XDG_CACHE_HOME",
        "HF_HOME",
        "TORCH_HOME",
        "MPLCONFIGDIR",
    ] {
        wrapped.env(name, scope.path());
    }
    #[cfg(target_os = "macos")]
    {
        // Foundation can create an item-replacement directory beside TMPDIR.
        // Keep that sibling inside this worker's already-admitted scratch.
        let temporary = scope.path().join("tmp");
        crate::safe_fs::create_private_dir_all(&temporary)?;
        let mut value = temporary.into_os_string();
        value.push("/");
        for name in ["TMPDIR", "TMP", "TEMP"] {
            wrapped.env(name, &value);
        }
        wrapped.env("CFFIXED_USER_HOME", scope.path());
    }
    Ok((wrapped, scope))
}

/// Check imports before activating a candidate generation. Python startup and
/// package code receive the same OS boundary as inference, with no model grant.
pub async fn check_runtime_import_for(
    mode: IsolationMode,
    python: &Path,
    generation: &Path,
    imports: &str,
    access: Access,
) -> Result<()> {
    let generation = generation.canonicalize()?;
    ensure!(
        python.canonicalize()?.starts_with(&generation),
        "runtime import interpreter is outside its candidate generation"
    );
    let mut command = Command::new(python);
    crate::process_env::apply(&mut command);
    command
        .args(["-c", imports])
        .env("PYTHONDONTWRITEBYTECODE", "1");
    let (command, _scope) = wrap_with_access_for(mode, command, &[generation], access)?;
    let mut command = tokio::process::Command::from(command);
    crate::operation::run_confined(&mut command, "managed runtime import check").await
}
