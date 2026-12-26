//! Whose turn it is: the order of `rank.rs` applied to the queue, the running
//! jobs and when each session was last served, read together at one instant
//! ([`Turns`]). The rules it answers for are in `gate.rs` and `budget.rs`.
//!
//! When a session was last served is `last-served.json` in the state
//! directory, one [`LastServed`] for every session. An admission writes it
//! ([`Turns::serve`]) under the `budget.lock` mutex it holds anyway. A missing
//! or damaged file reads as nobody served, and the next admission replaces it.
//! A write that fails leaves the last one, and is logged by every job it
//! happens to: the job starts all the same, but these services are what bounds
//! the wait of a measurement, so somebody has to see to it. Services, and the
//! running and waiting jobs of a session, are counted for each [`Kind`] of job.
//!
//! A ticket holds others back, and counts for its session, only while it
//! counts itself ([`TicketView::counts`]). A nested job has no size: it takes
//! no turn among the jobs, and goes before every measurement.
//!
//! A waiter of gatr 0.2.0 or older ([`TicketView::goes_by_arrival`]) waits
//! behind every ticket of its kind that arrived before it, whatever the
//! priorities. So it holds back no other of its kind here: ranked among them,
//! it could wait for one that waits for it, itself or through a third. It is
//! still let go first by a measurement, as a job waits for no queued one.
//!
//! **Graphics cards** (`gatr job --gpu`, `gpu.rs`) are held by the entries of
//! the running jobs that took them, and the jobs that wait for one go by the
//! same order, across the lanes and the small jobs, which have none. A job
//! starts with its place in its lane and its cards, or with neither
//! ([`Turns::obstacle`]):
//!
//! - One whose card is taken holds up nobody in its lane: a later job of the
//!   lane goes past it.
//! - One that is behind another in its lane holds up no card. Every other one
//!   does, also while its lane is full: a job that goes after it and wants that
//!   card waits. Without this, two streams of jobs could take the lane and the
//!   card in turns, and it would never find both free. So it holds its card back
//!   too when only jobs whose card is taken go before it in the lane, as the
//!   next place there is its own.
//!
//! Every job thus waits only for running jobs and for waiters that go before
//! it, so the first of them all waits for no other waiter, and no two can wait
//! for each other.
//!
//! A nested GPU job starts at once while its parent runs, which holds its cards
//! (`gatr job` refuses it otherwise). If the parent ended while it waited for a
//! measurement, it waits for its cards like another job, before all of them.

use std::collections::BTreeSet;
use std::io;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::gate::{JobState, JobView, scan_jobs_quietly};
use crate::gpu::Gpu;
use crate::queue::{
    NANOS_PER_SEC, TicketView, WaiterKind, Watched, now_nanos, queued_jobs, scan_queue_quietly,
};
use crate::rank::{LastServed, Priority, Waiter, WaitingJob};
use crate::size::{Lane, Size};
use crate::state::{Owner, Paths, read_json, write_json};

/// What the jobs of a session have to share to be counted together (see
/// `rank.rs`): their size, and the graphics cards they take. By the size alone,
/// the jobs that go past one whose card is taken would each cost it its turn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kind {
    size: Size,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gpu: Option<Gpu>,
}

impl Kind {
    /// The kind of the job `owner` describes; `None` for a nested one, which
    /// takes no turn.
    pub fn of(owner: &Owner) -> Option<Self> {
        Some(Self {
            size: owner.job_size()?,
            gpu: owner.gpu.clone(),
        })
    }
}

/// The waiters, and what their order follows from.
pub struct Turns {
    /// Every ticket, in the order they arrived.
    pub queue: Vec<TicketView>,
    /// Every entry under `jobs/`.
    pub jobs: Vec<JobView>,
    served: LastServed<Kind>,
    /// What the reader watched, which decides who has stalled.
    watched: Option<Watched>,
    now_nanos: u64,
}

