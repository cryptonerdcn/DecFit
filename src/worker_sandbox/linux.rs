//! Landlock and seccomp applied by a trusted single-thread launcher before exec.
//! Native host qualification is separate from source/cross-compilation checks.
use super::Access;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    ffi::CString,
    fs,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::{ffi::OsStrExt, fs::MetadataExt, process::CommandExt},
    },
    path::{Path, PathBuf},
    process::Command,
};

const POLICY: &str = "linux-landlock-seccomp-v1";
const MAX_SPEC: usize = 128 * 1024;
const EXEC: u64 = 1;
const WRITE: u64 = 2;
const READ: u64 = 4;
const DIR: u64 = 8;
const REFER: u64 = 1 << 13;
const TRUNCATE: u64 = 1 << 14;
const IOCTL: u64 = 1 << 15;
const ALL_V3: u64 = (1 << 15) - 1;
const READ_ONLY: u64 = READ | DIR;
const SCRATCH: u64 =
    READ | DIR | WRITE | (1 << 4) | (1 << 5) | (1 << 7) | (1 << 8) | REFER | TRUNCATE;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    schema: u32,
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, Option<String>)>,
    reads: Vec<PathBuf>,
    scratch: PathBuf,
}
#[repr(C)]
struct Ruleset {
    handled_access_fs: u64,
}
#[repr(C, packed)]
struct PathRule {
    allowed_access: u64,
    parent_fd: i32,
}

pub fn kernel_abi() -> Result<i32> {
    let value = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            1u32,
        )
    };
    ensure!(
        value >= 3,
        "enabled Landlock ABI 3+ is required: {}",
        std::io::Error::last_os_error()
    );
    ensure!(
        cfg!(any(target_arch = "x86_64", target_arch = "aarch64")),
        "no Linux syscall policy for this architecture"
    );
    Ok(value as i32)
}
fn require_unprivileged() -> Result<()> {
    use std::io::Read;
    ensure!(
        unsafe { libc::geteuid() } != 0
            && unsafe { libc::geteuid() } == unsafe { libc::getuid() }
            && unsafe { libc::getegid() } == unsafe { libc::getgid() },
        "Linux worker isolation requires a normal, non-setuid user"
    );
    let mut status = String::new();
    fs::File::open("/proc/self/status")?
        .take(65537)
        .read_to_string(&mut status)?;
    ensure!(status.len() <= 65536, "invalid process capability status");
    for key in ["CapEff:", "CapPrm:", "CapInh:", "CapAmb:"] {
        let value = status
            .lines()
            .find_map(|line| line.strip_prefix(key))
            .context("process capability status is incomplete")?
            .trim();
        ensure!(
            u64::from_str_radix(value, 16)? == 0,
            "Linux worker isolation does not accept an already privileged capability set"
        );
    }
    Ok(())
}
fn canonical(path: &Path) -> Result<PathBuf> {
    let p = path.canonicalize()?;
    ensure!(
        p.parent().is_some(),
        "filesystem root cannot be a sandbox input"
    );
    Ok(p)
}
fn text(value: &std::ffi::OsStr) -> Result<String> {
    let s = value.to_str().context("worker arguments must be UTF-8")?;
    ensure!(!s.contains('\0'), "worker argument contains NUL");
    Ok(s.to_owned())
}
fn proof_root(scratch: &Path) -> PathBuf {
    scratch.with_extension("linux-proof")
}
pub fn cleanup(scratch: &Path) {
    let _ = crate::safe_fs::remove_owned_dir_all(&proof_root(scratch));
}

