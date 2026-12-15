//! Windows resource queries and file locks; no user development tools are used.
use anyhow::{Context, Result, bail};
use std::{
    fs::File,
    io,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    path::{Path, PathBuf},
};
use windows_sys::{
    Wdk::System::SystemServices::RtlGetVersion,
    Win32::{
        Storage::FileSystem::{
            GetDiskFreeSpaceExW, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
            UnlockFileEx,
        },
        System::{
            IO::OVERLAPPED,
            Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX, OSVERSIONINFOW},
        },
    },
};

pub fn wide(value: &std::ffi::OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

pub fn disk_available(path: &Path) -> Result<u64> {
    let path = path
        .ancestors()
        .find(|p| p.exists())
        .context("cache volume is unavailable")?;
    let path = wide(path.as_os_str());
    let mut free = 0;
    if unsafe {
        GetDiskFreeSpaceExW(
            path.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error()).context("checking free space on the cache volume");
    }
    Ok(free)
}

pub fn memory_gib() -> Result<u64> {
    let mut info: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    info.dwLength = std::mem::size_of_val(&info) as u32;
    if unsafe { GlobalMemoryStatusEx(&mut info) } == 0 {
        return Err(io::Error::last_os_error()).context("checking physical memory");
    }
    Ok(info.ullTotalPhys / 1024 / 1024 / 1024)
}

pub fn os_version() -> Result<String> {
    let mut info: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    info.dwOSVersionInfoSize = std::mem::size_of_val(&info) as u32;
    if unsafe { RtlGetVersion(&mut info) } < 0 {
        bail!("cannot read the Windows version")
    }
    Ok(format!(
        "{}.{}.{}",
        info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber
    ))
}

pub fn registry_string(key: &str, value: &str) -> Result<String> {
    let key = wide(std::ffi::OsStr::new(key));
    let value = wide(std::ffi::OsStr::new(value));
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32))
            .context("reading Windows hardware identity");
    }
    let count = size as usize / 2;
    if count > buffer.len() {
        bail!("registry string exceeds its buffer")
    }
    let end = buffer[..count]
        .iter()
        .position(|v| *v == 0)
        .unwrap_or(count);
    Ok(String::from_utf16(&buffer[..end])?.trim().to_owned())
}

fn optional_docker_from_directories(
    directories: impl IntoIterator<Item = PathBuf>,
) -> Option<PathBuf> {
    directories
        .into_iter()
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join("docker.exe"))
        .find(|path| path.is_file())
}

/// Read-only optional discovery. Do not start a daemon or contact its context.
pub fn optional_docker() -> Option<PathBuf> {
    let mut directories: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default();
    if let Some(path) = std::env::var_os("ProgramFiles") {
        directories.push(PathBuf::from(path).join("Docker/Docker/resources/bin"));
    }
    if let Some(path) = std::env::var_os("LOCALAPPDATA") {
        directories.push(PathBuf::from(path).join("Programs/DockerDesktop/resources/bin"));
    }
    optional_docker_from_directories(directories)
}

pub fn lock(file: &File) -> Result<()> {
    let mut offset: OVERLAPPED = unsafe { std::mem::zeroed() };
    if unsafe {
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut offset,
        )
    } == 0
    {
        return Err(io::Error::last_os_error())
            .context("another DecFit operation is modifying this cache; wait and retry");
    }
    Ok(())
}

pub fn unlock(file: &File) {
    let mut offset: OVERLAPPED = unsafe { std::mem::zeroed() };
    unsafe {
        UnlockFileEx(file.as_raw_handle(), 0, 1, 0, &mut offset);
    }
}

/// Dependencies come from this verified library directory or Windows system
/// directories. The current directory and the user's PATH are excluded.
pub fn load_library(path: &Path) -> Result<libloading::Library> {
    let path = path
        .canonicalize()
        .context("native library is unavailable")?;
    let library = unsafe {
        libloading::os::windows::Library::load_with_flags(&path, 0x00000100 | 0x00000800)
    }
    .context("loading verified DLL and its local/system dependencies")?;
    Ok(library.into())
}

pub fn backend_search_directory(path: &Path) -> Result<()> {
    use windows_sys::Win32::System::LibraryLoader::{
        AddDllDirectory, LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_LIBRARY_SEARCH_USER_DIRS,
        SetDefaultDllDirectories,
    };
    static DIRECTORY: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let path = path.canonicalize()?;
    if let Some(existing) = DIRECTORY.get() {
        if existing != &path {
            anyhow::bail!(
                "a different native DLL generation is already loaded; restart the service"
            )
        }
        return Ok(());
    }
    if unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_USER_DIRS)
    } == 0
    {
        return Err(io::Error::last_os_error()).context("setting DLL search policy");
    }
    if unsafe { AddDllDirectory(wide(path.as_os_str()).as_ptr()) }.is_null() {
        return Err(io::Error::last_os_error()).context("adding fixed backend directory");
    }
    let _ = DIRECTORY.set(path);
    Ok(())
}

