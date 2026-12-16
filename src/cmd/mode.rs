//! `gatr mode`: show the compute mode, or switch it and make the running jobs
//! follow.

use std::io::{self, Write};

use super::{Status, paths};
use crate::cli::ModeArg;
use crate::exit;
use crate::gate::{gate_held_quietly, read_perf};
use crate::limit;
use crate::log::log;
use crate::mode::{Mode, read_mode, read_mode_quietly, write_mode};
use crate::state::with_perf_mutex;

pub fn mode(want: Option<ModeArg>) -> Result<Status, Status> {
    let paths = paths()?;
    let Some(want) = want else {
        return print(read_mode(&paths));
    };
    let mode = match want {
        ModeArg::Normal => Mode::Normal,
        ModeArg::LowCompute => Mode::LowCompute,
    };
    // Under the `perf.lock` mutex, which a measurement ending its drain
    // takes too: one seen draining here sees the new mode there, and gives
    // up. It also keeps two switches from writing the mode file at once.
    // Nothing is logged until the mutex is let go: a write to a stderr nobody
    // reads could block, and every measurement, switch and job with it.
    // What it found, and what it has to say either way: a switch that fails
    // still reports the warnings it met.
    let switch = || -> (io::Result<(Mode, Option<bool>)>, Vec<String>) {
        let (old, warning) = read_mode_quietly(&paths);
        let mut said: Vec<String> = warning.into_iter().collect();
        let measurement = match gate_held_quietly(&paths) {
            Ok((held, warning)) => {
                said.extend(warning);
                held.then(|| read_perf(&paths).is_some_and(|r| r.draining))
            }
            Err(err) => {
                said.push(format!(
                    "cannot tell whether a measurement holds the lock: {err}"
                ));
                None
            }
        };
        let written = write_mode(&paths, mode).map(|()| (old, measurement));
        (written, said)
    };
    let (switched, said) = if mode == Mode::Normal && !paths.dir.exists() {
        // Nothing to remove, and no state directory to create for it.
        (Ok((Mode::Normal, None)), Vec::new())
    } else {
        match paths
            .ensure()
            .and_then(|()| with_perf_mutex(&paths, || Ok(switch())))
        {
            Ok((written, said)) => (written, said),
            Err(err) => (Err(err), Vec::new()),
        }
    };
    for line in said {
        log!("{line}");
    }
    let (old, measurement) = switched.map_err(|err| {
        log!("cannot switch to {mode}: {}: {err}", paths.mode.display());
        Status::from(exit::USAGE)
    })?;
    if old == mode {
        return print(mode);
    }
    let low = mode == Mode::LowCompute;
    let jobs = limit::follow_mode(&paths, low);
    if low {
        match measurement {
            Some(true) => log!("a measurement waiting for the jobs to drain gives up"),
            Some(false) => {
                log!("a measurement already running keeps the perf lock until it releases it");
            }
            None => {}
        }
    } else {
        limit::rebalance_normal(&paths);
        if jobs > 0 {
            log!("{KEPT}");
        }
    }
    print(mode)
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
