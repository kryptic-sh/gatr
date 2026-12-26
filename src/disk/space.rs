//! When little space is left on a filesystem, and the warning of a job that
//! starts then. It holds nobody: space may never come back by itself.

use std::fmt;
use std::path::PathBuf;

use super::{Directory, TestDisk, directories, nearest_existing};
use crate::sys::{self, DiskSpace};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// Less free space than this is low, on a filesystem large enough for
/// [`LOW_SPACE_PERCENT`] of it to be more. One cold build can take tens of GiB,
/// so it leaves time to make room.
const LOW_SPACE_BYTES: u64 = 50 * GIB;

/// Less free space than this share of the filesystem is low, on a smaller one:
/// it may never have [`LOW_SPACE_BYTES`] free.
const LOW_SPACE_PERCENT: u64 = 5;

/// Whether so little is left that somebody should make room. Never where nothing
/// can be written, as nothing there runs out.
pub fn is_low(space: DiskSpace) -> bool {
    let share = space.size_bytes / 100 * LOW_SPACE_PERCENT;
    !space.read_only && space.free_bytes < share.min(LOW_SPACE_BYTES)
}

/// `bytes` as a person reads them: `2.5 GiB`, or `512.0 MiB` below one GiB.
pub fn human_bytes(bytes: u64) -> String {
    let (unit, name) = if bytes < GIB {
        (MIB, "MiB")
    } else {
        (GIB, "GiB")
    };
    format!("{:.1} {name}", bytes as f64 / unit as f64)
}

/// A directory of a job on whose filesystem little space is left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LowSpace {
    directory: Directory,
    free_bytes: u64,
}

impl LowSpace {
    /// The first directory of a job started here that is low on space now, if
    /// one is known to be. It only asks how much is left, which takes no time to
    /// speak of, but can hang on a mount that does not answer: so for a caller
    /// that holds none of the locks that others need to go on. May log.
    pub fn find() -> Option<Self> {
        Self::among(directories(), TestDisk::from_env().as_ref())
    }

    fn among(
        mut directories: impl Iterator<Item = (Directory, PathBuf)>,
        test: Option<&TestDisk>,
    ) -> Option<Self> {
        directories.find_map(|(directory, path)| {
            let path = nearest_existing(&path)?;
            let space = match test {
                Some(test) => test.of(&path).read().reading.space,
                None => sys::disk_space(&path).ok(),
            }?;
            is_low(space).then_some(Self {
                directory,
                free_bytes: space.free_bytes,
            })
        })
    }
}

impl fmt::Display for LowSpace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "low disk space: {} left for {}; \
             delete build output and temporary files that you no longer need",
            human_bytes(self.free_bytes),
            self.directory
        )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn space_is_low_below_the_lower_of_a_fixed_amount_and_a_share_of_the_size() {
        for (size_bytes, limit) in [
            (4000 * GIB, 50 * GIB),
            (1000 * GIB, 50 * GIB),
            (100 * GIB, 5 * GIB),
            (0, 0),
        ] {
            let low = |free_bytes| {
                is_low(DiskSpace {
                    free_bytes,
                    size_bytes,
                    read_only: false,
                })
            };
            assert!(!low(limit), "{limit} of {size_bytes}");
            assert_eq!(low(limit.saturating_sub(1)), limit > 0, "{size_bytes}");
        }
    }

    #[test]
    fn a_read_only_filesystem_is_never_low() {
        let full = DiskSpace {
            free_bytes: 0,
            size_bytes: 100 * GIB,
            read_only: false,
        };
        assert!(is_low(full));
        let read_only = DiskSpace {
            read_only: true,
            ..full
        };
        assert!(!is_low(read_only));
    }

    #[test]
    fn bytes_are_shown_in_a_unit_that_fits() {
        for (bytes, shown) in [
            (0, "0.0 MiB"),
            (3 * MIB, "3.0 MiB"),
            (GIB / 2, "512.0 MiB"),
            (GIB, "1.0 GiB"),
            (GIB * 5 / 2, "2.5 GiB"),
        ] {
            assert_eq!(human_bytes(bytes), shown);
        }
    }

    #[test]
    fn the_first_directory_known_to_be_low_is_named_with_what_is_left() {
        let root = tempfile::tempdir().unwrap();
        for (name, reading) in [
            ("unknown", "- - -"),
            ("enough", "- - 900/1000"),
            ("low", "- - 49/1000"),
            ("lower", "- - 0/1000"),
        ] {
            fs::create_dir(root.path().join(name)).unwrap();
            fs::write(root.path().join(name).join("disk"), reading).unwrap();
        }
        let test = TestDisk::File("disk".into());
        let found = |names: &[&'static str]| {
            let directories = names
                .iter()
                .map(|name| (Directory::Named(name), root.path().join(name)));
            LowSpace::among(directories, Some(&test))
        };
        let low = LowSpace {
            // Not made yet, so it is on the filesystem of what is above it.
            directory: Directory::Named("low/not/made"),
            free_bytes: 49,
        };
        let all = ["unknown", "enough", "low/not/made", "lower"];
        assert_eq!(found(&all), Some(low));
        assert_eq!(found(&["unknown", "enough"]), None);
    }
}
