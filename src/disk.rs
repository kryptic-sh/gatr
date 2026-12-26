//! The disk that a path is on: how busy it is, from two looks at its counters,
//! and how much space is left on it. What cannot be read is "not measured",
//! never a guess.

use std::path::Path;
use std::thread;
use std::time::Duration;

use crate::log::log;
use crate::state;
use crate::sys::{self, DiskCounters};

/// How far apart the two looks are: too short for a person to notice, and long
/// enough for many requests to finish. A request's time is counted only when
/// it finishes, so every reading is lumpy, a longer one too.
const LOOKS_APART: Duration = Duration::from_millis(100);

/// Test knob: the reading to take the disk to have, so that a test does not
/// depend on where it runs. `LATENCY_MS IN_FLIGHT FREE_BYTES`, each a number or
/// `-`: see [`parse_reading`].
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
    /// load that is noisy, as it depends on the instants they hit.
    pub requests_in_flight: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    /// `None` when not measured.
    pub load: Option<Load>,
    /// The bytes this user may still write; `None` when not known.
    pub free_bytes: Option<u64>,
}

/// Read the disk that `path` is on, which takes [`LOOKS_APART`] where its load
/// can be measured.
pub fn read(path: &Path) -> Reading {
    if let Some(raw) = state::env_nonempty(TEST_DISK_VAR) {
        if let Some(reading) = raw.to_str().and_then(parse_reading) {
            return reading;
        }
        log!(
            "ignoring {TEST_DISK_VAR}={}: not a reading of a disk",
            raw.to_string_lossy()
        );
    }
    let disk = sys::Disk::of(path);
    Reading {
        load: disk.and_then(|disk| watch(|| disk.counters())),
        free_bytes: sys::free_space(path).ok(),
    }
}

/// The load between two calls of `look`, which finds nothing when the disk is
/// gone.
fn watch(mut look: impl FnMut() -> Option<DiskCounters>) -> Option<Load> {
    let first = look()?;
    thread::sleep(LOOKS_APART);
    load_between(&first, &look()?)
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
fn load_between(first: &DiskCounters, second: &DiskCounters) -> Option<Load> {
    let reads = second.reads.checked_sub(first.reads)?;
    let writes = second.writes.checked_sub(first.writes)?;
    let read_ms = second.read_ms.checked_sub(first.read_ms)?;
    let write_ms = second.write_ms.checked_sub(first.write_ms)?;
    let finished = reads as f64 + writes as f64;
    let spent_ms = read_ms as f64 + write_ms as f64;
    Some(Load {
        latency_ms: (finished > 0.0).then_some(spent_ms / finished),
        requests_in_flight: (first.in_flight as f64 + second.in_flight as f64) / 2.0,
    })
}

/// A reading as [`TEST_DISK_VAR`] gives it. A `-` for the latency means that no
/// request finished, one for the requests in flight too that the load is not
/// measured, and one for the free space that it is not known.
fn parse_reading(text: &str) -> Option<Reading> {
    let mut words = text.split_whitespace();
    let [latency_ms, in_flight, free_bytes] = [words.next()?, words.next()?, words.next()?];
    if words.next().is_some() {
        return None;
    }
    let load = match (latency_ms, in_flight) {
        ("-", "-") => None,
        (latency_ms, in_flight) => Some(Load {
            latency_ms: match latency_ms {
                "-" => None,
                ms => Some(parse_figure(ms)?),
            },
            requests_in_flight: parse_figure(in_flight)?,
        }),
    };
    let free_bytes = match free_bytes {
        "-" => None,
        bytes => Some(bytes.parse().ok()?),
    };
    Some(Reading { load, free_bytes })
}

/// A number that a disk can show: finite, and not negative.
fn parse_figure(text: &str) -> Option<f64> {
    let figure: f64 = text.parse().ok()?;
    (figure.is_finite() && figure >= 0.0).then_some(figure)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: DiskCounters = DiskCounters {
        reads: 100,
        read_ms: 1_000,
        writes: 50,
        write_ms: 2_000,
        in_flight: 3,
    };

    #[test]
    fn the_latency_is_the_mean_of_what_finished_and_the_depth_of_the_two_looks() {
        let second = DiskCounters {
            reads: 130,
            read_ms: 1_100,
            writes: 60,
            write_ms: 2_300,
            in_flight: 9,
        };
        // 40 requests took 400 ms together.
        let expected = Load {
            latency_ms: Some(10.0),
            requests_in_flight: 6.0,
        };
        assert_eq!(load_between(&FIRST, &second), Some(expected));
    }

    /// One request that took far longer than the looks are apart says nothing
    /// of how many others wait.
    #[test]
    fn many_in_flight_are_counted_though_few_finish() {
        let [first, second] = [400, 500].map(|in_flight| DiskCounters { in_flight, ..FIRST });
        for (finished, latency_ms) in [(0, None), (1, Some(700.0))] {
            let second = DiskCounters {
                writes: second.writes + finished,
                write_ms: second.write_ms + 700 * finished,
                ..second
            };
            let expected = Load {
                latency_ms,
                requests_in_flight: 450.0,
            };
            assert_eq!(load_between(&first, &second), Some(expected));
        }
    }

    #[test]
    fn a_counter_that_went_back_gives_no_load() {
        let later = DiskCounters {
            reads: 200,
            read_ms: 3_000,
            writes: 200,
            write_ms: 3_000,
            in_flight: 0,
        };
        assert!(load_between(&FIRST, &later).is_some());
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
            assert_eq!(load_between(&FIRST, &back), None, "{back:?}");
        }
    }

    #[test]
    fn a_disk_without_requests_has_no_latency_and_none_in_flight() {
        let idle = DiskCounters {
            in_flight: 0,
            ..FIRST
        };
        let expected = Load {
            latency_ms: None,
            requests_in_flight: 0.0,
        };
        assert_eq!(load_between(&idle, &idle), Some(expected));
    }

    #[test]
    fn a_disk_that_vanishes_between_the_looks_gives_no_load() {
        let mut stays = [Some(FIRST), Some(FIRST)].into_iter();
        assert!(watch(|| stays.next().unwrap()).is_some());
        let mut vanishes = [Some(FIRST), None].into_iter();
        assert_eq!(watch(|| vanishes.next().unwrap()), None);
        assert_eq!(vanishes.next(), None, "it was looked at only once");
    }

    #[test]
    fn a_reading_is_set_only_by_three_numbers_or_dashes() {
        let reading = |load: Option<(Option<f64>, f64)>, free_bytes| {
            Some(Reading {
                load: load.map(|(latency_ms, requests_in_flight)| Load {
                    latency_ms,
                    requests_in_flight,
                }),
                free_bytes,
            })
        };
        for (text, expected) in [
            (
                "5.25 2.5 1024",
                reading(Some((Some(5.25), 2.5)), Some(1024)),
            ),
            ("- 0 1024", reading(Some((None, 0.0)), Some(1024))),
            ("- - -", reading(None, None)),
            // A latency without the requests that had it.
            ("5.25 - 1024", None),
            ("5.25 2.5", None),
            ("5.25 2.5 1024 1", None),
            ("5.25 2.5 -1", None),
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
}