pub fn wrap(
    command: &Command,
    reads: &[PathBuf],
    scratch: &Path,
    access: Access,
) -> Result<Command> {
    kernel_abi()?;
    require_unprivileged()?;
    ensure!(
        access.listen_port.is_none(),
        "Linux isolation cannot qualify a native HTTP listener: a TCP port rule does not restrict the bind address"
    );
    ensure!(
        !access.metal && !access.coreml,
        "backend is not supported by Linux CPU isolation"
    );
    let program = canonical(Path::new(command.get_program()))?;
    ensure!(program.is_file(), "worker executable is not a regular file");
    let scratch = canonical(scratch)?;
    ensure!(scratch.is_dir(), "worker scratch is not a directory");
    let spec = Spec {
        schema: 1,
        program,
        args: command.get_args().map(text).collect::<Result<_>>()?,
        env: command
            .get_envs()
            .map(|(k, v)| Ok((text(k)?, v.map(text).transpose()?)))
            .collect::<Result<_>>()?,
        reads: reads.iter().map(|p| canonical(p)).collect::<Result<_>>()?,
        scratch: scratch.clone(),
    };
    let bytes = serde_json::to_vec(&spec)?;
    ensure!(
        bytes.len() <= MAX_SPEC,
        "sandbox specification is too large"
    );
    let proof = proof_root(&scratch);
    crate::safe_fs::create_private_dir_all(&proof)?;
    crate::safe_fs::atomic_write(&proof.join("marker"), b"parent-readable-boundary-control")?;
    ensure!(
        fs::read(proof.join("marker"))? == b"parent-readable-boundary-control",
        "boundary control is not readable before isolation"
    );
    let path = scratch.join("linux-launch.json");
    crate::safe_fs::atomic_write(&path, &bytes)?;
    let mut wrapped = Command::new(std::env::current_exe()?);
    crate::process_env::apply(&mut wrapped);
    wrapped.arg("__linux-sandbox-launch").arg(path);
    Ok(wrapped)
}

fn add_path(fd: i32, path: &Path, rights: u64) -> Result<()> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    let raw = unsafe { libc::open(name.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    ensure!(
        raw >= 0,
        "cannot open sandbox input {}: {}",
        path.display(),
        std::io::Error::last_os_error()
    );
    let input = unsafe { OwnedFd::from_raw_fd(raw) };
    let rule = PathRule {
        allowed_access: if path.is_dir() { rights } else { rights & !DIR },
        parent_fd: input.as_raw_fd(),
    };
    ensure!(
        unsafe { libc::syscall(libc::SYS_landlock_add_rule, fd, 1i32, &rule, 0u32) } == 0,
        "cannot add Landlock input {}: {}",
        path.display(),
        std::io::Error::last_os_error()
    );
    Ok(())
}
fn restrict_files(spec: &Spec, abi: i32) -> Result<()> {
    let attr = Ruleset {
        handled_access_fs: ALL_V3 | if abi >= 5 { IOCTL } else { 0 },
    };
    let raw = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &attr,
            std::mem::size_of::<Ruleset>(),
            0u32,
        )
    };
    ensure!(
        raw >= 0,
        "cannot create Landlock ruleset: {}",
        std::io::Error::last_os_error()
    );
    let fd = unsafe { OwnedFd::from_raw_fd(raw as i32) };
    for path in &spec.reads {
        add_path(fd.as_raw_fd(), path, READ_ONLY)?;
    }
    for name in [
        "/usr/lib",
        "/usr/lib64",
        "/lib",
        "/lib64",
        "/usr/share/zoneinfo",
        "/etc/ld.so.cache",
        "/etc/localtime",
        "/etc/nsswitch.conf",
        "/etc/passwd",
        "/etc/group",
        "/proc/self",
        "/proc/cpuinfo",
        "/proc/meminfo",
        "/sys/devices/system/cpu",
    ] {
        let path = Path::new(name);
        if path.exists() {
            add_path(fd.as_raw_fd(), &path.canonicalize()?, READ_ONLY)?;
        }
    }
    add_path(fd.as_raw_fd(), &spec.program, READ | EXEC)?;
    for name in ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1"] {
        let path = Path::new(name);
        if path.exists() {
            add_path(fd.as_raw_fd(), &path.canonicalize()?, READ | EXEC)?;
        }
    }
    add_path(fd.as_raw_fd(), &spec.scratch, SCRATCH)?;
    for name in ["/dev/urandom", "/dev/random"] {
        add_path(fd.as_raw_fd(), Path::new(name), READ)?;
    }
    add_path(
        fd.as_raw_fd(),
        Path::new("/dev/null"),
        READ | WRITE | if abi >= 5 { IOCTL } else { 0 },
    )?;
    ensure!(
        unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } == 0,
        "cannot set no_new_privs"
    );
    ensure!(
        unsafe { libc::syscall(libc::SYS_landlock_restrict_self, fd.as_raw_fd(), 0u32) } == 0,
        "cannot enforce Landlock: {}",
        std::io::Error::last_os_error()
    );
    Ok(())
}

