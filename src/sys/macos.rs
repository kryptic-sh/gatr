//! macOS: background scheduling, and the processes found through libproc,
//! for low compute mode; the filesystem the state lives on; the machine's
//! memory; and a disk's counters, in `disk.rs`.
//!
//! Not run locally: CI's macOS runner is the only verification.

use std::ffi::c_void;
use std::io;

use super::ProcInfo;

mod disk;

pub use disk::Disk;

// <sys/proc_info.h>, fixed by the Darwin ABI; libc does not export them.
const PROC_PIDFDVNODEINFO: libc::c_int = 1;
/// `proc_fileinfo.fi_status`: the descriptor is close-on-exec.
const PROC_FP_CLEXEC: u32 = 2;

/// `struct proc_fileinfo` (<sys/proc_info.h>).
#[repr(C)]
struct ProcFileinfo {
    fi_openflags: u32,
    fi_status: u32,
    fi_offset: i64,
    fi_type: i32,
    fi_guardflags: u32,
}

/// `struct vnode_fdinfo` (<sys/proc_info.h>): what `PROC_PIDFDVNODEINFO`
/// fills in. Its size is checked against what the kernel writes.
#[repr(C)]
struct VnodeFdinfo {
    pfi: ProcFileinfo,
    pvi: libc::vnode_info,
}

/// Put process `pid` (this process for 0) in the background band, or take it
/// out: lowest CPU priority, efficiency cores on Apple Silicon, throttled I/O.
/// The kernel copies it to every process forked from `pid` from then on.
pub fn background(pid: libc::pid_t, on: bool) -> io::Result<()> {
    let value = if on { libc::PRIO_DARWIN_BG } else { 0 };
    // SAFETY: setpriority takes integers only; `id_t` is `pid`'s width.
    let ret = unsafe { libc::setpriority(libc::PRIO_DARWIN_PROCESS, pid as libc::id_t, value) };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The kind of network filesystem `path` is on (its `f_fstypename`: `nfs`,
/// `smbfs`, `afpfs`, `webdav`, a FUSE filesystem's own), or `None` for a
/// local one, which the kernel marks `MNT_LOCAL`.
pub fn network_fs(path: &std::path::Path) -> io::Result<Option<String>> {
    let stat = rustix::fs::statfs(path)?;
    if stat.f_flags & libc::MNT_LOCAL as u32 != 0 {
        return Ok(None);
    }
    let name = until_nul(&stat.f_fstypename);
    Ok(Some(String::from_utf8_lossy(&name).into_owned()))
}

/// The text in a field of a C struct, without the NUL that ends it.
fn until_nul(field: &[libc::c_char]) -> Vec<u8> {
    let text = field.iter().take_while(|&&c| c != 0);
    text.map(|&c| c as u8).collect()
}

/// The machine's physical memory in bytes (`hw.memsize`).
pub fn total_memory() -> io::Result<u64> {
    let mut total = 0u64;
    let mut len = size_of_val(&total);
    // SAFETY: the name is NUL-terminated; `total` is writable for the `len`
    // bytes passed, and sysctlbyname writes no more than that; a null new
    // value of length 0 changes nothing.
    let ret = unsafe {
        libc::sysctlbyname(
            c"hw.memsize".as_ptr(),
            (&raw mut total).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if ret != 0 {
        return Err(io::Error::last_os_error());
    }
    if len != size_of_val(&total) {
        return Err(io::Error::other("hw.memsize is not a 64-bit value"));
    }
    Ok(total)
}

/// A file's identity: its device and inode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileId {
    pub dev: u64,
    pub ino: u64,
}

impl FileId {
    pub fn of(path: &std::path::Path) -> io::Result<FileId> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path)?;
        Ok(FileId {
            dev: meta.dev(),
            ino: meta.ino(),
        })
    }
}

/// `proc_pidinfo(pid, flavor, 0, buf, size)` into `buf`, returning the bytes
/// written.
///
/// # Safety
///
/// `T` must be the type the kernel writes for `flavor`, or an array of it.
unsafe fn pidinfo<T>(pid: libc::c_int, flavor: libc::c_int, buf: &mut [T]) -> io::Result<usize> {
    let size = libc::c_int::try_from(size_of_val(buf)).map_err(io::Error::other)?;
    // SAFETY: `buf` is writable for `size` bytes, of a type the caller
    // vouches for.
    let ret = unsafe { libc::proc_pidinfo(pid, flavor, 0, buf.as_mut_ptr().cast(), size) };
    if ret <= 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(ret as usize)
}

/// The bytes `proc_pidinfo(pid, flavor)` would write: asked with a null
/// buffer, which is what makes the kernel answer with a size rather than
/// fail for want of room.
fn pidinfo_size(pid: libc::c_int, flavor: libc::c_int) -> io::Result<usize> {
    // SAFETY: a null buffer of size 0 is never written to.
    let ret = unsafe { libc::proc_pidinfo(pid, flavor, 0, std::ptr::null_mut(), 0) };
    if ret <= 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(ret as usize)
}

/// Process `pid`'s BSD information, if it runs.
fn bsdinfo(pid: libc::pid_t) -> Option<libc::proc_bsdinfo> {
    // SAFETY: plain integers and arrays of them; all-zero is valid.
    let mut info: [libc::proc_bsdinfo; 1] = unsafe { std::mem::zeroed() };
    // SAFETY: PROC_PIDTBSDINFO writes a proc_bsdinfo.
    match unsafe { pidinfo(pid, libc::PROC_PIDTBSDINFO, &mut info) } {
        Ok(n) if n == size_of::<libc::proc_bsdinfo>() => Some(info[0]),
        _ => None,
    }
}

/// A process's start time, microseconds since the epoch.
fn start_of(info: &libc::proc_bsdinfo) -> u64 {
    info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec
}

/// Process `pid`'s start time (microseconds since the epoch), if it runs.
pub fn start_time(pid: u32) -> Option<u64> {
    bsdinfo(libc::pid_t::try_from(pid).ok()?).map(|info| start_of(&info))
}

// `pbi_flags` bits (<sys/proc_info_private.h>), fixed by the Darwin ABI:
// the background band a process set on itself, and the one another process
// set on it. `setpriority(PRIO_DARWIN_PROCESS)` sets the first for the
// caller and the second for any other pid; `getpriority` reads only the
// caller's own first one, so neither tells another process's state.
const PROC_FLAG_DARWINBG: u32 = 0x8000;
const PROC_FLAG_EXT_DARWINBG: u32 = 0x10000;

/// Whether process `pid` is in the background band, set by itself or by
/// another process; `None` if it cannot be read.
pub fn in_background(pid: u32) -> Option<bool> {
    let info = bsdinfo(libc::pid_t::try_from(pid).ok()?)?;
    Some(info.pbi_flags & (PROC_FLAG_DARWINBG | PROC_FLAG_EXT_DARWINBG) != 0)
}

/// Every process on the machine, with its parent, its start time, and how it
/// holds the file `lock`, if it does. A descriptor that survives `exec`
/// counts as a member's: macOS cannot tell which open file description holds
/// the lock, so a process outside the job that opened the file without
/// close-on-exec would count too. A process that ends while it is read is
/// left out; one this user cannot look into is listed as holding nothing.
pub fn processes(lock: FileId) -> io::Result<Vec<ProcInfo>> {
    let mut pids: Vec<libc::pid_t> = Vec::new();
    loop {
        // SAFETY: a null buffer of size 0 asks only for the count.
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count < 0 {
            return Err(io::Error::last_os_error());
        }
        // Room for processes started between the two calls.
        pids.resize(count as usize + 64, 0);
        let bytes =
            libc::c_int::try_from(size_of_val(pids.as_slice())).map_err(io::Error::other)?;
        // SAFETY: `pids` is writable for `bytes` bytes of pid_t.
        let got = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast::<c_void>(), bytes) };
        if got < 0 {
            return Err(io::Error::last_os_error());
        }
        if (got as usize) < pids.len() {
            pids.truncate(got as usize);
            break;
        }
    }
    let mut procs = Vec::new();
    for pid in pids.into_iter().filter(|&p| p > 0) {
        let Some(info) = bsdinfo(pid) else {
            continue;
        };
        let (ppid, start) = (info.pbi_ppid, start_of(&info));
        let (holds, member) = held(pid, lock);
        procs.push(ProcInfo {
            pid: pid as u32,
            ppid,
            start,
            holds,
            member,
        });
    }
    Ok(procs)
}

