//! Holding a job back while its disk is busy (`disk.rs` says when it is), so
//! that the jobs that run finish first instead of all crawling together.
//!
//! - **Who:** a medium or large job that could start now while another medium or
//!   large one runs ([`may_hold`]). Never a small or nested one, nor one that a
//!   queued measurement waits for ([`Turns::measurement_waits_for`]): a few of
//!   those could hold it up one after the other.
//! - **When:** its own looks at its disks say that one is busy. A disk whose
//!   load is not known is not, nor is any yet on Windows and macOS, where none is
//!   looked at ([`COUNTERS_MAY_HOLD`](crate::disk::COUNTERS_MAY_HOLD)).
//! - **How long:** for [`HoldTimes::longest`] at most. The load may come from
//!   outside `gatr`, and would keep it waiting for good. That time runs from when
//!   the job was first held, or first queued behind a job that was, in its lane
//!   or for a card ([`Asking::look_ahead`]), whatever it waits for afterwards. So
//!   the time does not add up along a lane.
//! - **Then one at a time:** on a disk that is still busy, a job whose time is
//!   used up starts once every medium or large job that still runs was let in at
//!   least [`HoldTimes::apart`] ago, so that its load shows first. One that has
//!   ended leaves no load to show, so short jobs follow each other faster. It
//!   waits for that for [`HoldTimes::longest_apart`] at most, from when it first
//!   could start but for that, as jobs on another disk may keep starting.
//!
//! A held job waits as one that waits for a place does: with its ticket, so that
//! it keeps its place in its lane and its claim on a card. It waits for time
//! alone, so no two jobs can wait for each other by this.
//!
//! **Reading.** The disk is looked at without any lock, and only by a job that
//! nothing else keeps waiting. So [`admit`](crate::budget::admit) first says that
//! it has to be ([`Admission::ReadDisk`](crate::budget::Admission::ReadDisk)); the
//! job lets go of its locks, looks, and asks again with what it saw ([`Asking`]).
//! All else is decided anew then, so what changed meanwhile counts. The job has
//! its ticket before it looks, so that no later one takes its place meanwhile.
//! One behind it asks again soon ([`Holding::pause`]), as a look is over long
//! before the next poll.
//!
//! The rule is the same in low compute mode: there it keeps the disk usable for
//! whoever has the machine.
//!
//! **Off unless turned on,** as it has shown no gain (docs/design.md, "Why the
//! hold is off by default"): `gatr limit disk on` writes `disk-limit` in the
//! state directory, read and written under the `budget.lock` mutex as a lane's
//! limit is. While it is off no job looks at its disk for this.

use std::fmt;
use std::fs;
use std::io;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use clap::ValueEnum;
use serde::Serialize;

use crate::budget::{Look, look};
use crate::disk::{Busy, WINDOW, Watch};
use crate::gate;
use crate::log::log;
use crate::rank::Waiter;
use crate::size::Lane;
use crate::state::{self, Owner, Paths, with_budget_mutex, write_atomic};
use crate::turns::Turns;

/// How long the disk holds a job at most, the time behind held jobs included.
const LONGEST_HOLD: Duration = Duration::from_secs(5 * 60);

/// How long a job that was let in runs before the next one whose time is used up
/// may start on a busy disk, so that its load shows first.
const STARTS_APART: Duration = Duration::from_secs(10);

/// How many times [`STARTS_APART`] such a job waits for that at most.
const APART_AT_MOST: u32 = 3;

/// How long a job that is next after one that looks at its disk waits before it
/// asks again: a part of the time that takes (`LOOKS_APART` in `disk.rs`).
const AGAIN_SOON: Duration = Duration::from_millis(50);

/// Test knob: [`LONGEST_HOLD`] and [`STARTS_APART`] in whole seconds, as
/// `LONGEST APART`.
const TEST_HOLD_VAR: &str = "GATR_TEST_DISK_HOLD";

