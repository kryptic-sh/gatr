//! The disk a path is on, and its counters, which IOKit's registry has.
//!
//! The registry is a graph of what drives what. Going up from the volume that a
//! filesystem is mounted from, by partitions and by the container of an APFS
//! volume, leads to the `IOBlockStorageDriver` of the disk below it, which counts
//! the requests to the whole disk. It does not tell how many are in flight.
//!
//! The functions declared here are those of `IOKitLib.h` and CoreFoundation's
//! headers. Not run locally: CI's macOS runner is the only verification.

use std::collections::BTreeSet;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_ulong, c_void};
use std::path::Path;
use std::ptr::{self, NonNull};

use super::until_nul;
use crate::sys::DiskCounters;

/// A `CFTypeRef`, the pointer to any CoreFoundation object.
type CfRef = *const c_void;
/// An `io_object_t`: a Mach port, 0 for none.
type IoObject = u32;
/// A `kern_return_t`.
type KernReturn = c_int;

const KERN_SUCCESS: KernReturn = 0;
/// `kIOMainPortDefault`, by its value: macOS 11 has it under an older name.
const MAIN_PORT: u32 = 0;
/// `kCFAllocatorDefault`.
const DEFAULT_ALLOCATOR: CfRef = ptr::null();
/// `kCFStringEncodingUTF8`.
const UTF8: u32 = 0x0800_0100;
/// `kCFNumberSInt64Type`.
const SINT64: c_long = 4;

/// `kIOServicePlane`: the view of the registry in which a parent is what an
/// object is provided by.
const SERVICE_PLANE: &CStr = c"IOService";
/// `kIOBlockStorageDriverClass`.
const DRIVER_CLASS: &CStr = c"IOBlockStorageDriver";
/// `kIOBlockStorageDriverStatisticsKey`, the dictionary of its counters, and four
/// of their keys (`IOBlockStorageDriver.h`).
const STATISTICS: &CStr = c"Statistics";
const READS: &CStr = c"Operations (Read)";
const READ_TIME: &CStr = c"Total Time (Read)";
const WRITES: &CStr = c"Operations (Write)";
const WRITE_TIME: &CStr = c"Total Time (Write)";

/// The times are in nanoseconds (`IOBlockStorageDriver.h`).
const NANOS_PER_MS: u64 = 1_000_000;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOBSDNameMatching(main_port: u32, options: u32, name: *const c_char) -> CfRef;
    fn IORegistryEntryIDMatching(id: u64) -> CfRef;
    fn IOServiceGetMatchingService(main_port: u32, matching: CfRef) -> IoObject;
    fn IORegistryEntryGetParentIterator(
        entry: IoObject,
        plane: *const c_char,
        parents: *mut IoObject,
    ) -> KernReturn;
    fn IOIteratorNext(iterator: IoObject) -> IoObject;
    fn IOObjectConformsTo(object: IoObject, class: *const c_char) -> c_int;
    fn IORegistryEntryGetRegistryEntryID(entry: IoObject, id: *mut u64) -> KernReturn;
    fn IORegistryEntryCreateCFProperty(
        entry: IoObject,
        key: CfRef,
        allocator: CfRef,
        options: u32,
    ) -> CfRef;
    fn IOObjectRelease(object: IoObject) -> KernReturn;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: CfRef);
    fn CFGetTypeID(object: CfRef) -> c_ulong;
    fn CFDictionaryGetTypeID() -> c_ulong;
    fn CFDictionaryGetValue(dictionary: CfRef, key: CfRef) -> CfRef;
    fn CFNumberGetTypeID() -> c_ulong;
    fn CFNumberGetValue(number: CfRef, kind: c_long, value: *mut c_void) -> u8;
    fn CFStringCreateWithCString(allocator: CfRef, text: *const c_char, encoding: u32) -> CfRef;
}

/// A disk, by the id that its driver has in the registry until the next boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Disk {
    driver_id: u64,
}

impl Disk {
    /// The disk that `path` is on; `None` where there is none, it is not known,
    /// or there are several, as on a network filesystem or a Fusion Drive.
    pub fn of(path: &Path) -> Option<Self> {
        let stat = rustix::fs::statfs(path).ok()?;
        let volume = Entry::named(&bsd_name(&until_nul(&stat.f_mntfromname))?)?;
        one_driver(volume, Entry::parents, Entry::driver_id).map(Self::numbered)
    }

