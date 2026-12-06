//! What differs between operating systems: detaching the `perf-acquire`
//! holder, signal and console-control handling while a command runs, and
//! reading a command's exit status. The only module allowed `unsafe`.

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::*;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;
