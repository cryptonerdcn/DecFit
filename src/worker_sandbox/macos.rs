//! macOS custom Seatbelt policy; a fresh trusted Rust launcher applies it.
use super::Access;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::{CStr, CString},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};
#[path = "macos_lifetime.rs"]
pub(crate) mod lifetime;
pub(super) use lifetime::Scope;
pub(super) fn lifetime_available() -> bool {
    lifetime::available()
}
pub(super) const PROCESS_METADATA_IMPLEMENTATION_REVIEWED: bool = true;
pub(super) const QUALIFIED_SCOPE: &str = "aarch64; macOS 27.0; OS build 26A428; local policy/descriptor/lifetime checks; model acceptance is separate";
pub(super) const PROCESS_METADATA_REASON: &str = "Mac worker process-metadata policy is qualified only for aarch64 on macOS 27.0 build 26A428; this host is outside that scope or its OS version cannot be read; deployment is blocked";

fn qualified_host_values(arch: &str, version: Option<&str>, build: Option<&str>) -> bool {
    PROCESS_METADATA_IMPLEMENTATION_REVIEWED
        && arch == "aarch64"
        && version == Some("27.0")
        && build == Some("26A428")
}

enum OsVersionField {
    ProductVersion,
    Build,
}
fn read_os_version(field: OsVersionField) -> Result<String> {
    // Only these two public OS identifiers are read. This helper accepts no
    // user-supplied sysctl name, PID, hostname or process-data selector.
    let name = match field {
        OsVersionField::ProductVersion => c"kern.osproductversion",
        OsVersionField::Build => c"kern.osversion",
    };
    let mut bytes = [0u8; 128];
    let mut size = bytes.len();
    ensure!(
        unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                bytes.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        } == 0,
        "cannot read the public Mac OS qualification identifier"
    );
    ensure!(
        (2..=bytes.len()).contains(&size),
        "invalid Mac OS qualification identifier length"
    );
    let value = CStr::from_bytes_with_nul(&bytes[..size])
        .context("invalid Mac OS qualification identifier")?;
    let value = value.to_str()?;
    ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.'),
        "invalid Mac OS qualification identifier characters"
    );
    Ok(value.to_owned())
}
pub(super) fn host_qualified() -> bool {
    let version = read_os_version(OsVersionField::ProductVersion).ok();
    let build = read_os_version(OsVersionField::Build).ok();
    qualified_host_values(std::env::consts::ARCH, version.as_deref(), build.as_deref())
}
fn require_host_qualification() -> Result<()> {
    ensure!(host_qualified(), "{PROCESS_METADATA_REASON}");
    Ok(())
}

type InitFn = unsafe extern "C" fn(*const libc::c_char, u64, *mut *mut libc::c_char) -> libc::c_int;
type FreeFn = unsafe extern "C" fn(*mut libc::c_char);
struct SandboxApi {
    init: InitFn,
    free_error: FreeFn,
}
fn sandbox_api() -> Option<&'static SandboxApi> {
    static API: OnceLock<Option<SandboxApi>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        // The fixed install name is in the Apple SDK. Keep the loaded image
        // alive; function pointers must remain valid through policy setup.
        let library = libc::dlopen(
            c"/usr/lib/libsandbox.1.dylib".as_ptr(),
            libc::RTLD_LAZY | libc::RTLD_LOCAL,
        );
        if library.is_null() {
            return None;
        }
        let init = libc::dlsym(library, c"sandbox_init".as_ptr());
        let free = libc::dlsym(library, c"sandbox_free_error".as_ptr());
        if init.is_null() || free.is_null() {
            return None;
        }
        Some(SandboxApi {
            init: std::mem::transmute::<*mut libc::c_void, InitFn>(init),
            free_error: std::mem::transmute::<*mut libc::c_void, FreeFn>(free),
        })
    })
    .as_ref()
}

