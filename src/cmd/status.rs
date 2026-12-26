//! `gatr status`: the mode, the measurement lock, the lanes, the running jobs
//! and the queue of waiters, for people or (`--json`) for agents and
//! scripts. It changes nothing.

use std::io::{self, Write};
use std::time::SystemTime;

use serde::Serialize;

use super::{Status, paths};
use crate::budget::{self, Machine, read_limit_quietly};
use crate::exit;
use crate::gate::{JobState, JobView, gate_held, holder, scan_jobs};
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
    /// holding the lock, else the last job of its lane that goes before it.
    /// `None` when there is none of these (a medium or large job then waits
    /// for a place in its lane), or the holder has no record.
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
            of_its_kind.or(holder).or_else(|| {
                let job = match t.kind {
                    WaiterKind::Measurement => turns.last_job_first(me),
                    WaiterKind::Job => turns.job_ahead(&record.owner, me),
                };
                job.map(|t| t.id.as_str())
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
                    "    since {}, pid {}{}{}\n",
                    time::iso8601(owner.started),
                    owner.pid,
                    size_said(job.size),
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
                    "    since {}, {on}, pid {}{}{}\n",
                    time::iso8601(since),
                    owner.pid,
                    size_said(waiter.size),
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

/// `, medium` for a job of that size, else nothing.
fn size_said(size: Option<Size>) -> String {
    size.map_or_else(String::new, |size| format!(", {size}"))
}