/// What keeps a waiting job from starting, besides a measurement and a full
/// lane.
#[derive(Debug, Clone, Copy)]
pub enum Obstacle<'a> {
    /// A job of its lane goes before it and still waits: the last of them.
    Lane(&'a TicketView),
    /// A running job holds a card it wants.
    CardHeld(&'a JobView),
    /// A waiting job goes before it for a card it wants: the last of them.
    CardAwaited(&'a TicketView),
}

impl<'a> Obstacle<'a> {
    /// The id of the job in the way.
    pub fn id(&self) -> &'a str {
        match self {
            Self::Lane(t) | Self::CardAwaited(t) => &t.id,
            Self::CardHeld(j) => &j.id,
        }
    }
}

/// What the waiting jobs before some place in the order hold back, taken in
/// one by one from the first.
struct HeldBack<'a> {
    turns: &'a Turns,
    /// Each lane with the last job that keeps it to itself.
    lanes: Vec<(Lane, &'a TicketView)>,
    cards: Vec<(&'a Gpu, &'a TicketView)>,
    /// Every job taken in.
    taken_in: Vec<(&'a Owner, &'a TicketView)>,
}

impl<'a> HeldBack<'a> {
    /// What keeps the next job, which `owner` describes, from its lane.
    fn lane_obstacle(&self, owner: &Owner) -> Option<Obstacle<'a>> {
        let lane = owner.lane()?;
        let (_, t) = self.lanes.iter().rfind(|(held, _)| *held == lane)?;
        Some(Obstacle::Lane(t))
    }

    /// What keeps the next job, which `owner` describes, from its cards.
    fn card_obstacle(&self, owner: &Owner) -> Option<Obstacle<'a>> {
        let gpu = owner.gpu.as_ref()?;
        let awaited = || {
            let mut cards = self.cards.iter();
            cards.rfind(|(held, _)| held.conflicts_with(gpu))
        };
        self.turns
            .holding(gpu)
            .next()
            .map(Obstacle::CardHeld)
            .or_else(|| awaited().map(|(_, t)| Obstacle::CardAwaited(t)))
    }

    /// Take in the next job, that of ticket `t`, which `owner` describes.
    fn add(&mut self, t: &'a TicketView, owner: &'a Owner) {
        let card_taken = self.card_obstacle(owner).is_some();
        let behind_in_lane = self.lane_obstacle(owner).is_some();
        if let Some(lane) = owner.lane()
            && !card_taken
        {
            self.lanes.push((lane, t));
        }
        if let Some(gpu) = &owner.gpu
            && !behind_in_lane
        {
            self.cards.push((gpu, t));
        }
        self.taken_in.push((owner, t));
    }

    /// How many of those taken in go before the next job, which `owner`
    /// describes: those that keep its lane or its cards from it, and those that
    /// want both as it does, and so get them first even where they keep neither
    /// yet, being behind others themselves.
    fn before(&self, owner: &Owner) -> usize {
        let same_lane = |lane: Option<Lane>| lane.is_some() && lane == owner.lane();
        let same_card = |gpu: Option<&Gpu>| {
            let both = gpu.zip(owner.gpu.as_ref());
            both.is_some_and(|(gpu, wanted)| gpu.conflicts_with(wanted))
        };
        let lanes = self.lanes.iter().filter(|(lane, _)| same_lane(Some(*lane)));
        let cards = self.cards.iter().filter(|(gpu, _)| same_card(Some(*gpu)));
        let alike = self
            .taken_in
            .iter()
            .filter(|(other, _)| same_lane(other.lane()) && same_card(other.gpu.as_ref()));
        let ids: BTreeSet<_> = lanes
            .map(|(_, t)| &t.id)
            .chain(cards.map(|(_, t)| &t.id))
            .chain(alike.map(|(_, t)| &t.id))
            .collect();
        ids.len()
    }
}

impl Turns {
    /// Read them, for a reader that has `watched`, with what the looks would
    /// log. With `remove_dead`, the tickets of waiters that are gone are
    /// removed. For a caller holding the `budget.lock` mutex, so that no
    /// admission or change of a ticket falls between the parts.
    pub fn read(
        paths: &Paths,
        watched: Option<Watched>,
        remove_dead: bool,
    ) -> io::Result<(Self, Vec<String>)> {
        let naming = |what: &Path, err: io::Error| {
            io::Error::new(err.kind(), format!("cannot read {}: {err}", what.display()))
        };
        let (queue, mut said) =
            scan_queue_quietly(paths, remove_dead).map_err(|err| naming(&paths.queue, err))?;
        let (jobs, looks) =
            scan_jobs_quietly(paths, false).map_err(|err| naming(&paths.jobs, err))?;
        said.extend(looks);
        let (turns, warning) = Self::of(paths, queue, jobs, watched);
        said.extend(warning);
        Ok((turns, said))
    }

    /// The turns of `queue` beside `jobs`, both just read, with a warning when
    /// the last services cannot be. `status` reads those without the mutex:
    /// the file is replaced whole.
    pub fn of(
        paths: &Paths,
        queue: Vec<TicketView>,
        jobs: Vec<JobView>,
        watched: Option<Watched>,
    ) -> (Self, Option<String>) {
        let (served, warning) = match read_json(&paths.last_served) {
            Ok(served) => (served.unwrap_or_default(), None),
            Err(err) => (
                LastServed::default(),
                Some(format!(
                    "cannot read {} ({err}): taking no session as served lately",
                    paths.last_served.display()
                )),
            ),
        };
        let turns = Self {
            queue,
            jobs,
            served,
            watched,
            // Read last, so that nobody read above arrived after it.
            now_nanos: now_nanos(),
        };
        (turns, warning)
    }

