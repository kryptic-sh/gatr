//! `gatr status`: the mode, the measurement lock, the running jobs and the
//! queue of waiters, for people or (`--json`) for agents and scripts. It
//! changes nothing.

use std::io::{self, Write};
use std::time::SystemTime;

use serde::Serialize;

use super::{Status, paths};
use crate::exit;
use crate::gate::{JobState, gate_held, holder, scan_jobs};
use crate::log::log;
use crate::mode::{Mode, read_mode};
use crate::queue::{TicketView, WaiterKind, Watched, ahead_of, scan_queue};
use crate::state::{Owner, PerfRecord, sanitize};
use crate::time;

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
    /// `None` while the job registers.
    record: Option<Owner>,
}

/// A waiter, in queue order.
#[derive(Serialize)]
struct QueueEntry {
    id: String,
    kind: WaiterKind,
    /// Its waiter has stopped looking: it holds nobody back until it looks
    /// again.
    stalled: bool,
    /// The id of the measurement it waits for: the measurement queued just
    /// before it that holds it back (measurements only), else the one
    /// holding the lock. `None` when the lock is free or its holder has no
    /// record.
    waiting_on: Option<String>,
    /// When it started waiting (Unix seconds).
    since: Option<u64>,
    record: Option<Owner>,
}

#[derive(Serialize)]
struct Report {
    mode: Mode,
    perf: PerfView,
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
    let jobs = scan_jobs(&paths, false)
        .map_err(|e| fail(format!("cannot read {}", paths.jobs.display()), e))?
        .into_iter()
        .map(|view| JobEntry {
            id: view.id,
            state: match view.state {
                JobState::Running => EntryState::Running,
                JobState::Ended => EntryState::Stale,
                JobState::Unknown => EntryState::Unknown,
            },
            record: view.owner,
        })
        .collect();
    let tickets = scan_queue(&paths, false)
        .map_err(|e| fail(format!("cannot read {}", paths.queue.display()), e))?;
    let holder_id = perf.record.as_ref().map(|r| r.owner.id.clone());
    // Judged by the wall clock, for display: a one-shot look has watched
    // nothing, so a waiter can show stalled after a suspend before it has
    // looked again, though no measurement would pass it then.
    let wall = Some(Watched::wall_clock(SystemTime::now()));
    let queue = queue_entries(tickets, holder_id, wall);
    let report = Report {
        mode: read_mode(&paths),
        perf,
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

/// The live tickets as entries, each with what it waits on: a job on the
/// holder, a measurement on the measurement queued before it that holds it
/// back ([`ahead_of`]), else the holder.
fn queue_entries(
    tickets: Vec<TicketView>,
    holder_id: Option<String>,
    wall: Option<Watched>,
) -> Vec<QueueEntry> {
    let waiting_on: Vec<_> = tickets
        .iter()
        .map(|t| match (t.kind, &t.record) {
            (WaiterKind::Measurement, Some(r)) => {
                ahead_of(&tickets, &r.key(), wall).map(|a| a.id.clone())
            }
            _ => None,
        })
        .collect();
    tickets
        .into_iter()
        .zip(waiting_on)
        .filter(|(t, _)| t.live)
        .map(|(t, ahead)| QueueEntry {
            kind: t.kind,
            stalled: t.stalled(wall),
            waiting_on: ahead.or_else(|| holder_id.clone()),
            id: t.id,
            since: t.record.as_ref().map(|r| r.since),
            record: t.record.map(|r| r.owner),
        })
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
                "  since {}, {}, pid {}\n",
                time::iso8601(r.owner.started),
                r.held_until(),
                r.owner.pid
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
                    "    since {}, pid {}\n",
                    time::iso8601(owner.started),
                    owner.pid
                ));
                s.push_str(&format!("    $ {}\n", owner.command_line()));
            }
            None => s.push_str(&format!("  - {} (registering){tag}\n", sanitize(&job.id))),
        }
    }
    s.push_str(&format!("queue: {} waiting\n", report.queue.len()));
    let held = perf.state != PerfState::Free;
    for waiter in &report.queue {
        let kind = match waiter.kind {
            WaiterKind::Job => "job",
            WaiterKind::Measurement => "measurement",
        };
        let tag = if waiter.stalled {
            " [STALLED: it stopped looking; it holds nobody back]"
        } else {
            ""
        };
        let on = match &waiter.waiting_on {
            Some(id) => format!("waiting on {}", sanitize(id)),
            None if held => "waiting on the perf lock".to_owned(),
            None => "next".to_owned(),
        };
        match (&waiter.record, waiter.since) {
            (Some(owner), Some(since)) => {
                s.push_str(&format!("  - {kind}: {}{tag}\n", owner.describe()));
                s.push_str(&format!(
                    "    since {}, {on}, pid {}\n",
                    time::iso8601(since),
                    owner.pid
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
