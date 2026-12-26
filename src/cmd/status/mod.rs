//! `gatr status`: whether a new job would start now, the mode, the measurement
//! lock, the lanes, the graphics cards, the running jobs and the queue of
//! waiters. [`Report`] is what `--json` prints, and `text.rs` draws it for a
//! reader who may know nothing of `gatr`. It changes nothing.
//!
//! What a job would wait for is decided by [`look`], as its admission is.

mod text;

use std::io::{self, Write};
use std::time::SystemTime;

use serde::Serialize;

use super::{Status, paths};
use crate::budget::{self, Look, Machine, Waiting, look, read_limit_quietly};
use crate::exit;
use crate::gate::{JobState, JobView, gate_held, holder, refused_in, scan_jobs};
use crate::gpu::{CardName, Gpu};
use crate::identity;
use crate::limit::cpu_count_outside;
use crate::log::log;
use crate::mode::{Mode, read_mode};
use crate::queue::{TicketView, WaiterKind, Watched, scan_queue};
use crate::rank::{FairnessKey, Priority, Waiter};
use crate::size::{Lane, Size};
use crate::state::{Owner, Paths, PerfRecord, escape_json};
use crate::time;
use crate::turns::Turns;

/// The measurement lock's state, as `--json` spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum PerfState {
    /// No measurement holds the lock.
    Free,
    /// A measurement holds it and has not written its record yet (a record
    /// a killed measurement left is not its own).
    BeingTaken,
    /// A measurement holds it, and its record cannot be read.
    OwnerUnknown,
    /// Waiting for running jobs to finish; new jobs wait.
    Draining,
    /// Measuring; jobs wait.
    Measuring,
    /// `perf-release` asked its holder to let go.
    Released,
    /// Held past its deadline: jobs go ahead without waiting.
    Lapsed,
}

#[derive(Serialize)]
struct PerfView {
    state: PerfState,
    /// When jobs stop waiting for it (Unix seconds).
    deadline: Option<u64>,
    record: Option<PerfRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum EntryState {
    Running,
    /// Its job ended without removing it; `clean` (or the next drain) does.
    Stale,
    /// Its lock could not be tried; counted as running.
    Unknown,
}

#[derive(Serialize)]
struct JobEntry {
    id: String,
    state: EntryState,
    /// It is of the caller's session, or of its repository where neither has a
    /// session id ([`Owner::fairness_key`]).
    yours: bool,
    /// `None` while the job registers, and for a nested one, which is part of
    /// its parent ([`Owner::job_size`]).
    size: Option<Size>,
    /// `None` when `size` is.
    priority: Option<Priority>,
    /// `None` while the job registers.
    record: Option<Owner>,
}

/// One lane: its limit, and the jobs running in it.
#[derive(Serialize)]
struct LaneView {
    /// The limit in force.
    limit: u32,
    /// The limit set, if one is.
    set: Option<u32>,
    /// The jobs running in it ([`budget::running`]).
    running: u64,
    /// The jobs waiting for a place in it.
    waiting: usize,
    /// More run than the limit allows (it was set or lowered under them): no
    /// job of the lane starts until fewer do.
    over: bool,
    /// The limit file is damaged (or cannot be read): `set` is what it reads
    /// as, not what anyone set.
    damaged: bool,
}

#[derive(Serialize)]
struct Lanes {
    medium: LaneView,
    large: LaneView,
}

impl Lanes {
    fn of(&self, lane: Lane) -> &LaneView {
        match lane {
            Lane::Medium => &self.medium,
            Lane::Large => &self.large,
        }
    }
}

/// What kind of thing a job or measurement waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum WaitsFor {
    /// Nothing starts it while low compute mode is on: a GPU job.
    NormalMode,
    /// The measurement holding the lock.
    PerfLock,
    /// A waiting measurement that goes before it: only a measurement does.
    Measurement,
    /// Waiting jobs that go before it: in its lane for a job.
    Jobs,
    /// A place in its lane, the next of which is its own.
    Place,
    /// A graphics card that a running job holds.
    CardHeld,
    /// A graphics card that waiting jobs go before it for.
    CardAwaited,
}

