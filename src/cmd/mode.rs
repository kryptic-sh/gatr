//! `gatr mode`: show the compute mode, or switch it and make the running jobs
//! follow.

use std::io::{self, Write};

use super::{Status, paths};
use crate::cli::ModeArg;
use crate::exit;
use crate::gate::{JobState, gate_held_quietly, read_perf, scan_jobs_quietly};
use crate::limit;
use crate::log::log;
use crate::mode::{Mode, read_mode, read_mode_quietly, write_mode};
use crate::state::{Paths, with_perf_mutex, with_switch_mutex};

pub fn mode(want: Option<ModeArg>) -> Result<Status, Status> {
    let paths = paths()?;
    let Some(want) = want else {
        return print(read_mode(&paths));
    };
    let mode = match want {
        ModeArg::Normal => Mode::Normal,
        ModeArg::LowCompute => Mode::LowCompute,
    };
    if mode == Mode::Normal && !paths.dir.exists() {
        // Nothing to remove, and no state directory to create for it.
        return print(mode);
    }
    // Held until the running jobs follow, so that two switches at once cannot
    // leave them in the mode written first. Nothing is logged until both
    // mutexes are let go: a write to a stderr nobody reads could block, and
    // every other switch, measurement and job with it.
    let mut said = Vec::new();
    let switched = paths.ensure().and_then(|()| {
        with_switch_mutex(&paths, || {
            let (old, measurement) = with_perf_mutex(&paths, || write(&paths, mode, &mut said))?;
            // Also when the mode was on already: a switch that was killed on
            // its way may have left jobs behind.
            let (jobs, followed) = limit::follow_mode(&paths, mode == Mode::LowCompute);
            said.extend(followed);
            if mode == Mode::LowCompute {
                name_gpu_jobs(&paths, &mut said);
            }
            Ok((old, measurement, jobs))
        })
    });
    for line in said {
        log!("{line}");
    }
    let (old, measurement, jobs) = switched.map_err(|err| {
        log!("cannot switch to {mode}: {}: {err}", paths.mode.display());
        Status::from(exit::USAGE)
    })?;
    if old != mode {
        match (mode, measurement) {
            (Mode::LowCompute, Some(true)) => {
                log!("a measurement waiting for the jobs to drain gives up");
            }
            (Mode::LowCompute, Some(false)) => {
                log!("a measurement already running keeps the perf lock until it releases it");
            }
            (Mode::Normal, _) if jobs > 0 => log!("{KEPT}"),
            _ => {}
        }
    }
    print(mode)
}

/// Write `mode`, and return the mode before it and, while a measurement holds
/// the lock, whether it still drains. What it has to say goes to `said`, also
/// when it fails. Called holding the `perf.lock` mutex, which a measurement
/// ending its drain takes too: one seen draining here sees the new mode there,
/// and gives up.
fn write(paths: &Paths, mode: Mode, said: &mut Vec<String>) -> io::Result<(Mode, Option<bool>)> {
    let (old, warning) = read_mode_quietly(paths);
    said.extend(warning);
    let measurement = match gate_held_quietly(paths) {
        Ok((held, warning)) => {
            said.extend(warning);
            held.then(|| read_perf(paths).is_some_and(|r| r.draining))
        }
        Err(err) => {
            said.push(format!(
                "cannot tell whether a measurement holds the lock: {err}"
            ));
            None
        }
    };
    write_mode(paths, mode).map(|()| (old, measurement))
}

/// Say of each running GPU job that it goes on: no other starts from now on.
fn name_gpu_jobs(paths: &Paths, said: &mut Vec<String>) {
    // `limit::follow_mode` has just looked too, and said what goes wrong.
    let jobs = scan_jobs_quietly(paths, false).map_or_else(|_| Vec::new(), |(jobs, _)| jobs);
    for job in jobs.iter().filter(|j| j.state != JobState::Ended) {
        if let Some(gpu) = job.owner.as_ref().and_then(|owner| owner.gpu.as_ref()) {
            said.push(format!(
                "a running job keeps the GPU ({gpu}) until it ends: {}",
                job.describe()
            ));
        }
    }
}

fn print(mode: Mode) -> Result<Status, Status> {
    let mut out = io::stdout().lock();
    writeln!(out, "{mode}")
        .and_then(|()| out.flush())
        .map_err(|err| {
            log!("cannot write the mode: {err}");
            Status::from(exit::USAGE)
        })?;
    Ok(0)
}

/// What the processes of jobs already running keep when the mode goes back to
/// normal.
const KEPT: &str = if cfg!(target_os = "macos") {
    "processes already running keep niceness 19 (an unprivileged process cannot \
     lower it), the background band (a process may have chosen it itself) and \
     the parallelism caps in their environment until they end"
} else if cfg!(unix) {
    "processes already running keep niceness 19 (an unprivileged process cannot \
     lower it) and the parallelism caps in their environment until they end"
} else {
    "processes already running keep the parallelism caps in their environment \
     until they end"
};