    pub fn numbered(driver_id: u64) -> Self {
        Self { driver_id }
    }

    /// Its counters now; `None` when it is gone or does not count.
    pub fn counters(&self) -> Option<DiskCounters> {
        counters_in(&Entry::with_id(self.driver_id)?.statistics()?)
    }

    /// Always as if it had spinning platters, whose threshold is the higher one.
    /// Nothing depends on it yet: without the requests in flight no disk is busy.
    pub fn is_spinning(&self) -> bool {
        true
    }
}

/// The name of the disk or volume that a filesystem is mounted `from`, such as
/// `disk3s5`; `None` if that is no device.
fn bsd_name(from: &[u8]) -> Option<CString> {
    let name = from.strip_prefix(b"/dev/")?;
    (!name.is_empty()).then(|| CString::new(name).ok())?
}

/// The id of the only driver that is found going up from `entry`; `None` if there
/// is none, or not only one: the load of one of several disks is not that of the
/// volume. What is above a driver does not matter.
fn one_driver<E>(
    entry: E,
    parents: impl Fn(&E) -> Option<Vec<E>>,
    driver_id: impl Fn(&E) -> Option<u64>,
) -> Option<u64> {
    let mut drivers = BTreeSet::new();
    let mut entries = vec![entry];
    while let Some(entry) = entries.pop() {
        match driver_id(&entry) {
            Some(id) => {
                drivers.insert(id);
            }
            None => entries.extend(parents(&entry)?),
        }
    }
    let first = drivers.pop_first()?;
    drivers.is_empty().then_some(first)
}

/// What a driver counted, as it gives it.
#[derive(Debug, Clone, Copy)]
struct Statistics {
    reads: u64,
    read_ns: u64,
    writes: u64,
    write_ns: u64,
}

/// The counters in what a driver counted; `None` if it never counted a request,
/// though a volume on the disk is in use, or not the time they took: the disk
/// would look idle, or its requests take no time.
fn counters_in(counted: &Statistics) -> Option<DiskCounters> {
    let Statistics {
        reads,
        read_ns,
        writes,
        write_ns,
    } = *counted;
    let untimed = (reads > 0 && read_ns == 0) || (writes > 0 && write_ns == 0);
    if (reads == 0 && writes == 0) || untimed {
        return None;
    }
    Some(DiskCounters {
        reads,
        read_ms: read_ns / NANOS_PER_MS,
        writes,
        write_ms: write_ns / NANOS_PER_MS,
        in_flight: None,
    })
}

/// An object of IOKit's, released when dropped.
#[derive(Debug)]
struct Object(IoObject);

impl Object {
    /// `object`, a reference to which belongs to the caller, if it is one.
    fn owned(object: IoObject) -> Option<Self> {
        // Not `then_some`, which would release 0.
        (object != 0).then(|| Self(object))
    }
}

impl Drop for Object {
    fn drop(&mut self) {
        // SAFETY: it takes an integer. The reference is this value's own, so no
        // other handle ends with it. It fails only for what is no object.
        unsafe { IOObjectRelease(self.0) };
    }
}

/// An entry of the registry.
#[derive(Debug)]
struct Entry(Object);

impl Entry {
    /// The one of the disk or volume that `/dev` has as `name`.
    fn named(name: &CStr) -> Option<Self> {
        // SAFETY: `name` ends in a NUL and outlives the call; what it returns is
        // null or a matching dictionary that belongs to the caller.
        unsafe { Self::matching(IOBSDNameMatching(MAIN_PORT, 0, name.as_ptr())) }
    }

    fn with_id(id: u64) -> Option<Self> {
        // SAFETY: it takes an integer; what it returns is null or a matching
        // dictionary that belongs to the caller.
        unsafe { Self::matching(IORegistryEntryIDMatching(id)) }
    }

    /// The first one that `dictionary` matches.
    ///
    /// # Safety
    ///
    /// `dictionary` has to be null or a matching dictionary, a reference to which
    /// belongs to the caller, who gives it up.
    unsafe fn matching(dictionary: CfRef) -> Option<Self> {
        // SAFETY: as the caller promises. The call takes over the reference in
        // every case, and finds nothing for null.
        Object::owned(unsafe { IOServiceGetMatchingService(MAIN_PORT, dictionary) }).map(Self)
    }

