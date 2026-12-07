//! `gatr job`: run a command as heavy work.

use std::ffi::OsString;
use std::process::Command;

use super::{Status, setup};
use crate::exit;
use crate::gate::{self, Job, inside_job, inside_perf};
use crate::identity;
use crate::limit;
use crate::log::log;
use crate::mode::{Mode, read_mode_quietly};
use crate::run;
use crate::state::{Owner, Paths, with_perf_mutex};

pub fn job(what: Option<String>, command: &[OsString]) -> Result<Status, Status> {
    let paths = setup()?;
    // Already covered (a build script wrapping its own steps, or a job run by
    // a measurement): registering again would deadlock against a measurement
    // waiting on the outer entry. Only a process that is part of the job is
    // covered; one that left it (closed `GATR_JOB_FD`) registers, and if the
    // outer job waits for it while a measurement drains, both wait until the
    // measurement's `--drain` gives up.
    if inside_job(&paths).is_some() || inside_perf(&paths).is_some() {
        return Ok(run::run_direct(command));
    }
    let host = identity::host();
    let id = identity::new_id(&host);
    let owner = Owner {
        cpus: limit::own_cpus(),
        ..identity::owner(id.clone(), host, what, command)
    };
    let entry = gate::enter_job(&paths, &owner).map_err(|err| {
        log!("cannot register the job: {err}");
        Status::from(exit::USAGE)
    })?;
    // The command keeps the entry alive too, so that it outlives this
    // process if it is killed, for as long as the command runs.
    let status = run::run(command, |cmd| {
        cmd.env("GATR_JOB_ID", &id);
        start_in_mode(&paths, &entry, cmd);
        entry.share(cmd)
    });
    drop(entry);
    Ok(status)
}

/// In low compute mode, limit the job before its command starts. Read once
/// registered, so that `gatr mode` turning it on from here on finds the
/// entry; and under the `perf.lock` mutex `gatr mode` switches under, so that
/// a switch back to normal either comes first (the job starts unlimited) or
/// finds the job already limited, and lifts it. Nothing is logged until the
/// mutex is let go: a write to a stderr nobody reads could block, and every
/// measurement, switch and job with it.
fn start_in_mode(paths: &Paths, entry: &Job, cmd: &mut Command) {
    let mut apply = || -> Vec<String> {
        let (mode, warning) = read_mode_quietly(paths);
        let mut said: Vec<String> = warning.into_iter().collect();
        if mode == Mode::LowCompute {
            said.push(limit::job_start(entry, cmd));
        }
        said
    };
    let said = match with_perf_mutex(paths, || Ok(apply())) {
        Ok(said) => said,
        Err(err) => {
            log!(
                "cannot take {} ({err}): a switch of mode just now may miss this job",
                paths.perf_mutex.display()
            );
            apply()
        }
    };
    for line in said {
        log!("{line}");
    }
}
