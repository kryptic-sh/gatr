//! The disk a path is on, and its counters in `/proc/diskstats`.

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

use rustix::fs::{AtFlags, CWD, StatxFlags, major, minor, statx};

use crate::sys::DiskCounters;

/// The major number of a device that is none (`UNNAMED_MAJOR` in the kernel's
/// include/uapi/linux/major.h): what btrfs, tmpfs, overlay and network
/// filesystems have.
const UNNAMED_MAJOR: u32 = 0;

/// Where sysfs links each block device by its numbers.
const SYS_DEV_BLOCK: &str = "/sys/dev/block";

/// A block device, by its numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Disk {
    major: u32,
    minor: u32,
}

impl Disk {
    /// The disk that `path` is on; `None` where there is none, it is not known,
    /// or it counts nothing, as on tmpfs or a network filesystem.
    pub fn of(path: &Path) -> Option<Self> {
        Self::device_of(path)?.counted(Path::new(SYS_DEV_BLOCK))
    }

    /// The device whose counters tell how busy this one is, by its directory in
    /// `sys_dev_block`: for a partition its disk, as the other partitions keep
    /// that busy too, else itself (device-mapper and md devices are no
    /// partitions). It is itself too where sysfs does not say. `None` where the
    /// kernel was told to count nothing (`queue/iostats`): the disk would look
    /// idle.
    fn counted(self, sys_dev_block: &Path) -> Option<Self> {
        let own = sys_dev_block.join(format!("{}:{}", self.major, self.minor));
        // `own` is a link into the tree of devices, where a partition is in the
        // directory of its disk.
        let parent = own.join("..");
        let disk = if own.join("partition").exists() {
            let numbers = fs::read_to_string(parent.join("dev")).ok();
            numbers.and_then(|numbers| Self::numbered(&numbers))
        } else {
            None
        };
        let (counted, directory) = disk.map_or((self, own), |disk| (disk, parent));
        let iostats = fs::read_to_string(directory.join("queue/iostats"));
        let off = iostats.is_ok_and(|iostats| iostats.trim() == "0");
        (!off).then_some(counted)
    }

    /// Whether it is, or may be, a disk with spinning platters, whose requests
    /// take longer: also where the kernel does not say.
    pub fn is_spinning(&self) -> bool {
        self.spins(Path::new(SYS_DEV_BLOCK))
    }

    /// [`is_spinning`](Self::is_spinning) by the device's directory in
    /// `sys_dev_block`.
    fn spins(&self, sys_dev_block: &Path) -> bool {
        let queue = sys_dev_block.join(format!("{}:{}/queue", self.major, self.minor));
        fs::read_to_string(queue.join("rotational")).map_or(true, |spins| spins.trim() != "0")
    }

    /// The device that a `dev` file of sysfs names: `MAJOR:MINOR`.
    pub fn numbered(dev: &str) -> Option<Self> {
        let (major, minor) = dev.trim().split_once(':')?;
        Some(Self {
            major: major.parse().ok()?,
            minor: minor.parse().ok()?,
        })
    }

    /// The device of the filesystem that `path` is on, a partition say.
    ///
    /// Where the filesystem has no device number of its own, as btrfs, it is
    /// the one it was mounted from: of a btrfs over several devices, one. The
    /// mount is found by its id, as a file of a btrfs subvolume has another
    /// device number than its mount (`STATX_MNT_ID`, since Linux 5.8).
    fn device_of(path: &Path) -> Option<Self> {
        let stat = statx(CWD, path, AtFlags::empty(), StatxFlags::MNT_ID).ok()?;
        if stat.stx_dev_major != UNNAMED_MAJOR {
            return Some(Self {
                major: stat.stx_dev_major,
                minor: stat.stx_dev_minor,
            });
        }
        if stat.stx_mask & StatxFlags::MNT_ID.bits() == 0 {
            return None;
        }
        let mountinfo = fs::read("/proc/self/mountinfo").ok()?;
        Self::at(&mount_source(&mountinfo, stat.stx_mnt_id)?)
    }

