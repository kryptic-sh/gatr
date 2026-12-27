//! The disk a path is on, and its counters, which the partition manager keeps.
//!
//! Every handle here is opened with no access right: that is enough to ask a
//! device for its statistics, and needs no administrator (the remarks on
//! physical disks at `CreateFileW`).

use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::mem::offset_of;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr;

use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_OPENED, GetFinalPathNameByHandleW,
    IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, VOLUME_NAME_GUID,
};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    DEVICE_SEEK_PENALTY_DESCRIPTOR, DISK_EXTENT, DISK_PERFORMANCE, IOCTL_DISK_PERFORMANCE,
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_PROPERTY_QUERY,
    StorageDeviceSeekPenaltyProperty,
};

use super::MAX_LONG_PATH;
use crate::sys::DiskCounters;

/// The unit of the times in `DISK_PERFORMANCE` is 100 ns: Microsoft's driver
/// reference says so (`ntdddisk.h`), though not its page for programs
/// (`winioctl.h`), and psutil and gopsutil convert them by it.
const TIME_UNITS_PER_MS: u64 = 10_000;

/// A physical disk, by the number in its name `\\.\PhysicalDrive0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Disk {
    number: u32,
}

impl Disk {
    /// The disk that `path` is on; `None` where there is none, it is not known,
    /// or there are several, as on a network drive or a spanned volume.
    pub fn of(path: &Path) -> Option<Self> {
        let volume = open(&volume_of(path)?, 0)?;
        one_disk(&ask(&volume)?).map(Self::numbered)
    }

    pub fn numbered(number: u32) -> Self {
        Self { number }
    }

    fn open(self) -> Option<File> {
        open(Path::new(&format!(r"\\.\PhysicalDrive{}", self.number)), 0)
    }

    /// Its counters now; `None` when it is gone or does not count.
    pub fn counters(&self) -> Option<DiskCounters> {
        counters_in(&ask(&self.open()?)?)
    }

    /// Whether it is, or may be, a disk with spinning platters, whose requests
    /// take longer: also where the disk does not say.
    pub fn is_spinning(&self) -> bool {
        self.open()
            .and_then(|disk| ask::<DEVICE_SEEK_PENALTY_DESCRIPTOR>(&disk))
            .is_none_or(|answer| answer.IncursSeekPenalty != 0)
    }
}

/// Open the file, directory or device `path` with no access right.
fn open(path: &Path, flags: u32) -> Option<File> {
    let mut options = OpenOptions::new();
    options.access_mode(0).custom_flags(flags).open(path).ok()
}

/// The name of the volume that `path` is on, with links, mounted folders and
/// SUBST drives resolved. `None` for a network drive, and for one that the mount
/// manager does not know, as some RAM disks are.
fn volume_of(path: &Path) -> Option<PathBuf> {
    // A directory opens only with this flag.
    let file = open(path, FILE_FLAG_BACKUP_SEMANTICS)?;
    let mut name = vec![0u16; MAX_LONG_PATH];
    let size = u32::try_from(name.len()).ok()?;
    // SAFETY: `file` is an open handle, and `name` is writable for `size` UTF-16
    // units, the size passed; GetFinalPathNameByHandleW writes at most that many.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            name.as_mut_ptr(),
            size,
            VOLUME_NAME_GUID | FILE_NAME_OPENED,
        )
    };
    // Nothing on an error, and the size it needs if `name` is too short.
    let len = usize::try_from(len).ok()?;
    let name = name.get(..len).filter(|name| !name.is_empty())?;
    volume_in(Path::new(&OsString::from_wide(name)))
}

/// The `\\?\Volume{GUID}` that `path` starts with. Without the backslash after
/// it that names the volume, and with it its root directory.
fn volume_in(path: &Path) -> Option<PathBuf> {
    match path.components().next()? {
        Component::Prefix(volume) if matches!(volume.kind(), Prefix::Verbatim(_)) => {
            Some(volume.as_os_str().into())
        }
        _ => None,
    }
}

/// The most pieces of a volume that are looked at. One of more has no known
/// disk.
const EXTENTS_CAPACITY: usize = 16;

/// `VOLUME_DISK_EXTENTS` with room for more than one.
#[repr(C)]
#[derive(Default)]
struct Extents {
    count: u32,
    extents: [DISK_EXTENT; EXTENTS_CAPACITY],
}

/// The number of the disk that all extents of a volume are on; `None` if they
/// are on several, as the load of none of them is that of the volume.
fn one_disk(volume: &Extents) -> Option<u32> {
    let extents = volume.extents.get(..usize::try_from(volume.count).ok()?)?;
    let number = extents.first()?.DiskNumber;
    let on_it = |extent: &DISK_EXTENT| extent.DiskNumber == number;
    extents.iter().all(on_it).then_some(number)
}