struct Wait {
    waits_for: WaitsFor,
    /// The id of what is in the way, or of the last of them, if it has one.
    on: Option<String>,
    /// See [`QueueEntry::jobs_ahead`].
    jobs_ahead: usize,
}

/// Whether a new job of the caller's session and of normal priority would start
/// now.
#[derive(Serialize)]
struct NewJob {
    starts_now: bool,
    /// `None` when it starts.
    waits_for: Option<WaitsFor>,
    /// The id of what it would wait for: see [`QueueEntry::waiting_on`].
    waiting_on: Option<String>,
    /// The waiting jobs that would go before it.
    jobs_ahead: usize,
}

impl From<Option<Wait>> for NewJob {
    fn from(wait: Option<Wait>) -> Self {
        Self {
            starts_now: wait.is_none(),
            waits_for: wait.as_ref().map(|w| w.waits_for),
            jobs_ahead: wait.as_ref().map_or(0, |w| w.jobs_ahead),
            waiting_on: wait.and_then(|w| w.on),
        }
    }
}

/// A new job of each kind, started outside any other job.
#[derive(Serialize)]
struct NewJobs {
    small: NewJob,
    medium: NewJob,
    large: NewJob,
    /// A small one that takes every graphics card.
    gpu: NewJob,
}

/// A running job that holds a graphics card.
#[derive(Serialize)]
struct CardHolder {
    id: String,
    /// When it took the card (Unix seconds), unless its record cannot be read.
    since: Option<u64>,
}

/// One graphics card that a job has named, or every card.
#[derive(Serialize)]
struct CardView {
    /// `None` for every card: what a job with a bare `--gpu` takes.
    card: Option<CardName>,
    /// Whether a job that takes it would start now, if it is small, of the
    /// caller's session and of normal priority. One of another size may have to
    /// wait for a place in its lane too.
    starts_now: bool,
    /// The running jobs it cannot run beside.
    held_by: Vec<CardHolder>,
    /// The ids of the waiting jobs it cannot run beside, in the order of the
    /// queue.
    waiting: Vec<String>,
}

/// A waiter, in the order they stand in now ([`Turns::in_order`]).
#[derive(Serialize)]
struct QueueEntry {
    id: String,
    /// Its place in the queue as things stand now, from 1.
    position: usize,
    kind: WaiterKind,
    /// As for [`JobEntry::yours`].
    yours: bool,
    /// Its waiter has stopped looking: it holds nobody back until it looks
    /// again.
    stalled: bool,
    /// `None` when nothing is in its way, so that it starts at its next look,
    /// or without a record.
    waits_for: Option<WaitsFor>,
    /// The id of what it waits for. A measurement: the last of the
    /// measurements that go before it, else the measurement holding the lock,
    /// else the last of the jobs that go before it. A job: the measurement
    /// holding the lock unless that has lapsed, else the last job of its lane
    /// that goes before it, else the running job that holds a graphics card it
    /// takes, else the last job that goes before it for that card. `None` when
    /// there is none of these (a medium or large job then waits for a place in
    /// its lane), or the holder has no record.
    waiting_on: Option<String>,
    /// How many waiting jobs go before it: for a job, those that want its lane
    /// or its graphics card; for a measurement, those it lets start first.
    jobs_ahead: usize,
    /// A job's size; `None` for a measurement or a nested job.
    size: Option<Size>,
    /// The priority it was given; `None` for a nested job, or without a
    /// record.
    priority: Option<Priority>,
    /// The priority it goes by now, which waiting raises.
    effective_priority: Option<Priority>,
    /// When it started waiting (Unix seconds).
    since: Option<u64>,
    record: Option<Owner>,
}

#[derive(Serialize)]
struct Report {
    /// When this was read (Unix seconds).
    now: u64,
    new_job: NewJobs,
    mode: Mode,
    perf: PerfView,
    lanes: Lanes,
    /// Every card first, then each card that a job has named.
    gpu: Vec<CardView>,
    /// The caller's own first.
    jobs: Vec<JobEntry>,
    queue: Vec<QueueEntry>,
}