    /// The block device whose special file is `source`, if it is one: a
    /// filesystem without a device names anything as its source.
    fn at(source: &Path) -> Option<Self> {
        if !source.is_absolute() {
            return None;
        }
        let meta = fs::metadata(source).ok()?;
        meta.file_type().is_block_device().then(|| Self {
            major: major(meta.rdev()),
            minor: minor(meta.rdev()),
        })
    }

    /// Its counters now; `None` when it is not listed, or not as expected.
    pub fn counters(&self) -> Option<DiskCounters> {
        parse_diskstats(&fs::read_to_string("/proc/diskstats").ok()?, *self)
    }
}

/// The share of the last 10 seconds, in percent, in which some task waited for a
/// disk; `None` where the kernel does not tell it.
pub fn io_pressure_percent() -> Option<f64> {
    parse_pressure(&fs::read_to_string("/proc/pressure/io").ok()?)
}

/// The `avg10` of the `some` line of a `/proc/pressure/io` text (the kernel's
/// Documentation/accounting/psi.rst): `some avg10=1.23 avg60=...`.
fn parse_pressure(pressure: &str) -> Option<f64> {
    let some = pressure
        .lines()
        .find_map(|line| line.strip_prefix("some "))?;
    let mut averages = some.split_whitespace();
    averages
        .find_map(|average| average.strip_prefix("avg10="))?
        .parse()
        .ok()
}

/// The counters of `disk` in a `/proc/diskstats` text, whose lines are its
/// numbers, its name and the fields that the kernel's
/// Documentation/admin-guide/iostats.rst counts from 1. Used are 1 (reads
/// completed), 4 (milliseconds spent reading), 5 (writes completed), 8
/// (milliseconds spent writing) and 9 (requests in progress). The fields of
/// discards and flushes are left out.
fn parse_diskstats(diskstats: &str, disk: Disk) -> Option<DiskCounters> {
    let fields = diskstats.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        let numbers = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
        (numbers == (disk.major, disk.minor)).then_some(words)
    })?;
    // The name is now at 0, so that each field has its number.
    let fields: Vec<&str> = fields.collect();
    let field = |number: usize| fields.get(number)?.parse().ok();
    Some(DiskCounters {
        reads: field(1)?,
        read_ms: field(4)?,
        writes: field(5)?,
        write_ms: field(8)?,
        in_flight: Some(field(9)?),
    })
}

/// The source of mount `id` in a `/proc/self/mountinfo` text, whose lines are
/// `ID PARENT MAJOR:MINOR ROOT MOUNT_POINT OPTIONS [TAG...] - TYPE SOURCE ...`
/// (proc_pid_mountinfo(5)). In bytes, as a path in it may not be UTF-8.
fn mount_source(mountinfo: &[u8], id: u64) -> Option<PathBuf> {
    let id = id.to_string();
    let mut fields = mountinfo
        .split(|&b| b == b'\n')
        .map(|line| line.split(|&b| b == b' '))
        .find_map(|mut fields| (fields.next()? == id.as_bytes()).then_some(fields))?;
    fields.find(|field| *field == b"-")?;
    let source = fields.nth(1)?;
    Some(PathBuf::from(OsString::from_vec(unescape(source))))
}

