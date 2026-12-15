//! Read Windows process identity using handles, not shell text or PID alone.
use anyhow::{Context, Result, bail};
use std::io;
use windows_sys::{
    Wdk::System::Threading::{NtQueryInformationProcess, ProcessCommandLineInformation},
    Win32::{
        Foundation::{
            CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, LocalFree, UNICODE_STRING,
        },
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
            Threading::{
                GetExitCodeProcess, GetProcessTimes, OpenProcess,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_QUOTA, PROCESS_SYNCHRONIZE,
                PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
            },
        },
        UI::Shell::CommandLineToArgvW,
    },
};

pub struct Handle(pub HANDLE);
// A process/job handle is valid across threads and closed once by this owner.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub fn open(pid: u32, access: u32) -> Result<Handle> {
    let handle = unsafe { OpenProcess(access, 0, pid) };
    if handle.is_null() {
        return Err(io::Error::last_os_error()).context("opening the recorded process");
    }
    Ok(Handle(handle))
}

pub fn is_active(pid: u32) -> bool {
    if pid == 0 {
        return true;
    }
    match open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(handle) => {
            let mut exit = 259;
            (unsafe { GetExitCodeProcess(handle.0, &mut exit) }) == 0 || exit == 259
        }
        Err(error) => !error
            .downcast_ref::<io::Error>()
            .is_some_and(|e| e.raw_os_error() == Some(87)),
    }
}

pub fn created_time(pid: u32) -> Result<u64> {
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    creation(&handle)
}
pub fn creation(handle: &Handle) -> Result<u64> {
    let mut times: [FILETIME; 4] = unsafe { std::mem::zeroed() };
    let [created, exit, kernel, user] = &mut times;
    if unsafe { GetProcessTimes(handle.0, created, exit, kernel, user) } == 0 {
        return Err(io::Error::last_os_error()).context("reading process creation time");
    }
    Ok((times[0].dwHighDateTime as u64) << 32 | times[0].dwLowDateTime as u64)
}

pub fn parent_pid(pid: u32) -> Result<u32> {
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error()).context("reading the process parent");
    }
    let snapshot = Handle(raw);
    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of_val(&entry) as u32;
    let mut found = unsafe { Process32FirstW(snapshot.0, &mut entry) };
    while found != 0 {
        if entry.th32ProcessID == pid {
            return Ok(entry.th32ParentProcessID);
        }
        found = unsafe { Process32NextW(snapshot.0, &mut entry) };
    }
    bail!("process parent is unavailable")
}

pub fn arguments(pid: u32) -> Result<Vec<String>> {
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
    arguments_on_handle(&handle)
}

fn arguments_on_handle(handle: &Handle) -> Result<Vec<String>> {
    let mut needed = 0;
    unsafe {
        NtQueryInformationProcess(
            handle.0,
            ProcessCommandLineInformation,
            std::ptr::null_mut(),
            0,
            &mut needed,
        );
    }
    if !(std::mem::size_of::<UNICODE_STRING>() as u32..=1024 * 1024).contains(&needed) {
        bail!("invalid process command-line buffer length")
    }
    // usize storage keeps the returned UNICODE_STRING aligned.
    let mut buffer = vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
    let status = unsafe {
        NtQueryInformationProcess(
            handle.0,
            ProcessCommandLineInformation,
            buffer.as_mut_ptr().cast(),
            needed,
            &mut needed,
        )
    };
    if status < 0 {
        bail!("cannot verify process arguments (NTSTATUS {status:#x})")
    }
    let value = unsafe { &*buffer.as_ptr().cast::<UNICODE_STRING>() };
    let start = value.Buffer as usize;
    let base = buffer.as_ptr() as usize;
    let end = base + buffer.len() * std::mem::size_of::<usize>();
    if value.Length % 2 != 0
        || start < base
        || start
            .checked_add(value.Length as usize)
            .is_none_or(|end_value| end_value > end)
    {
        bail!("process command line has invalid bounds")
    }
    let mut command =
        unsafe { std::slice::from_raw_parts(value.Buffer, value.Length as usize / 2) }.to_vec();
    command.push(0);
    let mut count = 0;
    let parsed = unsafe { CommandLineToArgvW(command.as_ptr(), &mut count) };
    if parsed.is_null() {
        return Err(io::Error::last_os_error()).context("parsing process arguments");
    }
    let result = (|| {
        if !(1..=4096).contains(&count) {
            bail!("invalid process argument count")
        }
        let mut args = Vec::with_capacity(count as usize);
        for pointer in unsafe { std::slice::from_raw_parts(parsed, count as usize) } {
            let mut len = 0;
            while unsafe { *(*pointer).add(len) } != 0 {
                len += 1;
            }
            args.push(String::from_utf16(unsafe {
                std::slice::from_raw_parts(*pointer, len)
            })?);
        }
        Ok(args)
    })();
    unsafe {
        LocalFree(parsed.cast());
    }
    result
}

