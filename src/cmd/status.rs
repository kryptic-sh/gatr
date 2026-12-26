//! `gatr status`: the mode, the measurement lock, the lanes, the running jobs,
//! the graphics cards and the queue of waiters, for people or (`--json`) for
//! agents and scripts. It changes nothing.

use std::io::{self, Write};
use std::time::SystemTime;

use serde::Serialize;

use super::{Status, paths};
use crate::budget::{self, Machine, read_limit_quietly};
use crate::exit;
use crate::gate::{JobState, JobView, gate_held, holder, scan_jobs};
use crate::gpu::{CardName, Gpu};
use crate::identity;
use crate::limit::cpu_count_outside;
use crate::log::log;
use crate::mode::{Mode, read_mode};
use crate::queue::{TicketView, WaiterKind, Watched, scan_queue};
use crate::rank::Priority;
use crate::size::{Lane, Size};
use crate::state::{Owner, Paths, PerfRecord, sanitize};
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
    kind: WaiterKind,
    /// Its waiter has stopped looking: it holds nobody back until it looks
    /// again.
    stalled: bool,
    /// The id of what it waits for. A measurement: the last of the
    /// measurements that go before it, else the measurement holding the lock,
    /// else the last of the jobs that go before it. A job: the measurement
    /// holding the lock, else the last job of its lane that goes before it, else
    /// the running job that holds a graphics card it takes, else the last job
    /// that goes before it for that card. `None` when there is none of these (a
    /// medium or large job then waits for a place in its lane), or the holder
    /// has no record.
    waiting_on: Option<String>,
    /// A job's size; `None` for a measurement or a nested job.
    size: Option<Size>,
    /// The priority it was given; `None` for a nested job, or without a
    /// record.
    priority: Option<Priority>,
    /// When it started waiting (Unix seconds).
    since: Option<u64>,
    record: Option<Owner>,
}

#[derive(Serialize)]
struct Report {
    mode: Mode,
    perf: PerfView,
    lanes: Lanes,
    /// Every card first, then each card that a job has named.
    gpu: Vec<CardView>,
    jobs: Vec<JobEntry>,
    queue: Vec<QueueEntry>,
}

pub fn status(json: bool) -> Result<Status, Status> {
    let paths = paths()?;
    let fail = |what: String, err: io::Error| -> Status {
        log!("{what}: {err}");
        exit::USAGE.into()
    };
    let held =
        gate_held(&paths).map_err(|e| fail(format!("cannot try {}", paths.gate.display()), e))?;
    let perf = if held {
        let holder = holder(&paths);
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
        PerfView {
            state,
            deadline: Some(holder.deadline),
            record: holder.record,
        }
    } else {
        PerfView {
            state: PerfState::Free,
            deadline: None,
            record: None,
        }
    };
    let mode = read_mode(&paths);
    let views = scan_jobs(&paths, false)
        .map_err(|e| fail(format!("cannot read {}", paths.jobs.display()), e))?;
    let machine = Machine::with_cpus(cpu_count_outside(&paths));
    let lanes = Lanes {
        medium: lane_view(&paths, Lane::Medium, mode, machine, &views),
        large: lane_view(&paths, Lane::Large, mode, machine, &views),
    };
    let tickets = scan_queue(&paths, false)
        .map_err(|e| fail(format!("cannot read {}", paths.queue.display()), e))?;
    let holder_id = perf.record.as_ref().map(|r| r.owner.id.clone());
    // Judged by the wall clock, for display: a one-shot look has watched
    // nothing, so a waiter can show stalled after a suspend before it has
    // looked again, though no measurement would pass it then.
    let wall = Some(Watched::wall_clock(SystemTime::now()));
    let (turns, warning) = Turns::of(&paths, tickets, views, wall);
    if let Some(warning) = warning {
        log!("{warning}");
    }
    let queue = queue_entries(&turns, holder_id.as_deref(), wall);
    let jobs_start =
        mode == Mode::Normal && matches!(perf.state, PerfState::Free | PerfState::Lapsed);
    let gpu = card_views(&turns, jobs_start);
    let jobs = turns
        .jobs
        .into_iter()
        .map(|view| JobEntry {
            id: view.id,
            state: match view.state {
                JobState::Running => EntryState::Running,
                JobState::Ended => EntryState::Stale,
                JobState::Unknown => EntryState::Unknown,
            },
            size: view.owner.as_ref().and_then(Owner::job_size),
            priority: view.owner.as_ref().and_then(job_priority),
            record: view.owner,
        })
        .collect();
    let report = Report {
        mode,
        perf,
        lanes,
        gpu,
        jobs,
        queue,
    };
    let text = if json {
        let mut text = serde_json::to_string_pretty(&report)
            .map_err(|e| fail("cannot encode the status".to_owned(), io::Error::other(e)))?;
        text.push('\n');
        text
    } else {
        human(&report)
    };
    let mut out = io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|e| fail("cannot write the status".to_owned(), e))?;
    Ok(0)
}