pub fn status(json: bool) -> Result<Status, Status> {
    let report = report(&paths()?)?;
    let text = if json {
        let text = serde_json::to_string_pretty(&report)
            .map_err(|e| fail("cannot encode the status", io::Error::other(e)))?;
        escape_json(&text) + "\n"
    } else {
        text::human(&report)
    };
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| fail("cannot write the status", e))?;
    Ok(0)
}

/// Say that `what` failed, and give the status.
fn fail(what: &str, err: io::Error) -> Status {
    log!("{what}: {err}");
    exit::USAGE.into()
}

fn report(paths: &Paths) -> Result<Report, Status> {
    let perf = perf_view(paths)?;
    let mode = read_mode(paths);
    let views = scan_jobs(paths, false)
        .map_err(|e| fail(&format!("cannot read {}", paths.jobs.display()), e))?;
    let machine = Machine::with_cpus(cpu_count_outside(paths));
    let tickets = scan_queue(paths, false)
        .map_err(|e| fail(&format!("cannot read {}", paths.queue.display()), e))?;
    let lane = |lane| lane_view(paths, lane, mode, machine, &views, &tickets);
    let lanes = Lanes {
        medium: lane(Lane::Medium),
        large: lane(Lane::Large),
    };
    // Judged by the wall clock, for display: a one-shot look has watched
    // nothing, so a waiter can show stalled after a suspend before it has
    // looked again, though no measurement would pass it then.
    let wall = Some(Watched::wall_clock(SystemTime::now()));
    let (mut turns, warning) = Turns::of(paths, tickets, views, wall);
    if let Some(warning) = warning {
        log!("{warning}");
    }
    let newcomer = identity::owner(String::new(), String::new(), None, &[]);
    let caller = newcomer.fairness_key();
    let queue = queue_entries(&Standing::new(&turns, &lanes, &perf, mode), wall, &caller);
    // A new job has watched nobody: on its first look, nobody has stalled.
    turns.judge_by(None);
    let standing = Standing::new(&turns, &lanes, &perf, mode);
    let new_job = new_jobs(&standing, &newcomer);
    let gpu = card_views(&standing, &queue, &newcomer);
    let mut jobs: Vec<_> = turns
        .jobs
        .into_iter()
        .map(|view| job_entry(view, &caller))
        .collect();
    jobs.sort_by_key(|job| !job.yours);
    Ok(Report {
        now: time::now(),
        new_job,
        mode,
        perf,
        lanes,
        gpu,
        jobs,
        queue,
    })
}

fn perf_view(paths: &Paths) -> Result<PerfView, Status> {
    let held =
        gate_held(paths).map_err(|e| fail(&format!("cannot try {}", paths.gate.display()), e))?;
    if !held {
        return Ok(PerfView {
            state: PerfState::Free,
            deadline: None,
            record: None,
        });
    }
    let holder = holder(paths);
    if let Some(err) = &holder.unreadable {
        log!("cannot read {}: {err}", paths.perf.display());
    }
    let state = match &holder.record {
        _ if holder.lapsed(time::now()) => PerfState::Lapsed,
        None if holder.unreadable.is_some() => PerfState::OwnerUnknown,
        None => PerfState::BeingTaken,
        Some(r) if r.released => PerfState::Released,
        Some(r) if r.draining => PerfState::Draining,
        Some(_) => PerfState::Measuring,
    };
    Ok(PerfView {
        state,
        deadline: Some(holder.deadline),
        record: holder.record,
    })
}

fn job_entry(view: JobView, caller: &FairnessKey) -> JobEntry {
    JobEntry {
        id: view.id,
        state: match view.state {
            JobState::Running => EntryState::Running,
            JobState::Ended => EntryState::Stale,
            JobState::Unknown => EntryState::Unknown,
        },
        yours: is_of(view.owner.as_ref(), caller),
        size: view.owner.as_ref().and_then(Owner::job_size),
        priority: view.owner.as_ref().and_then(job_priority),
        record: view.owner,
    }
}

/// Whether `owner` is known, and counted as `caller`.
fn is_of(owner: Option<&Owner>, caller: &FairnessKey) -> bool {
    owner.is_some_and(|owner| owner.fairness_key() == *caller)
}

