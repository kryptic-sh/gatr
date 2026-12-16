//! `gatr limit`: show or set the machine-wide limits on jobs.

use std::io::{self, Write};

use super::{Status, paths};
use crate::budget::{in_use, over, read_budget, write_budget};
use crate::cli::{BudgetArg, LimitCommand};
use crate::exit;
use crate::gate::scan_jobs;
use crate::limit;
use crate::log::log;

pub fn limit(limit: LimitCommand) -> Result<Status, Status> {
    match limit {
        LimitCommand::Jobs { budget } => jobs(budget),
    }
}

/// Show the job budget, or set it. Running jobs keep running whatever it is
/// set to; when they hold more slots than the new budget, it says so.
fn jobs(want: Option<BudgetArg>) -> Result<Status, Status> {
    let paths = paths()?;
    let Some(want) = want else {
        return print(read_budget(&paths));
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
        limit::widen_normal(&paths);
        match scan_jobs(&paths, false) {
            Ok(jobs) if over(&jobs, budget) => log!(
                "the running jobs hold {} slot(s), more than the budget: \
                 they keep running, and no job starts until they fit",
                in_use(&jobs, Some(budget))
            ),
            Ok(_) => {}
            Err(err) => log!("cannot read {}: {err}", paths.jobs.display()),
        }
    } else {
        limit::rebalance_normal(&paths);
    }
    print(budget)
}

/// Print the budget: its number of slots, or `off`.
fn print(budget: Option<u32>) -> Result<Status, Status> {
    let text = budget.map_or_else(|| "off".to_owned(), |n| n.to_string());
    let mut out = io::stdout().lock();
    writeln!(out, "{text}")
        .and_then(|()| out.flush())
        .map_err(|err| {
            log!("cannot write the job budget: {err}");
            Status::from(exit::USAGE)
        })?;
    Ok(0)
}
