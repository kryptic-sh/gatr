//! `gatr limit`: show or set the machine-wide limits on jobs: the job budget
//! and the memory cap.

use std::io::{self, Write};

use super::{Status, paths};
use crate::budget::{in_use, over, read_budget, write_budget};
use crate::cli::{BudgetArg, LimitCommand, MemoryArg};
use crate::exit;
use crate::gate::scan_jobs;
use crate::log::log;
use crate::memory::{self, format_size, read_cap_quietly, write_cap};

pub fn limit(limit: LimitCommand) -> Result<Status, Status> {
    match limit {
        LimitCommand::Jobs { budget } => jobs(budget),
        LimitCommand::Memory { cap } => memory(cap),
    }
}

/// Show the job budget, or set it. Running jobs keep running whatever it is
/// set to; when they hold more slots than the new budget, it says so.
fn jobs(want: Option<BudgetArg>) -> Result<Status, Status> {
    let paths = paths()?;
    let Some(want) = want else {
        return print(read_budget(&paths).map(|n| n.to_string()), "job budget");
    };
    let budget = match want {
        BudgetArg::Off => None,
        BudgetArg::Slots(n) => Some(n),
    };
    write_budget(&paths, budget).map_err(|err| {
        log!(
            "cannot set the job budget: {}: {err}",
            paths.budget.display()
        );
        Status::from(exit::USAGE)
    })?;
    if let Some(budget) = budget {
        match scan_jobs(&paths, false) {
            Ok(jobs) if over(&jobs, budget) => log!(
                "the running jobs hold {} slot(s), more than the budget: \
                 they keep running, and no job starts until they fit",
                in_use(&jobs, Some(budget))
            ),
            Ok(_) => {}
            Err(err) => log!("cannot read {}: {err}", paths.jobs.display()),
        }
    }
    print(budget.map(|n| n.to_string()), "job budget")
}

/// Show the memory cap, or set it and apply it to the jobs' memory group, so
/// that it holds the jobs already in it too, where the system allows (see
/// `memory.rs`); it says how that went.
fn memory(want: Option<MemoryArg>) -> Result<Status, Status> {
    let paths = paths()?;
    let Some(want) = want else {
        let (cap, warning) = read_cap_quietly(&paths);
        if let Some(warning) = warning {
            log!("{warning}");
        }
        return print(cap.map(format_size), "memory cap");
    };
    let cap = match want {
        MemoryArg::Off => None,
        MemoryArg::Bytes(n) => Some(n),
    };
    write_cap(&paths, cap).map_err(|err| {
        log!(
            "cannot set the memory cap: {}: {err}",
            paths.memory.display()
        );
        Status::from(exit::USAGE)
    })?;
    // Without a state directory no job has run, and there is no group yet.
    if paths.dir.exists() {
        log!("{}", memory::apply(&paths));
    }
    print(cap.map(format_size), "memory cap")
}

/// Print a limit, `what`: its value, or `off`.
fn print(value: Option<String>, what: &str) -> Result<Status, Status> {
    let text = value.unwrap_or_else(|| "off".to_owned());
    let mut out = io::stdout().lock();
    writeln!(out, "{text}")
        .and_then(|()| out.flush())
        .map_err(|err| {
            log!("cannot write the {what}: {err}");
            Status::from(exit::USAGE)
        })?;
    Ok(0)
}
