//! What differs between operating systems: detaching the `perf-acquire`
//! holder, signal and console-control handling while a command runs, reading
//! a command's exit status, the priority, CPU and process-listing calls low
//! compute mode needs, telling a network filesystem (`network_fs`), and the
//! machine's memory (`total_memory`). The only module allowed `unsafe`.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub use linux::{network_fs, total_memory};

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub use macos::{network_fs, total_memory};

/// Nothing tells a network filesystem apart on the other Unixes yet: no
/// state directory there is reported as one.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn network_fs(_path: &std::path::Path) -> std::io::Result<Option<String>> {
    Ok(None)
}

/// The machine's memory is not read on the other Unixes yet.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn total_memory() -> std::io::Result<u64> {
    Err(std::io::ErrorKind::Unsupported.into())
}