/// The times of a hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HoldTimes {
    /// [`LONGEST_HOLD`].
    longest: Duration,
    /// [`STARTS_APART`].
    apart: Duration,
}

impl HoldTimes {
    /// Those in force. May log.
    pub fn in_force() -> Self {
        static TIMES: OnceLock<HoldTimes> = OnceLock::new();
        *TIMES.get_or_init(|| {
            let default = Self {
                longest: LONGEST_HOLD,
                apart: STARTS_APART,
            };
            let Some(raw) = state::env_nonempty(TEST_HOLD_VAR) else {
                return default;
            };
            raw.to_str().and_then(Self::parse).unwrap_or_else(|| {
                log!(
                    "ignoring {TEST_HOLD_VAR}={}: not two numbers of seconds",
                    raw.to_string_lossy()
                );
                default
            })
        })
    }

    fn parse(text: &str) -> Option<Self> {
        let (longest, apart) = text.split_once(' ')?;
        let secs = |text: &str| Some(Duration::from_secs(text.parse().ok()?));
        Some(Self {
            longest: secs(longest)?,
            apart: secs(apart)?,
        })
    }

    /// How long a job waits at most only for starts to be apart.
    fn longest_apart(self) -> Duration {
        self.apart.saturating_mul(APART_AT_MOST)
    }

    /// How long its disk can keep a new job waiting at most.
    pub fn in_all(self) -> Duration {
        self.longest.saturating_add(self.longest_apart())
    }
}

/// Whether the disk is reason enough for job `me`, which `owner` describes, to
/// wait, if it is busy, the limit is on and the job's time is not used up: see
/// the module doc. Asked of a job that nothing else keeps waiting.
pub fn may_hold(owner: &Owner, me: Waiter<'_>, turns: &Turns) -> bool {
    owner.lane().is_some()
        && turns.last_let_in_ago().is_some()
        && !turns.measurement_waits_for(owner, me)
}

/// What a job knows of its disk as it asks to be admitted, and what the answer
/// means for that.
#[derive(Debug, Clone, Copy)]
pub struct Asking {
    times: HoldTimes,
    /// How much of [`HoldTimes::longest`] is used up; `None` until that runs.
    used: Option<Duration>,
    /// How long ago it first waited only for starts to be apart, if it did.
    kept_apart: Option<Duration>,
    /// What its look at the disk found and when, if it looked since it last
    /// asked.
    seen: Option<(Instant, Seen)>,
    found: Found,
}

#[derive(Debug, Clone, Copy)]
enum Seen {
    /// Not busy, or not measured.
    Free,
    Busy(Busy),
}

/// What an answer means for the time that a job may be held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Found {
    Nothing,
    /// The disk holds it.
    Held,
    /// Its time is used up, and it waits only for starts to be apart.
    KeptApart,
    /// It is queued behind a job that the disk holds.
    BehindHeld,
    /// It is queued behind a job that will soon have looked at its disk, and
    /// `ahead` jobs, that one included, go before it.
    BehindLooking {
        ahead: usize,
    },
}

/// What the disk means for a job that nothing else keeps waiting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DiskRule {
    Start,
    /// It has to look at its disk, and ask again.
    Read,
    Hold {
        busy: Busy,
        /// How long the disk can still keep it waiting at most.
        left: Duration,
    },
}

impl Asking {
    /// What the disk means for job `me`, which `owner` describes. `limit` is
    /// asked for only where it matters.
    pub fn rule(
        &mut self,
        owner: &Owner,
        me: Waiter<'_>,
        turns: &Turns,
        limit: impl FnOnce() -> DiskLimit,
    ) -> DiskRule {
        let Some(let_in_ago) = turns.last_let_in_ago() else {
            return DiskRule::Start;
        };
        let Some((found, left)) = self.wait(let_in_ago) else {
            return DiskRule::Start;
        };
        if !may_hold(owner, me, turns) || limit() == DiskLimit::Off {
            return DiskRule::Start;
        }
        // Taking a lock can last, and what it saw grows old meanwhile.
        match self.seen.filter(|(at, _)| at.elapsed() <= WINDOW) {
            None => DiskRule::Read,
            Some((_, Seen::Free)) => DiskRule::Start,
            Some((_, Seen::Busy(busy))) => {
                self.found = found;
                DiskRule::Hold { busy, left }
            }
        }
    }