const LD: u16 = 0x20;
const EQ: u16 = 0x15;
const SET: u16 = 0x45;
const GE: u16 = 0x35;
const AND: u16 = 0x54;
const RET: u16 = 6;
const ALLOW: u32 = 0x7fff0000;
const ERRNO: u32 = 0x00050000;
const KILL: u32 = 0x80000000;
#[cfg(target_arch = "x86_64")]
const ARCH: u32 = 0xc000003e;
#[cfg(target_arch = "aarch64")]
const ARCH: u32 = 0xc00000b7;
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const ARCH: u32 = 0;
fn i(code: u16, jt: u8, jf: u8, k: u32) -> libc::sock_filter {
    libc::sock_filter { code, jt, jf, k }
}
fn filter() -> Vec<libc::sock_filter> {
    let mut p = vec![
        i(LD, 0, 0, 4),
        i(EQ, 1, 0, ARCH),
        i(RET, 0, 0, KILL),
        i(LD, 0, 0, 0),
    ];
    #[cfg(target_arch = "x86_64")]
    p.extend([i(SET, 0, 1, 0x40000000), i(RET, 0, 0, KILL)]);
    // Newer metadata syscalls (setxattrat/file_setattr) and future calls must
    // not bypass this reviewed policy. libc may use an older safe fallback.
    p.extend([i(GE, 0, 1, 463), i(RET, 0, 0, ERRNO | libc::ENOSYS as u32)]);
    let mut denied = vec![
        libc::SYS_socket,
        libc::SYS_connect,
        libc::SYS_bind,
        libc::SYS_listen,
        libc::SYS_accept,
        libc::SYS_accept4,
        libc::SYS_sendto,
        libc::SYS_sendmsg,
        libc::SYS_sendmmsg,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_pidfd_getfd,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_unshare,
        libc::SYS_setns,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_userfaultfd,
        libc::SYS_io_uring_setup,
        libc::SYS_io_uring_enter,
        libc::SYS_io_uring_register,
        libc::SYS_open_by_handle_at,
        libc::SYS_kexec_load,
        libc::SYS_kill,
        libc::SYS_tkill,
        libc::SYS_rt_sigqueueinfo,
        libc::SYS_rt_tgsigqueueinfo,
        libc::SYS_pidfd_send_signal,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        // Landlock does not mediate every metadata operation. Blocking these
        // prevents changing outside ACLs/labels without first reading a file.
        libc::SYS_fchmod,
        libc::SYS_fchmodat,
        libc::SYS_fchmodat2,
        libc::SYS_fchown,
        libc::SYS_fchownat,
        libc::SYS_setxattr,
        libc::SYS_lsetxattr,
        libc::SYS_fsetxattr,
        libc::SYS_removexattr,
        libc::SYS_lremovexattr,
        libc::SYS_fremovexattr,
        libc::SYS_utimensat,
        libc::SYS_inotify_init1,
        libc::SYS_inotify_add_watch,
        libc::SYS_fanotify_init,
        libc::SYS_fanotify_mark,
        libc::SYS_getxattr,
        libc::SYS_lgetxattr,
        libc::SYS_fgetxattr,
        libc::SYS_listxattr,
        libc::SYS_llistxattr,
        libc::SYS_flistxattr,
        libc::SYS_shmget,
        libc::SYS_shmat,
        libc::SYS_shmctl,
        libc::SYS_shmdt,
        libc::SYS_semget,
        libc::SYS_semop,
        libc::SYS_semctl,
        libc::SYS_semtimedop,
        libc::SYS_msgget,
        libc::SYS_msgsnd,
        libc::SYS_msgrcv,
        libc::SYS_msgctl,
        libc::SYS_mq_open,
        libc::SYS_mq_unlink,
        libc::SYS_mq_timedsend,
        libc::SYS_mq_timedreceive,
        libc::SYS_mq_notify,
        libc::SYS_mq_getsetattr,
        libc::SYS_process_madvise,
        libc::SYS_process_mrelease,
    ];
    #[cfg(target_arch = "x86_64")]
    denied.extend([
        libc::SYS_fork,
        libc::SYS_vfork,
        libc::SYS_chmod,
        libc::SYS_chown,
        libc::SYS_lchown,
        libc::SYS_utime,
        libc::SYS_utimes,
        libc::SYS_futimesat,
        libc::SYS_inotify_init,
    ]);
    for n in denied {
        p.extend([
            i(EQ, 0, 1, n as u32),
            i(RET, 0, 0, ERRNO | libc::EPERM as u32),
        ]);
    }
    // A socketpair is only a private stream between inherited threads. Datagram
    // and TIPC pairs plus destination-address message syscalls are not allowed.
    p.extend([
        i(EQ, 0, 8, libc::SYS_socketpair as u32),
        i(LD, 0, 0, 16),
        i(EQ, 1, 0, libc::AF_UNIX as u32),
        i(RET, 0, 0, ERRNO | libc::EPERM as u32),
        i(LD, 0, 0, 24),
        i(AND, 0, 0, 15),
        i(EQ, 1, 0, libc::SOCK_STREAM as u32),
        i(RET, 0, 0, ERRNO | libc::EPERM as u32),
        i(RET, 0, 0, ALLOW),
    ]);
    p.extend([
        i(EQ, 0, 1, libc::SYS_clone3 as u32),
        i(RET, 0, 0, ERRNO | libc::ENOSYS as u32),
    ]);
    p.extend([
        i(EQ, 0, 4, libc::SYS_clone as u32),
        i(LD, 0, 0, 16),
        i(SET, 1, 0, libc::CLONE_THREAD as u32),
        i(RET, 0, 0, ERRNO | libc::EPERM as u32),
        i(RET, 0, 0, ALLOW),
    ]);
    p.extend([
        i(EQ, 0, 4, libc::SYS_tgkill as u32),
        i(LD, 0, 0, 16),
        i(EQ, 1, 0, unsafe { libc::getpid() } as u32),
        i(RET, 0, 0, ERRNO | libc::EPERM as u32),
        i(RET, 0, 0, ALLOW),
    ]);
    // A harmless filter fingerprint used by require_confined. This alone is
    // not a Landlock attestation; the denied readable marker is checked too.
    p.extend([
        i(EQ, 0, 4, libc::SYS_prctl as u32),
        i(LD, 0, 0, 16),
        i(EQ, 0, 1, libc::PR_GET_DUMPABLE as u32),
        i(RET, 0, 0, ERRNO | libc::EPERM as u32),
        i(RET, 0, 0, ALLOW),
    ]);
    p.push(i(RET, 0, 0, ALLOW));
    p
}
fn restrict_syscalls() -> Result<()> {
    let p = filter();
    let f = libc::sock_fprog {
        len: p.len().try_into()?,
        filter: p.as_ptr() as *mut _,
    };
    ensure!(
        unsafe { libc::prctl(libc::PR_SET_SECCOMP, 2, &f, 0, 0) } == 0,
        "cannot enforce seccomp: {}",
        std::io::Error::last_os_error()
    );
    Ok(())
}

