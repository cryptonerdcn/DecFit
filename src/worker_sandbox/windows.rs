//! AppContainer candidate boundary. No network capabilities or loopback
//! exemption are granted. Native qualification is required before deployment.
use super::Access;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    ffi::{OsStr, c_void},
    fs,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    process::Command,
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{Authorization::*, Isolation::*, *},
    Storage::FileSystem::*,
    System::{Console::*, JobObjects::*, Threading::*},
};

const POLICY: &str = "windows-appcontainer-v1";
const MAX_SPEC: usize = 128 * 1024;
const MAX_FILES: usize = 100_000;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    schema: u32,
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, Option<String>)>,
    scratch: PathBuf,
    profile: String,
    job: String,
    proof: PathBuf,
}

fn wide(s: &OsStr) -> Result<Vec<u16>> {
    let mut v: Vec<_> = s.encode_wide().collect();
    ensure!(!v.contains(&0), "Windows sandbox value contains NUL");
    v.push(0);
    Ok(v)
}
fn text(s: &OsStr) -> Result<String> {
    s.to_str()
        .map(str::to_owned)
        .context("Windows sandbox arguments must be UTF-8")
}
fn owned(h: HANDLE) -> Result<OwnedHandle> {
    ensure!(
        !h.is_null() && h != INVALID_HANDLE_VALUE,
        "Windows sandbox handle failed: {}",
        std::io::Error::last_os_error()
    );
    Ok(unsafe { OwnedHandle::from_raw_handle(h) })
}
fn raw(h: &OwnedHandle) -> HANDLE {
    h.as_raw_handle() as HANDLE
}
struct Local(*mut c_void);
impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}
struct Sid(*mut c_void);
impl Drop for Sid {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { FreeSid(self.0) };
        }
    }
}
fn copy_aligned(p: *const c_void, bytes: usize) -> Vec<u64> {
    let mut out = vec![0u64; bytes.div_ceil(8)];
    unsafe { std::ptr::copy_nonoverlapping(p as *const u8, out.as_mut_ptr() as *mut u8, bytes) };
    out
}
fn token_info(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> Result<Vec<u64>> {
    let mut size = 0;
    unsafe { GetTokenInformation(token, class, std::ptr::null_mut(), 0, &mut size) };
    ensure!(size > 0 && size <= 65536, "invalid token information size");
    let mut out = vec![0u64; (size as usize).div_ceil(8)];
    ensure!(
        unsafe { GetTokenInformation(token, class, out.as_mut_ptr() as *mut _, size, &mut size) }
            != 0,
        "cannot query AppContainer token: {}",
        std::io::Error::last_os_error()
    );
    Ok(out)
}
fn current_token() -> Result<OwnedHandle> {
    let mut h = std::ptr::null_mut();
    ensure!(
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut h) } != 0,
        "cannot query current process token"
    );
    owned(h)
}

fn owner_security() -> Result<Local> {
    let token = current_token()?;
    let info = token_info(raw(&token), TokenUser)?;
    let user = unsafe { &*(info.as_ptr() as *const TOKEN_USER) };
    let mut text = std::ptr::null_mut();
    ensure!(
        unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) } != 0,
        "cannot encode current worker owner"
    );
    let text = Local(text as *mut _);
    let p = text.0 as *const u16;
    let mut len = 0;
    while len < 184 && unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    ensure!(len < 184, "invalid owner SID string");
    let user = String::from_utf16(unsafe { std::slice::from_raw_parts(p, len) })?;
    let sddl = wide(OsStr::new(&format!(
        "O:{user}D:P(A;;GA;;;{user})(A;;GA;;;SY)"
    )))?;
    let mut sd = std::ptr::null_mut();
    ensure!(
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut sd,
                std::ptr::null_mut(),
            )
        } != 0,
        "cannot create private Job ACL"
    );
    Ok(Local(sd))
}

