//! `gatr status`: the mode, the measurement lock, the running jobs, the job
//! budget, the memory cap and the queue of waiters, for people or (`--json`)
//! for agents and scripts. It changes nothing.

use std::io::{self, Write};
use std::time::SystemTime;

use serde::Serialize;

use super::{Status, paths};
use crate::budget::{self, read_budget_quietly};
use crate::exit;
use crate::gate::{JobState, gate_held, holder, scan_jobs};
use crate::log::log;
use crate::memory::{self, format_reading, format_size, read_cap_quietly};
use crate::mode::{Mode, read_mode};
use crate::queue::{TicketRecord, TicketView, WaiterKind, Watched, ahead_of_kind, scan_queue};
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

/// The job budget, and the slots the running jobs hold.
#[derive(Serialize)]
struct BudgetView {
    /// The budget's job slots; `None` without one.
    slots: Option<u32>,
    /// The slots the running jobs hold.
    in_use: u64,
    /// The running jobs hold more than the budget (it was set or lowered
    /// under them): no job starts until they fit ([`budget::over`]).
    over: bool,
    /// The `budget` file is damaged (or cannot be read): `slots` is what it
    /// reads as, not what anyone set.
    damaged: bool,
}

/// The memory cap for all jobs together.
#[derive(Serialize)]
struct MemoryView {
    /// The cap in bytes; `None` without one.
    cap: Option<u64>,
    /// The bytes the jobs' group uses now, where the system says (Linux,
    /// while its slice runs): tmpfs pages that jobs which have ended left
    /// behind count too, and leave the jobs less.
    in_use: Option<u64>,
    /// The `memory` file is damaged (or cannot be read): no cap applies,
    /// though one was set.
    damaged: bool,
}

/// A waiter, in queue order.
#[derive(Serialize)]
struct QueueEntry {
    id: String,
    kind: WaiterKind,
    /// Its waiter has stopped looking: it holds nobody back until it looks
    /// again.
    stalled: bool,
    /// The id of what it waits for. A measurement: the measurement queued just
    /// before it that holds it back, else the measurement holding the lock,
    /// else, under a job budget, the job queued just before it. A job: the
    /// measurement holding the lock, else, under a job budget, the job queued
    /// just before it. `None` when there is none of these (a job under a
    /// budget then waits for job slots), or the holder has no record.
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
    budget: BudgetView,
    memory: MemoryView,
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
    let views = scan_jobs(&paths, false)
        .map_err(|e| fail(format!("cannot read {}", paths.jobs.display()), e))?;
    let (slots, warning) = read_budget_quietly(&paths);
    if let Some(warning) = &warning {
        log!("{warning}");
    }
    let budget = BudgetView {
        slots,
        in_use: budget::in_use(&views, slots),
        over: slots.is_some_and(|n| budget::over(&views, n)),
        damaged: warning.is_some(),
    };
    let (cap, warning) = read_cap_quietly(&paths);
    if let Some(warning) = &warning {
        log!("{warning}");
    }
    let memory = MemoryView {
        in_use: cap.and_then(|_| memory::in_use(&paths)),
        cap,
        damaged: warning.is_some(),
    };
    let jobs = views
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
    let queue = queue_entries(tickets, holder_id, slots.is_some(), wall);
    let report = Report {
        mode: read_mode(&paths),
        perf,
        jobs,
        budget,
        memory,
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

/// The live tickets as entries, each with what it waits on (see
/// [`QueueEntry::waiting_on`]); `budgeted` says a job budget is set.
fn queue_entries(
    tickets: Vec<TicketView>,
    holder_id: Option<String>,
    budgeted: bool,
    wall: Option<Watched>,
) -> Vec<QueueEntry> {
    let waiting_on: Vec<_> = tickets
        .iter()
        .map(|t| {
            let key = t.record.as_ref().map(TicketRecord::key);
            let ahead = |kind| {
                let ahead = ahead_of_kind(&tickets, kind, key.as_ref()?, wall)?;
                Some(ahead.id.clone())
            };
            let job_ahead = || {
                if budgeted {
                    ahead(WaiterKind::Job)
                } else {
                    None
                }
            };
            match t.kind {
                WaiterKind::Measurement => ahead(WaiterKind::Measurement)
                    .or_else(|| holder_id.clone())
                    .or_else(job_ahead),
                WaiterKind::Job => holder_id.clone().or_else(job_ahead),
            }
        })
        .collect();
    tickets
        .into_iter()
        .zip(waiting_on)
        .filter(|(t, _)| t.live)
        .map(|(t, waiting_on)| QueueEntry {
            kind: t.kind,
            stalled: t.stalled(wall),
            waiting_on,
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
    let budget = &report.budget;
    match budget.slots {
        None => s.push_str("budget: off\n"),
        Some(n) => {
            let damaged = if budget.damaged {
                " [DAMAGED: the budget file cannot be read as a count; read as this]"
            } else {
                ""
            };
            let over = if budget.over {
                " [OVER: the running jobs hold more than the budget; no job starts until they fit]"
            } else {
                ""
            };
            let tag = format!("{damaged}{over}");
            s.push_str(&format!(
                "budget: {} of {n} job slot(s) in use{tag}\n",
                budget.in_use
            ));
        }
    }
    match (report.memory.cap, report.memory.damaged) {
        (Some(cap), _) => s.push_str(&format!(
            "memory cap: {} for all jobs together{}\n",
            format_size(cap),
            report
                .memory
                .in_use
                .map(|n| format!(", {} in use", format_reading(n)))
                .unwrap_or_default()
        )),
        (None, true) => s.push_str(
            "memory cap: none [DAMAGED: the memory file cannot be read as a cap; \
             no cap applies]\n",
        ),
        (None, false) => s.push_str("memory cap: off\n"),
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
                    slots_held(budget, owner),
                    memory_capped(&report.memory, owner)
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
            None if waiter.kind == WaiterKind::Job && budget.slots.is_some() => {
                "waiting for job slots".to_owned()
            }
            None => "next".to_owned(),
        };
        match (&waiter.record, waiter.since) {
            (Some(owner), Some(since)) => {
                s.push_str(&format!("  - {kind}: {}{tag}\n", owner.describe()));
                s.push_str(&format!(
                    "    since {}, {on}, pid {}{}\n",
                    time::iso8601(since),
                    owner.pid,
                    match waiter.kind {
                        WaiterKind::Job => slots_held(budget, owner),
                        WaiterKind::Measurement => String::new(),
                    }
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

/// `, K slot(s)` for a job under a job budget, else nothing: without one, the
/// slots a job declared decide nothing.
fn slots_held(budget: &BudgetView, owner: &Owner) -> String {
    match budget.slots {
        Some(_) => format!(", {} slot(s)", budget::slots_of(Some(owner))),
        None => String::new(),
    }
}

/// `, memory cap applies` or `, memory cap DOES NOT apply` for a running job
/// while a cap is set, else nothing.
fn memory_capped(memory: &MemoryView, owner: &Owner) -> &'static str {
    match (memory.cap, owner.memory_capped) {
        (None, _) => "",
        (Some(_), Some(true)) => ", memory cap applies",
        (Some(_), Some(false)) => ", memory cap DOES NOT apply (see its log)",
        (Some(_), None) => ", memory cap DOES NOT apply (it started before the cap was set)",
    }
}