pub struct Identity {
    pub executable: std::path::PathBuf,
    pub created: u64,
    pub arguments: Vec<String>,
}
fn image_on_handle(handle: &Handle) -> Result<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buffer = vec![0u16; 32768];
    let mut length = buffer.len() as u32;
    if unsafe {
        windows_sys::Win32::System::Threading::QueryFullProcessImageNameW(
            handle.0,
            0,
            buffer.as_mut_ptr(),
            &mut length,
        )
    } == 0
    {
        return Err(io::Error::last_os_error()).context("reading process executable");
    }
    Ok(std::path::PathBuf::from(std::ffi::OsString::from_wide(
        &buffer[..length as usize],
    )))
}
pub fn identity(pid: u32) -> Result<Option<Identity>> {
    let handle = match open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(handle) => handle,
        Err(_) if !is_active(pid) => return Ok(None),
        Err(error) => return Err(error),
    };
    let query = (|| -> Result<Identity> {
        Ok(Identity {
            executable: image_on_handle(&handle)?,
            created: creation(&handle)?,
            arguments: arguments_on_handle(&handle)?,
        })
    })();
    let mut exit = 259;
    if unsafe { GetExitCodeProcess(handle.0, &mut exit) } != 0 && exit != 259 {
        return Ok(None);
    }
    query.map(Some)
}

pub struct Job(Handle);
impl Job {
    pub fn for_process(pid: u32) -> Result<Self> {
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error()).context("creating a managed process job");
        }
        let job = Self(Handle(raw));
        job.set_cleanup(true)?;
        let process = open(pid, PROCESS_SET_QUOTA | PROCESS_TERMINATE)?;
        if unsafe { AssignProcessToJobObject(job.0.0, process.0) } == 0 {
            return Err(io::Error::last_os_error())
                .context("assigning the owned process to its cleanup job");
        }
        Ok(job)
    }
    fn set_cleanup(&self, enabled: bool) -> Result<()> {
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = if enabled {
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        } else {
            0
        };
        if unsafe {
            SetInformationJobObject(
                self.0.0,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error()).context("configuring managed process cleanup");
        }
        Ok(())
    }
    pub fn preserve(&self) -> Result<()> {
        self.set_cleanup(false)
    }
}

/// The service owns a non-inherited handle. Its death closes this handle and
/// stops its workers. Successful launcher exit does not close this service job.
pub fn manage_current_service() -> Result<()> {
    static JOB: std::sync::OnceLock<std::result::Result<Job, String>> = std::sync::OnceLock::new();
    JOB.get_or_init(|| Job::for_process(std::process::id()).map_err(|e| format!("{e:#}")))
        .as_ref()
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!(e.clone()))
}

pub fn prevent_stdio_inheritance() -> Result<()> {
    use windows_sys::Win32::{
        Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation},
        System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    };
    // Command creates its own handles for the selected null/log streams. Remove
    // inherited launcher copies too, so a detached service cannot hold the
    // PowerShell pipeline open after the launcher exits.
    for stream in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let handle = unsafe { GetStdHandle(stream) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            continue;
        }
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
            return Err(io::Error::last_os_error()).context("isolating background service streams");
        }
    }
    Ok(())
}

/// Recheck creation time on the same handle that will be terminated. Keeping
/// that handle open prevents PID reuse from redirecting this operation.
pub fn terminate(
    pid: u32,
    expected_creation: u64,
    expected_executable: &std::path::Path,
) -> Result<()> {
    let handle = open(
        pid,
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
    )?;
    if creation(&handle)? != expected_creation {
        bail!("recorded PID was reused; process and assets were preserved")
    }
    if image_on_handle(&handle)?.canonicalize()? != expected_executable.canonicalize()? {
        bail!("recorded process executable differs; process and assets were preserved")
    }
    if unsafe { TerminateProcess(handle.0, 0) } == 0 {
        return Err(io::Error::last_os_error()).context("stopping the verified DecFit process");
    }
    if unsafe { WaitForSingleObject(handle.0, 5000) } != 0 {
        bail!("managed process did not exit within 5 seconds")
    }
    Ok(())
}