/// `lane` under `mode`, with `jobs` registered. A damaged limit file is
/// logged.
fn lane_view(
    paths: &Paths,
    lane: Lane,
    mode: Mode,
    machine: Machine,
    jobs: &[JobView],
) -> LaneView {
    let (set, warning) = read_limit_quietly(paths, lane);
    if let Some(warning) = &warning {
        log!("{warning}");
    }
    let limit = machine.limit(lane, set, mode);
    let running = budget::running(jobs, lane, limit);
    LaneView {
        limit,
        set,
        running,
        over: running > u64::from(limit),
        damaged: warning.is_some(),
    }
}

/// The live tickets as entries, each with what it waits on (see
/// [`QueueEntry::waiting_on`]).
fn queue_entries(turns: &Turns, holder: Option<&str>, wall: Option<Watched>) -> Vec<QueueEntry> {
    let entry = |t: &TicketView| {
        let ahead = t.waiter().zip(t.record.as_ref()).and_then(|(me, record)| {
            let of_its_kind = match t.kind {
                WaiterKind::Measurement => turns.measurement_ahead(me).map(|t| t.id.as_str()),
                WaiterKind::Job => None,
            };
            of_its_kind.or(holder).or_else(|| match t.kind {
                WaiterKind::Measurement => turns.last_job_first(me).map(|t| t.id.as_str()),
                WaiterKind::Job => turns.obstacle(&record.owner, me).map(|o| o.id()),
            })
        });
        let owner = t.record.as_ref().map(|r| &r.owner);
        let is_job = t.kind == WaiterKind::Job;
        QueueEntry {
            id: t.id.clone(),
            kind: t.kind,
            stalled: t.stalled(wall),
            waiting_on: ahead.or(holder).map(str::to_owned),
            size: owner.filter(|_| is_job).and_then(Owner::job_size),
            priority: owner.and_then(|owner| {
                if is_job {
                    job_priority(owner)
                } else {
                    Some(owner.priority())
                }
            }),
            since: t.record.as_ref().map(|r| r.since),
            record: owner.cloned(),
        }
    };
    turns.in_order().into_iter().map(entry).collect()
}

/// Every card, then each one a running or waiting job names. `jobs_start` says
/// whether GPU jobs start at all as things are.
fn card_views(turns: &Turns, jobs_start: bool) -> Vec<CardView> {
    let waiters: Vec<(&TicketView, &Gpu)> = turns
        .in_order()
        .into_iter()
        .filter(|t| t.kind == WaiterKind::Job)
        .filter_map(|t| Some((t, t.record.as_ref()?.owner.gpu.as_ref()?)))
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

    let asking = Owner {
        size: Some(Size::Small),
        ..identity::owner(String::new(), String::new(), None, &[])
    };
    let view = |card: Option<&CardName>| {
        let gpu = Gpu::from(card.cloned());
        let asking = Owner {
            gpu: Some(gpu.clone()),
            ..asking.clone()
        };
        let me = turns.myself(&asking, None);
        CardView {
            card: card.cloned(),
            starts_now: jobs_start && turns.obstacle(&asking, me).is_none(),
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
                .map(|(t, _)| t.id.clone())
                .collect(),
        }
    };
    std::iter::once(None)
        .chain(cards.into_iter().map(Some))
        .map(view)
        .collect()
}