    /// Judge from now on who has stalled by what the reader has `watched`.
    pub fn judge_by(&mut self, watched: Option<Watched>) {
        self.watched = watched;
    }

    /// The ticket of waiter `id`, if it has one.
    fn ticket(&self, id: &str) -> Option<&TicketView> {
        self.queue.iter().find(|t| t.id == id)
    }

    /// The reader itself, `owner`, as the others see it: by its record, whose
    /// priority `gatr priority` may have changed. Without a readable one it
    /// arrived at `arrived`, or now if that is ahead of the clock, which went
    /// back, or not known.
    pub fn myself<'a>(&'a self, owner: &'a Owner, arrived: Option<u64>) -> Waiter<'a> {
        self.ticket(&owner.id)
            .and_then(TicketView::waiter)
            .unwrap_or(Waiter {
                priority: owner.priority(),
                arrived_nanos: arrived.map_or(self.now_nanos, |at| at.min(self.now_nanos)),
                id: &owner.id,
            })
    }

    /// `owner` with the priority its ticket says by now, for its entry.
    pub fn with_own_priority(&self, owner: &Owner) -> Owner {
        let mut owner = owner.clone();
        if let Some(record) = self.ticket(&owner.id).and_then(|t| t.record.as_ref()) {
            owner.priority = record.owner.priority;
            owner.priority_set_by = record.owner.priority_set_by.clone();
        }
        owner
    }

