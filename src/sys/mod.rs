//! What differs between operating systems: detaching the `perf-acquire`
//! holder, signal and console-control handling while a command runs, reading
//! a command's exit status, and the priority, CPU and process-listing calls
//! low compute mode needs. The only module allowed `unsafe`.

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

#[cfg(target_os = "macos")]
pub mod macos;
