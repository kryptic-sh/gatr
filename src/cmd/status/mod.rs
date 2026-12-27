//! `gatr status`: whether a new job would start now, the mode, the measurement
//! lock, the lanes, the graphics cards, the disk, the running jobs and the queue
//! of waiters. [`Report`] is what `--json` prints, and `text.rs` draws it for a
//! reader who may know nothing of `gatr`. It changes nothing.
//!
//! What a job would wait for is decided by [`look`], as its admission is, and
//! what one started here would be part of by [`Enclosing`], as `gatr job` does.
//! Whether its disk holds it back is decided by [`may_hold`], as there: for a new
//! job by the disk as it is now, and for a waiting one, which goes by its own
//! looks, by whether it has said that it is held (`held_until` on its
//! ticket).
//!
//! It takes no lock, so what it reads can change meanwhile. The queue is read
//! first: who leaves it is found in what is read after it.

mod text;

use std::io::{self, Write};
use std::thread;
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::enclosing::{Enclosing, Outer};
use super::{Status, paths};
use crate::budget::{self, Look, Machine, Waiting, look, read_limit_quietly};
use crate::disk::{self, Directory, Watch};
use crate::exit;
use crate::gate::{JobState, JobView, gate_held, holder, refused_in, scan_jobs_quietly};
use crate::gpu::{CardName, Gpu};
use crate::hold::{DiskLimit, may_hold};
use crate::identity;
use crate::limit::cpu_count_outside;
use crate::log::log;
use crate::mode::{Mode, read_mode};
use crate::queue::{TicketView, WaiterKind, Watched, scan_queue_quietly};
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
    /// `None` when it cannot be read.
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
    /// The running jobs whose entry cannot be read: each counts in `running` as
    /// many times as the limit, and so fills the lane.
    unreadable: usize,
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
    /// Nothing starts it here: a GPU job, inside a job that is not known to
    /// hold the card.
    OuterGpu,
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
    /// Its disk, which is busy.
    Disk,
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

/// The job or measurement that `gatr status` runs in, and a new job would.
#[derive(Serialize)]
struct Inside {
    kind: WaiterKind,
    id: String,
    /// This process has left the job: a new one is nested in it, takes no place
    /// and waits only for measurements. Else a new one is part of it, and waits
    /// for nothing.
    left: bool,
}

impl Inside {
    fn of(enclosing: &Enclosing) -> Option<Self> {
        let (kind, id, left) = match (&enclosing.part_of, &enclosing.job) {
            (Some(Outer::Job(id)), _) => (WaiterKind::Job, id, false),
            (Some(Outer::Measurement(id)), _) => (WaiterKind::Measurement, id, false),
            (None, Some(job)) => (WaiterKind::Job, &job.id, true),
            (None, None) => return None,
        };
        Some(Self {
            kind,
            id: id.clone(),
            left,
        })
    }
}

/// A new job of each kind, started where `gatr status` runs.
#[derive(Serialize)]
struct NewJobs {
    /// `None` outside any job and measurement.
    inside: Option<Inside>,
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
    /// What it would wait for; `None` when it starts.
    waits_for: Option<WaitsFor>,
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
    /// Until when its disk holds it back at most (Unix seconds); `None` unless
    /// it waits for that.
    held_until: Option<u64>,
    record: Option<Owner>,
}

/// The disk of the directory that `gatr status` runs in.
#[derive(Serialize)]
struct DiskView {
    /// The mean time a read or write took; `None` when none finished, or not
    /// measured.
    latency_ms: Option<f64>,
    /// The requests in flight, a mean; `None` when not measured, as always on
    /// macOS.
    requests_in_flight: Option<f64>,
    /// What this user may still write; `None` when not known.
    free_bytes: Option<u64>,
    /// Of the whole filesystem; `None` when not known.
    size_bytes: Option<u64>,
    /// Whether little space is left ([`disk::is_low`]); `None` when not known.
    low: Option<bool>,
    /// The directory whose disk is busy for a new job, which can be another than
    /// that of the figures; `None` when none is. Whatever the limit is.
    busy: Option<Directory>,
    /// Whether a busy disk holds jobs back.
    limit: DiskLimit,
    /// As for [`LaneView::damaged`].
    damaged: bool,
    /// Whether the load is measured, though no request may have finished. For the
    /// text alone.
    #[serde(skip)]
    measured: bool,
    /// Whether the load is measured but holds no job back, whatever the limit
    /// ([`Watch::only_shows_here`]). For the text alone.
    #[serde(skip)]
    only_shown: bool,
}