// Only this newly created task scratch receives a low label. Model/runtime
// files keep their original medium labels and read-only AppContainer grants.
fn low_scratch(path: &Path) -> Result<()> {
    let name = wide(path.as_os_str())?;
    let h = owned(unsafe {
        CreateFileW(
            name.as_ptr(),
            WRITE_OWNER,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            std::ptr::null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            std::ptr::null_mut(),
        )
    })?;
    let sddl = wide(OsStr::new("S:(ML;OICI;NW;;;LW)"))?;
    let mut sd = std::ptr::null_mut();
    ensure!(
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut sd,
                std::ptr::null_mut(),
            )
        } != 0,
        "cannot create scratch integrity label"
    );
    let sd = Local(sd);
    let mut present = 0;
    let mut defaulted = 0;
    let mut acl = std::ptr::null_mut();
    ensure!(
        unsafe { GetSecurityDescriptorSacl(sd.0, &mut present, &mut acl, &mut defaulted) } != 0
            && present != 0
            && !acl.is_null(),
        "invalid scratch integrity label"
    );
    ensure!(
        unsafe {
            SetSecurityInfo(
                raw(&h),
                SE_FILE_OBJECT,
                LABEL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
                acl,
            )
        } == 0,
        "cannot label private worker scratch"
    );
    Ok(())
}

fn check_token(token: HANDLE, profile: &str) -> Result<()> {
    let active = token_info(token, TokenIsAppContainer)?;
    ensure!(active[0] as u32 == 1, "worker is not in an AppContainer");
    let capabilities = token_info(token, TokenCapabilities)?;
    ensure!(
        capabilities[0] as u32 == 0,
        "worker has unexpected AppContainer capabilities"
    );
    let name = wide(OsStr::new(profile))?;
    let mut sid = std::ptr::null_mut();
    ensure!(
        unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid) } == 0,
        "cannot derive managed worker identity"
    );
    let sid = Sid(sid);
    let actual = token_info(token, TokenAppContainerSid)?;
    let actual = unsafe { &*(actual.as_ptr() as *const TOKEN_APPCONTAINER_INFORMATION) };
    ensure!(
        unsafe { EqualSid(actual.TokenAppContainer, sid.0) } != 0,
        "worker AppContainer identity differs"
    );
    Ok(())
}

// Verify real file access with the suspended child's token before any Python
// or native instruction runs. An overbroad read root must fail this control.
fn check_access(token: HANDLE, spec: &Spec) -> Result<()> {
    ensure!(
        fs::read(&spec.proof)? == b"parent-readable-boundary-control",
        "AppContainer boundary control is not readable by the broker"
    );
    ensure!(
        unsafe { ImpersonateLoggedOnUser(token) } != 0,
        "cannot verify worker file boundary"
    );
    let result = (|| -> Result<()> {
        let name = wide(spec.proof.as_os_str())?;
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_READ,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            )
        };
        if h != INVALID_HANDLE_VALUE && !h.is_null() {
            unsafe { CloseHandle(h) };
            anyhow::bail!("AppContainer can read an unrelated private control");
        }
        ensure!(
            unsafe { GetLastError() } == ERROR_ACCESS_DENIED,
            "AppContainer boundary control did not fail with access denied"
        );
        let positive = spec.scratch.join(".write-control");
        let name = wide(positive.as_os_str())?;
        let h = owned(unsafe {
            CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                0,
                std::ptr::null(),
                CREATE_NEW,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            )
        })
        .context("AppContainer cannot write its private scratch")?;
        drop(h);
        ensure!(
            unsafe { DeleteFileW(name.as_ptr()) } != 0,
            "cannot remove worker write control"
        );
        Ok(())
    })();
    if unsafe { RevertToSelf() } == 0 {
        std::process::abort();
    }
    result
}