/// `lane` under `mode`, with `jobs` registered and `tickets` in the queue. A
/// damaged limit file is logged.
fn lane_view(
    paths: &Paths,
    lane: Lane,
    mode: Mode,
    machine: Machine,
    jobs: &[JobView],
    tickets: &[TicketView],
) -> LaneView {
    let (set, warning) = read_limit_quietly(paths, lane);
    if let Some(warning) = &warning {
        log!("{warning}");
    }
    let limit = machine.limit(lane, set, mode);
    let running = budget::running(jobs, lane, limit);
    let waits = |t: &&TicketView| {
        let record = t.record.as_ref();
        t.live && t.kind == WaiterKind::Job && record.and_then(|r| r.owner.lane()) == Some(lane)
    };
    LaneView {
        limit,
        set,
        running,
        waiting: tickets.iter().filter(waits).count(),
        over: running > u64::from(limit),
        damaged: warning.is_some(),
    }
}

/// How things stand for whoever waits, or would.
struct Standing<'a> {
    turns: &'a Turns,
    lanes: &'a Lanes,
    perf: &'a PerfView,
    mode: Mode,
}

impl<'a> Standing<'a> {
    fn new(turns: &'a Turns, lanes: &'a Lanes, perf: &'a PerfView, mode: Mode) -> Self {
        Self {
            turns,
            lanes,
            perf,
            mode,
        }
    }

    /// The id of the measurement holding the lock, if its record can be read.
    fn holder_id(&self) -> Option<String> {
        self.perf.record.as_ref().map(|r| r.owner.id.clone())
    }

    /// What keeps job `me`, which `owner` describes, from starting.
    fn job_wait(&self, owner: &Owner, me: Waiter<'_>) -> Option<Wait> {
        // Jobs go past a measurement that has lapsed.
        if !matches!(self.perf.state, PerfState::Free | PerfState::Lapsed) {
            return Some(Wait {
                waits_for: WaitsFor::PerfLock,
                on: self.holder_id(),
                jobs_ahead: self.turns.jobs_ahead(owner, me),
            });
        }
        let limit = |lane| self.lanes.of(lane).limit;
        let Look::Wait(why) = look(owner, me, self.turns, limit) else {
            return None;
        };
        let jobs_ahead = why.ahead();
        let (waits_for, on) = match why {
            Waiting::Behind { id, .. } => (WaitsFor::Jobs, Some(id)),
            Waiting::CardHeld { id, .. } => (WaitsFor::CardHeld, Some(id)),
            Waiting::CardAwaited { id, .. } => (WaitsFor::CardAwaited, Some(id)),
            Waiting::Full { .. } => (WaitsFor::Place, None),
        };
        Some(Wait {
            waits_for,
            on,
            jobs_ahead,
        })
    }

    /// What keeps a new job, which `owner` describes, from starting.
    fn new_job_wait(&self, owner: &Owner) -> Option<Wait> {
        if owner.gpu.is_some() && refused_in(self.mode) {
            return Some(Wait {
                waits_for: WaitsFor::NormalMode,
                on: None,
                jobs_ahead: 0,
            });
        }
        self.job_wait(owner, self.turns.myself(owner, None))
    }

    /// What keeps waiting measurement `me` from taking the lock.
    fn measurement_wait(&self, me: Waiter<'_>) -> Option<Wait> {
        let (waits_for, on) = if let Some(ahead) = self.turns.measurement_ahead(me) {
            (WaitsFor::Measurement, Some(ahead.id.clone()))
        } else if self.perf.state != PerfState::Free {
            (WaitsFor::PerfLock, self.holder_id())
        } else {
            let last = self.turns.last_job_first(me)?;
            (WaitsFor::Jobs, Some(last.id.clone()))
        };
        Some(Wait {
            waits_for,
            on,
            jobs_ahead: self.turns.jobs_first(me).len(),
        })
    }
}

