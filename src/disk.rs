//! The disk that a path is on: how busy it is, from two looks at its counters,
//! and how much space is left on it (`space.rs` says when that is low). What
//! cannot be read is "not measured", never a guess.
//!
//! [`Watch`] looks at the disks of a job and judges by its looks whether one is
//! busy; what `gatr` makes of that is in `hold.rs`, and what a measurement says
//! of it in `cmd/disk_load.rs`. A disk is busy when both the mean latency and the
//! mean number of requests in flight are over its [`Threshold`]: either alone is
//! also high on a disk that keeps up. For a job, low pressure
//! ([`LOW_PRESSURE_PERCENT`]) overrules both; for a measurement it does not
//! ([`Watch::look_anew`]). So where the requests in flight are not measured, as on
//! macOS, no disk is ever busy.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Serialize, Serializer};

use crate::log::log;
use crate::state;
use crate::sys::{self, DiskCounters, DiskSpace};

mod space;

pub use space::{LowSpace, human_bytes, is_low};

/// How far apart the two looks are: too short for a person to notice, and long
/// enough for many requests to finish. A request's time is counted only when
/// it finishes, so every reading is lumpy, a longer one too.
const LOOKS_APART: Duration = Duration::from_millis(100);

/// How old a load may be and still count for whether the disk is busy: one pair
/// of looks is noisy, so a waiter goes by the mean of those it has.
pub const WINDOW: Duration = Duration::from_secs(10);

/// What the load of a disk has to be over, in both figures, for it to be busy.
/// First guesses, not measured.
#[derive(Debug, Clone, Copy)]
struct Threshold {
    latency_ms: f64,
    requests_in_flight: f64,
}

const SOLID_STATE_THRESHOLD: Threshold = Threshold {
    latency_ms: 5.0,
    requests_in_flight: 2.0,
};

const SPINNING_THRESHOLD: Threshold = Threshold {
    latency_ms: 75.0,
    requests_in_flight: 2.0,
};

/// The system here, if the counters of a disk are only shown on it. macOS does not
/// tell the requests in flight, and nobody has compared what it tells with the
/// disk of a real Mac yet (docs/backlog/macos-disk-hold.md and
/// macos-unchecked.md).
pub const ONLY_SHOWN_ON: Option<&str> = if cfg!(target_os = "macos") {
    Some("macOS")
} else {
    None
};

/// Whether a job may be held by what the counters of a disk say.
pub const COUNTERS_MAY_HOLD: bool = ONLY_SHOWN_ON.is_none();

/// The share of the time in which some task waited for a disk below which no
/// disk is busy for a job, whatever its load: hardly anybody waits for it.
const LOW_PRESSURE_PERCENT: f64 = 10.0;

/// The variables that name a directory which a job writes much to, beside the
/// one it runs in. The programs of Windows do not agree on the one for temporary
/// files, so there it is each that a common one goes by (docs/platforms.md).
const DIRECTORY_VARS: &[&str] = if cfg!(windows) {
    &["CARGO_TARGET_DIR", "TMPDIR", "TMP", "TEMP"]
} else {
    &["CARGO_TARGET_DIR", "TMPDIR"]
};

/// Test knob: the reading to take the disk to have, so that a test does not
/// depend on where it runs. `LATENCY_MS IN_FLIGHT FREE_BYTES`, each a number or
/// `-` (see [`parse_reading`]), then `some=PERCENT` for a pressure, which is not
/// known without it. `FREE_BYTES/SIZE_BYTES` gives the size of the filesystem
/// too; without it nothing is used there, so its space is never low. Or
/// `@FILE`, a file with such a text that every look reads again: relative to the
/// directory whose disk it is, if it is relative, so that each can have its own.
/// Without the file nothing is measured. A load that is given takes as long to
/// look at as one that is measured.
const TEST_DISK_VAR: &str = "GATR_TEST_DISK";

/// What the disk did between two looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Load {
    /// The mean time that the reads and writes which finished had taken, from
    /// being handed to the disk's queue; `None` when none finished. The time is
    /// counted in whole milliseconds, so the mean of a few requests can be off
    /// by up to about one.
    pub latency_ms: Option<f64>,
    /// How many requests were in flight: the mean of the two looks. On a light
    /// load that is noisy, as it depends on the instants they hit. `None` when
    /// not measured.
    pub requests_in_flight: Option<f64>,
    /// When none finished: what those that were in flight at the first look have
    /// taken at least, which is the time between the looks. `None` when some
    /// finished, or none is known to have been in flight then.
    pub at_least_ms: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// `None` when not measured.
    pub load: Option<Load>,
    /// `None` when not known.
    pub space: Option<DiskSpace>,
}

const NOT_MEASURED: Reading = Reading {
    load: None,
    space: None,
};

/// The mean load of a disk.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeanLoad {
    /// `None` when no request finished, and none is known to have taken long.
    pub latency_ms: Option<f64>,
    /// `latency_ms` counts looks in which no request finished, with the least
    /// that those in flight have taken, so it can be more.
    pub at_least: bool,
    /// `None` when not measured.
    pub requests_in_flight: Option<f64>,
}

