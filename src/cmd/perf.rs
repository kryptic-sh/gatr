//! `gatr perf`: run a command as a measurement.

use std::ffi::OsString;

use super::disk_load::DiskLoad;
use super::{Status, refuse_inside_job, setup};
use crate::cli::MeasureOpts;
use crate::gate::{Measurement, inside_perf};
use crate::identity;
use crate::log::log;
use crate::run;
use crate::state::{DRAIN_MIN, Owner, PERF_EXPIRES_MIN, PerfKind};

pub fn perf(opts: MeasureOpts, command: &[OsString]) -> Result<Status, Status> {
    let paths = setup()?;
    if let Some(id) = inside_perf(&paths) {
        if let Some(priority) = opts.priority {
            log!("ignoring --priority {priority}: this is part of measurement {id}");
        }
        return Ok(run::run_direct(command));
    }
    refuse_inside_job(&paths)?;
    let host = identity::host();
    let owner = Owner {
        priority: Some(opts.priority.unwrap_or_default()),
        ..identity::owner(identity::new_id(&host), host, opts.what, command)
    };
    let mut disks = DiskLoad::new();
    let measurement = Measurement::acquire(
        &paths,
        owner,
        PerfKind::Perf,
        opts.drain.unwrap_or(DRAIN_MIN),
        opts.expires.unwrap_or(PERF_EXPIRES_MIN),
        &|| false,
    )?;
    // Within the time that the expiry counts: that is a matter of minutes, and
    // these looks are the last thing before the command.
    disks.say_at_start();
    let status = run::run(command, |cmd| {
        cmd.env("GATR_PERF_ID", &measurement.id);
    });
    // Asked before the look, which is no part of the measurement. A lost lock has
    // let jobs run beside it: its numbers are void, and the load is theirs too.
    let lost = measurement.lost();
    let load = if lost {
        None
    } else {
        // However the command ended: a signal also ends one that measures until
        // it is stopped. The lock is still held, so no job adds to the load.
        disks.look_at_end()
    };
    let status = measurement.finish(status, lost);
    // Only now: nobody may read stderr, and a write that blocks would keep the
    // lock from every job.
    if let Some(load) = load {
        log!("{load}");
    }
    Ok(status)
}