/// `field` with each `\ooo` as the byte it stands for: so the kernel writes
/// spaces, tabs, line breaks and backslashes.
fn unescape(field: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&first, after)) = rest.split_first() {
        let escaped = after.split_at_checked(3).filter(|_| first == b'\\');
        let decoded = escaped.and_then(|(octal, after)| {
            let octal = str::from_utf8(octal).ok()?;
            Some((u8::from_str_radix(octal, 8).ok()?, after))
        });
        let (byte, after) = decoded.unwrap_or((first, after));
        bytes.push(byte);
        rest = after;
    }
    bytes
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use tempfile::TempDir;

    use super::*;
    use crate::state;

    /// Set where the disk under this crate has to be one whose load can be read,
    /// and some local mount one that can be asked, as in CI's Linux job, so that
    /// the tests of that fail there rather than checking nothing.
    const REQUIRE_DISK: &str = "GATR_TEST_REQUIRE_DISK";

    const NVME0N1: Disk = Disk {
        major: 259,
        minor: 4,
    };
    const NVME0N1P2: Disk = Disk {
        major: 259,
        minor: 6,
    };
    const DM_0: Disk = Disk {
        major: 254,
        minor: 0,
    };

    /// A sysfs with [`NVME0N1`], its partition [`NVME0N1P2`], and [`DM_0`], and
    /// the directory in it that links them by their numbers.
    fn sysfs() -> (TempDir, PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let links = root.path().join("dev/block");
        fs::create_dir_all(&links).unwrap();
        for (numbers, directory) in [
            ("259:4", "devices/nvme0n1"),
            ("259:6", "devices/nvme0n1/nvme0n1p2"),
            ("254:0", "devices/dm-0"),
        ] {
            let device = root.path().join(directory);
            fs::create_dir_all(&device).unwrap();
            fs::write(device.join("dev"), format!("{numbers}\n")).unwrap();
            symlink(device, links.join(numbers)).unwrap();
        }
        fs::write(links.join("259:6/partition"), "2\n").unwrap();
        for disk in ["259:4", "254:0"] {
            fs::create_dir(links.join(disk).join("queue")).unwrap();
            fs::write(links.join(disk).join("queue/iostats"), "1\n").unwrap();
        }
        (root, links)
    }

    #[test]
    fn a_partition_is_judged_by_its_whole_disk() {
        let (_root, links) = sysfs();
        assert_eq!(NVME0N1P2.counted(&links), Some(NVME0N1));
        assert_eq!(NVME0N1.counted(&links), Some(NVME0N1));
    }

    #[test]
    fn a_mapped_device_is_judged_by_itself() {
        let (root, links) = sysfs();
        // Even if its parent directory were that of a device.
        fs::write(root.path().join("devices/dev"), "259:4\n").unwrap();
        assert_eq!(DM_0.counted(&links), Some(DM_0));
    }

    #[test]
    fn a_partition_whose_disk_sysfs_does_not_tell_is_judged_by_itself() {
        let (root, links) = sysfs();
        let missing = root.path().join("missing");
        assert_eq!(NVME0N1P2.counted(&missing), Some(NVME0N1P2));
        let dev = links.join("259:4/dev");
        for odd in ["", "259", "259:x\n", ":", "259:4:1"] {
            fs::write(&dev, odd).unwrap();
            assert_eq!(NVME0N1P2.counted(&links), Some(NVME0N1P2), "{odd:?}");
        }
        fs::remove_file(&dev).unwrap();
        assert_eq!(NVME0N1P2.counted(&links), Some(NVME0N1P2));
    }

    #[test]
    fn a_disk_that_counts_nothing_is_not_measured() {
        let (_root, links) = sysfs();
        fs::write(links.join("259:4/queue/iostats"), "0\n").unwrap();
        assert_eq!(NVME0N1.counted(&links), None);
        assert_eq!(NVME0N1P2.counted(&links), None);
        assert_eq!(DM_0.counted(&links), Some(DM_0));
    }

    #[test]
    fn a_disk_spins_unless_the_kernel_says_that_it_does_not() {
        let (_root, links) = sysfs();
        assert!(NVME0N1.spins(&links), "without a word on it");
        for (rotational, spins) in [("0\n", false), ("1\n", true), ("", true)] {
            fs::write(links.join("259:4/queue/rotational"), rotational).unwrap();
            assert_eq!(NVME0N1.spins(&links), spins, "{rotational:?}");
        }
    }

    #[test]
    fn the_pressure_is_the_ten_second_average_of_some() {
        // Linux 7.3.
        let pressure = "some avg10=18.93 avg60=21.46 avg300=27.88 total=37949519676\n\
            full avg10=15.46 avg60=18.49 avg300=24.21 total=34498104362\n";
        assert_eq!(parse_pressure(pressure), Some(18.93));
        for odd in [
            "",
            "some",
            "some avg60=1.00",
            "full avg10=1.00",
            "some avg10=x",
        ] {
            assert_eq!(parse_pressure(odd), None, "{odd:?}");
        }
    }

    #[test]
    fn the_counters_are_those_of_the_device_asked_for() {
        // Linux 7.3, then one of before 4.18, without discards and flushes.
        let diskstats = " 259       4 nvme0n1 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17\n \
             259       6 nvme0n1p2 101 102 103 104 105 106 107 108 109 110 111 0 0 0 0 0 0\n   \
             8       6 sda6 201 202 203 204 205 206 207 208 209 210 211\n";
        let expected = |hundreds: u64| DiskCounters {
            reads: hundreds + 1,
            read_ms: hundreds + 4,
            writes: hundreds + 5,
            write_ms: hundreds + 8,
            in_flight: Some(hundreds + 9),
        };
        let sda6 = Disk { major: 8, minor: 6 };
        assert_eq!(parse_diskstats(diskstats, NVME0N1P2), Some(expected(100)));
        assert_eq!(parse_diskstats(diskstats, sda6), Some(expected(200)));
        let absent = Disk { major: 8, minor: 4 };
        assert_eq!(parse_diskstats(diskstats, absent), None);
    }

    #[test]
    fn odd_diskstats_give_no_counters() {
        for odd in [
            "",
            "\n\n",
            "259",
            "259 6",
            "259 6 nvme0n1p2",
            "259 6 nvme0n1p2 1 2 3 4 5 6 7 8",
            "259 6 nvme0n1p2 1 2 3 x 5 6 7 8 9 10 11",
            "259 6 nvme0n1p2 1 2 3 -4 5 6 7 8 9 10 11",
            "259 6 nvme0n1p2 99999999999999999999 2 3 4 5 6 7 8 9 10 11",
        ] {
            assert_eq!(parse_diskstats(odd, NVME0N1P2), None, "{odd:?}");
        }
        // A line that cannot be read hides no other.
        let after = "x y z\n259 6 nvme0n1p2 1 2 3 4 5 6 7 8 9 10 11";
        assert!(parse_diskstats(after, NVME0N1P2).is_some());
    }

    #[test]
    fn the_source_of_a_mount_is_found_by_its_id() {
        let mountinfo = b"43 1 0:25 /@ / rw shared:1 - btrfs /dev/nvme0n1p2 rw,subvol=/@\n\
            4 43 0:26 /- /- rw - btrfs /dev/mapper/a\\040b\\134x2d rw\n\
            5 43 0:45 / /caf\xe9 rw shared:1 master:2 - tmpfs tmpfs rw\n\
            6 43 0:46 / /cut rw\n\
            7 43 0:47 / /cut rw - tmpfs";
        for (id, source) in [
            (43, Some("/dev/nvme0n1p2")),
            (4, Some("/dev/mapper/a b\\x2d")),
            (5, Some("tmpfs")),
            (6, None),
            (7, None),
            (8, None),
        ] {
            let found = mount_source(mountinfo, id);
            assert_eq!(found.as_deref(), source.map(Path::new), "{id}");
        }
    }

    /// Filesystems that answer at once, unlike one on a network or in FUSE.
    const LOCAL: &[&[u8]] = &[
        b"btrfs",
        b"erofs",
        b"ext4",
        b"iso9660",
        b"overlay",
        b"squashfs",
        b"tmpfs",
        b"vfat",
        b"xfs",
    ];

    /// Of every local mount here that can be asked. Which are read-only depends
    /// on the machine: with systemd often some below `/run/credentials`. Where
    /// there is none to ask, as in a plain chroot or before Linux 5.8, it passes
    /// with a note, unless [`REQUIRE_DISK`] is set.
    #[test]
    fn a_filesystem_is_read_only_if_its_mount_or_its_superblock_is() {
        let mountinfo = || fs::read("/proc/self/mountinfo").unwrap();
        let mut compared = 0;
        for line in mountinfo().split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
            let fields: Vec<_> = line.split(|&b| b == b' ').collect();
            let dash = fields.iter().position(|field| *field == b"-").unwrap();
            if !LOCAL.contains(&fields[dash + 1]) {
                continue;
            }
            let point = PathBuf::from(OsString::from_vec(unescape(fields[4])));
            // Another mount can hide this one, or take its place meanwhile, even
            // with the same id.
            let is_there = || {
                statx(CWD, &point, AtFlags::empty(), StatxFlags::MNT_ID)
                    .is_ok_and(|stat| stat.stx_mnt_id.to_string().as_bytes() == fields[0])
                    && mountinfo().split(|&b| b == b'\n').any(|now| now == line)
            };
            let before = is_there();
            let space = crate::sys::disk_space(&point);
            let Some(space) = space.ok().filter(|_| before && is_there()) else {
                continue;
            };
            let read_only = [fields[5], fields[dash + 3]]
                .iter()
                .any(|options| options.split(|&b| b == b',').any(|option| option == b"ro"));
            let line = String::from_utf8_lossy(line);
            assert_eq!(space.read_only, read_only, "{line}");
            compared += 1;
        }
        if compared == 0 {
            let note = "not checked: no local mount could be asked";
            assert!(state::env_nonempty(REQUIRE_DISK).is_none(), "{note}");
            eprintln!("{note}");
        }
    }

    #[test]
    fn only_an_octal_escape_is_decoded() {
        for (field, decoded) in [
            (&b"a\\040b"[..], &b"a b"[..]),
            (b"\\134040", b"\\040"),
            (b"a\\04", b"a\\04"),
            (b"\\999", b"\\999"),
            (b"\\777", b"\\777"),
            (b"\\", b"\\"),
        ] {
            assert_eq!(unescape(field), decoded);
        }
    }

    #[test]
    fn a_source_that_is_no_block_device_gives_none() {
        // A directory, a character device, a missing file, and names.
        for source in ["/", "/dev/null", "/missing/device", "tmpfs", ""] {
            assert_eq!(Disk::at(Path::new(source)), None, "{source:?}");
        }
    }

    #[test]
    fn a_path_without_a_device_has_no_disk() {
        assert_eq!(Disk::of(Path::new("/proc")), None);
        assert_eq!(Disk::of(Path::new("/missing")), None);
    }

    /// The disk under this crate is found and read, as sysfs and
    /// `/proc/diskstats` have it when read apart from the code tested. Without a
    /// listed device (overlay in a container, tmpfs, btrfs) nothing is checked,
    /// and with statistics turned off no counters are. The test passes then, and
    /// a test runner may hide its note, unless [`REQUIRE_DISK`] is set.
    #[test]
    fn the_disk_under_this_crate_is_measured_if_the_kernel_lists_it() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let dev = fs::metadata(here).unwrap().dev();
        let own = format!("{}:{}", major(dev), minor(dev));
        let diskstats = fs::read_to_string("/proc/diskstats").unwrap_or_default();
        let listed = |numbers: &str| {
            diskstats.lines().any(|line| {
                let words: Vec<_> = line.split_whitespace().take(2).collect();
                words.join(":") == numbers
            })
        };
        let not_checked = |why: &str| {
            let note = format!("not checked: {} is on {own}, {why}", here.display());
            assert!(state::env_nonempty(REQUIRE_DISK).is_none(), "{note}");
            eprintln!("{note}");
        };
        if !listed(&own) {
            return not_checked("which /proc/diskstats does not list");
        }
        let read = |file: PathBuf| fs::read_to_string(file).map(|text| text.trim().to_owned());
        let mut expected = own.clone();
        if let Ok(mut directory) = fs::canonicalize(format!("/sys/dev/block/{own}")) {
            if directory.join("partition").exists() {
                directory.pop();
                expected = read(directory.join("dev")).unwrap();
            }
            if read(directory.join("queue/iostats")).is_ok_and(|on| on == "0") {
                assert_eq!(Disk::of(here), None);
                return not_checked("whose statistics are turned off");
            }
        }
        let disk = Disk::of(here).expect("a disk");
        assert_eq!(format!("{}:{}", disk.major, disk.minor), expected);
        assert!(disk.counters().is_some(), "{disk:?}");
    }
}