struct Acl {
    handle: OwnedHandle,
    descriptor: Vec<u64>,
    protected: bool,
}
impl Acl {
    fn capture(path: &Path) -> Result<Self> {
        let name = wide(path.as_os_str())?;
        let h = owned(unsafe {
            CreateFileW(
                name.as_ptr(),
                READ_CONTROL | WRITE_DAC,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
                std::ptr::null_mut(),
            )
        })?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        ensure!(
            unsafe { GetFileInformationByHandle(raw(&h), &mut info) } != 0
                && info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "sandbox ACL input is a reparse point or cannot be inspected"
        );
        let mut sd = std::ptr::null_mut();
        ensure!(
            unsafe {
                GetSecurityInfo(
                    raw(&h),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut sd,
                )
            } == 0,
            "cannot read original sandbox input ACL"
        );
        let sd = Local(sd);
        let len = unsafe { GetSecurityDescriptorLength(sd.0) } as usize;
        ensure!(len > 0 && len <= 1024 * 1024, "invalid original ACL size");
        let mut control = 0;
        let mut revision = 0;
        ensure!(
            unsafe { GetSecurityDescriptorControl(sd.0, &mut control, &mut revision) } != 0,
            "cannot inspect original ACL flags"
        );
        Ok(Self {
            handle: h,
            descriptor: copy_aligned(sd.0, len),
            protected: control & SE_DACL_PROTECTED as u16 != 0,
        })
    }
    fn dacl(&self) -> Result<*mut ACL> {
        let mut present = 0;
        let mut defaulted = 0;
        let mut acl = std::ptr::null_mut();
        ensure!(
            unsafe {
                GetSecurityDescriptorDacl(
                    self.descriptor.as_ptr() as *mut _,
                    &mut present,
                    &mut acl,
                    &mut defaulted,
                )
            } != 0
                && present != 0
                && !acl.is_null(),
            "sandbox input has no explicit DACL"
        );
        Ok(acl)
    }
    fn grant(&self, sid: PSID, permissions: u32) -> Result<()> {
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: permissions,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: 0,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: sid as *mut u16,
            },
        };
        let mut new = std::ptr::null_mut();
        ensure!(
            unsafe { SetEntriesInAclW(1, &entry, self.dacl()?, &mut new) } == 0,
            "cannot grant AppContainer input access"
        );
        let new = Local(new as *mut _);
        ensure!(
            unsafe {
                SetSecurityInfo(
                    raw(&self.handle),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    new.0 as *const ACL,
                    std::ptr::null(),
                )
            } == 0,
            "cannot apply AppContainer input ACL"
        );
        Ok(())
    }
    fn restore(&self) -> Result<()> {
        ensure!(
            unsafe {
                SetSecurityInfo(
                    raw(&self.handle),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION
                        | if self.protected {
                            PROTECTED_DACL_SECURITY_INFORMATION
                        } else {
                            UNPROTECTED_DACL_SECURITY_INFORMATION
                        },
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    self.dacl()?,
                    std::ptr::null(),
                )
            } == 0,
            "cannot restore original worker input ACL"
        );
        Ok(())
    }
}

