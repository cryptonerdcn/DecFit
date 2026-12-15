use super::*;
use anyhow::{Context, bail, ensure};
use std::ffi::CString;
use std::io::Write;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;

pub(super) enum Mode {
    New,
    Append,
    Lock,
    Read,
    PackageRead,
}

fn cstring(value: &std::ffi::OsStr) -> Result<CString> {
    CString::new(value.as_bytes()).context("state path contains NUL")
}

fn metadata(file: &File) -> Result<libc::stat> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(file.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(unsafe { stat.assume_init() })
}

fn safe_parent(file: &File) -> Result<()> {
    safe_write_scope(file, &metadata(file)?, true)
}

fn safe_write_scope(file: &File, stat: &libc::stat, allow_sticky_directory: bool) -> Result<()> {
    let owner = unsafe { libc::geteuid() };
    ensure!(
        stat.st_uid == owner || stat.st_uid == 0,
        "state parent is owned by another user"
    );
    ensure!(
        stat.st_mode & 0o022 == 0 || (allow_sticky_directory && stat.st_mode & libc::S_ISVTX != 0),
        "state parent permits unsafe shared writes; use a private directory"
    );
    check_acl(file, false)?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn check_acl(file: &File, private_read: bool) -> Result<()> {
    unsafe extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut libc::c_void;
        fn acl_get_entry(
            acl: *mut libc::c_void,
            index: libc::c_int,
            entry: *mut *mut libc::c_void,
        ) -> libc::c_int;
        fn acl_get_tag_type(entry: *mut libc::c_void, tag: *mut libc::c_int) -> libc::c_int;
        fn acl_get_permset_mask_np(entry: *mut libc::c_void, mask: *mut u64) -> libc::c_int;
        fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
    }
    let acl = unsafe { acl_get_fd_np(file.as_raw_fd(), 0x100) };
    if acl.is_null() {
        let error = std::io::Error::last_os_error();
        // Darwin represents an absent extended ACL as ENOENT, including for
        // an already opened root or a new private file on APFS.
        if error.raw_os_error() == Some(libc::ENOENT) {
            return Ok(());
        }
        return Err(error.into());
    }
    let result = (|| -> Result<()> {
        let mut index = 0; // ACL_FIRST_ENTRY, then ACL_NEXT_ENTRY.
        loop {
            let mut entry = std::ptr::null_mut();
            if unsafe { acl_get_entry(acl, index, &mut entry) } != 0 {
                let error = std::io::Error::last_os_error();
                if matches!(
                    error.raw_os_error(),
                    Some(libc::EINVAL) | Some(libc::ENOENT)
                ) {
                    break;
                }
                return Err(error.into());
            }
            index = -1;
            let mut tag = 0;
            let mut mask = 0;
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0
                || unsafe { acl_get_permset_mask_np(entry, &mut mask) } != 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
            let write = (1 << 2)
                | (1 << 4)
                | (1 << 5)
                | (1 << 6)
                | (1 << 8)
                | (1 << 10)
                | (1 << 12)
                | (1 << 13);
            let forbidden = write | if private_read { (1 << 1) | (1 << 9) } else { 0 };
            ensure!(
                tag != 1 || mask & forbidden == 0,
                "state has an extended ACL grant; use a private directory"
            );
        }
        Ok(())
    })();
    unsafe {
        acl_free(acl);
    }
    result
}

#[cfg(not(target_os = "macos"))]
fn check_acl(_file: &File, _private_read: bool) -> Result<()> {
    Ok(())
}