    /// For what the job waits on a busy disk where the last medium or large job
    /// was let in `let_in_ago`, and for how long at most, if it does.
    fn wait(&self, let_in_ago: Duration) -> Option<(Found, Duration)> {
        let used = self.used.unwrap_or_default();
        if used < self.times.longest {
            return Some((Found::Held, self.times.in_all().saturating_sub(used)));
        }
        let kept_apart = self.kept_apart.unwrap_or_default();
        let left = self.times.longest_apart().saturating_sub(kept_apart);
        (let_in_ago < self.times.apart && !left.is_zero()).then_some((Found::KeptApart, left))
    }

    /// Look what those wait for that job `me`, which `owner` describes, is queued
    /// behind: time behind one that the disk holds counts as its own hold, and
    /// one that only looks at its disk will soon be gone. `lane_limit` is the
    /// limit in force on a lane.
    pub fn look_ahead(
        &mut self,
        owner: &Owner,
        me: Waiter<'_>,
        turns: &Turns,
        mut lane_limit: impl FnMut(Lane) -> u32,
        limit: impl FnOnce() -> DiskLimit,
    ) {
        let mut found = Found::Nothing;
        for ahead in turns.first_ahead(owner, me) {
            let Some((record, waiter)) = ahead.record.as_ref().zip(ahead.waiter()) else {
                continue;
            };
            let starts = look(&record.owner, waiter, turns, &mut lane_limit);
            if matches!(starts, Look::Wait(_)) || !may_hold(&record.owner, waiter, turns) {
                continue;
            }
            found = if record.held_until.is_some() {
                Found::BehindHeld
            } else {
                Found::BehindLooking {
                    ahead: turns.jobs_ahead(owner, me),
                }
            };
            if found == Found::BehindHeld {
                break;
            }
        }
        if found != Found::Nothing && limit() == DiskLimit::On {
            self.found = found;
        }
    }
}

/// What a waiting job keeps of its disk from one look to the next.
#[derive(Default)]
pub struct Holding {
    /// Made at its first look.
    watch: Option<Watch>,
    seen: Option<(Instant, Seen)>,
    /// Since when its time runs: it was held, or behind a job that was.
    counts_since: Option<Instant>,
    /// Since when it waits only for starts to be apart.
    apart_since: Option<Instant>,
    /// Behind how many jobs it is, the first of which looks at its disk, and
    /// since when it is that many; `None` unless it is now.
    behind_looking: Option<(usize, Instant)>,
}

impl Holding {
    /// What it knows as it asks to be admitted now. What it saw of the disk
    /// counts for this once.
    pub fn asking(&mut self) -> Asking {
        Asking {
            times: HoldTimes::in_force(),
            used: self.counts_since.map(|at| at.elapsed()),
            kept_apart: self.apart_since.map(|at| at.elapsed()),
            seen: self.seen.take(),
            found: Found::Nothing,
        }
    }

    /// Look at the disk, holding no lock, for the next time it asks.
    pub fn read_disk(&mut self) {
        let busy = self.watch.get_or_insert_with(Watch::for_a_job).look();
        self.seen = Some((Instant::now(), busy.map_or(Seen::Free, Seen::Busy)));
    }

    /// Take in what the answer to `asked` means for its time.
    pub fn note(&mut self, asked: Asking) {
        let now = Instant::now();
        match asked.found {
            Found::Held | Found::BehindHeld => {
                self.counts_since.get_or_insert(now);
            }
            Found::KeptApart => {
                self.apart_since.get_or_insert(now);
            }
            Found::Nothing | Found::BehindLooking { .. } => {}
        }
        self.behind_looking = match asked.found {
            Found::BehindLooking { ahead } => {
                let same = self.behind_looking.filter(|(before, _)| *before == ahead);
                Some(same.unwrap_or((ahead, now)))
            }
            _ => None,
        };
    }