/// A new job of each kind, by the one `newcomer` describes, whose size does
/// not matter.
fn new_jobs(standing: &Standing<'_>, newcomer: &Owner) -> NewJobs {
    let new_job = |size, gpu| {
        let owner = Owner {
            size: Some(size),
            gpu,
            ..newcomer.clone()
        };
        NewJob::from(standing.new_job_wait(&owner))
    };
    NewJobs {
        small: new_job(Size::Small, None),
        medium: new_job(Size::Medium, None),
        large: new_job(Size::Large, None),
        gpu: new_job(Size::Small, Some(Gpu::Every)),
    }
}

/// The live tickets as entries, in the order they stand in, each with what it
/// waits for.
fn queue_entries(
    standing: &Standing<'_>,
    wall: Option<Watched>,
    caller: &FairnessKey,
) -> Vec<QueueEntry> {
    let entry = |(position, t): (usize, &TicketView)| {
        let owner = t.record.as_ref().map(|r| &r.owner);
        let is_job = t.kind == WaiterKind::Job;
        let wait = t.waiter().zip(owner).and_then(|(me, owner)| {
            if is_job {
                standing.job_wait(owner, me)
            } else {
                standing.measurement_wait(me)
            }
        });
        QueueEntry {
            id: t.id.clone(),
            position,
            kind: t.kind,
            yours: is_of(owner, caller),
            stalled: t.stalled(wall),
            waits_for: wait.as_ref().map(|w| w.waits_for),
            jobs_ahead: wait.as_ref().map_or(0, |w| w.jobs_ahead),
            waiting_on: match wait {
                Some(wait) => wait.on,
                // Nothing is known of what it waits for.
                None if owner.is_none() => standing.holder_id(),
                None => None,
            },
            size: owner.filter(|_| is_job).and_then(Owner::job_size),
            priority: owner.and_then(|owner| {
                if is_job {
                    job_priority(owner)
                } else {
                    Some(owner.priority())
                }
            }),
            effective_priority: standing.turns.effective_priority(t),
            since: t.record.as_ref().map(|r| r.since),
            record: owner.cloned(),
        }
    };
    (1..).zip(standing.turns.in_order()).map(entry).collect()
}

/// Every card, then each one a running job or one in the `queue` names.
/// `newcomer` describes a job of the caller's session.
fn card_views(standing: &Standing<'_>, queue: &[QueueEntry], newcomer: &Owner) -> Vec<CardView> {
    let turns = standing.turns;
    let waiters: Vec<(&QueueEntry, &Gpu)> = queue
        .iter()
        .filter(|entry| entry.kind == WaiterKind::Job)
        .filter_map(|entry| Some((entry, entry.record.as_ref()?.gpu.as_ref()?)))
        .collect();
    let running = turns.jobs.iter().filter(|j| j.state != JobState::Ended);
    let mut cards: Vec<&CardName> = running
        .filter_map(JobView::gpu)
        .chain(waiters.iter().map(|(_, gpu)| *gpu))
        .filter_map(|gpu| match gpu {
            Gpu::Every => None,
            Gpu::Card(name) => Some(name),
        })
        .collect();
    cards.sort_unstable();
    cards.dedup();

    let view = |card: Option<&CardName>| {
        let gpu = Gpu::from(card.cloned());
        let asking = Owner {
            size: Some(Size::Small),
            gpu: Some(gpu.clone()),
            ..newcomer.clone()
        };
        CardView {
            card: card.cloned(),
            starts_now: standing.new_job_wait(&asking).is_none(),
            held_by: turns
                .holding(&gpu)
                .map(|j| CardHolder {
                    id: j.id.clone(),
                    since: j.owner.as_ref().and_then(|owner| owner.admitted),
                })
                .collect(),
            waiting: waiters
                .iter()
                .filter(|(_, wanted)| wanted.conflicts_with(&gpu))
                .map(|(entry, _)| entry.id.clone())
                .collect(),
        }
    };
    std::iter::once(None)
        .chain(cards.into_iter().map(Some))
        .map(view)
        .collect()
}

/// The priority of the job `owner` describes; `None` for a nested one, which
/// has none of its own.
fn job_priority(owner: &Owner) -> Option<Priority> {
    owner.job_size().map(|_| owner.priority())
}