/// Restoration authority is held only in parent memory and opened no-follow
/// object handles. A child-writable receipt cannot nominate cleanup targets.
pub struct Scope {
    profile: String,
    sid: Vec<u64>,
    acls: Vec<Acl>,
    proof: Option<PathBuf>,
}
impl Drop for Scope {
    fn drop(&mut self) {
        for entry in self.acls.iter().rev() {
            if entry.restore().is_err() {
                eprintln!("DecFit: cannot restore one temporary AppContainer ACL");
            }
        }
        if let Some(proof) = &self.proof {
            let _ = crate::safe_fs::remove_owned_dir_all(proof);
        }
        if let Ok(name) = wide(OsStr::new(&self.profile)) {
            if unsafe { DeleteAppContainerProfile(name.as_ptr()) } != 0 {
                eprintln!("DecFit: cannot remove temporary AppContainer profile");
            }
        }
    }
}
impl Scope {
    fn new() -> Result<Self> {
        let profile = format!("DecFit.Worker.{}", &crate::auth::random_token()?[..32]);
        let name = wide(OsStr::new(&profile))?;
        let mut sid = std::ptr::null_mut();
        ensure!(
            unsafe {
                CreateAppContainerProfile(
                    name.as_ptr(),
                    name.as_ptr(),
                    name.as_ptr(),
                    std::ptr::null(),
                    0,
                    &mut sid,
                )
            } == 0,
            "cannot create private AppContainer profile"
        );
        let sid = Sid(sid);
        let len = unsafe { GetLengthSid(sid.0) } as usize;
        if !(8..=68).contains(&len) {
            unsafe { DeleteAppContainerProfile(name.as_ptr()) };
            anyhow::bail!("invalid AppContainer SID length");
        }
        Ok(Self {
            profile,
            sid: copy_aligned(sid.0, len),
            acls: Vec::new(),
            proof: None,
        })
    }
    fn admit(
        &mut self,
        path: &Path,
        write: bool,
        recursive: bool,
        seen: &mut HashSet<(u32, u64)>,
    ) -> Result<()> {
        ensure!(
            self.acls.len() < MAX_FILES,
            "too many AppContainer input objects"
        );
        let entry = Acl::capture(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        ensure!(
            unsafe { GetFileInformationByHandle(raw(&entry.handle), &mut info) } != 0,
            "cannot identify AppContainer input"
        );
        let key = (
            info.dwVolumeSerialNumber,
            ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64,
        );
        if seen.insert(key) {
            let rights = if write {
                FILE_ALL_ACCESS & !(WRITE_DAC | WRITE_OWNER | DELETE)
            } else {
                FILE_GENERIC_READ | FILE_GENERIC_EXECUTE
            };
            self.acls.push(entry);
            self.acls
                .last()
                .expect("entry was just pushed")
                .grant(self.sid.as_ptr() as PSID, rights)?;
        }
        if recursive && info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
            for child in fs::read_dir(path)? {
                self.admit(&child?.path(), write, true, seen)?;
            }
        }
        Ok(())
    }
}

pub fn wrap(
    command: &Command,
    reads: &[PathBuf],
    scratch: &Path,
    access: Access,
) -> Result<(Command, Scope)> {
    ensure!(
        access.listen_port.is_none(),
        "AppContainer has no loopback exemption; native HTTP listener isolation is not qualified"
    );
    ensure!(
        !access.metal && !access.coreml,
        "requested backend is not available in Windows CPU isolation"
    );
    let program = PathBuf::from(command.get_program()).canonicalize()?;
    ensure!(program.is_file(), "worker executable is not a regular file");
    let scratch = scratch.canonicalize()?;
    ensure!(
        scratch.parent().is_some() && scratch.is_dir(),
        "invalid worker scratch"
    );
    let mut scope = Scope::new()?;
    let proof = scratch.with_extension("windows-proof");
    crate::safe_fs::create_private_dir_all(&proof)?;
    scope.proof = Some(proof.clone());
    crate::safe_fs::atomic_write(&proof.join("marker"), b"parent-readable-boundary-control")?;
    ensure!(
        fs::read(proof.join("marker"))? == b"parent-readable-boundary-control",
        "worker boundary control is unreadable before isolation"
    );
    low_scratch(&scratch)?;
    let mut seen = HashSet::new();
    scope.admit(&program, false, false, &mut seen)?;
    // Only fixed adjacent CRT files are added, never the entire executable's
    // parent directory. Formal package admission separately verifies their pins.
    if let Some(dir) = program.parent() {
        for name in [
            "concrt140.dll",
            "msvcp140.dll",
            "msvcp140_1.dll",
            "msvcp140_2.dll",
            "vcruntime140.dll",
            "vcruntime140_1.dll",
            "vcomp140.dll",
        ] {
            let p = dir.join(name);
            if p.exists() {
                scope.admit(&p, false, false, &mut seen)?;
            }
        }
    }
    for root in reads {
        let p = root.canonicalize()?;
        ensure!(
            p.parent().is_some(),
            "filesystem root cannot be a worker read input"
        );
        scope.admit(&p, false, true, &mut seen)?;
    }
    scope.admit(&scratch, true, true, &mut seen)?;
    let spec = Spec {
        schema: 1,
        program,
        args: command.get_args().map(text).collect::<Result<_>>()?,
        env: command
            .get_envs()
            .map(|(k, v)| Ok((text(k)?, v.map(text).transpose()?)))
            .collect::<Result<_>>()?,
        scratch: scratch.clone(),
        profile: scope.profile.clone(),
        job: format!("Local\\DecFit.Worker.{}", &scope.profile[14..]),
        proof: proof.join("marker"),
    };
    let data = serde_json::to_vec(&spec)?;
    ensure!(
        data.len() <= MAX_SPEC,
        "Windows sandbox specification is too large"
    );
    let path = scratch.join("windows-launch.json");
    crate::safe_fs::atomic_write(&path, &data)?;
    // Newly written spec is not needed by the untrusted child. The parent-owned
    // scope retains all restoration records; no spec data is read during cleanup.
    let mut wrapped = Command::new(std::env::current_exe()?);
    crate::process_env::apply(&mut wrapped);
    wrapped.arg("__windows-sandbox-launch").arg(path);
    Ok((wrapped, scope))
}