/// The counters in what a disk answered; `None` if it never counted a request,
/// though a volume on it is in use: it would look idle. The numbers of requests
/// have 32 bits and wrap, which costs one reading.
fn counters_in(answer: &DISK_PERFORMANCE) -> Option<DiskCounters> {
    if answer.ReadCount == 0 && answer.WriteCount == 0 {
        return None;
    }
    let ms = |time: i64| Some(u64::try_from(time).ok()? / TIME_UNITS_PER_MS);
    Some(DiskCounters {
        reads: answer.ReadCount.into(),
        read_ms: ms(answer.ReadTime)?,
        writes: answer.WriteCount.into(),
        write_ms: ms(answer.WriteTime)?,
        in_flight: Some(answer.QueueDepth.into()),
    })
}

/// What a device answers to a control code.
///
/// # Safety
///
/// Any bytes have to be a value of the type, as the device writes them, and the
/// control code has to take [`QUESTION`](Self::QUESTION) as its input, or none
/// without it.
unsafe trait Answer: Default {
    const CODE: u32;
    const QUESTION: Option<STORAGE_PROPERTY_QUERY> = None;
    /// A shorter answer is none.
    const LEAST_BYTES: usize = size_of::<Self>();
}

// SAFETY: it has only integers, and the code takes no input.
unsafe impl Answer for Extents {
    const CODE: u32 = IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS;
    // It is as long as the volume has extents.
    const LEAST_BYTES: usize = offset_of!(Self, extents) + size_of::<DISK_EXTENT>();
}

// SAFETY: it has only integers, and the code takes no input.
unsafe impl Answer for DISK_PERFORMANCE {
    const CODE: u32 = IOCTL_DISK_PERFORMANCE;
}

// SAFETY: it has only integers, and the code takes a STORAGE_PROPERTY_QUERY.
unsafe impl Answer for DEVICE_SEEK_PENALTY_DESCRIPTOR {
    const CODE: u32 = IOCTL_STORAGE_QUERY_PROPERTY;
    const QUESTION: Option<STORAGE_PROPERTY_QUERY> = Some(STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceSeekPenaltyProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    });
}

