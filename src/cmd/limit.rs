//! `gatr limit`: show or set the machine-wide limits on jobs.

use std::io::{self, Write};

use super::{Status, paths};
use crate::budget::{effective_limit, read_limit, running, write_limit};
use crate::cli::{LimitArg, LimitCommand};
use crate::exit;
use crate::gate::scan_jobs;
use crate::limit::{cpu_count, own_cpus};
use crate::log::log;
use crate::mode::read_mode;
use crate::size::Lane;
use crate::state::Paths;

pub fn limit(limit: LimitCommand) -> Result<Status, Status> {
    match limit {
        LimitCommand::Medium(opts) => lane_limit(Lane::Medium, opts.limit),
        LimitCommand::Large(opts) => lane_limit(Lane::Large, opts.limit),
    }
}

/// Show the limit set on `lane`, or set it. Running jobs keep running
/// whatever it is set to; when more run than the lane now allows, it says so.
fn lane_limit(lane: Lane, want: Option<LimitArg>) -> Result<Status, Status> {
    let paths = paths()?;
    let set = match want {
        None => read_limit(&paths, lane),
        Some(want) => {
            let set = match want {
                LimitArg::Off => None,
                LimitArg::Jobs(n) => Some(n),
            };
            write_limit(&paths, lane, set).map_err(|err| {
                log!(
                    "cannot set the {lane} limit: {}: {err}",
                    paths.limit(lane).display()
                );
                Status::from(exit::USAGE)
            })?;
            set
        }
    };
    say_if_over(&paths, lane, set);
    print(set)
}

/// Say when more jobs of `lane` run than it allows with `set` as its limit:
/// the default when none is set, and low compute mode's own while that is on.
fn say_if_over(paths: &Paths, lane: Lane, set: Option<u32>) {
    let cpus = cpu_count(own_cpus().as_deref());
    let limit = effective_limit(lane, set, read_mode(paths), cpus);
    match scan_jobs(paths, false) {
        Ok(jobs) => {
            let running = running(&jobs, lane, limit);
            if running > u64::from(limit) {
                log!(
                    "{running} {lane} job(s) are running, more than the limit: they keep \
                     running, and no {lane} job starts until fewer than {limit} run"
                );
            }
        }
        Err(err) => log!("cannot read {}: {err}", paths.jobs.display()),
    }
}

/// Print a limit: its number of jobs, or `off`.
fn print(limit: Option<u32>) -> Result<Status, Status> {
    let text = limit.map_or_else(|| "off".to_owned(), |n| n.to_string());
    let mut out = io::stdout().lock();
    writeln!(out, "{text}")
        .and_then(|()| out.flush())
        .map_err(|err| {
            log!("cannot write the limit: {err}");
            Status::from(exit::USAGE)
        })?;
    Ok(0)
}
