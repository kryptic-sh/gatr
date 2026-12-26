//! Unix: `setsid` for the holder, `sigaction` handlers while a command runs,
//! and the inherited copy of a job's entry lock.
//!
//! Verified on Linux; macOS only by CI.

use std::fs::{self, File};
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::raw::c_int;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicI32, Ordering};

use super::DiskSpace;

/// The running command's pid while it may be signalled: set once it has
/// started, cleared once it has exited and before it is reaped, so the pid
/// always names that command (alive, or a zombie that still holds the pid).
/// 0 otherwise.
static CHILD: AtomicI32 = AtomicI32::new(0);
/// A signal to forward that arrived before the command started, or 0.
static PENDING: AtomicI32 = AtomicI32::new(0);

/// Signals `gatr` survives while its command runs: the terminal sends them to
/// the whole process group, so the command gets them itself.
const SURVIVED: [c_int; 2] = [libc::SIGINT, libc::SIGQUIT];
/// Signals `gatr` passes on to its command: they are sent to `gatr` alone
/// (a harness's timeout, a closed terminal).
const FORWARDED: [c_int; 2] = [libc::SIGTERM, libc::SIGHUP];

extern "C" fn survive(_: c_int) {}

/// This thread's `errno`.
fn errno_location() -> *mut c_int {
    // SAFETY: each returns a pointer to the calling thread's errno, valid for
    // the thread's life, and is async-signal-safe.
    unsafe {
        #[cfg(any(target_os = "linux", target_os = "dragonfly"))]
        let location = libc::__errno_location();
        #[cfg(any(target_os = "macos", target_os = "ios", target_os = "freebsd"))]
        let location = libc::__error();
        #[cfg(any(target_os = "android", target_os = "netbsd", target_os = "openbsd"))]
        let location = libc::__errno();
        location
    }
}

#[cfg(not(any(
    target_os = "linux",
    target_os = "dragonfly",
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "android",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
compile_error!("gatr does not know where errno lives on this OS");

extern "C" fn forward(sig: c_int) {
    let pid = CHILD.load(Ordering::SeqCst);
    if pid > 0 {
        let errno = errno_location();
        // SAFETY: kill(2) is async-signal-safe. `pid` is the command this
        // process spawned, alive or a zombie not yet reaped (see CHILD), so
        // it names no other process. errno is saved and put back, so the
        // interrupted code never sees kill's.
        unsafe {
            let saved = *errno;
            libc::kill(pid, sig);
            *errno = saved;
        }
    } else {
        PENDING.store(sig, Ordering::SeqCst);
    }
}

/// Install `handler` for `sig` unless the signal is ignored, returning the
/// action it replaced, or `None` when it was left alone.
///
/// An ignored signal stays ignored, so the command inherits that as it would
/// have without gatr (`nohup` relies on it); a handler is reset to the
/// default by `exec`, which is why gatr uses handlers and never `SIG_IGN`.
fn install(sig: c_int, handler: extern "C" fn(c_int)) -> io::Result<Option<libc::sigaction>> {
    // SAFETY: sigaction is plain old data, valid when zeroed; the libc calls
    // get valid pointers to locals, and both handlers are async-signal-safe
    // (`survive` does nothing; `forward` only touches atomics and errno, and
    // calls kill).
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(sig, std::ptr::null(), &mut old) != 0 {
            return Err(io::Error::last_os_error());
        }
        if old.sa_sigaction == libc::SIG_IGN {
            return Ok(None);
        }
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask);
        if libc::sigaction(sig, &action, std::ptr::null_mut()) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(old))
    }
}

/// Signal handling for the time a command runs: SIGINT and SIGQUIT do not end
/// `gatr` (the command gets them from the terminal too, and `gatr` then
/// reports its status), and SIGTERM and SIGHUP are passed on to the command.
/// Dropping it puts the previous actions back.
pub struct SignalGuard {
    restore: Vec<(c_int, libc::sigaction)>,
}

impl SignalGuard {
    /// Install the handlers. Call before spawning the command, then
    /// [`set_child`](Self::set_child) once it runs, so that a forwarded
    /// signal arriving in between is not lost.
    pub fn install() -> io::Result<SignalGuard> {
        CHILD.store(0, Ordering::SeqCst);
        PENDING.store(0, Ordering::SeqCst);
        let mut guard = SignalGuard {
            restore: Vec::new(),
        };
        for (sigs, handler) in [
            (SURVIVED, survive as extern "C" fn(c_int)),
            (FORWARDED, forward),
        ] {
            for sig in sigs {
                if let Some(old) = install(sig, handler)? {
                    guard.restore.push((sig, old));
                }
            }
        }
        Ok(guard)
    }

