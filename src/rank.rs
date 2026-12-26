//! Who goes first among the waiters: their priorities, how waiting raises
//! them, and the order that follows. Pure: the caller passes in the time, what
//! runs and when each session was last served ([`LastServed`]).
//!
//! - **Jobs** go in the order of their [`JobRank`]: by effective priority;
//!   then those of a session that was not served within the last
//!   [`PRIORITY_AGE`]. Among the sessions that were, the one with the fewest
//!   jobs running goes first, then the one served longest ago. Among the
//!   others, running jobs do not count, or one that never ends would hold its
//!   session back for good: the one whose waiting jobs began to age first goes
//!   first. Within a session, the priority the jobs were given decides, then
//!   their arrival. A job ages from its arrival or from when its session was
//!   last served, whichever is later, so a long backlog does not outrank
//!   newcomers by being long.
//! - **Measurements** go in the order of their [`MeasurementRank`]: by
//!   effective priority, then by arrival. They age from their arrival.
//! - **Between the two**, by effective priority, then by when each began to age
//!   ([`WaitingJob::goes_before_measurement`]): a measurement waits for no job
//!   of a lower priority. The order of the jobs among themselves is the same
//!   whether one waits or not.
//!
//! So a measurement that has risen to high waits for one more job, at most, of
//! each session that was not served since it arrived: the service puts the
//! others of that session behind it. By their arrival alone, a few sessions
//! that each keep an old job behind their urgent ones would hold it back for
//! good, as those rise again and again.
//!
//! These are no single order of both kinds: a measurement can wait for a job
//! that later ones of the same priority go before, as their sessions were not
//! served of late. Once the session of that job has not been for a
//! [`PRIORITY_AGE`] either, no job of the same priority goes before it from a
//! session that began to age later.
//!
//! An urgent job, one given high, can still wait for aged ones: once its
//! session has gone a [`PRIORITY_AGE`] without being served, for one job at
//! most of each session whose jobs began to age before its own did. Ranking it
//! before them would let a stream of urgent jobs hold them back for good. It
//! also waits for each measurement that ranks before it, so for every earlier
//! one that has risen to high.
//!
//! Services, running and waiting jobs are counted for each kind of job: its size
//! and the graphics cards it takes, if any. Not for each lane: small jobs have no
//! lane, but one that needs a card is ranked among the jobs of every size that
//! want it. And not for each size alone: while a job waits for its card, others
//! of its session and size go past it, and each would count as a service that
//! puts it behind the other sessions again, for good if they keep coming.
//!
//! So what is said of a session here holds for its jobs of one kind, each kind
//! being like a session of its own:
//!
//! - Its urgent job can wait behind its own aged ones of another kind.
//! - In a lane, a session that queues jobs with and without a card, or for
//!   several cards, gets a turn for each.
//! - A measurement that has risen to high waits for one more job, at most, of
//!   each kind of each such session.
//!
//! The names of cards are on trust, as priorities are: a session that made up a
//! name for each job would count as new each time, and go ahead of its turn.
//!
//! A job never waits for a measurement that is itself still waiting. Jobs wait
//! only for jobs, in one order, so the first of them waits for no other waiter
//! and no two waiters can wait for each other.
//!
//! Times are nanoseconds since the Unix epoch, as a ticket records them. A
//! service ahead of the clock counts as now; an arrival is the waiter's to
//! correct ([`Waiter::arrived_nanos`]).

use std::cmp::Reverse;
use std::fmt;
use std::time::Duration;

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

/// How long a waiter waits for each level its effective priority rises, and how
/// long a service puts a session behind those without one.
pub const PRIORITY_AGE: Duration = Duration::from_secs(60 * 60);

/// How long [`LastServed`] keeps a line, only so that the file stays small. It
/// has to be longer than any job is expected to run: without its line, the
/// backlog of a session ages from its arrival again, and would go before every
/// newcomer each time such a job ends.
pub const SERVED_KEPT: Duration = Duration::from_secs(24 * 60 * 60);

/// How soon a job or a measurement is needed. Ordered from low to high.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub enum Priority {
    Low,
    #[default]
    Normal,
    High,
}

impl Priority {
    /// Its name on the command line and in records.
    fn name(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::High => "high",
        }
    }

    /// This priority at `now_nanos` after ageing since `from_nanos`: one level
    /// higher for every whole [`PRIORITY_AGE`], up to high.
    fn aged(self, from_nanos: u64, now_nanos: u64) -> Self {
        let waited = u128::from(now_nanos.saturating_sub(from_nanos));
        match self as u128 + waited / PRIORITY_AGE.as_nanos() {
            0 => Self::Low,
            1 => Self::Normal,
            _ => Self::High,
        }
    }
}

impl fmt::Display for Priority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Who a job is counted for: its session, or its repository when it has no
/// session id.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FairnessKey {
    Session(String),
    Repository(String),
}

impl FairnessKey {
    /// The key of an owner with `session` (`-` or empty for none) and `repo`.
    pub fn new(session: &str, repo: &str) -> Self {
        match session {
            "" | "-" => Self::Repository(repo.to_owned()),
            _ => Self::Session(session.to_owned()),
        }
    }
}

/// When each session was last served a job of each kind, as it is stored: one
/// line for each. `K` is a kind of job (see the module doc), whose fields are
/// part of the line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct LastServed<K>(Vec<ServedLine<K>>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ServedLine<K> {
    #[serde(flatten)]
    kind: K,
    #[serde(flatten)]
    key: FairnessKey,
    served_nanos: u64,
}