pub fn require_confined() -> Result<()> {
    require_unprivileged()?;
    ensure!(
        unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) } == 1,
        "worker lacks no_new_privs"
    );
    ensure!(
        unsafe { libc::prctl(libc::PR_GET_SECCOMP, 0, 0, 0, 0) } == 2,
        "worker lacks seccomp filtering"
    );
    ensure!(
        std::env::var("DECFIT_WORKER_SANDBOX").as_deref() == Ok(POLICY),
        "worker lacks managed launcher identity"
    );
    ensure!(
        unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM),
        "worker lacks the required filter fingerprint"
    );
    let proof = PathBuf::from(
        std::env::var_os("DECFIT_WORKER_PROOF").context("worker proof path is absent")?,
    );
    let m = fs::symlink_metadata(&proof)?;
    ensure!(
        m.is_file()
            && !m.file_type().is_symlink()
            && m.uid() == unsafe { libc::geteuid() }
            && m.mode() & 0o777 == 0o600
            && m.len() == 32,
        "invalid worker boundary control"
    );
    ensure!(
        fs::read(&proof).is_err_and(|e| e.raw_os_error() == Some(libc::EACCES)),
        "worker can read a forbidden boundary control"
    );
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
    if fd >= 0 {
        unsafe { libc::close(fd) };
        bail!("worker can create a network socket");
    }
    ensure!(
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM),
        "worker network filter is absent"
    );
    Ok(())
}