    /// The command is running as `pid`: forward to it from now on, and pass
    /// on a signal that arrived before it started.
    pub fn set_child(&self, pid: u32) {
        let Ok(pid) = i32::try_from(pid) else {
            return;
        };
        CHILD.store(pid, Ordering::SeqCst);
        let pending = PENDING.swap(0, Ordering::SeqCst);
        if pending != 0
            && let (Some(pid), Some(sig)) = (
                rustix::process::Pid::from_raw(pid),
                rustix::process::Signal::from_named_raw(pending),
            )
        {
            // The command may have exited already; nothing left to tell.
            let _ = rustix::process::kill_process(pid, sig);
        }
    }

    /// Wait until the command `pid` has exited, without reaping it, then
    /// stop forwarding: from here its pid may be reaped and reused. The
    /// caller reaps it next (`Child::wait`).
    pub fn wait_exited(&self, pid: u32) -> io::Result<()> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(rustix::process::Pid::from_raw)
            .ok_or_else(|| io::Error::other("not a pid"))?;
        let options =
            rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT;
        let waited = loop {
            match rustix::process::waitid(rustix::process::WaitId::Pid(pid), options) {
                Err(rustix::io::Errno::INTR) => {}
                other => break other,
            }
        };
        CHILD.store(0, Ordering::SeqCst);
        waited.map(drop).map_err(io::Error::from)
    }
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        for (sig, old) in &self.restore {
            // SAFETY: `old` is the action sigaction returned for `sig`.
            unsafe {
                libc::sigaction(*sig, old, std::ptr::null_mut());
            }
        }
        CHILD.store(0, Ordering::SeqCst);
    }
}

/// A copy of `file`'s descriptor that a command spawned while it exists
/// inherits (`dup` never sets `FD_CLOEXEC` on the copy). It shares `file`'s
/// open file description, and so the `flock` held on it.
///
/// Every process spawned while it is open inherits it. `gatr job` starts no
/// other thread, and spawns only the job's command in that time.
pub fn inheritable_dup(file: &File) -> io::Result<OwnedFd> {
    rustix::io::dup(file).map_err(io::Error::from)
}

/// Whether descriptor `fd` of this process is open on the file at `path`
/// (same device and inode). Asked before this process opens anything that
/// could take a closed `fd`'s number.
pub fn fd_is_file(fd: c_int, path: &Path) -> io::Result<bool> {
    // SAFETY: F_DUPFD_CLOEXEC only reads `fd`, whatever number it is (one not
    // open here fails with EBADF), and returns a new descriptor or -1.
    let copy = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
    if copy < 0 {
        let err = io::Error::last_os_error();
        return if err.raw_os_error() == Some(libc::EBADF) {
            Ok(false)
        } else {
            Err(err)
        };
    }
    // SAFETY: `copy` is a descriptor just created for this process and owned
    // by nothing else.
    let copy = File::from(unsafe { OwnedFd::from_raw_fd(copy) });
    let (held, entry) = (copy.metadata()?, fs::metadata(path)?);
    Ok(held.dev() == entry.dev() && held.ino() == entry.ino())
}

/// Leave the caller's session and process group, so that the terminal's
/// signals and a harness killing its command's group do not reach the
/// `perf-acquire` holder.
pub fn detach_self() -> io::Result<()> {
    rustix::process::setsid().map(drop).map_err(io::Error::from)
}

/// Prepare the holder's command; on Unix it detaches itself.
pub fn detach_command(_cmd: &mut Command) {}

/// A command's exit status as a shell reports it: its code, or 128 plus the
/// signal that ended it.
pub fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .or_else(|| status.signal().map(|sig| 128 + sig))
        .unwrap_or(crate::exit::USAGE.into())
}

/// A process, as low compute mode looks at one job's entry lock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub pid: u32,
    pub ppid: u32,
    /// When it started, in the OS's own units: told apart from a later
    /// process given the same pid.
    pub start: u64,
    /// It holds the entry lock open.
    pub holds: bool,
    /// It holds the entry lock as a member of the job: through the locked
    /// open file description (Linux), or a descriptor that survives `exec`
    /// (macOS, which cannot tell descriptions apart).
    pub member: bool,
}