impl fmt::Display for MeanLoad {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at_least = if self.at_least { "at least " } else { "" };
        match (self.latency_ms, self.requests_in_flight) {
            (Some(latency_ms), _) => write!(f, "{at_least}{latency_ms:.2} ms a request")?,
            (None, Some(0.0)) => return f.write_str("no requests"),
            (None, _) => f.write_str("no request finished")?,
        }
        match self.requests_in_flight {
            Some(in_flight) => write!(f, ", {in_flight:.1} in flight"),
            None => Ok(()),
        }
    }
}

/// The disk that a job finds busy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Busy {
    /// One of the directories on it.
    pub directory: Directory,
    /// The mean of what the job saw.
    pub load: MeanLoad,
}

/// A directory whose disk a job works on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Directory {
    Working,
    /// The one that a variable of [`DIRECTORY_VARS`] names.
    Named(&'static str),
}

impl Serialize for Directory {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl Directory {
    /// Its name in `gatr status --json`.
    fn name(self) -> &'static str {
        match self {
            Self::Working => "working-directory",
            Self::Named(variable) => variable,
        }
    }
}

impl fmt::Display for Directory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Working => "the working directory",
            Self::Named(variable) => variable,
        })
    }
}

/// Where the readings of a disk come from.
#[derive(Debug, Clone, PartialEq)]
enum Source {
    Counters(sys::Disk),
    /// [`TEST_DISK_VAR`].
    Test(TestDisk),
}

/// What [`TEST_DISK_VAR`] says.
#[derive(Debug, Clone, PartialEq)]
enum TestDisk {
    Fixed(TestReading),
    File(PathBuf),
}

/// One reading of [`TEST_DISK_VAR`], with the pressure if it gives one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct TestReading {
    reading: Reading,
    pressure_percent: Option<f64>,
}

impl TestDisk {
    /// What the variable says, if it is set to something that can be read. May
    /// log.
    fn from_env() -> Option<Self> {
        let raw = state::env_nonempty(TEST_DISK_VAR)?;
        let set = raw.to_str().and_then(|text| match text.strip_prefix('@') {
            Some(file) => Some(Self::File(file.into())),
            None => parse_test_reading(text).map(Self::Fixed),
        });
        if set.is_none() {
            log!(
                "ignoring {TEST_DISK_VAR}={}: not a reading of a disk",
                raw.to_string_lossy()
            );
        }
        set
    }

    /// The one of `directory`.
    fn of(&self, directory: &Path) -> Self {
        match self {
            Self::Fixed(reading) => Self::Fixed(*reading),
            Self::File(file) => Self::File(directory.join(file)),
        }
    }

    fn read(&self) -> TestReading {
        let read = |file| parse_test_reading(&fs::read_to_string(file).ok()?);
        let reading = match self {
            Self::Fixed(reading) => Some(*reading),
            Self::File(file) => read(file),
        };
        reading.unwrap_or(TestReading {
            reading: NOT_MEASURED,
            pressure_percent: None,
        })
    }
}

impl Source {
    /// Of the disk that `directory` is on, if its load can be measured.
    fn of(directory: &Path, test: Option<&TestDisk>) -> Option<Self> {
        match test {
            Some(test) => Some(Self::Test(test.of(directory))),
            None => sys::Disk::of(directory).map(Self::Counters),
        }
    }

    fn threshold(&self) -> Threshold {
        match self {
            Self::Counters(disk) if disk.is_spinning() => SPINNING_THRESHOLD,
            Self::Counters(_) | Self::Test(_) => SOLID_STATE_THRESHOLD,
        }
    }

    /// Whether its load may hold a job.
    fn may_hold(&self) -> bool {
        match self {
            Self::Counters(_) => COUNTERS_MAY_HOLD,
            Self::Test(_) => true,
        }
    }
}

/// A disk with the loads seen on it, and when.
struct Watched {
    /// The first that is on it.
    directory: Directory,
    source: Source,
    threshold: Threshold,
    /// Those of the last [`WINDOW`] ([`add_load`]).
    loads: Vec<(Instant, Load)>,
}

/// The disks that a job started here works on, each once, and what one process
/// has seen of them. Nothing is kept for another process.
pub struct Watch {
    disks: Vec<Watched>,
}

impl Watch {
    /// The disks of [`directories`]. May log.
    pub fn new() -> Self {
        Self::of(directories(), TestDisk::from_env().as_ref())
    }

    /// Those of them whose load may hold a job: none where [`COUNTERS_MAY_HOLD`]
    /// says so, so that no job spends time on a look that means nothing. May log.
    pub fn for_a_job() -> Self {
        let test = TestDisk::from_env();
        Self::that_may_hold(directories(), test.as_ref(), COUNTERS_MAY_HOLD)
    }

    /// [`for_a_job`](Self::for_a_job), where `counters_may_hold` says whether
    /// disks other than those of a `test` may hold one.
    fn that_may_hold(
        directories: impl Iterator<Item = (Directory, PathBuf)>,
        test: Option<&TestDisk>,
        counters_may_hold: bool,
    ) -> Self {
        if test.is_none() && !counters_may_hold {
            return Self { disks: Vec::new() };
        }
        Self::of(directories, test)
    }

