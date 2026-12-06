//! `gatr job`: run a command as heavy work.

use std::ffi::OsString;

use super::{Status, setup};
use crate::exit;
use crate::gate::{self, inside_job, inside_perf};
use crate::identity;
use crate::log::log;
use crate::run;

pub fn job(what: Option<String>, command: &[OsString]) -> Result<Status, Status> {
    let paths = setup()?;
    // Already covered (a build script wrapping its own steps, or a job run by
    // a measurement): registering again would deadlock against a measurement
    // waiting on the outer entry.
    if inside_job(&paths).is_some() || inside_perf(&paths).is_some() {
        return Ok(run::run_direct(command));
    }
    let host = identity::host();
    let id = identity::new_id(&host);
    let owner = identity::owner(id.clone(), host, what, command);
    let entry = gate::enter_job(&paths, &owner).map_err(|err| {
        log!("cannot register the job: {err}");
        Status::from(exit::USAGE)
    })?;
    // This process holds the entry lock for the command's whole run. Phase 03
    // hands it to the command here, so that the entry outlives a killed
    // wrapper for as long as the command runs.
    let status = run::run(command, "GATR_JOB_ID", &id);
    drop(entry);
    Ok(status)
}
