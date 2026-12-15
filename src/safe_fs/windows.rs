use super::*;
use anyhow::{Context, ensure};
use std::ffi::OsStr;
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::SystemServices::{ACCESS_ALLOWED_ACE_TYPE, ACCESS_DENIED_ACE_TYPE};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

pub(super) enum Mode {
    New,
    Append,
    Lock,
    Read,
    Inspect,
}

fn wide(path: &OsStr) -> Result<Vec<u16>> {
    let mut result: Vec<_> = path.encode_wide().collect();
    ensure!(!result.contains(&0), "state path contains NUL");
    result.push(0);
    Ok(result)
}

struct Local(*mut std::ffi::c_void);
impl Drop for Local {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

struct User {
    data: Vec<usize>,
    default_owner: Vec<usize>,
}
impl User {
    fn current() -> Result<Self> {
        let mut handle = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut handle) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let token = unsafe { OwnedHandle::from_raw_handle(handle) };
        let information = |class| -> Result<Vec<usize>> {
            let mut size = 0;
            unsafe {
                GetTokenInformation(token.as_raw_handle(), class, null_mut(), 0, &mut size);
            }
            ensure!(size > 0, "cannot determine current Windows user");
            let mut data = vec![0_usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
            if unsafe {
                GetTokenInformation(
                    token.as_raw_handle(),
                    class,
                    data.as_mut_ptr().cast(),
                    size,
                    &mut size,
                )
            } == 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(data)
        };
        Ok(Self {
            data: information(TokenUser)?,
            default_owner: information(TokenOwner)?,
        })
    }
    fn sid(&self) -> PSID {
        unsafe { (*(self.data.as_ptr().cast::<TOKEN_USER>())).User.Sid }
    }
    fn owns(&self, owner: PSID) -> bool {
        // An elevated token can default new std-created temporary directories
        // to its owner group. Accept only this token's actual default owner.
        let default = unsafe { (*(self.default_owner.as_ptr().cast::<TOKEN_OWNER>())).Owner };
        !owner.is_null()
            && (unsafe { EqualSid(owner, self.sid()) } != 0
                || unsafe { EqualSid(owner, default) } != 0)
    }
    fn descriptor(&self, directory: bool) -> Result<Local> {
        let mut sid = null_mut();
        if unsafe { ConvertSidToStringSidW(self.sid(), &mut sid) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let owned = Local(sid.cast());
        let mut length = 0;
        while unsafe { *sid.add(length) } != 0 {
            length += 1;
        }
        let sid = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(sid, length) });
        let inheritance = if directory { "OICI" } else { "" };
        let sddl = format!("O:{sid}D:P(A;{inheritance};FA;;;{sid})(A;{inheritance};FA;;;SY)");
        let sddl = wide(OsStr::new(&sddl))?;
        let mut descriptor = null_mut();
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                null_mut(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        drop(owned);
        Ok(Local(descriptor))
    }
}

fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "private state must not use reparse points"
    );
    Ok(info)
}

fn file_from(handle: HANDLE) -> Result<File> {
    if handle == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn descriptor_for(file: &File) -> Result<(Local, PSID, *mut ACL)> {
    let mut descriptor = null_mut();
    let mut owner = null_mut();
    let mut acl = null_mut();
    let result = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            null_mut(),
            &mut acl,
            null_mut(),
            &mut descriptor,
        )
    };
    if result != 0 {
        return Err(std::io::Error::from_raw_os_error(result as i32).into());
    }
    Ok((Local(descriptor), owner, acl))
}