impl<K> Default for LastServed<K> {
    /// Nobody was served.
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: PartialEq> LastServed<K> {
    /// When `key` was last served with a job of `kind`, no later than
    /// `now_nanos`. `None` for never, or when that is [`SERVED_KEPT`] ago.
    pub fn time(&self, kind: &K, key: &FairnessKey, now_nanos: u64) -> Option<u64> {
        self.0
            .iter()
            .find(|line| line.kind == *kind && line.key == *key)
            .filter(|line| line.is_kept(now_nanos))
            .map(|line| line.served_nanos.min(now_nanos))
    }

    /// Note that `key` is served with a job of `kind` at `now_nanos`, and drop
    /// the lines that no longer count. A time ahead of the clock is set to now:
    /// left as it is, it would count as now, and hold its session back, until
    /// the clock got there.
    pub fn record(&mut self, kind: K, key: FairnessKey, now_nanos: u64) {
        self.0
            .retain(|line| line.is_kept(now_nanos) && !(line.kind == kind && line.key == key));
        for line in &mut self.0 {
            line.served_nanos = line.served_nanos.min(now_nanos);
        }
        self.0.push(ServedLine {
            kind,
            key,
            served_nanos: now_nanos,
        });
    }
}

impl<K> ServedLine<K> {
    fn is_kept(&self, now_nanos: u64) -> bool {
        u128::from(now_nanos.saturating_sub(self.served_nanos)) < SERVED_KEPT.as_nanos()
    }
}

/// What a waiting job or measurement says of itself. The id tells apart two
/// that arrived at the same instant, so no two waiters may share one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Waiter<'a> {
    /// The priority it was given, before any ageing.
    pub priority: Priority,
    /// When it arrived. One ahead of the clock counts as no wait, but keeps
    /// its place behind everyone who arrives until the clock gets there, so a
    /// waiter that finds its own ahead has to set it to now in its ticket.
    pub arrived_nanos: u64,
    pub id: &'a str,
}

impl<'a> Waiter<'a> {
    /// The rank of this waiting measurement among the others at `now_nanos`:
    /// the first in line has the least.
    pub fn measurement_rank(&self, now_nanos: u64) -> MeasurementRank<'a> {
        MeasurementRank {
            effective: Reverse(self.priority.aged(self.arrived_nanos, now_nanos)),
            arrived_nanos: self.arrived_nanos,
            id: self.id,
        }
    }
}

/// A waiting measurement's place among the waiting measurements: the least
/// goes first, by the declared order of the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MeasurementRank<'a> {
    pub effective: Reverse<Priority>,
    arrived_nanos: u64,
    id: &'a str,
}

/// A waiting job, with what is known of its session: its [`FairnessKey`], as
/// far as jobs of the same kind go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitingJob<'a> {
    pub waiter: Waiter<'a>,
    /// How many jobs of its session run.
    pub running: usize,
    /// When its session was last served ([`LastServed::time`]).
    pub served_nanos: Option<u64>,
    /// The earliest arrival among the waiting jobs of its session, this one
    /// included.
    pub session_arrived_nanos: u64,
}

impl<'a> WaitingJob<'a> {
    /// When its session was last served, no later than `now_nanos`.
    fn served_by(&self, now_nanos: u64) -> Option<u64> {
        self.served_nanos.map(|served| served.min(now_nanos))
    }

    /// Since when a job of its session that arrived at `arrived_nanos` ages, at
    /// `now_nanos`.
    fn ages_from(&self, arrived_nanos: u64, now_nanos: u64) -> u64 {
        self.served_by(now_nanos)
            .map_or(arrived_nanos, |served| arrived_nanos.max(served))
    }

    /// Its rank among waiting jobs at `now_nanos`.
    pub fn rank(&self, now_nanos: u64) -> JobRank<'a> {
        let Waiter {
            priority,
            arrived_nanos,
            id,
        } = self.waiter;
        JobRank {
            effective: Reverse(priority.aged(self.ages_from(arrived_nanos, now_nanos), now_nanos)),
            recent_service: self
                .served_by(now_nanos)
                .filter(|served| u128::from(now_nanos - served) < PRIORITY_AGE.as_nanos())
                .map(|served| (self.running, served)),
            session_ages_from_nanos: self.ages_from(self.session_arrived_nanos, now_nanos),
            given: Reverse(priority),
            arrived_nanos,
            id,
        }
    }

    /// Whether the waiting `measurement` lets this job go first at
    /// `now_nanos`: its effective priority is higher, or the same and it began
    /// to age earlier, which for the measurement is its arrival.
    pub fn goes_before_measurement(&self, measurement: &Waiter<'_>, now_nanos: u64) -> bool {
        let as_measurement = MeasurementRank {
            effective: self.rank(now_nanos).effective,
            arrived_nanos: self.ages_from(self.waiter.arrived_nanos, now_nanos),
            id: self.waiter.id,
        };
        as_measurement < measurement.measurement_rank(now_nanos)
    }

    /// Whether this job goes after `other`, a waiting job that wants the same
    /// slot or graphics card, at `now_nanos`.
    pub fn waits_behind(&self, other: &WaitingJob<'_>, now_nanos: u64) -> bool {
        other.rank(now_nanos) < self.rank(now_nanos)
    }
}

/// A waiting job's place among the waiting jobs: the least goes first, by the
/// declared order of the fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct JobRank<'a> {
    pub effective: Reverse<Priority>,
    /// How many jobs of its session run and when it was last served, unless
    /// that is a whole [`PRIORITY_AGE`] ago. `None` is the least.
    recent_service: Option<(usize, u64)>,
    /// When the first of its session's waiting jobs began to age: the same for
    /// each of them, so that the fields below decide between them.
    session_ages_from_nanos: u64,
    given: Reverse<Priority>,
    arrived_nanos: u64,
    id: &'a str,
}

#[cfg(test)]
mod tests;
