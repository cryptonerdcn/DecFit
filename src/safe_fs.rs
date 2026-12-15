//! Private state and report writes. Never follow a caller-planted file link.
//!
//! On Unix, directory descriptors anchor every write across path renames. On
//! Windows, directory handles exclude delete sharing while an operation runs.
use anyhow::Result;
use std::fs::File;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

#[cfg(unix)]
#[path = "safe_fs/unix.rs"]
mod unix;
#[cfg(windows)]
#[path = "safe_fs/windows.rs"]
mod windows;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
use windows as platform;

fn absolute(path: &Path) -> Result<PathBuf> {
    let path = std::path::absolute(path)?;
    anyhow::ensure!(
        !path.components().any(|c| matches!(c, Component::ParentDir)),
        "private state paths must not contain parent components"
    );
    #[cfg(windows)]
    {
        use std::path::Prefix;
        anyhow::ensure!(
            matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))),
            "private state requires a local disk path"
        );
        for component in path.components() {
            if let Component::Normal(name) = component {
                let name = name.to_string_lossy();
                let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
                let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                    || (stem.len() == 4
                        && (stem.starts_with("COM") || stem.starts_with("LPT"))
                        && stem.as_bytes()[3].is_ascii_digit()
                        && stem.as_bytes()[3] != b'0');
                anyhow::ensure!(
                    !name.contains(':') && !name.ends_with(['.', ' ']) && !reserved,
                    "private state path contains an unsafe Windows file name"
                );
            }
        }
        // Raw Win32 file APIs need the verbatim disk prefix beyond MAX_PATH.
        // This is a lexical transformation; no filesystem link is resolved.
        if matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
        {
            let mut verbatim = std::ffi::OsString::from(r"\\?\");
            verbatim.push(path.as_os_str());
            return Ok(PathBuf::from(verbatim));
        }
    }
    // These are fixed macOS system aliases, not user-controlled links. All
    // components after the mapping are still opened without following links.
    #[cfg(target_os = "macos")]
    for (alias, target) in [("/var", "/private/var"), ("/tmp", "/private/tmp")] {
        if let Ok(rest) = path.strip_prefix(alias) {
            return Ok(Path::new(target).join(rest));
        }
    }
    Ok(path)
}

/// Use only for a DecFit-managed directory. Existing ancestors are not chmod'ed.
pub fn create_private_dir_all(path: &Path) -> Result<()> {
    platform::create_private_dir_all(&absolute(path)?)
}

/// Create a private directory without claiming an existing destination.
pub fn create_new_private_dir(path: &Path) -> Result<()> {
    platform::create_new_private_dir(&absolute(path)?)
}

pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    platform::atomic_write(&absolute(path)?, bytes)
}

pub fn create_new_private(path: &Path) -> Result<File> {
    platform::open(&absolute(path)?, platform::Mode::New)
}

pub fn open_private_append(path: &Path) -> Result<File> {
    platform::open(&absolute(path)?, platform::Mode::Append)
}

pub fn open_private_lock(path: &Path) -> Result<File> {
    platform::open(&absolute(path)?, platform::Mode::Lock)
}

/// Open a resumable managed download without truncating a planted link first.
pub fn open_private_resume(path: &Path) -> Result<File> {
    platform::open(&absolute(path)?, platform::Mode::Lock)
}

pub fn read_private(path: &Path) -> Result<Vec<u8>> {
    let mut file = platform::open(&absolute(path)?, platform::Mode::Read)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(crate) struct PackageInput {
    pub(crate) file: File,
    #[cfg(windows)]
    _ancestors: windows::Directory,
}

/// Read a fixed package file without following links. On Windows the returned
/// handle also keeps the file and its directories from being replaced.
pub(crate) fn open_package_input(path: &Path) -> Result<PackageInput> {
    let path = absolute(path)?;
    #[cfg(unix)]
    return Ok(PackageInput {
        file: unix::open(&path, unix::Mode::PackageRead)?,
    });
    #[cfg(windows)]
    return windows::open_package_input(&path);
}

/// Remove a managed tree through opened directories, without resolving links.
/// A missing tree is a no-op. The selected root itself must be a directory.
pub fn remove_owned_dir_all(path: &Path) -> Result<()> {
    platform::remove_owned_dir_all(&absolute(path)?)
}