    fn of(
        directories: impl Iterator<Item = (Directory, PathBuf)>,
        test: Option<&TestDisk>,
    ) -> Self {
        let mut disks: Vec<Watched> = Vec::new();
        for (directory, path) in directories {
            let Some(source) = nearest_existing(&path).and_then(|path| Source::of(&path, test))
            else {
                continue;
            };
            if disks.iter().all(|disk| disk.source != source) {
                disks.push(Watched {
                    directory,
                    threshold: source.threshold(),
                    source,
                    loads: Vec::new(),
                });
            }
        }
        Self { disks }
    }

    /// Look at the disks for a job, which takes [`LOOKS_APART`] where the load of
    /// one can be measured, so for a caller that holds no lock. Returns the first
    /// that is busy now, by this look and the earlier ones, unless the pressure is
    /// low. One that may not hold a job ([`COUNTERS_MAY_HOLD`]) is not busy for it.
    pub fn look(&mut self) -> Option<Busy> {
        let pressure_percent = self.take_loads();
        if pressure_percent.is_some_and(|percent| percent < LOW_PRESSURE_PERCENT) {
            return None;
        }
        self.first_busy(Source::may_hold)
    }

    /// Look at the disks for a measurement so many times, one after the other, and
    /// go by the load in these looks alone. The pressure does not count: with the
    /// jobs ended there can be nobody who waits for the disk, while the writes
    /// they left behind still slow down what is measured.
    pub fn look_anew(&mut self, looks: u32) -> Option<Busy> {
        for disk in &mut self.disks {
            disk.loads.clear();
        }
        for _ in 0..looks {
            self.take_loads();
        }
        self.first_busy(|_| true)
    }

    /// Take in the load that each disk has now. Returns the pressure, if it is
    /// known.
    fn take_loads(&mut self) -> Option<f64> {
        let sources: Vec<_> = self.disks.iter().map(|disk| &disk.source).collect();
        let mut loads = watch(&sources, |source| match source {
            Source::Counters(disk) => disk.counters(),
            Source::Test(_) => None,
        });
        let mut pressure_percent = sys::io_pressure_percent();
        let mut test_load = false;
        for (load, source) in loads.iter_mut().zip(sources) {
            if let Source::Test(test) = source {
                let set = test.read();
                *load = set.reading.load;
                pressure_percent = set.pressure_percent;
                test_load |= load.is_some();
            }
        }
        if test_load {
            thread::sleep(LOOKS_APART);
        }
        let now = Instant::now();
        for (disk, load) in self.disks.iter_mut().zip(loads) {
            add_load(&mut disk.loads, load, now);
        }
        pressure_percent
    }

    /// The first disk that `counts` and whose loads are over its threshold.
    fn first_busy(&self, counts: impl Fn(&Source) -> bool) -> Option<Busy> {
        let mut disks = self.disks.iter().filter(|disk| counts(&disk.source));
        disks.find_map(|disk| {
            Some(Busy {
                directory: disk.directory,
                load: busy(&disk.loads, disk.threshold)?,
            })
        })
    }

    /// Whether there is no disk to look at, so that a look takes no time.
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.disks.is_empty()
    }

    /// The mean load of each disk whose load the looks measured, and the first
    /// directory that is on it.
    pub fn loads(&self) -> impl Iterator<Item = (Directory, MeanLoad)> {
        let load = |disk: &Watched| Some((disk.directory, mean_load(&disk.loads)?));
        self.disks.iter().filter_map(load)
    }

    /// The disk of the working directory.
    fn working(&self) -> Option<&Watched> {
        let mut disks = self.disks.iter();
        disks.find(|disk| disk.directory == Directory::Working)
    }

    /// Whether the load of the disk of the working directory is measured, but may
    /// not hold a job.
    pub fn only_shows_here(&self) -> bool {
        self.working()
            .is_some_and(|disk| !disk.loads.is_empty() && !disk.source.may_hold())
    }

    /// The disk of the working directory, as the last look that found it saw it.
    pub fn here(&self) -> Reading {
        let disk = self.working();
        let space = match disk.map(|disk| &disk.source) {
            Some(Source::Test(test)) => test.read().reading.space,
            Some(Source::Counters(_)) | None => sys::disk_space(Path::new(".")).ok(),
        };
        Reading {
            load: disk.and_then(|disk| Some(disk.loads.last()?.1)),
            space,
        }
    }
}

/// The directories that a job started here works in: the working directory and
/// those that [`DIRECTORY_VARS`] name.
fn directories() -> impl Iterator<Item = (Directory, PathBuf)> {
    directories_named_by(DIRECTORY_VARS, state::env_nonempty).into_iter()
}

