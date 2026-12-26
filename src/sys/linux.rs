//! Linux: CPU affinity, cores and I/O priority, and the processes found
//! through `/proc`, for a job's limits; the filesystem the state lives on; the
//! machine's memory; and, in `disk`, the counters of a path's device.

use std::fs;
use std::io;
use std::path::Path;

use rustix::process::Pid;
use rustix::thread::{CpuSet, sched_getaffinity, sched_setaffinity};

use super::ProcInfo;

mod disk;

pub use disk::{Disk, io_pressure_percent};

// ioprio_set(2) (include/uapi/linux/ioprio.h), fixed by the kernel ABI.
const IOPRIO_WHO_PROCESS: libc::c_int = 1;
const IOPRIO_CLASS_SHIFT: u32 = 13;
const IOPRIO_CLASS_BE: libc::c_int = 2;
/// The best-effort class's lowest level.
pub const IOPRIO_BE_LOWEST: libc::c_int = 7;

// Filesystem magic numbers (include/uapi/linux/magic.h), fixed by the kernel
// ABI, of the filesystems whose files other machines can reach too.
const NFS_SUPER_MAGIC: u32 = 0x6969;
const SMB_SUPER_MAGIC: u32 = 0x517B;
const CIFS_SUPER_MAGIC: u32 = 0xFF53_4D42;
const SMB2_SUPER_MAGIC: u32 = 0xFE53_4D42;
const FUSE_SUPER_MAGIC: u32 = 0x6573_5546;
const V9FS_MAGIC: u32 = 0x0102_1997;
const CEPH_SUPER_MAGIC: u32 = 0x00C3_6400;
const AFS_SUPER_MAGIC: u32 = 0x5346_414F;
const AFS_FS_MAGIC: u32 = 0x6B41_4653;
const CODA_SUPER_MAGIC: u32 = 0x7375_7245;

/// The name of a network filesystem with magic number `magic`, or `None` for
/// any other. FUSE counts, as most FUSE filesystems that hold a state
/// directory (sshfs, rclone, s3fs) reach files on another machine.
fn network_kind(magic: u32) -> Option<&'static str> {
    Some(match magic {
        NFS_SUPER_MAGIC => "NFS",
        SMB_SUPER_MAGIC => "SMB",
        CIFS_SUPER_MAGIC | SMB2_SUPER_MAGIC => "SMB/CIFS",
        FUSE_SUPER_MAGIC => "FUSE",
        V9FS_MAGIC => "9P",
        CEPH_SUPER_MAGIC => "Ceph",
        AFS_SUPER_MAGIC | AFS_FS_MAGIC => "AFS",
        CODA_SUPER_MAGIC => "Coda",
        _ => return None,
    })
}

/// The kind of network filesystem `path` is on, or `None` for a local one.
pub fn network_fs(path: &Path) -> io::Result<Option<String>> {
    let stat = rustix::fs::statfs(path)?;
    // Truncated on purpose: every magic number is 32 bits wide, and the field
    // is a signed `long` on 64-bit targets.
    Ok(network_kind(stat.f_type as u32).map(str::to_owned))
}

/// The machine's physical memory in bytes, less what the kernel keeps for
/// itself: `MemTotal` of `/proc/meminfo`.
///
/// A container's or a service's cgroup limit is not seen, unless the container
/// puts a `meminfo` of its own there (LXCFS does). `memory.max` is left out on
/// purpose: it belongs to the calling process's cgroup and may be set on any
/// of its ancestors, while callers in different cgroups share one state
/// directory and have to agree on the machine's size.
pub fn total_memory() -> io::Result<u64> {
    parse_mem_total(&fs::read_to_string("/proc/meminfo")?).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "/proc/meminfo has no usable MemTotal line",
        )
    })
}

/// The `MemTotal` of a `/proc/meminfo` text, in bytes. The kernel writes it in
/// units of 1024 bytes, which it calls `kB`; any other unit, and 0, is refused.
fn parse_mem_total(meminfo: &str) -> Option<u64> {
    let value = meminfo.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
    let kib: u64 = value.trim().strip_suffix(" kB")?.trim_end().parse().ok()?;
    kib.checked_mul(1024).filter(|&bytes| bytes > 0)
}