#[cfg(target_os = "macos")]
fn clear_acl(file: &File) -> Result<()> {
    unsafe extern "C" {
        fn acl_init(count: libc::c_int) -> *mut libc::c_void;
        fn acl_set_fd_np(fd: libc::c_int, acl: *mut libc::c_void, kind: libc::c_int)
        -> libc::c_int;
        fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
    }
    let acl = unsafe { acl_init(0) };
    if acl.is_null() {
        return Err(std::io::Error::last_os_error().into());
    }
    let result = unsafe { acl_set_fd_np(file.as_raw_fd(), acl, 0x100) };
    let error = std::io::Error::last_os_error();
    unsafe {
        acl_free(acl);
    }
    if result != 0 {
        return Err(error.into());
    }
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn clear_acl(_file: &File) -> Result<()> {
    Ok(())
}

fn directory(path: &Path, create: bool, access: libc::c_int) -> Result<File> {
    let flags = access | libc::O_CLOEXEC | libc::O_DIRECTORY;
    let fd = unsafe { libc::open(c"/".as_ptr(), flags) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut current = unsafe { File::from_raw_fd(fd) };
    safe_parent(&current)?;
    for component in path.components() {
        match component {
            Component::RootDir | Component::CurDir => continue,
            Component::Normal(value) => {
                let name = cstring(value)?;
                let flags = flags | libc::O_NOFOLLOW;
                let mut fd = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
                let mut created = false;
                if fd < 0
                    && create
                    && std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound
                {
                    safe_parent(&current)?;
                    if unsafe { libc::mkdirat(current.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
                        let error = std::io::Error::last_os_error();
                        if error.kind() != std::io::ErrorKind::AlreadyExists {
                            return Err(error.into());
                        }
                    } else {
                        created = true;
                    }
                    fd = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
                }
                if fd < 0 {
                    return Err(std::io::Error::last_os_error())
                        .context("opening state directory without following links");
                }
                current = unsafe { File::from_raw_fd(fd) };
                if created {
                    ensure!(
                        metadata(&current)?.st_uid == unsafe { libc::geteuid() },
                        "new state directory was replaced by another user"
                    );
                    clear_acl(&current)?;
                }
                // A stable descriptor alone does not make a hostile ancestor
                // an approved location for later state reads or replacements.
                safe_parent(&current)?;
            }
            _ => bail!("unsafe state directory component"),
        }
    }
    Ok(current)
}

fn file_parent(path: &Path, create: bool, access: libc::c_int) -> Result<(File, CString)> {
    let parent = path.parent().context("state file has no parent")?;
    let name = cstring(path.file_name().context("state file has no name")?)?;
    let directory = directory(parent, create, access)?;
    safe_parent(&directory)?;
    Ok((directory, name))
}

fn entry_stat(parent: &File, name: &CString) -> Result<Option<libc::stat>> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe {
        libc::fstatat(
            parent.as_raw_fd(),
            name.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    } != 0
    {
        let error = std::io::Error::last_os_error();
        if error.kind() == std::io::ErrorKind::NotFound {
            return Ok(None);
        }
        return Err(error.into());
    }
    Ok(Some(unsafe { stat.assume_init() }))
}

fn same_entry(left: &libc::stat, right: &libc::stat) -> bool {
    left.st_dev == right.st_dev && left.st_ino == right.st_ino
}

struct DirectoryEntries(*mut libc::DIR);

impl Drop for DirectoryEntries {
    fn drop(&mut self) {
        unsafe { libc::closedir(self.0) };
    }
}

fn directory_entries(directory: &File) -> Result<Vec<CString>> {
    // Open a separate directory stream, anchored at the same directory inode.
    let fd = unsafe {
        libc::openat(
            directory.as_raw_fd(),
            c".".as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let raw = unsafe { libc::fdopendir(fd) };
    if raw.is_null() {
        let error = std::io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(error.into());
    }
    let stream = DirectoryEntries(raw);
    let mut entries = Vec::new();
    loop {
        #[cfg(target_os = "macos")]
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(target_os = "linux")]
        unsafe {
            *libc::__errno_location() = 0;
        }
        let entry = unsafe { libc::readdir(stream.0) };
        if entry.is_null() {
            let error = std::io::Error::last_os_error();
            ensure!(
                error.raw_os_error() == Some(0),
                "reading managed directory: {error}"
            );
            break;
        }
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name.to_bytes() != b"." && name.to_bytes() != b".." {
            entries.push(name.to_owned());
        }
    }
    Ok(entries)
}

fn remove_directory_at(parent: &File, name: &CString, depth: usize) -> Result<()> {
    ensure!(depth < 1024, "managed directory nesting is too deep");
    let Some(before) = entry_stat(parent, name)? else {
        return Ok(());
    };
    ensure!(
        before.st_mode & libc::S_IFMT == libc::S_IFDIR,
        "managed removal root must be a directory, not a link or special file"
    );
    let fd = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error())
            .context("opening managed removal directory without following links");
    }
    let directory = unsafe { File::from_raw_fd(fd) };
    let opened = metadata(&directory)?;
    ensure!(
        same_entry(&before, &opened),
        "managed removal directory changed"
    );
    ensure!(
        opened.st_uid == unsafe { libc::geteuid() },
        "managed removal directory is owned by another user"
    );
    safe_parent(&directory)?;
    for entry in directory_entries(&directory)? {
        let Some(stat) = entry_stat(&directory, &entry)? else {
            continue;
        };
        if stat.st_mode & libc::S_IFMT == libc::S_IFDIR {
            ensure!(
                stat.st_dev == opened.st_dev,
                "managed removal crosses a filesystem"
            );
            remove_directory_at(&directory, &entry, depth + 1)?;
        } else if unsafe { libc::unlinkat(directory.as_raw_fd(), entry.as_ptr(), 0) } != 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() != std::io::ErrorKind::NotFound {
                return Err(error.into());
            }
        }
    }
    let current = entry_stat(parent, name)?.context("managed removal directory disappeared")?;
    ensure!(
        same_entry(&opened, &current),
        "managed removal directory was replaced"
    );
    if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

pub(super) fn remove_owned_dir_all(path: &Path) -> Result<()> {
    let (parent, name) = match file_parent(path, false, libc::O_RDONLY) {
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
    remove_directory_at(&parent, &name, 0)
}

fn existing_destination(parent: &File, name: &CString) -> Result<()> {
    loop {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe {
            libc::fstatat(
                parent.as_raw_fd(),
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::NotFound {
                return Ok(());
            }
            return Err(error.into());
        }
        let stat = unsafe { stat.assume_init() };
        ensure!(
            stat.st_mode & libc::S_IFMT == libc::S_IFREG,
            "state destination must be a plain file with one link"
        );
        ensure!(
            stat.st_uid == unsafe { libc::geteuid() },
            "state destination is owned by another user"
        );
        // A competing atomic rename can retire this exact inode after name lookup
        // and before the kernel returns its metadata. Re-check the name in that
        // case only; a live inode with multiple links is still rejected.
        if stat.st_nlink == 0 {
            continue;
        }
        ensure!(
            stat.st_nlink == 1,
            "state destination must be a plain file with one link"
        );
        return Ok(());
    }
}

fn private_file(file: &File, read_only: bool) -> Result<()> {
    let stat = metadata(file)?;
    ensure!(
        stat.st_mode & libc::S_IFMT == libc::S_IFREG && stat.st_nlink == 1,
        "private state must be a plain file with one link"
    );
    ensure!(
        stat.st_uid == unsafe { libc::geteuid() },
        "private state is owned by another user"
    );
    if read_only {
        ensure!(
            stat.st_mode & 0o077 == 0,
            "private state has permissions for other users"
        );
        check_acl(file, true)?;
    } else if unsafe { libc::fchmod(file.as_raw_fd(), 0o600) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if !read_only {
        clear_acl(file)?;
    }
    Ok(())
}

pub(super) fn create_private_dir_all(path: &Path) -> Result<()> {
    ensure!(
        path.file_name().is_some(),
        "use a dedicated private directory"
    );
    let directory = directory(path, true, libc::O_RDONLY)?;
    private_directory(&directory)
}

pub(super) fn create_new_private_dir(path: &Path) -> Result<()> {
    let (parent, name) = file_parent(path, true, libc::O_RDONLY)?;
    let fd = parent.as_raw_fd();
    if unsafe { libc::mkdirat(fd, name.as_ptr(), 0o700) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let directory = unsafe {
        libc::openat(
            fd,
            name.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        )
    };
    if directory < 0 {
        return Err(std::io::Error::last_os_error()).context("opening new private directory");
    }
    private_directory(&unsafe { File::from_raw_fd(directory) })
}

fn private_directory(directory: &File) -> Result<()> {
    let stat = metadata(directory)?;
    ensure!(
        stat.st_uid == unsafe { libc::geteuid() },
        "private directory is owned by another user"
    );
    if unsafe { libc::fchmod(directory.as_raw_fd(), 0o700) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    clear_acl(directory)?;
    Ok(())
}

pub(super) fn open(path: &Path, mode: Mode) -> Result<File> {
    let read_only = matches!(mode, Mode::Read | Mode::PackageRead);
    let access = match mode {
        // Seatbelt allows searching ancestors of the selected package.
        #[cfg(target_os = "macos")]
        Mode::PackageRead => libc::O_SEARCH,
        _ => libc::O_RDONLY,
    };
    let (parent, name) = file_parent(path, !read_only, access)?;
    let flags = libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | libc::O_NONBLOCK
        | match mode {
            Mode::Read | Mode::PackageRead => libc::O_RDONLY,
            Mode::New => libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
            Mode::Append => libc::O_WRONLY | libc::O_APPEND | libc::O_CREAT,
            Mode::Lock => libc::O_RDWR | libc::O_CREAT,
        };
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags, 0o600) };
    if fd < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let file = unsafe { File::from_raw_fd(fd) };
    if matches!(mode, Mode::PackageRead) {
        let stat = metadata(&file)?;
        ensure!(
            stat.st_mode & libc::S_IFMT == libc::S_IFREG && stat.st_nlink == 1,
            "package input must be a regular file with one link"
        );
        safe_write_scope(&parent, &metadata(&parent)?, false)?;
        safe_write_scope(&file, &stat, false)?;
    } else {
        private_file(&file, read_only)?;
    }
    Ok(file)
}

pub(super) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let (parent, name) = file_parent(path, true, libc::O_RDONLY)?;
    existing_destination(&parent, &name)?;
    let (mut file, temporary) = loop {
        let mut random = [0_u8; 16];
        getrandom::fill(&mut random).map_err(|e| anyhow::anyhow!("state temporary name: {e}"))?;
        let temporary = CString::new(format!(".decfit-{}.tmp", hex::encode(random)))?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd >= 0 {
            break (unsafe { File::from_raw_fd(fd) }, temporary);
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(error.into());
        }
    };
    let result = (|| -> Result<()> {
        private_file(&file, false)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        existing_destination(&parent, &name)?;
        if unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                temporary.as_ptr(),
                parent.as_raw_fd(),
                name.as_ptr(),
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    })();
    if result.is_err() {
        unsafe {
            libc::unlinkat(parent.as_raw_fd(), temporary.as_ptr(), 0);
        }
    }
    result
}