/// The report for people.
fn human(report: &Report) -> String {
    let mut s = format!("mode: {}\n", report.mode);
    let perf = &report.perf;
    // Set whenever the lock is held.
    let deadline = perf.deadline.map(time::iso8601).unwrap_or_default();
    match (&perf.record, perf.state) {
        (_, PerfState::Free) => s.push_str("perf: free\n"),
        (Some(r), state) => {
            let tag = match state {
                PerfState::Lapsed => format!(" [LAPSED: jobs go ahead since {deadline}]"),
                PerfState::Released => " [released: its holder is letting go]".to_owned(),
                _ => String::new(),
            };
            s.push_str(&format!("perf: held by {}{tag}\n", r.owner.describe()));
            s.push_str(&format!(
                "  since {}, {}, pid {}{}\n",
                time::iso8601(r.owner.started),
                r.held_until(),
                r.owner.pid,
                priority_said(Some(r.owner.priority()), &r.owner)
            ));
            s.push_str(&format!("  $ {}\n", r.owner.command_line()));
        }
        (None, PerfState::Lapsed) => s.push_str(&format!(
            "perf: held, with no readable record [LAPSED: jobs go ahead since {deadline}]\n"
        )),
        (None, PerfState::OwnerUnknown) => s.push_str(&format!(
            "perf: held, owner unknown (its record cannot be read); jobs go ahead after {deadline}\n"
        )),
        (None, _) => s.push_str(&format!(
            "perf: being taken (no record yet); jobs go ahead after {deadline}\n"
        )),
    }
    let stale = report
        .jobs
        .iter()
        .filter(|j| j.state == EntryState::Stale)
        .count();
    s.push_str(&format!(
        "jobs: {} running, {stale} stale\n",
        report.jobs.len() - stale
    ));
    for (lane, view) in [
        (Lane::Medium, &report.lanes.medium),
        (Lane::Large, &report.lanes.large),
    ] {
        s.push_str(&lane_line(lane, view, report.mode));
    }
    for view in &report.gpu {
        s.push_str(&card_line(view, report.mode));
    }
    for job in &report.jobs {
        let tag = match job.state {
            EntryState::Running => "",
            EntryState::Stale => " [STALE: it ended without removing its entry]",
            EntryState::Unknown => " [UNKNOWN: its lock cannot be tried]",
        };
        match &job.record {
            Some(owner) => {
                s.push_str(&format!("  - {}{tag}\n", owner.describe()));
                s.push_str(&format!(
                    "    since {}, pid {}{}{}{}\n",
                    time::iso8601(owner.started),
                    owner.pid,
                    size_said(job.size),
                    gpu_said(owner),
                    priority_said(job.priority, owner)
                ));
                s.push_str(&format!("    $ {}\n", owner.command_line()));
            }
            None => s.push_str(&format!("  - {} (registering){tag}\n", sanitize(&job.id))),
        }
    }
    s.push_str(&format!("queue: {} waiting\n", report.queue.len()));
    let held = perf.state != PerfState::Free;
    for waiter in &report.queue {
        let kind = waiter.kind.name();
        let tag = if waiter.stalled {
            " [STALLED: it stopped looking; it holds nobody back]"
        } else {
            ""
        };
        let on = match &waiter.waiting_on {
            Some(id) => format!("waiting on {}", sanitize(id)),
            None if held => "waiting on the perf lock".to_owned(),
            None => waiter.size.and_then(Size::lane).map_or_else(
                || "next".to_owned(),
                |lane| format!("waiting for a place in the {lane} lane"),
            ),
        };
        match (&waiter.record, waiter.since) {
            (Some(owner), Some(since)) => {
                s.push_str(&format!("  - {kind}: {}{tag}\n", owner.describe()));
                s.push_str(&format!(
                    "    since {}, {on}, pid {}{}{}{}\n",
                    time::iso8601(since),
                    owner.pid,
                    size_said(waiter.size),
                    gpu_said(owner),
                    priority_said(waiter.priority, owner)
                ));
                s.push_str(&format!("    $ {}\n", owner.command_line()));
            }
            _ => s.push_str(&format!(
                "  - {kind}: {} (queuing), {on}{tag}\n",
                sanitize(&waiter.id)
            )),
        }
    }
    s
}