/// Whether process `pid` holds `lock` open, and whether through a
/// descriptor that survives `exec` (no close-on-exec flag).
fn held(pid: libc::pid_t, lock: FileId) -> (bool, bool) {
    let empty = libc::proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    };
    let mut fds = Vec::new();
    loop {
        let Ok(needed) = pidinfo_size(pid, libc::PROC_PIDLISTFDS) else {
            return (false, false);
        };
        fds.resize(needed / size_of::<libc::proc_fdinfo>() + 16, empty);
        // SAFETY: PROC_PIDLISTFDS writes an array of proc_fdinfo.
        let Ok(got) = (unsafe { pidinfo(pid, libc::PROC_PIDLISTFDS, &mut fds) }) else {
            return (false, false);
        };
        let n = got / size_of::<libc::proc_fdinfo>();
        if n < fds.len() {
            fds.truncate(n);
            break;
        }
    }
    let (mut holds, mut member) = (false, false);
    for fd in fds
        .iter()
        .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_VNODE as u32)
    {
        // SAFETY: plain integers and arrays of them; all-zero is valid.
        let mut info: VnodeFdinfo = unsafe { std::mem::zeroed() };
        let size = size_of::<VnodeFdinfo>() as libc::c_int;
        // SAFETY: `info` is writable for `size` bytes, and PROC_PIDFDVNODEINFO
        // writes a vnode_fdinfo.
        let ret = unsafe {
            libc::proc_pidfdinfo(
                pid,
                fd.proc_fd,
                PROC_PIDFDVNODEINFO,
                (&raw mut info).cast(),
                size,
            )
        };
        if ret != size {
            continue;
        }
        let stat = &info.pvi.vi_stat;
        // `st_dev` is a signed 32-bit dev_t, which std's `dev()` widens with
        // its sign; this unsigned copy is widened the same way.
        let id = FileId {
            dev: stat.vst_dev as libc::dev_t as u64,
            ino: stat.vst_ino,
        };
        if id == lock {
            holds = true;
            member |= info.pfi.fi_status & PROC_FP_CLEXEC == 0;
        }
    }
    (holds, member)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_found_with_its_start_time() {
        let me = std::process::id();
        assert!(start_time(me).is_some());
        assert!(in_background(me).is_some());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lock");
        let file = std::fs::File::create(&path).unwrap();
        file.lock().unwrap();
        let procs = processes(FileId::of(&path).unwrap()).unwrap();
        let mine = procs.iter().find(|p| p.pid == me).expect("this process");
        assert!(mine.holds);
        assert_eq!(Some(mine.start), start_time(me));
    }

    #[test]
    fn a_local_directory_is_not_a_network_filesystem() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(network_fs(dir.path()).unwrap(), None);
        assert!(network_fs(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn this_machine_has_a_plausible_amount_of_memory() {
        let total = total_memory().unwrap();
        assert!(total > 128 << 20, "{total} bytes");
    }
}