    /// How long to wait, without a word, for the job ahead to have looked at its
    /// disk. The longer, the more jobs go first, as each looks in turn: so many
    /// waiting jobs together ask little more often than a few. `None` once
    /// nothing moved for a whole poll: then it waits as for any other.
    pub fn pause(&self) -> Option<Duration> {
        let poll = gate::poll();
        let (ahead, since) = self.behind_looking?;
        let ahead = u32::try_from(ahead).unwrap_or(u32::MAX);
        (since.elapsed() < poll).then(|| AGAIN_SOON.saturating_mul(ahead).min(poll))
    }
}

/// Whether jobs are held while their disk is busy, as `gatr limit disk` sets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum DiskLimit {
    /// Medium and large jobs wait while their disk is busy.
    On,
    /// No job waits for a disk, as without a limit set.
    Off,
}

/// What applies while nothing is set.
const DEFAULT_DISK_LIMIT: DiskLimit = DiskLimit::Off;

/// What a damaged file reads as, though the default is off: there is a file only
/// once somebody set the limit, and damage must not lift it, as for a lane's.
const DAMAGED_DISK_LIMIT: DiskLimit = DiskLimit::On;

impl fmt::Display for DiskLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::On => "on",
            Self::Off => "off",
        })
    }
}

impl DiskLimit {
    /// The one in force. A file holding anything but `on` or `off` on one line,
    /// or one that cannot be read, reads as on, with a warning.
    pub fn read(paths: &Paths) -> Self {
        let (limit, warning) = Self::read_quietly(paths);
        if let Some(warning) = warning {
            log!("{warning}");
        }
        limit
    }

    /// [`read`](Self::read), returning its warning rather than writing it: for a
    /// caller holding the `budget.lock` mutex, which writes nothing until it has
    /// let go.
    pub fn read_quietly(paths: &Paths) -> (Self, Option<String>) {
        let path = &paths.disk_limit;
        let read_as = DAMAGED_DISK_LIMIT;
        match fs::read(path) {
            Ok(bytes) => match Self::parse(&bytes) {
                Some(limit) => (limit, None),
                None => (
                    read_as,
                    Some(format!(
                        "unexpected limit file {}: treating it as {read_as}",
                        path.display()
                    )),
                ),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => (DEFAULT_DISK_LIMIT, None),
            Err(err) => (
                read_as,
                Some(format!(
                    "cannot read {} ({err}): treating it as {read_as}",
                    path.display()
                )),
            ),
        }
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        match line.strip_suffix(b"\r").unwrap_or(line) {
            b"on" => Some(Self::On),
            b"off" => Some(Self::Off),
            _ => None,
        }
    }

    /// Set it, under the `budget.lock` mutex, so that every admission reads the
    /// old one or the new one whole.
    pub fn write(self, paths: &Paths) -> io::Result<()> {
        paths.ensure()?;
        with_budget_mutex(paths, || {
            write_atomic(&paths.disk_limit, format!("{self}\n").as_bytes())
        })
    }
}

#[cfg(test)]
impl Asking {
    /// A job of whose time `used` is used up, that has looked and found its disk
    /// `busy`, or not.
    pub fn after_a_look(used: Option<Duration>, busy: Option<Busy>) -> Self {
        Self {
            times: HoldTimes {
                longest: LONGEST_HOLD,
                apart: STARTS_APART,
            },
            used,
            kept_apart: None,
            seen: Some((Instant::now(), busy.map_or(Seen::Free, Seen::Busy))),
            found: Found::Nothing,
        }
    }

    /// The same without a look.
    pub fn without_a_look(used: Option<Duration>) -> Self {
        Self {
            seen: None,
            ..Self::after_a_look(used, None)
        }
    }
}

#[cfg(test)]
mod tests;
