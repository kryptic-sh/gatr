//! `gatr status`: the mode, the measurement lock, and the running jobs, for
//! people or (`--json`) for agents and scripts. It changes nothing.

use std::io::{self, Write};

use serde::Serialize;

use super::{Status, paths};
use crate::exit;
use crate::gate::{JobState, gate_held, scan_jobs};
use crate::log::log;
use crate::mode::{Mode, read_mode};
use crate::state::{Owner, PerfRecord, read_json};
use crate::time;

/// The measurement lock's state, as `--json` spells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum PerfState {
    /// No measurement holds the lock.
    Free,
    /// A measurement holds it and has not written its record yet, or its
    /// record cannot be read.
    BeingTaken,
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

#[derive(Serialize)]
struct Report {
    mode: Mode,
    perf: PerfView,
    jobs: Vec<JobEntry>,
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
        let record = read_json::<PerfRecord>(&paths.perf).unwrap_or_else(|err| {
            log!("cannot read {}: {err}", paths.perf.display());
            None
        });
        let state = match &record {
            None => PerfState::BeingTaken,
            Some(r) if r.lapsed(time::now()) => PerfState::Lapsed,
            Some(r) if r.released => PerfState::Released,
            Some(r) if r.draining => PerfState::Draining,
            Some(_) => PerfState::Measuring,
        };
        PerfView {
            state,
            deadline: record.as_ref().map(PerfRecord::deadline),
            record,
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
    let report = Report {
        mode: read_mode(&paths),
        perf,
        jobs,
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

/// The report for people.
fn human(report: &Report) -> String {
    let mut s = format!("mode: {}\n", report.mode);
    let perf = &report.perf;
    match (&perf.record, perf.state) {
        (_, PerfState::Free) => s.push_str("perf: free\n"),
        (None, _) => s.push_str("perf: being taken (no record yet)\n"),
        (Some(r), state) => {
            let tag = match state {
                PerfState::Lapsed => format!(
                    " [LAPSED: jobs go ahead since {}]",
                    time::iso8601(r.deadline())
                ),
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
            None => s.push_str(&format!("  - {} (registering){tag}\n", job.id)),
        }
    }
    s
}
