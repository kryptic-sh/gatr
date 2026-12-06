//! `gatr perf`: run a command as a measurement.

use std::ffi::OsString;

use super::{Status, refuse_inside_job, setup};
use crate::cli::MeasureOpts;
use crate::gate::{Measurement, inside_perf};
use crate::identity;
use crate::run;
use crate::state::{DRAIN_MIN, PERF_EXPIRES_MIN, PerfKind};

pub fn perf(opts: MeasureOpts, command: &[OsString]) -> Result<Status, Status> {
    let paths = setup()?;
    if inside_perf(&paths).is_some() {
        return Ok(run::run_direct(command));
    }
    refuse_inside_job(&paths)?;
    let host = identity::host();
    let owner = identity::owner(identity::new_id(&host), host, opts.what, command);
    let measurement = Measurement::acquire(
        &paths,
        owner,
        PerfKind::Perf,
        opts.drain.unwrap_or(DRAIN_MIN),
        opts.expires.unwrap_or(PERF_EXPIRES_MIN),
        &|| false,
    )?;
    let status = run::run(command, |cmd| {
        cmd.env("GATR_PERF_ID", &measurement.id);
    });
    Ok(measurement.finish(status))
}