fn require_unconfined() -> Result<()> {
    #[link(name = "sandbox")]
    unsafe extern "C" {
        fn sandbox_check(
            pid: libc::pid_t,
            operation: *const libc::c_char,
            flags: libc::c_int,
            ...
        ) -> libc::c_int;
    }
    ensure!(
        unsafe { sandbox_check(libc::getpid(), std::ptr::null(), 0) } == 0,
        "the trusted Mac launcher cannot run inside an existing sandbox"
    );
    Ok(())
}
pub(super) fn launcher_available() -> bool {
    sandbox_api().is_some() && require_unconfined().is_ok()
}

pub(super) fn run_guardian() -> Result<()> {
    require_host_qualification()?;
    #[link(name = "sandbox")]
    unsafe extern "C" {
        fn sandbox_check(
            pid: libc::pid_t,
            operation: *const libc::c_char,
            flags: libc::c_int,
            ...
        ) -> libc::c_int;
    }
    // This role is a trusted parent-side control process, never a service that
    // an already-confined worker can invoke after re-executing this same CLI.
    ensure!(
        unsafe { sandbox_check(libc::getpid(), std::ptr::null(), 0) } == 0,
        "the lifetime guard cannot run from an isolated worker"
    );
    ensure!(
        unsafe { libc::getpgrp() } == unsafe { libc::getpid() },
        "the lifetime guard requires its separate owned process group"
    );
    lifetime::run_guardian()
}

/// An internal worker entry is not a public unsandboxed inference fallback.
pub fn require_confined() -> Result<()> {
    require_resource_policy()?;
    require_host_qualification()?;
    Ok(())
}

/// Check the active resource policy independently of host qualification.
fn require_resource_policy() -> Result<()> {
    #[link(name = "sandbox")]
    unsafe extern "C" {
        fn sandbox_check(
            pid: libc::pid_t,
            operation: *const libc::c_char,
            flags: libc::c_int,
            ...
        ) -> libc::c_int;
        static SANDBOX_CHECK_NO_REPORT: libc::c_int;
    }
    let pid = unsafe { libc::getpid() };
    let active = unsafe { sandbox_check(pid, std::ptr::null(), 0) };
    ensure!(
        active == 1 && std::env::var("DECFIT_WORKER_SANDBOX").as_deref() == Ok("macos-seatbelt-v2"),
        "this internal worker requires the managed OS isolation launcher"
    );
    // This query checks the kernel policy, not DAC or a self-reported marker.
    // Existing fixed OS paths avoid treating a nonexistent path as a denial.
    let quiet = unsafe { SANDBOX_CHECK_NO_REPORT };
    for operation in [c"file-read-data", c"file-write-data"] {
        ensure!(
            unsafe {
                sandbox_check(
                    pid,
                    operation.as_ptr(),
                    quiet | 1,
                    c"/private/etc/hosts".as_ptr(),
                )
            } == 1,
            "worker file policy is not restricted"
        );
    }
    for operation in [c"network-outbound", c"process-fork"] {
        ensure!(
            unsafe { sandbox_check(pid, operation.as_ptr(), quiet) } == 1,
            "worker network/process policy is not restricted"
        );
    }
    // Authorization queries only: these request no process payload or sysctl
    // data. Do not replace them with argument/environment read probes.
    for operation in [
        c"process-info-dirtycontrol",
        c"process-info-ledger",
        c"process-info-listpids",
        c"process-info-pidfdinfo",
        c"process-info-pidfileportinfo",
        c"process-info-pidinfo",
        c"process-info-rusage",
        c"process-info-setcontrol",
    ] {
        let result = unsafe { sandbox_check(pid, operation.as_ptr(), quiet) };
        ensure!(
            result == 1,
            "worker process-information authorization query failed: {operation:?}: {result}"
        );
    }
    Ok(())
}