/// The CPUs thread `tid` (this thread for `None`) may run on, ascending.
pub fn allowed_cpus(tid: Option<Pid>) -> io::Result<Vec<usize>> {
    let set = sched_getaffinity(tid)?;
    Ok((0..CpuSet::MAX_CPU)
        .filter(|&cpu| set.is_set(cpu))
        .collect())
}

/// Let thread `tid` (this thread for `None`) run only on `cpus`.
pub fn pin(tid: Option<Pid>, cpus: &[usize]) -> io::Result<()> {
    let mut set = CpuSet::new();
    for &cpu in cpus {
        set.set(cpu);
    }
    sched_setaffinity(tid, &set).map_err(io::Error::from)
}

/// The logical CPUs of `cpu`'s core, itself included; none where the system
/// does not say.
pub fn core_siblings(cpu: usize) -> Vec<usize> {
    let path = format!("/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list");
    fs::read_to_string(path)
        .ok()
        .and_then(|list| parse_cpu_list(&list))
        .unwrap_or_default()
}

/// The CPUs a list like `0-3,8` names, as the kernel writes them.
fn parse_cpu_list(list: &str) -> Option<Vec<usize>> {
    let mut cpus = Vec::new();
    for part in list.trim().split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        cpus.extend(first.parse::<usize>().ok()?..=last.parse().ok()?);
    }
    Some(cpus)
}

/// Set thread `tid` (this thread for 0) to the lowest best-effort I/O
/// priority. Not the idle class, which can starve a build.
pub fn lowest_io_priority(tid: i32) -> io::Result<()> {
    let ioprio = (IOPRIO_CLASS_BE << IOPRIO_CLASS_SHIFT) | IOPRIO_BE_LOWEST;
    // SAFETY: ioprio_set takes three integers and touches no memory of ours;
    // rustix has no wrapper for it.
    let ret = unsafe { libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, tid, ioprio) };
    if ret < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The threads of process `pid`.
pub fn threads(pid: u32) -> io::Result<Vec<Pid>> {
    let mut tids = Vec::new();
    for entry in fs::read_dir(format!("/proc/{pid}/task"))? {
        if let Some(tid) = entry?
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
            .and_then(Pid::from_raw)
        {
            tids.push(tid);
        }
    }
    Ok(tids)
}

/// Every process this user can look into, with its parent, its start time,
/// and whether it holds the job entry lock at `lock` (inode `ino`) through
/// the open file description that holds the lock: the one its `gatr job`
/// took the lock on, which the job's command and what it starts inherit. Any
/// other descriptor on the file, opened anew (a `status` looking at it, a
/// `cat`), is a different description and does not count. A process that
/// ends while it is read, or that this user cannot read, is left out or
/// listed as holding nothing.
pub fn processes(lock: &Path, ino: u64) -> io::Result<Vec<ProcInfo>> {
    let mut procs = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let Some(pid) = entry?
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        let Some((ppid, start)) = stat(&format!("/proc/{pid}/stat")) else {
            continue;
        };
        let member = holds_locked(pid, lock, ino);
        procs.push(ProcInfo {
            pid,
            ppid,
            start,
            holds: member,
            member,
        });
    }
    Ok(procs)
}

/// Process `pid`'s start time, in clock ticks since boot, if it runs.
pub fn start_time(pid: u32) -> Option<u64> {
    stat(&format!("/proc/{pid}/stat")).map(|(_, start)| start)
}

/// Thread `tid`'s start time, if it is a thread of process `pid`.
pub fn thread_start_time(pid: u32, tid: Pid) -> Option<u64> {
    stat(&format!("/proc/{pid}/task/{}/stat", tid.as_raw_nonzero())).map(|(_, start)| start)
}

/// The parent and start time in a `stat` file.
fn stat(path: &str) -> Option<(u32, u64)> {
    parse_stat(&fs::read_to_string(path).ok()?)
}

/// The parent (field 4) and start time (field 22) of a `stat` line, counted
/// from the state (field 3), which follows the command name's closing
/// parenthesis: the name itself may hold spaces and parentheses.
fn parse_stat(stat: &str) -> Option<(u32, u64)> {
    let (_, rest) = stat.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    Some((fields.get(1)?.parse().ok()?, fields.get(19)?.parse().ok()?))
}