/// The disk as `watch` just saw it, and the directory whose disk is `busy` for a
/// new job. A damaged limit file is logged.
fn disk_view(paths: &Paths, watch: &Watch, busy: Option<Directory>) -> DiskView {
    let read = watch.here();
    let (limit, warning) = DiskLimit::read_quietly(paths);
    if let Some(warning) = &warning {
        log!("{warning}");
    }
    DiskView {
        latency_ms: read.load.and_then(|load| load.latency_ms),
        requests_in_flight: read.load.and_then(|load| load.requests_in_flight),
        free_bytes: read.space.map(|space| space.free_bytes),
        size_bytes: read.space.map(|space| space.size_bytes),
        low: read.space.map(disk::is_low),
        busy,
        limit,
        damaged: warning.is_some(),
        measured: read.load.is_some(),
        only_shown: watch.only_shows_here(),
    }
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
    disk: DiskView,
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
    // Before the rest, which is then as fresh as it can be: it takes far less
    // time than passes between the two looks at the disk.
    let mut watch = Watch::new();
    let busy = watch.look().map(|busy| busy.directory);
    let disk = disk_view(paths, &watch, busy);
    let mode = read_mode(paths);
    let machine = Machine::with_cpus(cpu_count_outside(paths));
    // In this order: see the module doc.
    let mut tickets = settled(
        || scan_queue_quietly(paths, false),
        |t| t.live && t.record.is_none(),
    )
    .map_err(|e| fail(&format!("cannot read {}", paths.queue.display()), e))?;
    let perf = perf_view(paths)?;
    let views = settled(
        || scan_jobs_quietly(paths, false),
        |j| j.state != JobState::Ended && j.owner.is_none(),
    )
    .map_err(|e| fail(&format!("cannot read {}", paths.jobs.display()), e))?;
    // Those that got what they waited for since, or have yet to give their
    // ticket back.
    tickets.retain(|t| {
        let holds = perf.record.as_ref().is_some_and(|r| r.owner.id == t.id);
        !holds && !views.iter().any(|j| j.id == t.id)
    });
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
    let enclosing = Enclosing::find(paths);
    let disks = Disks {
        limit: disk.limit,
        busy: busy.is_some(),
    };
    let standing = Standing::new(&turns, &lanes, &perf, mode, disks);
    let queue = queue_entries(&standing, wall, &caller);
    // A new job has watched nobody: on its first look, nobody has stalled.
    turns.judge_by(None);
    let standing = Standing::new(&turns, &lanes, &perf, mode, disks);
    let new_job = new_jobs(&standing, &enclosing, &newcomer);
    let gpu = card_views(&standing, &enclosing, &queue, &newcomer);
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
        disk,
        jobs,
        queue,
    })
}

/// How often [`settled`] looks, and how long it waits in between: far longer
/// than it takes to write a record.
const LOOKS: u32 = 5;
const LOOK_AGAIN: Duration = Duration::from_millis(10);

/// What `look` finds, looked at again for a moment while any of it is
/// `unwritten`: an entry or a ticket is there an instant before its record. One
/// that stays so is damaged. What the last look would log is logged.
fn settled<T>(
    mut look: impl FnMut() -> io::Result<(Vec<T>, Vec<String>)>,
    unwritten: impl Fn(&T) -> bool,
) -> io::Result<Vec<T>> {
    let mut found = look()?;
    for _ in 1..LOOKS {
        if !found.0.iter().any(&unwritten) {
            break;
        }
        thread::sleep(LOOK_AGAIN);
        found = look()?;
    }
    let (views, said) = found;
    for line in said {
        log!("{line}");
    }
    Ok(views)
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
        unreadable: jobs
            .iter()
            .filter(|j| j.state != JobState::Ended && j.owner.is_none())
            .count(),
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
    disks: Disks,
}

/// What can hold a job back by its disk.
#[derive(Clone, Copy)]
struct Disks {
    limit: DiskLimit,
    /// Whether one that a new job started here works on is busy now.
    busy: bool,
}

impl<'a> Standing<'a> {
    fn new(
        turns: &'a Turns,
        lanes: &'a Lanes,
        perf: &'a PerfView,
        mode: Mode,
        disks: Disks,
    ) -> Self {
        Self {
            turns,
            lanes,
            perf,
            mode,
            disks,
        }
    }

    /// The id of the measurement holding the lock, if its record can be read.
    fn holder_id(&self) -> Option<String> {
        self.perf.record.as_ref().map(|r| r.owner.id.clone())
    }

