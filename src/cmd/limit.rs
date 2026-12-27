//! `gatr limit`: show or set the machine-wide limits on jobs.

use std::fmt::Display;
use std::io::{self, Write};

use super::{Status, paths};
use crate::budget::{Machine, read_limit, running, write_limit};
use crate::cli::{LimitArg, LimitCommand};
use crate::disk::ONLY_SHOWN_ON;
use crate::exit;
use crate::gate::scan_jobs;
use crate::hold::DiskLimit;
use crate::limit::cpu_count_outside;
use crate::log::log;
use crate::mode::read_mode;
use crate::size::Lane;
use crate::state::Paths;

pub fn limit(limit: LimitCommand) -> Result<Status, Status> {
    match limit {
        LimitCommand::Medium(opts) => lane_limit(Lane::Medium, opts.limit),
        LimitCommand::Large(opts) => lane_limit(Lane::Large, opts.limit),
        LimitCommand::Disk { limit } => disk_limit(limit),
    }
}

/// Show whether a busy disk holds jobs back, or set it. Says so where it holds
/// none back yet whatever is set.
fn disk_limit(want: Option<DiskLimit>) -> Result<Status, Status> {
    let paths = paths()?;
    let set = match want {
        None => DiskLimit::read(&paths),
        Some(want) => {
            want.write(&paths).map_err(|err| {
                log!(
                    "cannot set the disk limit: {}: {err}",
                    paths.disk_limit.display()
                );
                Status::from(exit::USAGE)
            })?;
            want
        }
    };
    if set == DiskLimit::On {
        if let Some(system) = ONLY_SHOWN_ON {
            log!(
                "on {system} a busy disk holds no job back yet, whatever is set: `gatr status` \
                 only shows its load"
            );
        } else if cfg!(not(any(target_os = "linux", windows))) {
            log!(
                "a busy disk holds no job back on this system yet, whatever is set: its load is \
                 not measured"
            );
        }
    }
    print(set)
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
    match set {
        Some(jobs) => print(jobs),
        None => print("off"),
    }
}

/// Say when more jobs of `lane` run than it allows with `set` as its limit:
/// the default when none is set, and low compute mode's own while that is on.
fn say_if_over(paths: &Paths, lane: Lane, set: Option<u32>) {
    let machine = Machine::with_cpus(cpu_count_outside(paths));
    let limit = machine.limit(lane, set, read_mode(paths));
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

/// Print a limit as it is set.
fn print(limit: impl Display) -> Result<Status, Status> {
    let mut out = io::stdout().lock();
    writeln!(out, "{limit}")
        .and_then(|()| out.flush())
        .map_err(|err| {
            log!("cannot write the limit: {err}");
            Status::from(exit::USAGE)
        })?;
    Ok(0)
}