/// This role starts in a new synchronous Rust process, before Tokio or any
/// model runtime. Formal entries require the exact reviewed host scope.
pub fn run_launcher() -> Result<()> {
    require_host_qualification()?;
    require_unconfined()?;
    let api = sandbox_api().context("required Mac sandbox interface is unavailable")?;
    let mut args = std::env::args_os().skip(2);
    let scratch = PathBuf::from(
        args.next()
            .context("sandbox launcher has no lifetime scratch")?,
    );
    let nonce = args
        .next()
        .context("sandbox launcher has no lifetime nonce")?;
    let policy = CString::new(
        args.next()
            .context("sandbox launcher has no policy")?
            .to_str()
            .context("sandbox policy is not UTF-8")?,
    )?;
    lifetime::join_launcher(&scratch, nonce.to_str().context("invalid lifetime nonce")?)?;
    apply_and_scrub(&policy, api)?;
    let program = args.next().context("sandbox launcher has no executable")?;
    let mut command = Command::new(program);
    command.args(args);
    use std::os::unix::process::CommandExt;
    Err(command.exec()).context("executing the OS-isolated worker")
}

const FD_BOUND: libc::rlim_t = 1 << 20;
fn fd_limit() -> Result<libc::rlimit> {
    let mut value = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    ensure!(
        unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut value) } == 0,
        "cannot read the trusted worker descriptor limit"
    );
    Ok(value)
}

/// Resolve the API before this function. Full process inspection is used only
/// before policy setup. A bounded complete close follows the SPI call so it
/// cannot leave a newly opened descriptor for the model executable.
fn apply_and_scrub(policy: &CStr, api: &SandboxApi) -> Result<()> {
    require_unconfined()?;
    close_inherited_descriptors()?;
    let before = fd_limit()?;
    let bound = before.rlim_cur.min(FD_BOUND);
    ensure!(bound >= 3, "worker descriptor limit is too small");
    let limit = libc::rlimit {
        rlim_cur: bound,
        rlim_max: bound,
    };
    ensure!(
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } == 0,
        "cannot bound trusted worker descriptor cleanup"
    );
    let bounded = fd_limit()?;
    ensure!(
        bounded.rlim_cur == bound && bounded.rlim_max == bound,
        "worker descriptor limit was not applied"
    );
    let mut error = std::ptr::null_mut();
    let status = unsafe { (api.init)(policy.as_ptr(), 0, &mut error) };
    if !error.is_null() {
        unsafe { (api.free_error)(error) };
    }
    ensure!(
        status == 0,
        "applying the restrictive Mac worker policy failed"
    );
    let after = fd_limit()?;
    ensure!(
        after.rlim_cur == bound && after.rlim_max == bound,
        "policy setup changed the worker descriptor bound"
    );
    for fd in 3..bound as libc::c_int {
        loop {
            if unsafe { libc::close(fd) } == 0 {
                break;
            }
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EBADF) => break,
                Some(libc::EINTR) => continue,
                _ => anyhow::bail!("cannot remove a policy-setup descriptor"),
            }
        }
    }
    require_resource_policy()
}

/// File descriptors carry access that a later pathname policy cannot revoke.
/// Run only in the trusted, single-threaded early launcher, before constructing
/// Tokio or loading a third-party runtime. The worker protocol uses only 0..=2.
fn close_inherited_descriptors() -> Result<()> {
    for fd in open_descriptors()? {
        if fd >= 3 {
            // No other thread can open or reuse this descriptor here. Recheck
            // the complete table below, including descriptors above RLIMIT_NOFILE.
            unsafe { libc::close(fd) };
        }
    }
    ensure!(
        open_descriptors()?.into_iter().all(|fd| fd < 3),
        "cannot close inherited worker descriptors"
    );
    Ok(())
}

fn open_descriptors() -> Result<Vec<libc::c_int>> {
    let pid = unsafe { libc::getpid() };
    let required =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    ensure!(required > 0, "cannot size the worker descriptor table");
    let entry = std::mem::size_of::<libc::proc_fdinfo>();
    // Leave space for OS startup descriptors. A full or malformed result is
    // refused, rather than trusting a truncated list. There is no fd-opening
    // application thread in this launcher.
    let count = (required as usize).div_ceil(entry) + 32;
    ensure!(count <= 1_048_576, "worker descriptor table is too large");
    let mut entries = vec![
        libc::proc_fdinfo {
            proc_fd: -1,
            proc_fdtype: 0
        };
        count
    ];
    let bytes = entries.len() * entry;
    let received = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            entries.as_mut_ptr().cast(),
            bytes as libc::c_int,
        )
    };
    ensure!(
        received > 0 && (received as usize) < bytes && (received as usize) % entry == 0,
        "cannot read the complete worker descriptor table"
    );
    entries.truncate(received as usize / entry);
    Ok(entries.into_iter().map(|entry| entry.proc_fd).collect())
}

