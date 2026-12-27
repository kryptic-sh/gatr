//! What differs between operating systems: detaching the `perf-acquire`
//! holder, signal and console-control handling while a command runs, reading
//! a command's exit status, the priority, CPU and process-listing calls a job's
//! limits need, telling a network filesystem (`network_fs`), the machine's
//! memory (`total_memory`), and a disk's counters (`Disk`), the wait for disks
//! (`io_pressure_percent`) and the space left (`disk_space`). The only module
//! allowed `unsafe`.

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
pub use linux::{Disk, io_pressure_percent, network_fs, total_memory};

#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Disk, network_fs, total_memory};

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

/// What a disk has counted since some time in the past.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskCounters {
    /// The reads that finished, and the time they took together.
    pub reads: u64,
    pub read_ms: u64,
    /// The writes that finished, and the time they took together.
    pub writes: u64,
    pub write_ms: u64,
    /// The requests in flight now; `None` where the system does not tell, as on
    /// macOS.
    pub in_flight: Option<u64>,
}

/// How much of a filesystem this user can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskSpace {
    /// What this user may still write.
    pub free_bytes: u64,
    /// The whole size, what is used included.
    pub size_bytes: u64,
    /// Whether it is mounted read-only, so that nobody can write there. Always
    /// `false` on Windows, where it would take another call to tell.
    pub read_only: bool,
}

/// Only Linux tells it.
#[cfg(not(target_os = "linux"))]
pub fn io_pressure_percent() -> Option<f64> {
    None
}

/// A disk whose counters can be read: none yet on the other Unixes.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disk {}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
impl Disk {
    /// Always `None`: not measured.
    pub fn of(_path: &std::path::Path) -> Option<Self> {
        None
    }

    pub fn counters(&self) -> Option<DiskCounters> {
        match *self {}
    }

    pub fn is_spinning(&self) -> bool {
        match *self {}
    }
}