/// Whether process `pid` holds a descriptor on `lock` (inode `ino`) whose
/// open file description holds a `flock` on it. Decided from the link's
/// text and `fdinfo` alone, so nothing here touches the file a descriptor
/// names (a stat could hang on a stuck network mount).
fn holds_locked(pid: u32, lock: &Path, ino: u64) -> bool {
    let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else {
        return false;
    };
    fds.filter_map(Result::ok).any(|fd| {
        fs::read_link(fd.path()).is_ok_and(|target| target == lock)
            && fs::read_to_string(
                Path::new("/proc")
                    .join(pid.to_string())
                    .join("fdinfo")
                    .join(fd.file_name()),
            )
            .is_ok_and(|info| fdinfo_holds_flock(&info, ino))
    })
}

/// Whether an `fdinfo` text shows a `flock` on inode `ino` held through its
/// descriptor's open file description: the kernel lists, under `lock:`, only
/// the locks taken through that description, each with its
/// `MAJOR:MINOR:INODE` (as `/proc/locks` does, on every kernel that has
/// `lock:` lines; the separate `ino:` line is only in Linux 5.14 and later).
fn fdinfo_holds_flock(info: &str, ino: u64) -> bool {
    info.lines()
        .filter_map(|l| l.strip_prefix("lock:"))
        .any(|lock| {
            let words: Vec<&str> = lock.split_whitespace().collect();
            // `1: FLOCK ADVISORY WRITE PID MAJ:MIN:INO START END`
            words.get(1) == Some(&"FLOCK")
                && words
                    .get(5)
                    .and_then(|id| id.rsplit(':').next())
                    .is_some_and(|i| i.parse() == Ok(ino))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn only_the_locked_description_counts() {
        use std::os::fd::AsRawFd;
        let dir = tempfile::tempdir().unwrap();
        File::create(dir.path().join("lock")).unwrap();
        let path = dir.path().join("lock").canonicalize().unwrap();
        let ino = fs::metadata(&path).unwrap().ino();
        let me = std::process::id();
        let info =
            |f: &File| fs::read_to_string(format!("/proc/self/fdinfo/{}", f.as_raw_fd())).unwrap();
        // Opened, not locked: no lock through it.
        let looker = File::open(&path).unwrap();
        assert!(!holds_locked(me, &path, ino));
        let locked = File::open(&path).unwrap();
        locked.lock().unwrap();
        assert!(holds_locked(me, &path, ino));
        assert!(fdinfo_holds_flock(&info(&locked), ino));
        assert!(
            !fdinfo_holds_flock(&info(&looker), ino),
            "another description on the locked file counted"
        );
        let copy = locked.try_clone().unwrap();
        assert!(
            fdinfo_holds_flock(&info(&copy), ino),
            "a copy of the locked description did not count"
        );
        drop((locked, copy, looker));
        let procs = processes(&path, ino).unwrap();
        let mine = procs.iter().find(|p| p.pid == me).expect("this process");
        assert_eq!(Some(mine.start), start_time(me));
        assert!(!mine.member);
    }

    #[test]
    fn network_filesystems_are_told_from_local_ones() {
        for (magic, kind) in [
            (NFS_SUPER_MAGIC, "NFS"),
            (SMB_SUPER_MAGIC, "SMB"),
            (CIFS_SUPER_MAGIC, "SMB/CIFS"),
            (SMB2_SUPER_MAGIC, "SMB/CIFS"),
            (FUSE_SUPER_MAGIC, "FUSE"),
            (V9FS_MAGIC, "9P"),
            (CEPH_SUPER_MAGIC, "Ceph"),
            (AFS_SUPER_MAGIC, "AFS"),
            (AFS_FS_MAGIC, "AFS"),
            (CODA_SUPER_MAGIC, "Coda"),
        ] {
            assert_eq!(network_kind(magic), Some(kind));
        }
        // ext4, tmpfs, btrfs, xfs (magic.h).
        for local in [0xEF53, 0x0102_1994, 0x9123_683E, 0x5846_5342] {
            assert_eq!(network_kind(local), None, "{local:#x}");
        }
        // The test's own temporary directory is local on every machine this
        // suite runs on.
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(network_fs(dir.path()).unwrap(), None);
        assert!(network_fs(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn a_thread_is_pinned_and_lowered_alone() {
        // On a thread of its own, so the rest of the suite keeps its CPUs and
        // I/O priority.
        std::thread::spawn(|| {
            let tid = rustix::thread::gettid();
            let cpus = allowed_cpus(Some(tid)).unwrap();
            assert!(!cpus.is_empty());
            let last = *cpus.last().unwrap();
            pin(Some(tid), &[last]).unwrap();
            assert_eq!(allowed_cpus(None).unwrap(), vec![last]);
            assert!(thread_start_time(std::process::id(), tid).is_some());
            lowest_io_priority(tid.as_raw_nonzero().get()).unwrap();
            // SAFETY: ioprio_get takes integers only.
            let got = unsafe { libc::syscall(libc::SYS_ioprio_get, IOPRIO_WHO_PROCESS, 0) };
            let want = (IOPRIO_CLASS_BE << IOPRIO_CLASS_SHIFT) | IOPRIO_BE_LOWEST;
            assert_eq!(got, libc::c_long::from(want));
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_core_names_its_own_cpus() {
        assert_eq!(parse_cpu_list("0,16\n"), Some(vec![0, 16]));
        assert_eq!(parse_cpu_list("2-3,8"), Some(vec![2, 3, 8]));
        assert_eq!(parse_cpu_list("\n"), None);
        assert_eq!(parse_cpu_list("0-x"), None);
        let cpu = allowed_cpus(None).unwrap()[0];
        let siblings = core_siblings(cpu);
        assert!(siblings.is_empty() || siblings.contains(&cpu));
        assert_eq!(core_siblings(usize::MAX), Vec::<usize>::new());
    }

    #[test]
    fn stat_fields_are_read_past_a_name_with_parentheses() {
        let tail = (5..=21)
            .map(|n| n.to_string())
            .collect::<Vec<_>>()
            .join(" ");
        let line = format!("42 (a) b (c)) S 7 {tail} 999 0 0");
        assert_eq!(parse_stat(&line), Some((7, 999)));
        assert_eq!(parse_stat("42 (cut"), None);
        assert_eq!(parse_stat("42 (short) R 1 42"), None);
    }

    #[test]
    fn fdinfo_lock_lines_name_the_description() {
        let lock = "lock:\t1: FLOCK  ADVISORY  WRITE 2929477 00:2d:118427 0 EOF\n";
        let new = format!("pos:\t0\nflags:\t02100001\nmnt_id:\t40\nino:\t118427\n{lock}");
        // Before Linux 5.14, fdinfo has no `ino:` line.
        let old = format!("pos:\t0\nflags:\t02100001\nmnt_id:\t40\n{lock}");
        for info in [&new, &old] {
            assert!(fdinfo_holds_flock(info, 118427), "{info}");
            assert!(!fdinfo_holds_flock(info, 1), "{info}");
        }
        let open = "pos:\t0\nflags:\t02100000\nmnt_id:\t40\nino:\t118427\n";
        assert!(!fdinfo_holds_flock(open, 118427));
        let posix = "lock:\t1: POSIX  ADVISORY  WRITE 2929477 00:2d:118427 0 EOF\n";
        assert!(!fdinfo_holds_flock(posix, 118427));
    }

    #[test]
    fn this_machine_has_a_plausible_amount_of_memory() {
        let total = total_memory().unwrap();
        assert!(total > 128 << 20, "{total} bytes");
    }

    #[test]
    fn the_total_is_read_from_meminfo_in_bytes() {
        let meminfo = "MemTotal:       63330860 kB\n\
                       MemFree:        13285220 kB\n\
                       MemAvailable:   46518548 kB\n";
        assert_eq!(parse_mem_total(meminfo), Some(63_330_860 * 1024));
        // Not only as the first line.
        let later = "MemFree:        13285220 kB\nMemTotal:           2048 kB\n";
        assert_eq!(parse_mem_total(later), Some(2048 * 1024));
    }

    #[test]
    fn a_damaged_meminfo_gives_no_total() {
        for damaged in [
            "",
            "MemFree:        13285220 kB\n",
            "MemTotal:",
            "MemTotal:       kB\n",
            "MemTotal:       63330860\n",
            "MemTotal:       63330860 MB\n",
            "MemTotal:       -63330860 kB\n",
            "MemTotal:       6333x860 kB\n",
            "MemTotal:       0 kB\n",
            // More bytes than 64 bits hold.
            "MemTotal:       18446744073709551615 kB\n",
        ] {
            assert_eq!(parse_mem_total(damaged), None, "{damaged:?}");
        }
    }
}