/// Quote one CreateProcess argument without a shell or lossy path conversion.
fn quote(value: &str) -> String {
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in value.chars() {
        if c == '\\' {
            slashes += 1;
            continue;
        }
        if c == '\"' {
            out.push_str(&"\\".repeat(slashes * 2 + 1));
        } else {
            out.push_str(&"\\".repeat(slashes));
        }
        slashes = 0;
        out.push(c);
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}
fn valid_profile(name: &str) -> bool {
    name.strip_prefix("DecFit.Worker.").is_some_and(|v| {
        v.len() == 32
            && v.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

struct AttributeList {
    storage: Vec<u128>,
}
impl AttributeList {
    fn new() -> Result<Self> {
        let mut bytes = 0;
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 4, 0, &mut bytes) };
        ensure!(
            bytes > 0 && bytes <= 65536,
            "invalid process attribute size"
        );
        let mut this = Self {
            storage: vec![0; bytes.div_ceil(16)],
        };
        ensure!(
            unsafe { InitializeProcThreadAttributeList(this.ptr(), 4, 0, &mut bytes) } != 0,
            "cannot initialize process attributes"
        );
        Ok(this)
    }
    fn ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr() as _
    }
    fn set<T>(&mut self, key: u32, value: &T) -> Result<()> {
        ensure!(
            unsafe {
                UpdateProcThreadAttribute(
                    self.ptr(),
                    0,
                    key as usize,
                    value as *const T as *const _,
                    std::mem::size_of::<T>(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            } != 0,
            "cannot set process isolation attribute"
        );
        Ok(())
    }
    fn handles(&mut self, handles: &[HANDLE]) -> Result<()> {
        ensure!(
            unsafe {
                UpdateProcThreadAttribute(
                    self.ptr(),
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr() as *const _,
                    std::mem::size_of_val(handles),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            } != 0,
            "cannot limit inherited handles"
        );
        Ok(())
    }
}
impl Drop for AttributeList {
    fn drop(&mut self) {
        unsafe { DeleteProcThreadAttributeList(self.ptr()) };
    }
}
fn duplicate_standard(which: STD_HANDLE) -> Result<OwnedHandle> {
    let original = unsafe { GetStdHandle(which) };
    ensure!(
        !original.is_null() && original != INVALID_HANDLE_VALUE,
        "worker standard handle is unavailable"
    );
    let mut h = std::ptr::null_mut();
    ensure!(
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                original,
                GetCurrentProcess(),
                &mut h,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            )
        } != 0,
        "cannot duplicate worker standard handle"
    );
    owned(h)
}

pub fn run_launcher() -> Result<()> {
    let args: Vec<_> = std::env::args_os().collect();
    ensure!(args.len() == 3, "invalid AppContainer launcher arguments");
    let path = PathBuf::from(&args[2]);
    launch_spec(&path)
}

fn launch_spec(path: &Path) -> Result<()> {
    let meta = fs::symlink_metadata(&path)?;
    ensure!(
        meta.is_file() && !meta.file_type().is_symlink() && meta.len() <= MAX_SPEC as u64,
        "invalid AppContainer specification"
    );
    let bytes = crate::safe_fs::read_private(&path)?;
    ensure!(
        bytes.len() <= MAX_SPEC,
        "AppContainer specification is too large"
    );
    let spec: Spec = serde_json::from_slice(&bytes)?;
    ensure!(
        spec.schema == 1
            && valid_profile(&spec.profile)
            && spec.args.len() <= 256
            && spec.env.len() <= 128,
        "invalid AppContainer fields"
    );
    ensure!(
        spec.program == spec.program.canonicalize()? && spec.program.is_file(),
        "worker executable changed"
    );
    ensure!(
        spec.scratch == spec.scratch.canonicalize()?
            && spec.scratch == std::env::current_dir()?.canonicalize()?
            && path.parent() == Some(spec.scratch.as_path()),
        "worker scratch changed"
    );
    ensure!(
        spec.job == format!("Local\\DecFit.Worker.{}", &spec.profile[14..]),
        "unexpected worker Job identity"
    );
    let profile = wide(OsStr::new(&spec.profile))?;
    let mut app_sid = std::ptr::null_mut();
    ensure!(
        unsafe { DeriveAppContainerSidFromAppContainerName(profile.as_ptr(), &mut app_sid) } == 0,
        "cannot derive AppContainer identity"
    );
    let app_sid = Sid(app_sid);
    let job_name = wide(OsStr::new(&spec.job))?;
    let security = owner_security()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: security.0,
        bInheritHandle: 0,
    };
    let job = owned(unsafe { CreateJobObjectW(&attributes, job_name.as_ptr()) })?;
    ensure!(
        unsafe { GetLastError() } != ERROR_ALREADY_EXISTS,
        "worker Job name already exists"
    );
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    ensure!(
        unsafe {
            SetInformationJobObject(
                raw(&job),
                JobObjectExtendedLimitInformation,
                &limits as *const _ as *const _,
                std::mem::size_of_val(&limits) as u32,
            )
        } != 0,
        "cannot set worker Job boundary"
    );
    let stdin = duplicate_standard(STD_INPUT_HANDLE)?;
    let stdout = duplicate_standard(STD_OUTPUT_HANDLE)?;
    let stderr = duplicate_standard(STD_ERROR_HANDLE)?;
    let handles = [raw(&stdin), raw(&stdout), raw(&stderr)];
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: app_sid.0,
        Capabilities: std::ptr::null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let child_policy = 1u32; // PROCESS_CREATION_CHILD_PROCESS_RESTRICTED.
    let mut attributes = AttributeList::new()?;
    attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, &capabilities)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, &child_policy)?;
    attributes.handles(&handles)?;
    let jobs = [raw(&job)];
    attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    startup.lpAttributeList = attributes.ptr();
    let program = text(spec.program.as_os_str())?;
    let command = std::iter::once(program.clone())
        .chain(spec.args.iter().cloned())
        .map(|s| quote(&s))
        .collect::<Vec<_>>()
        .join(" ");
    let mut command = wide(OsStr::new(&command))?;
    ensure!(
        command.len() <= 32767,
        "Windows worker command line is too long"
    );
    let program = wide(spec.program.as_os_str())?;
    let cwd = wide(spec.scratch.as_os_str())?;
    let mut env = std::collections::BTreeMap::new();
    for (k, v) in &spec.env {
        if let Some(v) = v {
            ensure!(
                !k.contains(['=', '\0']) && !v.contains('\0'),
                "invalid worker environment"
            );
            ensure!(
                k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "unsupported worker environment name"
            );
            // Windows environment names/order are case-insensitive. The
            // controlled names are ASCII, so uppercase gives one stable key.
            env.insert(k.to_ascii_uppercase(), v.clone());
        }
    }
    for k in [
        "HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "TMPDIR",
        "TMP",
        "TEMP",
        "XDG_CACHE_HOME",
        "HF_HOME",
        "TORCH_HOME",
        "MPLCONFIGDIR",
    ] {
        env.insert(k.to_owned(), text(spec.scratch.as_os_str())?);
    }
    env.insert("DECFIT_WORKER_SANDBOX".into(), POLICY.into());
    env.insert("DECFIT_APP_PROFILE".into(), spec.profile.clone());
    let mut block = Vec::new();
    for (k, v) in env {
        block.extend(wide(OsStr::new(&format!("{k}={v}")))?);
    }
    block.push(0);
    let mut process = PROCESS_INFORMATION::default();
    ensure!(
        unsafe {
            CreateProcessW(
                program.as_ptr(),
                command.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                EXTENDED_STARTUPINFO_PRESENT
                    | CREATE_UNICODE_ENVIRONMENT
                    | CREATE_NO_WINDOW
                    | CREATE_SUSPENDED,
                block.as_ptr() as *const _,
                cwd.as_ptr(),
                &startup.StartupInfo,
                &mut process,
            )
        } != 0,
        "cannot start AppContainer worker: {}",
        std::io::Error::last_os_error()
    );
    // UpdateProcThreadAttribute keeps these value pointers until the list is
    // destroyed. Keep each backing value live through that destruction.
    drop(attributes);
    std::hint::black_box((&capabilities, &child_policy, &handles, &jobs));
    let process_handle = owned(process.hProcess)?;
    let thread = owned(process.hThread)?;
    let mut token = std::ptr::null_mut();
    ensure!(
        unsafe {
            OpenProcessToken(
                raw(&process_handle),
                TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
                &mut token,
            )
        } != 0,
        "cannot inspect suspended AppContainer token"
    );
    let token = owned(token)?;
    check_token(raw(&token), &spec.profile)?;
    check_access(raw(&token), &spec)?;
    ensure!(
        unsafe { ResumeThread(raw(&thread)) } != u32::MAX,
        "cannot resume isolated worker"
    );
    ensure!(
        unsafe { WaitForSingleObject(raw(&process_handle), INFINITE) } == WAIT_OBJECT_0,
        "cannot wait for AppContainer worker"
    );
    let mut code = 0;
    ensure!(
        unsafe { GetExitCodeProcess(raw(&process_handle), &mut code) } != 0,
        "cannot read worker exit status"
    );
    ensure!(code == 0, "AppContainer worker exited with code {code}");
    Ok(())
    // Only the trusted broker holds the noninherited Job handle. If the broker
    // is killed, closing that last handle kills the worker before pipe joins.
}

pub fn require_confined() -> Result<()> {
    let token = current_token()?;
    let profile =
        std::env::var("DECFIT_APP_PROFILE").context("worker lacks its managed profile")?;
    ensure!(
        valid_profile(&profile) && std::env::var("DECFIT_WORKER_SANDBOX").as_deref() == Ok(POLICY),
        "worker lacks managed isolation identity"
    );
    check_token(raw(&token), &profile)?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    ensure!(
        unsafe {
            QueryInformationJobObject(
                std::ptr::null_mut(),
                JobObjectExtendedLimitInformation,
                &mut limits as *mut _ as *mut _,
                std::mem::size_of_val(&limits) as u32,
                std::ptr::null_mut(),
            )
        } != 0,
        "worker is not in its constrained Job"
    );
    ensure!(
        limits.BasicLimitInformation.ActiveProcessLimit == 1
            && limits.BasicLimitInformation.LimitFlags
                & (JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS)
                == JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        "worker Job restrictions differ"
    );
    Ok(())
}