fn private_acl(file: &File, user: &User, directory: bool, set: bool) -> Result<()> {
    let (_old, owner, actual) = descriptor_for(file)?;
    ensure!(
        user.owns(owner),
        "private state is owned by another Windows user"
    );
    let expected = user.descriptor(directory)?;
    let mut present = 0;
    let mut defaulted = 0;
    let mut acl = null_mut();
    if unsafe { GetSecurityDescriptorDacl(expected.0, &mut present, &mut acl, &mut defaulted) } == 0
    {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        present != 0 && !acl.is_null(),
        "private Windows DACL is missing"
    );
    if set {
        let result = unsafe {
            SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                acl,
                null(),
            )
        };
        if result != 0 {
            return Err(std::io::Error::from_raw_os_error(result as i32).into());
        }
    } else {
        ensure!(!actual.is_null(), "private state has a public Windows DACL");
        let expected =
            unsafe { std::slice::from_raw_parts(acl.cast::<u8>(), (*acl).AclSize as usize) };
        let actual =
            unsafe { std::slice::from_raw_parts(actual.cast::<u8>(), (*actual).AclSize as usize) };
        ensure!(
            expected == actual,
            "private state has permissions for other Windows users"
        );
    }
    Ok(())
}

/// Keep every ancestor open without delete sharing until the operation ends.
pub(super) struct Directory {
    handles: Vec<File>,
}

enum DirectoryCreation {
    Existing,
    Missing,
    New,
}

impl Directory {
    fn open(
        path: &Path,
        creation: DirectoryCreation,
        private_target: bool,
        user: &User,
    ) -> Result<Self> {
        let mut handles = Vec::new();
        let mut prefix = PathBuf::new();
        for component in path.components() {
            prefix.push(component.as_os_str());
            if !matches!(component, Component::Normal(_)) {
                continue;
            }
            let target = prefix == path;
            let exclusive = target && matches!(creation, DirectoryCreation::New);
            if exclusive {
                let parent = handles
                    .last()
                    .context("new private directory requires a dedicated parent")?;
                trusted_write_scope(parent, user, true)?;
            }
            let wide = wide(prefix.as_os_str())?;
            let access = FILE_READ_ATTRIBUTES
                | READ_CONTROL
                | if target && private_target {
                    WRITE_DAC
                } else {
                    0
                };
            let open_existing = || unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    access,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                    null_mut(),
                )
            };
            let mut handle = if exclusive {
                INVALID_HANDLE_VALUE
            } else {
                open_existing()
            };
            if exclusive
                || (handle == INVALID_HANDLE_VALUE
                    && !matches!(creation, DirectoryCreation::Existing)
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound)
            {
                let descriptor = user.descriptor(true)?;
                let attributes = SECURITY_ATTRIBUTES {
                    nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: descriptor.0,
                    bInheritHandle: 0,
                };
                if unsafe { CreateDirectoryW(wide.as_ptr(), &attributes) } == 0 {
                    let error = std::io::Error::last_os_error();
                    if exclusive || error.kind() != std::io::ErrorKind::AlreadyExists {
                        return Err(error.into());
                    }
                }
                handle = open_existing();
            }
            let file = file_from(handle)?;
            ensure!(
                info(&file)?.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
                "state ancestor is not a directory"
            );
            if target && private_target {
                private_acl(&file, user, true, true)?;
            }
            handles.push(file);
        }
        ensure!(!handles.is_empty(), "use a dedicated state directory");
        Ok(Self { handles })
    }
    fn last(&self) -> &File {
        self.handles.last().unwrap()
    }
}

fn trusted_parent(file: &File, user: &User) -> Result<()> {
    trusted_write_scope(file, user, false)
}

