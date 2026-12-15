//! OS-specific facilities. Model protocols and API semantics remain shared.
#[cfg(target_os = "linux")]
#[path = "platform/linux.rs"]
pub mod linux;
#[cfg(windows)]
#[path = "platform/windows.rs"]
pub mod windows;
#[cfg(windows)]
#[path = "platform/windows_process.rs"]
pub mod windows_process;