/// This private command is dispatched before Tokio/application initialization.
pub fn run_launcher() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    ensure!(args.len() == 3, "invalid sandbox launcher arguments");
    let path = PathBuf::from(&args[2]);
    launch_spec(&path)
}

fn launch_spec(path: &Path) -> Result<()> {
    let m = fs::symlink_metadata(&path)?;
    ensure!(
        m.is_file() && !m.file_type().is_symlink() && m.len() <= MAX_SPEC as u64,
        "invalid launch specification"
    );
    let bytes = crate::safe_fs::read_private(path)?;
    ensure!(bytes.len() <= MAX_SPEC, "launch specification is too large");
    let spec: Spec = serde_json::from_slice(&bytes)?;
    ensure!(
        spec.schema == 1
            && spec.args.len() <= 256
            && spec.env.len() <= 128
            && spec.reads.len() <= 64,
        "unsupported launch specification"
    );
    ensure!(
        spec.program == canonical(&spec.program)? && spec.program.is_file(),
        "worker executable changed"
    );
    ensure!(
        spec.scratch == canonical(&spec.scratch)?
            && spec.scratch == canonical(&std::env::current_dir()?)?
            && path.parent() == Some(spec.scratch.as_path()),
        "worker scratch changed"
    );
    for p in &spec.reads {
        ensure!(*p == canonical(p)?, "worker input changed");
    }
    let proof = proof_root(&spec.scratch).join("marker");
    ensure!(
        fs::read(&proof)? == b"parent-readable-boundary-control",
        "boundary control is unreadable before policy"
    );
    let abi = kernel_abi()?;
    require_unprivileged()?;
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args).env_clear().current_dir(&spec.scratch);
    for (k, v) in &spec.env {
        if let Some(v) = v {
            cmd.env(k, v);
        }
    }
    for k in [
        "HOME",
        "TMPDIR",
        "TMP",
        "TEMP",
        "XDG_CACHE_HOME",
        "HF_HOME",
        "TORCH_HOME",
        "MPLCONFIGDIR",
    ] {
        cmd.env(k, &spec.scratch);
    }
    cmd.env("DECFIT_WORKER_SANDBOX", POLICY)
        .env("DECFIT_WORKER_PROOF", &proof);
    ensure!(
        unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 4u32) } == 0,
        "cannot close inherited worker descriptors"
    );
    restrict_files(&spec, abi)?;
    restrict_syscalls()?;
    // The trusted launcher verifies enforcement before any third-party exec.
    ensure!(
        fs::read(&proof).is_err_and(|e| e.raw_os_error() == Some(libc::EACCES)),
        "Landlock boundary did not deny the control input"
    );
    let error = cmd.exec();
    bail!("cannot execute isolated worker: {error}")
}