/// `medium: 2 of 7 running`, where the limit comes from when it is not simply
/// the one set, and what is wrong with it.
fn lane_line(lane: Lane, view: &LaneView, mode: Mode) -> String {
    let source = match (mode, view.set) {
        (Mode::LowCompute, Some(set)) if set > view.limit => {
            format!(" (low compute mode; set: {set})")
        }
        (Mode::LowCompute, _) => " (low compute mode)".to_owned(),
        (Mode::Normal, None) => " (default)".to_owned(),
        (Mode::Normal, Some(_)) => String::new(),
    };
    let damaged = if view.damaged {
        " [DAMAGED: its limit file cannot be read as a count; read as the lowest limit]"
    } else {
        ""
    };
    let over = if view.over {
        " [OVER: more run than the limit; none starts until fewer do]"
    } else {
        ""
    };
    format!(
        "{lane}: {} of {} running{source}{damaged}{over}\n",
        view.running, view.limit
    )
}

/// `gpu, every card: a job would wait; held by ID since T; waiting: ID, ID`.
fn card_line(view: &CardView, mode: Mode) -> String {
    let gpu = Gpu::from(view.card.clone());
    let now = match (mode, view.starts_now) {
        (Mode::LowCompute, _) => "refused in low compute mode",
        (Mode::Normal, true) => "a job would start now",
        (Mode::Normal, false) => "a job would wait",
    };
    let list = |what: &str, items: Vec<String>| {
        if items.is_empty() {
            String::new()
        } else {
            format!("; {what} {}", items.join(", "))
        }
    };
    let holders = view.held_by.iter().map(|holder| {
        let since = holder.since.map(time::iso8601);
        let since = since.map_or_else(String::new, |since| format!(" since {since}"));
        format!("{}{since}", sanitize(&holder.id))
    });
    let waiters = view.waiting.iter().map(|id| sanitize(id).into_owned());
    format!(
        "gpu, {gpu}: {now}{}{}\n",
        list("held by", holders.collect()),
        list("waiting:", waiters.collect())
    )
}

/// The priority of the job `owner` describes; `None` for a nested one, which
/// has none of its own.
fn job_priority(owner: &Owner) -> Option<Priority> {
    owner.job_size().map(|_| owner.priority())
}

/// `, high priority` for a job or measurement of that one, which `owner`
/// describes, with who set it if another session did.
fn priority_said(priority: Option<Priority>, owner: &Owner) -> String {
    let Some(priority) = priority else {
        return String::new();
    };
    let by = owner.priority_set_by.as_ref().map(|by| {
        format!(
            " (set by {}, session {}, in {})",
            sanitize(&by.agent),
            sanitize(&by.session),
            sanitize(&by.repo)
        )
    });
    format!(", {priority} priority{}", by.unwrap_or_default())
}

/// `, gpu: card a` for a job that takes that card, else nothing.
fn gpu_said(owner: &Owner) -> String {
    let gpu = owner.gpu.as_ref();
    gpu.map_or_else(String::new, |gpu| format!(", gpu: {gpu}"))
}

/// `, medium` for a job of that size, else nothing.
fn size_said(size: Option<Size>) -> String {
    size.map_or_else(String::new, |size| format!(", {size}"))
}