/// What `device` answers; `None` when it refuses, does not know the code, or
/// has more to say than there is room for.
fn ask<A: Answer>(device: &File) -> Option<A> {
    let question = A::QUESTION;
    let (asked, asked_bytes) = question.as_ref().map_or((ptr::null(), 0), |question| {
        (ptr::from_ref(question).cast(), size_of_val(question))
    });
    let mut answer = A::default();
    let mut answered_bytes = 0;
    // SAFETY: `device` is an open handle, not opened for overlapped use, so none
    // is passed and the call is over when it returns. `asked` is null or valid for
    // `asked_bytes`, `answer` is writable for the size passed and may hold any
    // bytes, as `Answer` requires, and `answered_bytes` is a writable u32.
    let answered = unsafe {
        DeviceIoControl(
            device.as_raw_handle(),
            A::CODE,
            asked,
            u32::try_from(asked_bytes).ok()?,
            (&raw mut answer).cast(),
            u32::try_from(size_of::<A>()).ok()?,
            &mut answered_bytes,
            ptr::null_mut(),
        )
    };
    let whole = usize::try_from(answered_bytes).ok()? >= A::LEAST_BYTES;
    (answered != 0 && whole).then_some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state;

    /// Set where the disk under this crate has to be one whose load can be read,
    /// so that the test of that fails there rather than checking nothing.
    const REQUIRE_DISK: &str = "GATR_TEST_REQUIRE_DISK";

    #[test]
    fn times_are_counted_in_units_of_100_ns_and_given_in_milliseconds() {
        let answer = DISK_PERFORMANCE {
            ReadTime: 12_345_678,
            WriteTime: 9_999,
            ReadCount: 7,
            WriteCount: u32::MAX,
            QueueDepth: 3,
            ..Default::default()
        };
        let expected = DiskCounters {
            reads: 7,
            read_ms: 1_234,
            writes: u32::MAX.into(),
            write_ms: 0,
            in_flight: Some(3),
        };
        assert_eq!(counters_in(&answer), Some(expected));
    }

    #[test]
    fn an_answer_that_counts_nothing_or_makes_no_sense_gives_no_counters() {
        let good = DISK_PERFORMANCE {
            ReadCount: 1,
            ..Default::default()
        };
        assert!(counters_in(&good).is_some());
        for odd in [
            DISK_PERFORMANCE::default(),
            // In flight, but nothing was ever counted.
            DISK_PERFORMANCE {
                ReadCount: 0,
                QueueDepth: 5,
                ..good
            },
            DISK_PERFORMANCE {
                ReadTime: -1,
                ..good
            },
            DISK_PERFORMANCE {
                WriteTime: -1,
                ..good
            },
        ] {
            assert_eq!(counters_in(&odd), None);
        }
    }

    #[test]
    fn a_volume_has_a_disk_only_if_all_its_extents_are_on_that_one() {
        let on = |disks: &[u32]| {
            let mut volume = Extents {
                count: u32::try_from(disks.len()).unwrap(),
                ..Default::default()
            };
            for (extent, disk) in volume.extents.iter_mut().zip(disks) {
                extent.DiskNumber = *disk;
            }
            one_disk(&volume)
        };
        for (disks, expected) in [
            (&[][..], None),
            (&[2], Some(2)),
            (&[2, 2, 2], Some(2)),
            (&[2, 2, 0], None),
            (&[0, 1], None),
            (&[1; EXTENTS_CAPACITY], Some(1)),
            // More than there was room for.
            (&[1; EXTENTS_CAPACITY + 1], None),
        ] {
            assert_eq!(on(disks), expected, "{disks:?}");
        }
    }

    /// Windows fills in the first as it does the second.
    #[test]
    fn the_room_for_extents_is_laid_out_as_windows_has_it() {
        use windows_sys::Win32::System::Ioctl::VOLUME_DISK_EXTENTS;

        let ours = (offset_of!(Extents, count), offset_of!(Extents, extents));
        let theirs = (
            offset_of!(VOLUME_DISK_EXTENTS, NumberOfDiskExtents),
            offset_of!(VOLUME_DISK_EXTENTS, Extents),
        );
        assert_eq!(ours, theirs);
        assert_eq!(Extents::LEAST_BYTES, size_of::<VOLUME_DISK_EXTENTS>());
    }

    #[test]
    fn a_volume_is_named_without_what_follows_its_guid() {
        let volume = r"\\?\Volume{6a1c8e6c-0000-0000-0000-100000000000}";
        for (path, expected) in [
            (format!(r"{volume}\a\b"), Some(volume)),
            (format!(r"{volume}\"), Some(volume)),
            (r"\\?\C:\a".to_owned(), None),
            (r"\\?\UNC\server\share\a".to_owned(), None),
            (r"C:\a".to_owned(), None),
            ("a".to_owned(), None),
            (String::new(), None),
        ] {
            let found = volume_in(Path::new(&path));
            assert_eq!(found.as_deref(), expected.map(Path::new), "{path:?}");
        }
    }

    #[test]
    fn what_is_missing_has_no_disk_and_no_counters_and_spins() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Disk::of(&dir.path().join("missing")), None);
        let missing = Disk::numbered(u32::MAX);
        assert_eq!(missing.counters(), None);
        assert!(missing.is_spinning());
    }

    /// The disk under this crate is found and read, and that of its drive is the
    /// one that the drive's letter gives. Where Windows does not tell it, or
    /// refuses the counters, the test passes with a note of how far it came,
    /// unless [`REQUIRE_DISK`] is set.
    #[test]
    fn the_disk_under_this_crate_is_measured_if_windows_counts_it() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let volume = volume_of(here);
        let disk = Disk::of(here);
        let counters = disk.and_then(|disk| disk.counters());
        let spins = disk.map(|disk| disk.is_spinning());
        eprintln!(
            "{}: {volume:?}, {disk:?}, spinning {spins:?}, {counters:?}",
            here.display()
        );
        // The root of its drive is on the disk of the volume that the drive's
        // letter names. The crate itself can be on another, by a mounted folder
        // or a junction. The letter of a SUBST drive names no volume.
        if let Some(Component::Prefix(prefix)) = here.components().next()
            && let Prefix::Disk(letter) = prefix.kind()
        {
            let letter = char::from(letter);
            let volume = open(Path::new(&format!(r"\\.\{letter}:")), 0);
            if let Some(extents) = volume.and_then(|volume| ask::<Extents>(&volume)) {
                let root = Disk::of(Path::new(&format!(r"{letter}:\")));
                assert_eq!(root, one_disk(&extents).map(Disk::numbered));
            }
        }
        if counters.is_none() {
            let note = "not checked: the load of this disk is not measured";
            assert!(state::env_nonempty(REQUIRE_DISK).is_none(), "{note}");
            eprintln!("{note}");
        }
    }
}