/// The working directory and those that `variables` name, with the `value` of
/// each. One that several name comes once, under the first: on Windows `TMP` and
/// `TEMP` are mostly the same.
fn directories_named_by(
    variables: &[&'static str],
    value: impl Fn(&str) -> Option<OsString>,
) -> Vec<(Directory, PathBuf)> {
    let mut directories = vec![(Directory::Working, PathBuf::from("."))];
    for &variable in variables {
        let Some(path) = value(variable).map(PathBuf::from) else {
            continue;
        };
        if directories.iter().all(|(_, known)| *known != path) {
            directories.push((Directory::Named(variable), path));
        }
    }
    directories
}

/// `path`, or the nearest directory above it that exists: a build directory is
/// often not made yet.
fn nearest_existing(path: &Path) -> Option<PathBuf> {
    // One above a relative path is the working directory, not nothing.
    let path = Path::new(".").join(path);
    let existing = path.ancestors().find(|path| path.exists());
    existing.map(Path::to_owned)
}

/// Take in `load`, seen at `now` if it is measured, and forget those older than
/// [`WINDOW`].
fn add_load(loads: &mut Vec<(Instant, Load)>, load: Option<Load>, now: Instant) {
    loads.retain(|(at, _)| now.saturating_duration_since(*at) <= WINDOW);
    loads.extend(load.map(|load| (now, load)));
}

/// The mean of `loads`, if there is any. One in which no request finished counts
/// with the least that those in flight have taken, so that a disk that finishes
/// nothing at all is busy.
fn mean_load(loads: &[(Instant, Load)]) -> Option<MeanLoad> {
    let latency_ms = |(_, load): &(Instant, Load)| load.latency_ms.or(load.at_least_ms);
    let latencies: Vec<f64> = loads.iter().filter_map(latency_ms).collect();
    let depth = |(_, load): &(Instant, Load)| load.requests_in_flight;
    let depths: Vec<f64> = loads.iter().filter_map(depth).collect();
    (!loads.is_empty()).then(|| MeanLoad {
        latency_ms: mean(&latencies),
        at_least: loads.iter().any(|(_, load)| load.at_least_ms.is_some()),
        requests_in_flight: mean(&depths),
    })
}

/// The mean of `loads`, one if there is no more, if that says that the disk is
/// busy. It never does without the requests in flight.
fn busy(loads: &[(Instant, Load)], threshold: Threshold) -> Option<MeanLoad> {
    mean_load(loads).filter(|mean| {
        mean.latency_ms.is_some_and(|ms| ms > threshold.latency_ms)
            && mean
                .requests_in_flight
                .is_some_and(|in_flight| in_flight > threshold.requests_in_flight)
    })
}

fn mean(figures: &[f64]) -> Option<f64> {
    (!figures.is_empty()).then(|| figures.iter().sum::<f64>() / figures.len() as f64)
}

/// The load of each of `disks` between two calls of `look`, which finds nothing
/// when the disk is gone. They share one wait, and without any there is none.
fn watch<D>(disks: &[D], look: impl Fn(&D) -> Option<DiskCounters>) -> Vec<Option<Load>> {
    let first: Vec<_> = disks.iter().map(&look).collect();
    let start = Instant::now();
    if first.iter().any(Option::is_some) {
        thread::sleep(LOOKS_APART);
    }
    // No more than passed between the two looks at any of them.
    let apart = start.elapsed();
    let load =
        |(disk, first): (&D, Option<DiskCounters>)| load_between(&first?, &look(disk)?, apart);
    disks.iter().zip(first).map(load).collect()
}

/// The load that two looks show; `None` when a counter went back. That is a
/// counter that wrapped or a disk that was attached anew, which look the same,
/// so nothing is known of the time between. Linux prints the milliseconds as
/// 32 bits, so on a busy disk one pair of looks now and then is lost to a wrap;
/// the next pair is fine.
///
/// The requests in flight are not worked out from the time that the finished
/// ones took: with a latency near the time between the looks or above it, most
/// of that time was spent before the first look, or is not counted yet.
///
/// Where no read or write finished, those in flight at the first look still are,
/// and so have taken `apart` at least, the time that passed between the looks.
/// (A discard is in flight too, and is not counted when it finishes. That can
/// mislead only while so many are that the disk seems busy.)
fn load_between(first: &DiskCounters, second: &DiskCounters, apart: Duration) -> Option<Load> {
    let reads = second.reads.checked_sub(first.reads)?;
    let writes = second.writes.checked_sub(first.writes)?;
    let read_ms = second.read_ms.checked_sub(first.read_ms)?;
    let write_ms = second.write_ms.checked_sub(first.write_ms)?;
    let finished = reads as f64 + writes as f64;
    let spent_ms = read_ms as f64 + write_ms as f64;
    let in_flight = first.in_flight.zip(second.in_flight);
    let some_in_flight = first.in_flight.is_some_and(|in_flight| in_flight > 0);
    Some(Load {
        latency_ms: (finished > 0.0).then_some(spent_ms / finished),
        requests_in_flight: in_flight.map(|(first, second)| (first as f64 + second as f64) / 2.0),
        at_least_ms: (finished == 0.0 && some_in_flight).then(|| as_ms(apart)),
    })
}

fn as_ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

/// A reading as [`TEST_DISK_VAR`] gives it, with the pressure if it is there.
fn parse_test_reading(text: &str) -> Option<TestReading> {
    let (reading, pressure_percent) = match text.split_once(" some=") {
        Some((reading, percent)) => (reading, Some(parse_figure(percent.trim_end())?)),
        None => (text, None),
    };
    Some(TestReading {
        reading: parse_reading(reading)?,
        pressure_percent,
    })
}

/// The three words of a reading in [`TEST_DISK_VAR`]. A `-` for the latency means
/// that no request finished, one for the requests in flight that they are not
/// measured, one for both that the load is not, and one for the free space that it
/// is not known.
fn parse_reading(text: &str) -> Option<Reading> {
    let mut words = text.split_whitespace();
    let [latency_ms, in_flight, space] = [words.next()?, words.next()?, words.next()?];
    if words.next().is_some() {
        return None;
    }
    let load = match (latency_ms, in_flight) {
        ("-", "-") => None,
        (latency_ms, in_flight) => {
            let latency_ms = match latency_ms {
                "-" => None,
                ms => Some(parse_figure(ms)?),
            };
            let requests_in_flight = match in_flight {
                "-" => None,
                in_flight => Some(parse_figure(in_flight)?),
            };
            let some_in_flight = requests_in_flight.is_some_and(|in_flight| in_flight > 0.0);
            Some(Load {
                latency_ms,
                requests_in_flight,
                at_least_ms: (latency_ms.is_none() && some_in_flight).then(|| as_ms(LOOKS_APART)),
            })
        }
    };
    let space = match space {
        "-" => None,
        space => {
            let (free_bytes, size_bytes) = space.split_once('/').unwrap_or((space, space));
            Some(DiskSpace {
                free_bytes: free_bytes.parse().ok()?,
                size_bytes: size_bytes.parse().ok()?,
                read_only: false,
            })
        }
    };
    Some(Reading { load, space })
}

/// A number that a disk can show: finite, and not negative.
fn parse_figure(text: &str) -> Option<f64> {
    let figure: f64 = text.parse().ok()?;
    (figure.is_finite() && figure >= 0.0).then_some(figure)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::iter;

    use super::*;

    /// The time between the looks, as measured.
    const APART: Duration = Duration::from_millis(120);

    const FIRST: DiskCounters = DiskCounters {
        reads: 100,
        read_ms: 1_000,
        writes: 50,
        write_ms: 2_000,
        in_flight: Some(3),
    };

    #[test]
    fn the_latency_is_the_mean_of_what_finished_and_the_depth_of_the_two_looks() {
        let second = DiskCounters {
            reads: 130,
            read_ms: 1_100,
            writes: 60,
            write_ms: 2_300,
            in_flight: Some(9),
        };
        // 40 requests took 400 ms together.
        let expected = Load {
            latency_ms: Some(10.0),
            requests_in_flight: Some(6.0),
            at_least_ms: None,
        };
        assert_eq!(load_between(&FIRST, &second, APART), Some(expected));
    }

    /// One request that took far longer than the looks are apart says nothing
    /// of how many others wait.
    #[test]
    fn many_in_flight_are_counted_though_few_finish() {
        let [first, second] = [400, 500].map(|in_flight| DiskCounters {
            in_flight: Some(in_flight),
            ..FIRST
        });
        for (finished, latency_ms, at_least_ms) in [(0, None, Some(120.0)), (1, Some(700.0), None)]
        {
            let second = DiskCounters {
                writes: second.writes + finished,
                write_ms: second.write_ms + 700 * finished,
                ..second
            };
            let expected = Load {
                latency_ms,
                requests_in_flight: Some(450.0),
                at_least_ms,
            };
            assert_eq!(load_between(&first, &second, APART), Some(expected));
        }
    }

    #[test]
    fn a_counter_that_went_back_gives_no_load() {
        let later = DiskCounters {
            reads: 200,
            read_ms: 3_000,
            writes: 200,
            write_ms: 3_000,
            in_flight: Some(0),
        };
        assert!(load_between(&FIRST, &later, APART).is_some());
        for back in [
            DiskCounters { reads: 99, ..later },
            DiskCounters {
                read_ms: 999,
                ..later
            },
            DiskCounters {
                writes: 49,
                ..later
            },
            // As one of 32 bits does that wrapped.
            DiskCounters {
                write_ms: 0,
                ..later
            },
        ] {
            assert_eq!(load_between(&FIRST, &back, APART), None, "{back:?}");
        }
    }

    #[test]
    fn a_disk_without_requests_has_no_latency_and_none_in_flight() {
        let idle = DiskCounters {
            in_flight: Some(0),
            ..FIRST
        };
        let expected = Load {
            latency_ms: None,
            requests_in_flight: Some(0.0),
            at_least_ms: None,
        };
        assert_eq!(load_between(&idle, &idle, APART), Some(expected));
        // Those that came since have taken no known time.
        let load = load_between(&idle, &FIRST, APART);
        assert_eq!(load.unwrap().at_least_ms, None);
    }

    /// The counters are in whole milliseconds, so the time of a few quick requests
    /// can be missing. However many wait, that must not look like a stall.
    #[test]
    fn requests_that_finish_without_a_counted_time_make_no_disk_busy() {
        let first = DiskCounters {
            in_flight: Some(50),
            ..FIRST
        };
        let second = DiskCounters {
            writes: first.writes + 3,
            ..first
        };
        let load = load_between(&first, &second, APART).unwrap();
        let expected = Load {
            latency_ms: Some(0.0),
            requests_in_flight: Some(50.0),
            at_least_ms: None,
        };
        assert_eq!(load, expected);
        assert_eq!(busy(&[(Instant::now(), load)], SOLID_STATE_THRESHOLD), None);
    }

    #[test]
    fn a_disk_that_does_not_tell_what_is_in_flight_has_a_latency_and_is_never_busy() {
        let first = DiskCounters {
            in_flight: None,
            ..FIRST
        };
        let second = DiskCounters {
            writes: 60,
            write_ms: 3_000,
            ..first
        };
        let slow = load_between(&first, &second, APART).unwrap();
        let expected = Load {
            latency_ms: Some(100.0),
            requests_in_flight: None,
            at_least_ms: None,
        };
        assert_eq!(slow, expected);
        // Whether it is idle or stalls is not known.
        let none_finished = load_between(&first, &first, APART).unwrap();
        let expected = Load {
            latency_ms: None,
            ..expected
        };
        assert_eq!(none_finished, expected);
        let now = Instant::now();
        for (loads, says) in [
            (&[(now, slow)][..], "100.00 ms a request"),
            (&[(now, none_finished)], "no request finished"),
            (&[(now, none_finished), (now, slow)], "100.00 ms a request"),
        ] {
            assert_eq!(mean_load(loads).unwrap().to_string(), says);
            for threshold in [SOLID_STATE_THRESHOLD, SPINNING_THRESHOLD] {
                assert_eq!(busy(loads, threshold), None, "{loads:?}");
            }
        }
    }

    #[test]
    fn a_disk_that_vanishes_between_the_looks_gives_no_load() {
        let [stays, vanishes, absent] = [
            vec![Some(FIRST), Some(FIRST)],
            vec![Some(FIRST), None],
            vec![None],
        ]
        .map(|seen| RefCell::new(seen.into_iter()));
        let loads = watch(&[&stays, &vanishes, &absent], |seen| {
            seen.borrow_mut().next().unwrap()
        });
        assert!(loads[0].is_some());
        assert_eq!(loads[1..], [None, None]);
        assert_eq!(
            vanishes.borrow_mut().next(),
            None,
            "it was looked at only once"
        );
    }

    #[test]
    fn a_reading_is_set_only_by_three_numbers_or_dashes() {
        let reading = |load: Option<(Option<f64>, Option<f64>)>, space: Option<(u64, u64)>| {
            Some(Reading {
                load: load.map(|(latency_ms, requests_in_flight)| Load {
                    latency_ms,
                    requests_in_flight,
                    at_least_ms: (latency_ms.is_none()
                        && requests_in_flight.is_some_and(|n| n > 0.0))
                    .then_some(100.0),
                }),
                space: space.map(|(free_bytes, size_bytes)| DiskSpace {
                    free_bytes,
                    size_bytes,
                    read_only: false,
                }),
            })
        };
        for (text, expected) in [
            (
                "5.25 2.5 1024",
                reading(Some((Some(5.25), Some(2.5))), Some((1024, 1024))),
            ),
            (
                "- 0 1024",
                reading(Some((None, Some(0.0))), Some((1024, 1024))),
            ),
            (
                "5.25 - 1024",
                reading(Some((Some(5.25), None)), Some((1024, 1024))),
            ),
            ("- - 1024/4096", reading(None, Some((1024, 4096)))),
            ("- 7 -", reading(Some((None, Some(7.0))), None)),
            ("- - -", reading(None, None)),
            ("5.25 2.5", None),
            ("5.25 2.5 1024 1", None),
            ("5.25 2.5 -1", None),
            ("- - 1024/", None),
            ("- - /4096", None),
            ("- - -/4096", None),
            ("x 2.5 1024", None),
            ("NaN 2.5 1024", None),
            ("inf 2.5 1024", None),
            ("-5.25 2.5 1024", None),
            ("5.25 NaN 1024", None),
            ("5.25 inf 1024", None),
            ("5.25 -2.5 1024", None),
        ] {
            assert_eq!(parse_reading(text), expected, "{text:?}");
        }
    }

    const BUSY: Load = Load {
        latency_ms: Some(20.0),
        requests_in_flight: Some(8.0),
        at_least_ms: None,
    };

    /// Whether loads seen so many seconds ago, the oldest first, make a solid
    /// state disk busy at the time of the last.
    fn is_busy(seen: &[(u64, Load)]) -> bool {
        let now = Instant::now() + Duration::from_secs(1000);
        let mut loads = Vec::new();
        for (secs, load) in seen {
            add_load(&mut loads, Some(*load), now - Duration::from_secs(*secs));
        }
        add_load(&mut loads, None, now);
        busy(&loads, SOLID_STATE_THRESHOLD).is_some()
    }

    #[test]
    fn a_disk_is_busy_only_when_both_figures_are_over_their_threshold() {
        let load = |latency_ms, requests_in_flight| Load {
            latency_ms: Some(latency_ms),
            requests_in_flight: Some(requests_in_flight),
            at_least_ms: None,
        };
        for (latency_ms, in_flight, solid_state, spinning) in [
            (5.1, 2.1, true, false),
            (5.0, 100.0, false, false),
            (100.0, 2.0, false, false),
            (75.0, 9.0, true, false),
            (75.1, 2.1, true, true),
            (0.0, 0.0, false, false),
        ] {
            let loads = [(Instant::now(), load(latency_ms, in_flight))];
            for (threshold, expected) in [
                (SOLID_STATE_THRESHOLD, solid_state),
                (SPINNING_THRESHOLD, spinning),
            ] {
                let found = busy(&loads, threshold);
                assert_eq!(found.is_some(), expected, "{loads:?} over {threshold:?}");
            }
        }
    }

    #[test]
    fn the_mean_of_the_looks_in_the_window_decides() {
        const IDLE: Load = Load {
            latency_ms: Some(0.1),
            requests_in_flight: Some(0.0),
            at_least_ms: None,
        };
        assert!(is_busy(&[(0, BUSY)]), "one look is enough");
        assert!(is_busy(&[(4, IDLE), (2, BUSY), (0, BUSY)]));
        assert!(!is_busy(&[(6, IDLE), (4, IDLE), (3, IDLE), (0, BUSY)]));
        // What is older counts for nothing, either way.
        assert!(is_busy(&[(13, IDLE), (12, IDLE), (11, IDLE), (10, BUSY)]));
        assert!(!is_busy(&[(11, BUSY), (0, IDLE)]));
        assert!(!is_busy(&[(11, BUSY)]));
        assert!(!is_busy(&[]), "no look at all");
    }

    /// Unless something was in flight at its first look, when no latency is
    /// known.
    #[test]
    fn a_disk_that_finishes_nothing_is_as_slow_as_its_oldest_requests_at_least() {
        let none_finished = |requests_in_flight, at_least_ms| Load {
            latency_ms: None,
            requests_in_flight: Some(requests_in_flight),
            at_least_ms,
        };
        assert!(is_busy(&[(0, none_finished(50.0, Some(100.0)))]));
        assert!(!is_busy(&[(0, none_finished(1.0, Some(100.0)))]));
        assert!(!is_busy(&[(0, none_finished(50.0, None))]));
        assert!(is_busy(&[(1, none_finished(50.0, None)), (0, BUSY)]));
        let light = Load {
            requests_in_flight: Some(1.0),
            ..BUSY
        };
        assert!(!is_busy(&[(1, none_finished(0.0, None)), (0, light)]));
    }

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn a_spinning_disk_has_the_higher_threshold() {
        // A device that is none says nothing, and so spins.
        #[cfg(target_os = "linux")]
        let none = sys::Disk::numbered("0:0").unwrap();
        #[cfg(windows)]
        let none = sys::Disk::numbered(u32::MAX);
        assert!(none.is_spinning());
        let threshold = Source::Counters(none).threshold();
        assert_eq!(threshold.latency_ms, SPINNING_THRESHOLD.latency_ms);
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn a_disk_whose_counters_nobody_checked_holds_no_job_and_is_remarked_on() {
        #[cfg(target_os = "linux")]
        let disk = sys::Disk::numbered("0:0").unwrap();
        #[cfg(windows)]
        let disk = sys::Disk::numbered(u32::MAX);
        #[cfg(target_os = "macos")]
        let disk = sys::Disk::numbered(u64::MAX);
        let busy_with = |source| Watch {
            disks: vec![Watched {
                directory: Directory::Working,
                source,
                threshold: SOLID_STATE_THRESHOLD,
                loads: vec![(Instant::now(), BUSY)],
            }],
        };
        let checked = cfg!(any(target_os = "linux", windows));
        let test = TestDisk::File("disk".into());
        for (source, holds) in [
            (Source::Counters(disk), checked),
            (Source::Test(test), true),
        ] {
            let watch = busy_with(source.clone());
            let for_a_job = watch.first_busy(Source::may_hold);
            assert_eq!(for_a_job.is_some(), holds, "{source:?}");
            assert_eq!(watch.only_shows_here(), !holds, "{source:?}");
            assert!(watch.first_busy(|_| true).is_some(), "{source:?}");
        }
    }

    #[test]
    fn a_job_looks_for_its_disks_only_where_their_load_may_hold_it() {
        let watch_for = |test: Option<&TestDisk>, counters_may_hold| {
            let mut asked = false;
            let directories = iter::from_fn(|| {
                asked = true;
                None
            });
            Watch::that_may_hold(directories, test, counters_may_hold);
            asked
        };
        let test = TestDisk::File("disk".into());
        assert!(!watch_for(None, false));
        assert!(watch_for(None, true));
        assert!(watch_for(Some(&test), false), "a test sets the load");
    }

    /// A watch of directories below a new one, each with its reading in a file
    /// `disk`, if it has one.
    fn watch_of(readings: &[(&'static str, Option<&str>)]) -> (tempfile::TempDir, Watch) {
        let root = tempfile::tempdir().unwrap();
        for (directory, reading) in readings {
            let directory = root.path().join(directory);
            fs::create_dir_all(&directory).unwrap();
            if let Some(reading) = reading {
                fs::write(directory.join("disk"), reading).unwrap();
            }
        }
        let directories: Vec<_> = readings
            .iter()
            .map(|(name, _)| (Directory::Named(name), root.path().join(name)))
            .collect();
        let test = TestDisk::File("disk".into());
        let watch = Watch::of(directories.into_iter(), Some(&test));
        (root, watch)
    }

    #[test]
    fn a_job_finds_its_disk_busy_when_any_of_its_disks_is() {
        let free = Some("0.1 0 -");
        let busy = Some("20 8 -");
        for (here, target, tmp, expected) in [
            (free, free, free, None),
            (busy, free, free, Some("here")),
            (free, busy, free, Some("target")),
            (free, free, busy, Some("tmp")),
            (None, None, busy, Some("tmp")),
            (busy, None, busy, Some("here")),
            (None, None, None, None),
        ] {
            let (_root, mut watch) = watch_of(&[("here", here), ("target", target), ("tmp", tmp)]);
            let found = watch.look();
            let named = found.map(|busy| busy.directory.name());
            assert_eq!(named, expected, "{here:?} {target:?} {tmp:?}");
        }
    }

    #[test]
    fn low_pressure_makes_no_disk_busy() {
        for (pressure, expected) in [("", true), (" some=10", true), (" some=9.99", false)] {
            let (_root, mut watch) = watch_of(&[("here", Some(&format!("20 8 -{pressure}")))]);
            assert_eq!(watch.look().is_some(), expected, "{pressure:?}");
        }
    }

    #[test]
    fn a_missing_look_counts_for_nothing_beside_the_others() {
        let (root, mut watch) = watch_of(&[("here", Some("20 8 -"))]);
        assert!(watch.look().is_some());
        fs::remove_file(root.path().join("here/disk")).unwrap();
        assert!(watch.look().is_some(), "the look before it still counts");
        let seen = &mut watch.disks[0].loads;
        assert_eq!(seen.len(), 1);
        seen.clear();
        assert!(watch.look().is_none(), "without any look it is not busy");
    }

    #[test]
    fn looks_anew_forget_the_earlier_ones() {
        let (root, mut watch) = watch_of(&[("here", Some("20 8 -"))]);
        assert!(watch.look().is_some());
        fs::write(root.path().join("here/disk"), "0.1 0 -").unwrap();
        assert!(watch.look().is_some(), "the look before it still counts");
        assert!(watch.look_anew(2).is_none());
        assert_eq!(watch.disks[0].loads.len(), 2);
        let load = MeanLoad {
            latency_ms: Some(0.1),
            at_least: false,
            requests_in_flight: Some(0.0),
        };
        let loads: Vec<_> = watch.loads().collect();
        assert_eq!(loads, [(Directory::Named("here"), load)]);
    }

    #[test]
    fn each_disk_is_watched_once_and_one_not_made_yet_by_what_is_above_it() {
        let root = tempfile::tempdir().unwrap();
        let at = |path: &str| root.path().join(path);
        fs::create_dir(at("made")).unwrap();
        let test = TestDisk::File("disk".into());
        let directories = ["made", "made/target/debug", "other/tmp", "made"]
            .map(|path| (Directory::Named(path), at(path)));
        let watch = Watch::of(directories.into_iter(), Some(&test));
        let expected = [at("made/disk"), at("disk")].map(|file| Source::Test(TestDisk::File(file)));
        let sources: Vec<_> = watch.disks.into_iter().map(|disk| disk.source).collect();
        assert_eq!(sources, expected);
        // A relative one is below the working directory.
        let above = nearest_existing(Path::new("missing/directory")).unwrap();
        assert!(above.is_dir(), "{above:?}");
        // Both, as Windows spells a canonical path in another way.
        assert_eq!(
            fs::canonicalize(above).unwrap(),
            fs::canonicalize(".").unwrap()
        );
    }

    #[test]
    fn a_directory_that_several_variables_name_comes_once_under_the_first() {
        let named = |tmp: Option<&str>, temp: Option<&str>| -> Vec<_> {
            let value = |variable: &str| match variable {
                "TMP" => tmp.map(OsString::from),
                "TEMP" => temp.map(OsString::from),
                _ => None,
            };
            directories_named_by(&["TMPDIR", "TMP", "TEMP"], value)
                .into_iter()
                .map(|(directory, path)| (directory.name(), path))
                .collect()
        };
        let here = ("working-directory", PathBuf::from("."));
        let [tmp, temp] = [("TMP", "a"), ("TEMP", "b")].map(|(name, path)| (name, path.into()));
        assert_eq!(named(Some("a"), Some("a")), [here.clone(), tmp.clone()]);
        assert_eq!(
            named(Some("a"), Some("b")),
            [here.clone(), tmp, temp.clone()]
        );
        assert_eq!(named(None, Some("b")), [here.clone(), temp]);
        assert_eq!(named(None, None), [here]);
    }

    #[test]
    fn a_pressure_follows_a_reading_only_as_a_number() {
        let pressure = |text| Some(parse_test_reading(text)?.pressure_percent);
        assert_eq!(pressure("5 2 -"), Some(None));
        assert_eq!(pressure("5 2 - some=12.5\n"), Some(Some(12.5)));
        for odd in [
            "5 2 - some=",
            "5 2 - some=x",
            "5 2 some=1",
            "some=1",
            "5 2 - 1",
        ] {
            assert_eq!(pressure(odd), None, "{odd:?}");
        }
    }
}