    /// `waiter`, a waiting job that `owner` describes, with what is known of
    /// its session. `None` for a nested job, which takes no turn.
    fn job<'a>(&self, owner: &Owner, waiter: Waiter<'a>) -> Option<WaitingJob<'a>> {
        let kind = Kind::of(owner)?;
        let key = owner.fairness_key();
        let alike =
            |other: &Owner| Kind::of(other).as_ref() == Some(&kind) && other.fairness_key() == key;
        Some(WaitingJob {
            waiter,
            running: self
                .jobs
                .iter()
                .filter(|j| j.state != JobState::Ended && j.owner.as_ref().is_some_and(alike))
                .count(),
            served_nanos: self.served.time(&kind, &key, self.now_nanos),
            session_arrived_nanos: queued_jobs(&self.queue, self.watched)
                .into_iter()
                .filter_map(|t| t.record.as_ref())
                .filter(|r| alike(&r.owner))
                .map(|r| r.arrived)
                .fold(waiter.arrived_nanos, u64::min),
        })
    }

    /// The waiting job of ticket `t`, unless it is nested or has no readable
    /// record.
    fn job_of<'a>(&self, t: &'a TicketView) -> Option<WaitingJob<'a>> {
        self.job(&t.record.as_ref()?.owner, t.waiter()?)
    }

    /// The running jobs that keep one that wants `gpu` from starting. An entry
    /// that cannot be read holds every card ([`JobView::gpu`]).
    pub fn holding(&self, gpu: &Gpu) -> impl Iterator<Item = &JobView> {
        self.jobs.iter().filter(move |j| {
            j.state != JobState::Ended && j.gpu().is_some_and(|held| held.conflicts_with(gpu))
        })
    }

    /// Whether `owner` describes a nested job whose parent still runs, which
    /// holds the cards it wants.
    fn parent_runs(&self, owner: &Owner) -> bool {
        self.jobs
            .iter()
            .any(|j| j.state != JobState::Ended && Some(&j.id) == owner.nested_in.as_ref())
    }

    /// How long ago the last of the medium and large jobs that run was let in, to
    /// the second; `None` when none runs. One of gatr 0.2.0 or older, which
    /// records only when it came, is taken to have been let in then.
    pub fn last_let_in_ago(&self) -> Option<Duration> {
        let now = self.now_nanos / NANOS_PER_SEC;
        let running = self.jobs.iter().filter(|j| j.state != JobState::Ended);
        running
            .filter_map(|j| j.owner.as_ref())
            .filter(|owner| owner.lane().is_some())
            .map(|owner| now.saturating_sub(owner.admitted.unwrap_or(owner.started)))
            .min()
            .map(Duration::from_secs)
    }

    /// Whether a queued measurement can wait for job `me`, which `owner`
    /// describes: it lets that go first, or another that wants the same lane, or
    /// a card too. That one may be behind this one, though the measurement goes
    /// before this one, as jobs go among themselves in another order. Any two
    /// cards count as the same, as a waiter for every card links them all.
    /// A measurement that goes by arrival (see the module doc) may wait for
    /// anyone, and so may one without a readable record.
    pub fn measurement_waits_for(&self, owner: &Owner, me: Waiter<'_>) -> bool {
        let alike = |t: &TicketView| {
            t.record.as_ref().is_none_or(|record| {
                let other = &record.owner;
                (other.lane().is_some() && other.lane() == owner.lane())
                    || (other.gpu.is_some() && owner.gpu.is_some())
            })
        };
        let goes_before = |measurement: Waiter<'_>| {
            self.job(owner, me)
                .is_none_or(|job| job.goes_before_measurement(&measurement, self.now_nanos))
                || self.jobs_first(measurement).into_iter().any(alike)
        };
        self.queue
            .iter()
            .filter(|t| t.kind == WaiterKind::Measurement && t.counts(self.watched))
            .any(|t| t.goes_by_arrival() || t.waiter().is_none_or(goes_before))
    }

    /// What keeps waiting job `me`, which `owner` describes, from starting: see
    /// the module doc. `None` for one that needs only a place in its lane, if
    /// that. A waiter that goes by arrival is never in the way (see the module
    /// doc).
    pub fn obstacle(&self, owner: &Owner, me: Waiter<'_>) -> Option<Obstacle<'_>> {
        if self.parent_runs(owner) {
            return None;
        }
        let held_back = self.held_back_before(owner, me);
        held_back
            .lane_obstacle(owner)
            .or_else(|| held_back.card_obstacle(owner))
    }

    /// Those that job `me`, which `owner` describes, is queued behind and that
    /// can be next themselves: the first of its lane, and if it wants a card, all
    /// that hold one back.
    pub fn first_ahead(&self, owner: &Owner, me: Waiter<'_>) -> Vec<&TicketView> {
        let held_back = self.held_back_before(owner, me);
        let mut lanes = held_back.lanes.iter();
        let first = lanes.find(|(lane, _)| Some(*lane) == owner.lane());
        let cards = held_back.cards.iter().filter(|_| owner.gpu.is_some());
        first
            .map(|(_, t)| *t)
            .into_iter()
            .chain(cards.map(|(_, t)| *t))
            .collect()
    }

    /// Until when waiter `id` has said that its disk holds it back.
    pub fn held_until(&self, id: &str) -> Option<u64> {
        self.ticket(id)?.record.as_ref()?.held_until
    }

    /// How many waiting jobs go before `me`, which `owner` describes, for its
    /// lane or its cards. At least one when [`obstacle`](Self::obstacle) names
    /// a waiting job, and none when it names nothing.
    pub fn jobs_ahead(&self, owner: &Owner, me: Waiter<'_>) -> usize {
        if self.parent_runs(owner) {
            return 0;
        }
        self.held_back_before(owner, me).before(owner)
    }

    /// What the waiting jobs that go before `me`, which `owner` describes, hold
    /// back.
    fn held_back_before(&self, owner: &Owner, me: Waiter<'_>) -> HeldBack<'_> {
        let mine = self.job(owner, me);
        // A nested job goes before every other, and among each other they go by
        // arrival.
        let goes_before_me = |t: &TicketView, waiter: Waiter<'_>| match (self.job_of(t), &mine) {
            (Some(other), Some(mine)) => mine.waits_behind(&other, self.now_nanos),
            (None, Some(_)) => true,
            (Some(_), None) => false,
            (None, None) => (waiter.arrived_nanos, waiter.id) < (me.arrived_nanos, me.id),
        };
        let mut ahead: Vec<_> = queued_jobs(&self.queue, self.watched)
            .into_iter()
            .filter(|t| t.id != me.id && !t.goes_by_arrival())
            .filter(|t| t.waiter().is_some_and(|waiter| goes_before_me(t, waiter)))
            .collect();
        // Stable, and the queue is in the order they arrived.
        ahead.sort_by_cached_key(|t| self.job_of(t).map(|job| job.rank(self.now_nanos)));
        let mut held_back = HeldBack {
            turns: self,
            lanes: Vec::new(),
            cards: Vec::new(),
            taken_in: Vec::new(),
        };
        for t in ahead {
            if let Some(record) = &t.record {
                held_back.add(t, &record.owner);
            }
        }
        held_back
    }

    /// The priority that the waiter of ticket `t` has by now, after ageing.
    /// `None` for a nested job, which has none, or without a readable record.
    pub fn effective_priority(&self, t: &TicketView) -> Option<Priority> {
        let effective = match t.kind {
            WaiterKind::Job => self.job_of(t)?.rank(self.now_nanos).effective,
            WaiterKind::Measurement => t.waiter()?.measurement_rank(self.now_nanos).effective,
        };
        Some(effective.0)
    }

    /// The measurement that measurement `me` waits behind: of those that go
    /// before it, the last. One without a readable record has no known place,
    /// so it holds nobody back, and neither does one that goes by arrival (see
    /// the module doc).
    pub fn measurement_ahead(&self, me: Waiter<'_>) -> Option<&TicketView> {
        let mine = me.measurement_rank(self.now_nanos);
        self.queue
            .iter()
            .filter(|t| t.kind == WaiterKind::Measurement && t.counts(self.watched))
            .filter(|t| !t.goes_by_arrival())
            .filter_map(|t| Some((t.waiter()?.measurement_rank(self.now_nanos), t)))
            .filter(|(rank, _)| *rank < mine)
            .max_by_key(|(rank, _)| *rank)
            .map(|(_, t)| t)
    }

    /// The queued jobs that go before measurement `me`, whatever their lane and
    /// whether or not they can start yet.
    pub fn jobs_first(&self, me: Waiter<'_>) -> Vec<&TicketView> {
        queued_jobs(&self.queue, self.watched)
            .into_iter()
            .filter(|t| self.goes_first(t, me))
            .collect()
    }

    /// Of the queued jobs that go before measurement `me`
    /// ([`jobs_first`](Self::jobs_first)), the one whose turn comes last.
    pub fn last_job_first(&self, me: Waiter<'_>) -> Option<&TicketView> {
        self.jobs_first(me)
            .into_iter()
            .max_by_key(|t| self.job_of(t).map(|job| job.rank(self.now_nanos)))
    }

    /// Whether the queued job of ticket `t` goes before `measurement`. A nested
    /// one always does: its parent runs, and may be waiting for it, so the
    /// measurement would drain in vain. One without a record yet has no known
    /// place: it does too, for the instant until its record lands.
    fn goes_first(&self, t: &TicketView, measurement: Waiter<'_>) -> bool {
        self.job_of(t)
            .is_none_or(|job| job.goes_before_measurement(&measurement, self.now_nanos))
    }

    /// The live tickets in the order they stand in now, as far as there is one:
    /// nested jobs, which wait for no other, then the jobs of every lane by
    /// their rank, with each measurement after the last job it lets go first.
    /// Those without a readable record come last. Each job that starts can
    /// change the order.
    pub fn in_order(&self) -> Vec<&TicketView> {
        let live = |kind| {
            self.queue
                .iter()
                .filter(move |t| t.live && t.kind == kind && t.record.is_some())
        };
        let mut jobs: Vec<_> = live(WaiterKind::Job).collect();
        jobs.sort_by_cached_key(|t| self.job_of(t).map(|job| job.rank(self.now_nanos)));
        let mut measurements: Vec<_> = live(WaiterKind::Measurement)
            .filter_map(|t| Some((t.waiter()?, t)))
            .collect();
        measurements.sort_by_key(|(waiter, _)| waiter.measurement_rank(self.now_nanos));

        let mut order = Vec::with_capacity(self.queue.len());
        let mut rest = jobs.as_slice();
        for (waiter, measurement) in measurements {
            let first = rest
                .iter()
                .rposition(|t| t.counts(self.watched) && self.goes_first(t, waiter))
                .map_or(0, |last| last + 1);
            let (before, after) = rest.split_at(first);
            order.extend_from_slice(before);
            order.push(measurement);
            rest = after;
        }
        order.extend_from_slice(rest);
        order.extend(self.queue.iter().filter(|t| t.live && t.record.is_none()));
        order
    }

    /// Note that the job `owner` describes is served now, returning what goes
    /// wrong to log. The caller holds the `budget.lock` mutex since
    /// [`read`](Self::read).
    pub fn serve(mut self, paths: &Paths, owner: &Owner) -> Option<String> {
        let kind = Kind::of(owner)?;
        self.served
            .record(kind, owner.fairness_key(), self.now_nanos);
        write_json(&paths.last_served, &self.served)
            .err()
            .map(|err| {
                format!(
                    "cannot write {} ({err}): this job does not count as a turn of its \
                     session, and while no turn is noted, sessions that keep queueing \
                     urgent jobs can hold a measurement back",
                    paths.last_served.display()
                )
            })
    }
}

#[cfg(test)]
mod tests;