    /// What keeps job `me`, which `owner` describes, from starting, where
    /// `disk_busy` says whether its disk does if it may.
    fn job_wait(&self, owner: &Owner, me: Waiter<'_>, disk_busy: bool) -> Option<Wait> {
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
            let held =
                disk_busy && self.disks.limit == DiskLimit::On && may_hold(owner, me, self.turns);
            return held.then_some(Wait {
                waits_for: WaitsFor::Disk,
                on: None,
                jobs_ahead: 0,
            });
        };
        let jobs_ahead = why.ahead();
        let (waits_for, on) = match why {
            Waiting::Behind { id, .. } => (WaitsFor::Jobs, Some(id)),
            Waiting::CardHeld { id, .. } => (WaitsFor::CardHeld, Some(id)),
            Waiting::CardAwaited { id, .. } => (WaitsFor::CardAwaited, Some(id)),
            Waiting::Full { .. } => (WaitsFor::Place, None),
            // `look` leaves the disk to its caller.
            Waiting::DiskBusy { .. } => (WaitsFor::Disk, None),
        };
        Some(Wait {
            waits_for,
            on,
            jobs_ahead,
        })
    }

    /// What keeps a new job, which `owner` describes, from starting in what is
    /// `enclosing` it.
    fn new_job_wait(&self, enclosing: &Enclosing, owner: &Owner) -> Option<Wait> {
        let refused = |waits_for, on| {
            Some(Wait {
                waits_for,
                on,
                jobs_ahead: 0,
            })
        };
        let outer = owner.gpu.as_ref().and_then(|g| enclosing.without_gpu(g));
        if let Some(outer) = outer {
            return refused(WaitsFor::OuterGpu, Some(outer.id.clone()));
        }
        if enclosing.part_of.is_some() {
            return None;
        }
        if let Some(parent) = &enclosing.job {
            let nested = Owner {
                size: None,
                nested_in: Some(parent.id.clone()),
                ..owner.clone()
            };
            return self.job_wait(&nested, self.turns.myself(&nested, None), self.disks.busy);
        }
        if owner.gpu.is_some() && refused_in(self.mode) {
            return refused(WaitsFor::NormalMode, None);
        }
        self.job_wait(owner, self.turns.myself(owner, None), self.disks.busy)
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

/// A new job of each kind in what is `enclosing` it, by the one `newcomer`
/// describes, whose size does not matter.
fn new_jobs(standing: &Standing<'_>, enclosing: &Enclosing, newcomer: &Owner) -> NewJobs {
    let new_job = |size, gpu| {
        let owner = Owner {
            size: Some(size),
            gpu,
            ..newcomer.clone()
        };
        NewJob::from(standing.new_job_wait(enclosing, &owner))
    };
    NewJobs {
        inside: Inside::of(enclosing),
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
        let held_until = t.record.as_ref().and_then(|r| r.held_until);
        let wait = t.waiter().zip(owner).and_then(|(me, owner)| {
            if is_job {
                standing.job_wait(owner, me, held_until.is_some())
            } else {
                standing.measurement_wait(me)
            }
        });
        let waits_for = wait.as_ref().map(|w| w.waits_for);
        QueueEntry {
            id: t.id.clone(),
            position,
            kind: t.kind,
            yours: is_of(owner, caller),
            stalled: t.stalled(wall),
            waits_for,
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
            held_until: held_until.filter(|_| waits_for == Some(WaitsFor::Disk)),
            record: owner.cloned(),
        }
    };
    (1..).zip(standing.turns.in_order()).map(entry).collect()
}

/// Every card, then each one a running job or one in the `queue` names.
/// `newcomer` describes a job of the caller's session, started in what is
/// `enclosing` it.
fn card_views(
    standing: &Standing<'_>,
    enclosing: &Enclosing,
    queue: &[QueueEntry],
    newcomer: &Owner,
) -> Vec<CardView> {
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
        let wait = standing.new_job_wait(enclosing, &asking);
        CardView {
            card: card.cloned(),
            starts_now: wait.is_none(),
            waits_for: wait.map(|w| w.waits_for),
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    /// What [`settled`] finds in `written`, whether a record is there on each
    /// look, and how many looks it took.
    fn settle(written: impl Fn(u32) -> bool) -> (Vec<bool>, u32) {
        let looks = Cell::new(0);
        let look = || {
            looks.set(looks.get() + 1);
            Ok((vec![true, written(looks.get())], Vec::new()))
        };
        (settled(look, |written| !written).unwrap(), looks.get())
    }

    #[test]
    fn a_record_being_written_is_waited_for_and_a_damaged_one_only_for_a_moment() {
        assert_eq!(settle(|_| true), (vec![true, true], 1));
        assert_eq!(settle(|look| look == 3), (vec![true, true], 3));
        assert_eq!(settle(|_| false), (vec![true, false], LOOKS));
    }
}