    /// The entries right above it; `None` if they cannot be read.
    fn parents(&self) -> Option<Vec<Self>> {
        let mut parents = 0;
        // SAFETY: the name of the plane ends in a NUL, and `parents` is writable.
        let result = unsafe {
            IORegistryEntryGetParentIterator(self.0.0, SERVICE_PLANE.as_ptr(), &mut parents)
        };
        if result != KERN_SUCCESS {
            return None;
        }
        let parents = Object::owned(parents)?;
        // SAFETY: it takes an integer, an iterator that lives until the closure is
        // dropped. What it returns belongs to the caller.
        let next = || Object::owned(unsafe { IOIteratorNext(parents.0) }).map(Self);
        Some(std::iter::from_fn(next).collect())
    }

    /// Its id, if it is the driver of a disk.
    fn driver_id(&self) -> Option<u64> {
        // SAFETY: the name of the class ends in a NUL.
        let is_driver = unsafe { IOObjectConformsTo(self.0.0, DRIVER_CLASS.as_ptr()) } != 0;
        let mut id = 0;
        // SAFETY: `id` is a writable u64.
        let known = is_driver
            && unsafe { IORegistryEntryGetRegistryEntryID(self.0.0, &mut id) } == KERN_SUCCESS;
        known.then_some(id)
    }

    /// The counters of the driver that it is; `None` if any is missing.
    fn statistics(&self) -> Option<Statistics> {
        let key = CfObject::string(STATISTICS)?;
        // SAFETY: `key` is a CFString. What it returns is null or an object that
        // belongs to the caller.
        let statistics = unsafe {
            CfObject::owned(IORegistryEntryCreateCFProperty(
                self.0.0,
                key.as_ref(),
                DEFAULT_ALLOCATOR,
                0,
            ))
        }?;
        Some(Statistics {
            reads: statistics.number(READS)?,
            read_ns: statistics.number(READ_TIME)?,
            writes: statistics.number(WRITES)?,
            write_ns: statistics.number(WRITE_TIME)?,
        })
    }
}

/// A CoreFoundation object, released when dropped.
struct CfObject(NonNull<c_void>);

impl CfObject {
    /// `object`, if it is not null.
    ///
    /// # Safety
    ///
    /// `object` has to be null or a CoreFoundation object, a reference to which
    /// belongs to the caller, who gives it up.
    unsafe fn owned(object: CfRef) -> Option<Self> {
        NonNull::new(object.cast_mut()).map(Self)
    }

    fn string(text: &CStr) -> Option<Self> {
        // SAFETY: `text` ends in a NUL and is copied. What the call returns is null
        // or a string that belongs to the caller.
        unsafe {
            Self::owned(CFStringCreateWithCString(
                DEFAULT_ALLOCATOR,
                text.as_ptr(),
                UTF8,
            ))
        }
    }

    fn as_ref(&self) -> CfRef {
        self.0.as_ptr()
    }

    /// The number that it has under `key`, if it is a dictionary with a number
    /// there that is not negative.
    fn number(&self, key: &CStr) -> Option<u64> {
        let key = Self::string(key)?;
        // SAFETY: `self` is a live object, and asked for a value only if it is a
        // dictionary, by a key that is a CFString, as the keys of a property are.
        // The value is null or an object that the dictionary keeps alive, so it is
        // not released here.
        let value = unsafe {
            if CFGetTypeID(self.as_ref()) != CFDictionaryGetTypeID() {
                return None;
            }
            CFDictionaryGetValue(self.as_ref(), key.as_ref())
        };
        if value.is_null() {
            return None;
        }
        let mut number = 0i64;
        // SAFETY: `value` is a live object, as `self` is, and read only if it is a
        // number, into an i64, the type that is asked for.
        let read = unsafe {
            CFGetTypeID(value) == CFNumberGetTypeID()
                && CFNumberGetValue(value, SINT64, (&raw mut number).cast()) != 0
        };
        read.then(|| u64::try_from(number).ok())?
    }
}