pub(super) fn quoted(path: &Path) -> Result<String> {
    let value = path.to_str().context("sandbox paths must be UTF-8")?;
    ensure!(
        !value.chars().any(|c| c.is_control()),
        "sandbox path contains a control character"
    );
    Ok(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

// Only OS metadata and hardware capability data needed by the fixed runtimes.
// uname needs hostname as well as OS type/version; do not log its value.
// Exact names are deliberate: kern.procargs2 and kern.proc.* can disclose a
// different process's arguments/environment despite process-info (target self).
// Do not replace this list with an unfiltered grant or a namespace prefix.
const READABLE_SYSCTLS: &[&str] = &[
    "kern.ostype",
    "kern.hostname",
    "kern.version",
    "kern.osrelease",
    "kern.osversion",
    "kern.osproductversion",
    "hw.activecpu",
    "hw.cacheconfig",
    "hw.cpufamily",
    "hw.cpusubfamily",
    "hw.cpufrequency",
    "hw.logicalcpu",
    "hw.logicalcpu_max",
    "hw.machine",
    "hw.memsize",
    "hw.model",
    "hw.ncpu",
    "hw.nperflevels",
    "hw.packages",
    "hw.pagesize",
    "hw.pagesize_compat",
    "hw.physicalcpu",
    "hw.physicalcpu_max",
    "hw.perflevel0.physicalcpu",
    "hw.perflevel0.name",
    "hw.perflevel1.name",
    "machdep.cpu.brand_string",
    "machdep.cpu.vendor",
    "hw.optional.AdvSIMD",
    "hw.optional.arm.caps",
    "hw.optional.arm.FEAT_AES",
    "hw.optional.arm.FEAT_BF16",
    "hw.optional.arm.FEAT_DIT",
    "hw.optional.arm.FEAT_DotProd",
    "hw.optional.arm.FEAT_FCMA",
    "hw.optional.arm.FEAT_FHM",
    "hw.optional.arm.FEAT_FP16",
    "hw.optional.arm.FEAT_I8MM",
    "hw.optional.arm.FEAT_JSCVT",
    "hw.optional.arm.FEAT_LSE",
    "hw.optional.arm.FEAT_RDM",
    "hw.optional.arm.FEAT_SHA512",
    "hw.optional.arm.FEAT_SME",
    "hw.optional.arm.FEAT_SME2",
    "hw.optional.arm.FEAT_SME2p1",
    "hw.optional.arm.FEAT_SME_B16B16",
    "hw.optional.arm.FEAT_SME_F16F16",
    "hw.optional.arm.SME_BI32I32",
    "hw.optional.arm.SME_I16I32",
    "hw.optional.arm.sme_max_svl_b",
    "hw.optional.armv8_2_fhm",
    "hw.optional.armv8_2_sha3",
    "hw.optional.armv8_2_sha512",
    "hw.optional.armv8_crc32",
];

pub(super) fn profile(
    program: &Path,
    read_paths: &[PathBuf],
    scratch: &Path,
    access: Access,
) -> Result<String> {
    let mut policy = String::from("(version 1)\n(deny default)\n");
    // Metadata is needed for path traversal and dynamic-loader probes. It does
    // not grant file contents or directory enumeration below those paths.
    policy.push_str("(allow file-read-metadata)\n(allow file-read* (literal \"/\") (subpath \"/System\") (subpath \"/usr/lib\") (subpath \"/usr/share\") (subpath \"/Library/Apple/System/Library\") (subpath \"/private/var/db/dyld\") (subpath \"/private/var/db/timezone\") (literal \"/private/etc/localtime\") (literal \"/dev/null\") (literal \"/dev/random\") (literal \"/dev/urandom\"))\n");
    policy.push_str("(allow file-map-executable)\n(deny process-info*)\n(deny sysctl-read)\n");
    policy.push_str("(allow sysctl-read (sysctl-name");
    for name in READABLE_SYSCTLS {
        policy.push_str(&format!(" \"{name}\""));
    }
    policy.push_str("))\n");
    policy.push_str("(allow mach-lookup (global-name \"com.apple.cfprefsd.daemon\") (global-name \"com.apple.cfprefsd.agent\"))\n");
    let launcher = std::env::current_exe()?.canonicalize()?;
    policy.push_str(&format!("(allow file-read* (literal {}) (literal {}))\n(allow process-exec (literal {}) (literal {}))\n",quoted(program)?,quoted(&launcher)?,quoted(program)?,quoted(&launcher)?));
    for path in read_paths {
        let path = path
            .canonicalize()
            .with_context(|| format!("sandbox input is missing: {}", path.display()))?;
        // The caller supplies selected assets, never a user home or the full
        // cache. A root directory cannot be admitted as an input.
        ensure!(
            path.parent().is_some(),
            "sandbox input cannot be the filesystem root"
        );
        let rule = if path.is_dir() { "subpath" } else { "literal" };
        policy.push_str(&format!("(allow file-read* ({rule} {}))\n", quoted(&path)?));
    }
    policy.push_str(&format!(
        "(allow file-read* file-write* (subpath {}))\n",
        quoted(scratch)?
    ));
    policy.push_str("(allow file-write* (literal \"/dev/null\"))\n");
    if let Some(port) = access.listen_port {
        ensure!(port != 0, "sandbox listener port cannot be zero");
        policy.push_str(&format!(
            "(allow network-inbound network-bind (local ip \"localhost:{port}\"))\n"
        ));
    }
    if access.metal {
        policy.push_str("(allow mach-lookup (global-name \"com.apple.MTLCompilerService\") (global-name \"com.apple.MTLCompilerService.shared\") (global-name \"com.apple.cvmsServ\"))\n(allow iokit-open (iokit-user-client-class \"AGXDeviceUserClient\") (iokit-user-client-class \"AGXCommandQueue\") (iokit-user-client-class \"IOSurfaceRootUserClient\") (iokit-user-client-class \"IOAccelerator\"))\n");
    }
    if access.coreml {
        policy.push_str("(allow mach-lookup (global-name \"com.apple.CoreMLModelLoadingService\") (global-name \"com.apple.CoreMLModelLoadingService.system\") (global-name \"com.apple.modelcatalogd\"))\n");
    }
    Ok(policy)
}

pub fn wrap(
    command: &Command,
    read_paths: &[PathBuf],
    scratch: &Path,
    access: Access,
) -> Result<(Command, Scope)> {
    let program = PathBuf::from(command.get_program())
        .canonicalize()
        .context("sandbox executable is missing")?;
    ensure!(program.is_file(), "sandbox executable is not a file");
    let policy = profile(&program, read_paths, scratch, access)?;
    let guard = Scope::start(scratch)?;
    let mut wrapped = Command::new(std::env::current_exe()?);
    crate::process_env::apply(&mut wrapped);
    for (name, value) in command.get_envs() {
        if let Some(value) = value {
            wrapped.env(name, value);
        } else {
            wrapped.env_remove(name);
        }
    }
    // Runtime configuration follows the same trusted mode as the OS grants.
    // Copying a caller's explicit environment must not override that mode.
    configure_native_devices(&mut wrapped, access);
    // Preserve the invocation path: CPython uses the venv executable path to
    // locate its selected site-packages even when it is a sealed symlink.
    wrapped
        .arg("__macos-sandbox-launch")
        .arg(scratch)
        .arg(&guard.nonce)
        .arg(policy)
        .arg(command.get_program())
        .args(command.get_args());
    wrapped.env("DECFIT_WORKER_SANDBOX", "macos-seatbelt-v2");
    Ok((wrapped, guard))
}

fn configure_native_devices(command: &mut Command, access: Access) {
    command.env("GGML_METAL_DEVICES", if access.metal { "1" } else { "0" });
}