/// The niceness at which a process runs last.
pub const LOWEST_NICENESS: i32 = 19;

/// Lower process `pid`'s priority (this process, or on Linux this thread, for
/// `None`; on Linux a `pid` is a thread id) to `niceness`, absolutely rather
/// than by an increment. A niceness already there or above is left as it is,
/// since an unprivileged process cannot go back down. Returns whether it
/// changed anything.
pub fn raise_niceness(pid: Option<rustix::process::Pid>, niceness: i32) -> io::Result<bool> {
    use rustix::process::{getpriority_process, setpriority_process};
    if getpriority_process(pid)? >= niceness {
        return Ok(false);
    }
    setpriority_process(pid, niceness)?;
    Ok(true)
}

/// The space of the filesystem of `path`. An error too where that has no size,
/// as `/proc`.
pub fn disk_space(path: &Path) -> io::Result<DiskSpace> {
    // The statvfs of macOS counts blocks in 32 bits, too few for 16 TiB in
    // blocks of 4 KiB.
    #[cfg(target_os = "macos")]
    let (blocks, available, block_bytes, read_only) = {
        let stat = rustix::fs::statfs(path)?;
        let read_only = stat.f_flags & libc::MNT_RDONLY as u32 != 0;
        (
            stat.f_blocks,
            stat.f_bavail,
            u64::from(stat.f_bsize),
            read_only,
        )
    };
    #[cfg(not(target_os = "macos"))]
    let (blocks, available, block_bytes, read_only) = {
        let stat = rustix::fs::statvfs(path)?;
        let read_only = stat.f_flag.contains(rustix::fs::StatVfsMountFlags::RDONLY);
        (stat.f_blocks, stat.f_bavail, stat.f_frsize, read_only)
    };
    if blocks == 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(DiskSpace {
        free_bytes: available.saturating_mul(block_bytes),
        size_bytes: blocks.saturating_mul(block_bytes),
        read_only,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    #[test]
    fn an_inheritable_copy_shares_the_lock_and_survives_exec() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let file = File::create(&path).unwrap();
        file.lock().unwrap();
        let copy = inheritable_dup(&file).unwrap();
        let flags = rustix::io::fcntl_getfd(&copy).unwrap();
        assert!(!flags.contains(rustix::io::FdFlags::CLOEXEC));
        // The lock belongs to the description both share.
        drop(file);
        let other = File::open(&path).unwrap();
        assert!(matches!(
            other.try_lock(),
            Err(std::fs::TryLockError::WouldBlock)
        ));
        drop(copy);
        other.try_lock().unwrap();
    }

    #[test]
    fn fd_is_file_names_only_the_file_it_is_open_on() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        let file = File::create(&a).unwrap();
        File::create(&b).unwrap();
        let fd = file.as_raw_fd();
        assert!(fd_is_file(fd, &a).unwrap());
        assert!(!fd_is_file(fd, &b).unwrap());
        drop(file);
        // Its number is closed now (nothing else in this test opens files
        // meanwhile; another test's thread could, and then it names that
        // file, not `a`).
        assert!(!fd_is_file(fd, &a).unwrap());
    }

    #[test]
    fn exit_codes_are_a_shells() {
        // Raw wait statuses: exit code 3, and death by signal 15.
        assert_eq!(exit_code(ExitStatus::from_raw(3 << 8)), 3);
        assert_eq!(exit_code(ExitStatus::from_raw(15)), 143);
    }

    #[test]
    fn the_space_of_a_directory_is_known() {
        let dir = tempfile::tempdir().unwrap();
        let space = disk_space(dir.path()).unwrap();
        assert!(space.free_bytes > 0);
        assert!(space.size_bytes >= space.free_bytes, "{space:?}");
        assert!(!space.read_only, "{space:?}");
        assert!(disk_space(&dir.path().join("missing")).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_filesystem_without_a_size_is_not_said_to_be_full() {
        assert!(disk_space(Path::new("/proc")).is_err());
    }

    /// The system volume is sealed. Linux has a test of its own
    /// (`linux/disk.rs`).
    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_volume_is_read_only() {
        let space = disk_space(Path::new("/")).unwrap();
        assert!(space.read_only, "/ has {space:?}");
    }
}