impl Drop for CfObject {
    fn drop(&mut self) {
        // SAFETY: it is a live object, and the reference is this value's own.
        unsafe { CFRelease(self.as_ref()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state;

    /// Set where the disk under this crate has to be one whose load can be read,
    /// so that the test of that fails there rather than checking nothing.
    const REQUIRE_DISK: &str = "GATR_TEST_REQUIRE_DISK";

    const COUNTED: Statistics = Statistics {
        reads: 7,
        read_ns: 1_234_567_890,
        writes: 5_000_000_000,
        write_ns: 999_999,
    };

    #[test]
    fn times_are_counted_in_nanoseconds_and_given_in_milliseconds() {
        let expected = DiskCounters {
            reads: 7,
            read_ms: 1_234,
            writes: 5_000_000_000,
            write_ms: 0,
            in_flight: None,
        };
        assert_eq!(counters_in(&COUNTED), Some(expected));
    }

    #[test]
    fn a_driver_that_counts_nothing_or_no_time_gives_no_counters() {
        let only_writes = Statistics {
            reads: 0,
            read_ns: 0,
            ..COUNTED
        };
        assert!(counters_in(&only_writes).is_some());
        for odd in [
            Statistics {
                writes: 0,
                write_ns: 0,
                ..only_writes
            },
            Statistics {
                write_ns: 0,
                ..only_writes
            },
            Statistics {
                read_ns: 0,
                ..COUNTED
            },
        ] {
            assert_eq!(counters_in(&odd), None, "{odd:?}");
        }
    }

    #[test]
    fn a_volume_is_named_by_its_device() {
        for (from, expected) in [
            (&b"/dev/disk3s5"[..], Some(c"disk3s5")),
            (b"/dev/disk3s1s1", Some(c"disk3s1s1")),
            (b"/dev/", None),
            (b"tmpfs", None),
            (b"//user@server/share", None),
            (b"server:/dev/disk3s5", None),
            (b"", None),
        ] {
            let name = bsd_name(from);
            let from = String::from_utf8_lossy(from);
            assert_eq!(name.as_deref(), expected, "{from:?}");
        }
    }

    /// The entries of a registry by their number, each with those right above it.
    /// One of 100 or more is a driver.
    fn driver_above(entry: u64, above: &[(u64, &[u64])]) -> Option<u64> {
        let parents = |entry: &u64| {
            let (_, parents) = above.iter().find(|(of, _)| of == entry)?;
            Some(parents.to_vec())
        };
        one_driver(entry, parents, |entry| (*entry >= 100).then_some(*entry))
    }

    #[test]
    fn a_volume_has_a_disk_only_if_all_that_is_above_it_leads_to_that_one() {
        // A volume, its container, that one's physical stores and their disks.
        assert_eq!(driver_above(1, &[(1, &[2]), (2, &[100])]), Some(100));
        assert_eq!(driver_above(100, &[]), Some(100));
        let two_partitions: [(u64, &[u64]); 4] = [(1, &[2, 3]), (2, &[4]), (3, &[4]), (4, &[100])];
        assert_eq!(driver_above(1, &two_partitions), Some(100));
        let fusion: [(u64, &[u64]); 3] = [(1, &[2, 3]), (2, &[100]), (3, &[101])];
        assert_eq!(driver_above(1, &fusion), None);
        let no_driver: [(u64, &[u64]); 2] = [(1, &[2]), (2, &[])];
        assert_eq!(driver_above(1, &no_driver), None);
        // What is above 3 cannot be read.
        assert_eq!(driver_above(1, &[(1, &[2, 3]), (2, &[100])]), None);
    }

    #[test]
    fn what_is_missing_has_no_disk_and_no_counters() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Disk::of(&dir.path().join("missing")), None);
        // Mounted from `devfs`, which is no device.
        assert_eq!(Disk::of(Path::new("/dev")), None);
        assert!(Entry::named(c"no such disk").is_none());
        assert_eq!(Disk::numbered(u64::MAX).counters(), None);
    }

    /// The disk under this crate is found and read. Where macOS does not tell it,
    /// or its driver does not count, the test passes with a note of how far it
    /// came, unless [`REQUIRE_DISK`] is set.
    #[test]
    fn the_disk_under_this_crate_is_measured_if_macos_counts_it() {
        let here = Path::new(env!("CARGO_MANIFEST_DIR"));
        let disk = Disk::of(here);
        let statistics = disk
            .and_then(|disk| Entry::with_id(disk.driver_id))
            .and_then(|driver| driver.statistics());
        let counters = disk.and_then(|disk| disk.counters());
        eprintln!("{}: {disk:?}, {statistics:?}, {counters:?}", here.display());
        if let Some(first) = counters {
            let second = disk.and_then(|disk| disk.counters()).unwrap();
            assert!(second.reads >= first.reads && second.writes >= first.writes);
        } else {
            let note = "not checked: the load of this disk is not measured";
            assert!(state::env_nonempty(REQUIRE_DISK).is_none(), "{note}");
            eprintln!("{note}");
        }
    }
}