fn trusted_write_scope(file: &File, user: &User, allow_system_owner: bool) -> Result<()> {
    let (_descriptor, owner, acl) = descriptor_for(file)?;
    let system = sid("S-1-5-18")?;
    let administrators = sid("S-1-5-32-544")?;
    ensure!(
        user.owns(owner)
            || (allow_system_owner
                && !owner.is_null()
                && (unsafe { EqualSid(owner, system.0) } != 0
                    || unsafe { EqualSid(owner, administrators.0) } != 0)),
        "state parent is owned by another Windows user"
    );
    ensure!(
        !acl.is_null(),
        "state parent has no Windows access restrictions"
    );
    for index in 0..unsafe { (*acl).AceCount } {
        let mut entry = null_mut();
        if unsafe { GetAce(acl, index as u32, &mut entry) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let header = unsafe { &*entry.cast::<ACE_HEADER>() };
        if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 {
            continue;
        }
        ensure!(
            u32::from(header.AceType) == ACCESS_ALLOWED_ACE_TYPE
                || u32::from(header.AceType) == ACCESS_DENIED_ACE_TYPE,
            "state parent has unsupported Windows access rules"
        );
        if u32::from(header.AceType) == ACCESS_DENIED_ACE_TYPE {
            continue;
        }
        let ace = unsafe { &*entry.cast::<ACCESS_ALLOWED_ACE>() };
        let destructive = FILE_WRITE_DATA
            | FILE_APPEND_DATA
            | FILE_DELETE_CHILD
            | FILE_WRITE_ATTRIBUTES
            | DELETE
            | WRITE_DAC
            | WRITE_OWNER
            | GENERIC_WRITE
            | GENERIC_ALL;
        if ace.Mask & destructive == 0 {
            continue;
        }
        let principal = (&ace.SidStart as *const u32).cast_mut().cast();
        ensure!(
            unsafe { EqualSid(principal, user.sid()) } != 0
                || unsafe { EqualSid(principal, system.0) } != 0
                || unsafe { EqualSid(principal, administrators.0) } != 0,
            "state parent permits unsafe shared Windows writes; use a private directory"
        );
    }
    Ok(())
}

fn sid(text: &str) -> Result<Local> {
    let text = wide(OsStr::new(text))?;
    let mut value = null_mut();
    if unsafe { ConvertStringSidToSidW(text.as_ptr(), &mut value) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(Local(value))
}

pub(super) fn create_private_dir_all(path: &Path) -> Result<()> {
    let user = User::current()?;
    Directory::open(path, DirectoryCreation::Missing, true, &user)?;
    Ok(())
}

pub(super) fn create_new_private_dir(path: &Path) -> Result<()> {
    let user = User::current()?;
    Directory::open(path, DirectoryCreation::New, true, &user)?;
    Ok(())
}

fn open_file(path: &Path, mode: Mode, user: &User) -> Result<File> {
    let read = matches!(mode, Mode::Read | Mode::Inspect);
    let descriptor = user.descriptor(false)?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    let access = READ_CONTROL
        | if read {
            GENERIC_READ
        } else if matches!(mode, Mode::Append) {
            WRITE_DAC | GENERIC_READ | FILE_APPEND_DATA
        } else {
            WRITE_DAC | GENERIC_READ | GENERIC_WRITE
        };
    let disposition = match mode {
        Mode::New => CREATE_NEW,
        Mode::Read | Mode::Inspect => OPEN_EXISTING,
        _ => OPEN_ALWAYS,
    };
    let file = file_from(unsafe {
        CreateFileW(
            wide(path.as_os_str())?.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &attributes,
            disposition,
            FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    })?;
    let information = info(&file)?;
    if matches!(mode, Mode::Inspect)
        && information.nNumberOfLinks == 0
        && information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
    {
        let (_descriptor, owner, _acl) = descriptor_for(&file)?;
        ensure!(
            user.owns(owner),
            "state destination is owned by another Windows user"
        );
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "state inode was retired by a concurrent replacement",
        )
        .into());
    }
    ensure!(
        information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0
            && information.nNumberOfLinks == 1,
        "private state must be a plain file with one link"
    );
    if matches!(mode, Mode::Inspect) {
        let (_descriptor, owner, _acl) = descriptor_for(&file)?;
        ensure!(
            user.owns(owner),
            "state destination is owned by another Windows user"
        );
    } else {
        private_acl(&file, user, false, !read)?;
    }
    Ok(file)
}

pub(super) fn open(path: &Path, mode: Mode) -> Result<File> {
    let user = User::current()?;
    let parent = Directory::open(
        path.parent().context("state file has no parent")?,
        if matches!(mode, Mode::Read) {
            DirectoryCreation::Existing
        } else {
            DirectoryCreation::Missing
        },
        false,
        &user,
    )?;
    trusted_parent(parent.last(), &user)?;
    open_file(path, mode, &user)
}

fn destination(path: &Path, user: &User) -> Result<()> {
    loop {
        match std::fs::symlink_metadata(path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        }
        match open_file(path, Mode::Inspect, user) {
            Ok(_) => return Ok(()),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
}

pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let user = User::current()?;
    let parent_path = path.parent().context("state file has no parent")?;
    let parent = Directory::open(parent_path, DirectoryCreation::Missing, false, &user)?;
    trusted_parent(parent.last(), &user)?;
    destination(path, &user)?;
    let (mut file, temporary) = loop {
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("state temporary name: {e}"))?;
        let temporary = parent_path.join(format!(".decfit-{}.tmp", hex::encode(random)));
        match open_file(&temporary, Mode::New, &user) {
            Ok(file) => break (file, temporary),
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    };
    let result = (|| -> Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        destination(path, &user)?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}

/// Remove through opened handles. Ancestors cannot be renamed while they are
/// held, and reparse-point children are deleted as links, never traversed.
pub(super) fn remove_owned_dir_all(path: &Path) -> Result<()> {
    let user = User::current()?;
    let parent = match Directory::open(
        path.parent().context("managed removal has no parent")?,
        DirectoryCreation::Existing,
        false,
        &user,
    ) {
        Ok(parent) => parent,
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            return Ok(());
        }
        Err(error) => return Err(error),
    };
    trusted_parent(parent.last(), &user)?;
    let volume = info(parent.last())?.dwVolumeSerialNumber;
    remove_node(path, &user, volume, true, 0)
}
fn remove_node(path: &Path, user: &User, volume: u32, root: bool, depth: usize) -> Result<()> {
    ensure!(depth < 256, "managed removal tree is too deep");
    let handle = unsafe {
        CreateFileW(
            wide(path.as_os_str())?.as_ptr(),
            DELETE | READ_CONTROL | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::NotFound {
            return Ok(());
        }
        return Err(error.into());
    }
    let file = unsafe { File::from_raw_handle(handle) };
    let mut information: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    ensure!(
        information.dwVolumeSerialNumber == volume,
        "managed removal crosses a filesystem"
    );
    let (_descriptor, owner, _acl) = descriptor_for(&file)?;
    ensure!(
        user.owns(owner),
        "managed removal entry is owned by another Windows user"
    );
    let directory = information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0;
    let reparse = information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
    ensure!(
        !root || (directory && !reparse),
        "managed removal root must be a directory, not a reparse point"
    );
    if directory && !reparse {
        // The open directory excludes delete sharing, so this path remains
        // attached to the same inode throughout enumeration and recursion.
        for entry in std::fs::read_dir(path)? {
            let entry = entry?;
            remove_node(&entry.path(), user, volume, false, depth + 1)?;
        }
    }
    let mut disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
    if unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&mut disposition as *mut FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error()).context("deleting the opened managed entry");
    }
    // The selected entry is removed when its final handle closes.
    drop(file);
    Ok(())
}

// Installed package files can be administrator-owned. Leave their ACL intact.
pub(super) fn open_package_input(path: &Path) -> Result<PackageInput> {
    let user = User::current()?;
    let ancestors = Directory::open(
        path.parent().context("input has no parent")?,
        DirectoryCreation::Existing,
        false,
        &user,
    )?;
    trusted_write_scope(ancestors.last(), &user, true)?;
    let file = file_from(unsafe {
        CreateFileW(
            wide(path.as_os_str())?.as_ptr(),
            GENERIC_READ | FILE_READ_ATTRIBUTES,
            FILE_SHARE_READ,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT,
            null_mut(),
        )
    })?;
    let identity = info(&file)?;
    ensure!(
        identity.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0 && identity.nNumberOfLinks == 1,
        "package input must be a plain file with one link"
    );
    trusted_write_scope(&file, &user, true)?;
    Ok(PackageInput {
        file,
        _ancestors: ancestors,
    })
}