pub fn sha256_file(path: &Path) -> Result<String> {
    use std::io::Read;
    use windows_sys::Win32::Security::Cryptography::*;
    struct Provider(BCRYPT_ALG_HANDLE);
    impl Drop for Provider {
        fn drop(&mut self) {
            unsafe {
                BCryptCloseAlgorithmProvider(self.0, 0);
            }
        }
    }
    struct Hash(BCRYPT_HASH_HANDLE);
    impl Drop for Hash {
        fn drop(&mut self) {
            unsafe {
                BCryptDestroyHash(self.0);
            }
        }
    }
    fn check(status: i32) -> Result<()> {
        if status < 0 {
            bail!("Windows SHA-256 failed: {status:#x}")
        }
        Ok(())
    }
    let mut provider = std::ptr::null_mut();
    check(unsafe {
        BCryptOpenAlgorithmProvider(&mut provider, BCRYPT_SHA256_ALGORITHM, std::ptr::null(), 0)
    })?;
    let provider = Provider(provider);
    let mut hash = std::ptr::null_mut();
    check(unsafe {
        BCryptCreateHash(
            provider.0,
            &mut hash,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
            0,
            0,
        )
    })?;
    let hash = Hash(hash);
    let mut file = File::open(path)?;
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        check(unsafe { BCryptHashData(hash.0, buffer.as_ptr(), n as u32, 0) })?;
    }
    let mut digest = [0u8; 32];
    check(unsafe { BCryptFinishHash(hash.0, digest.as_mut_ptr(), 32, 0) })?;
    Ok(hex::encode(digest))
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct NvidiaGpu {
    pub name: String,
    pub total_vram_bytes: u64,
    pub free_vram_bytes: u64,
    pub driver: String,
    pub compute_capability: String,
}
pub fn nvidia_gpus() -> Result<Vec<NvidiaGpu>> {
    use std::ffi::{CStr, c_char, c_void};
    let library = load_library(
        &PathBuf::from(std::env::var_os("SystemRoot").context("SystemRoot is missing")?)
            .join("System32/nvml.dll"),
    )?;
    unsafe {
        let init = library.get::<unsafe extern "C" fn() -> u32>(b"nvmlInit_v2\0")?;
        if init() != 0 {
            bail!("NVIDIA driver query unavailable")
        }
        let query = (|| -> Result<Vec<NvidiaGpu>> {
            let count =
                library.get::<unsafe extern "C" fn(*mut u32) -> u32>(b"nvmlDeviceGetCount_v2\0")?;
            let handle = library.get::<unsafe extern "C" fn(u32, *mut *mut c_void) -> u32>(
                b"nvmlDeviceGetHandleByIndex_v2\0",
            )?;
            let name = library.get::<unsafe extern "C" fn(*mut c_void, *mut c_char, u32) -> u32>(
                b"nvmlDeviceGetName\0",
            )?;
            #[repr(C)]
            struct Memory {
                total: u64,
                free: u64,
                used: u64,
            }
            let memory = library.get::<unsafe extern "C" fn(*mut c_void, *mut Memory) -> u32>(
                b"nvmlDeviceGetMemoryInfo\0",
            )?;
            let driver = library.get::<unsafe extern "C" fn(*mut c_char, u32) -> u32>(
                b"nvmlSystemGetDriverVersion\0",
            )?;
            let capability = library
                .get::<unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> u32>(
                    b"nvmlDeviceGetCudaComputeCapability\0",
                )?;
            let mut driver_text = [0i8; 96];
            let mut total = 0;
            if driver(driver_text.as_mut_ptr(), 96) != 0 || count(&mut total) != 0 || total > 32 {
                bail!("NVIDIA driver query failed")
            }
            let driver = CStr::from_ptr(driver_text.as_ptr())
                .to_string_lossy()
                .into_owned();
            let mut result = Vec::new();
            for i in 0..total {
                let mut device = std::ptr::null_mut();
                let mut title = [0i8; 96];
                let mut mem = Memory {
                    total: 0,
                    free: 0,
                    used: 0,
                };
                let (mut major, mut minor) = (0, 0);
                if handle(i, &mut device) != 0
                    || name(device, title.as_mut_ptr(), 96) != 0
                    || memory(device, &mut mem) != 0
                    || capability(device, &mut major, &mut minor) != 0
                {
                    continue;
                }
                result.push(NvidiaGpu {
                    name: CStr::from_ptr(title.as_ptr())
                        .to_string_lossy()
                        .into_owned(),
                    total_vram_bytes: mem.total,
                    free_vram_bytes: mem.free,
                    driver: driver.clone(),
                    compute_capability: format!("{major}.{minor}"),
                });
            }
            Ok(result)
        })();
        if let Ok(shutdown) = library.get::<unsafe extern "C" fn() -> u32>(b"nvmlShutdown\0") {
            shutdown();
        }
        query
    }
}
