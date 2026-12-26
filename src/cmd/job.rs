//! `gatr job`: run a command as heavy work.

use std::ffi::OsString;
use std::process::Command;

use super::{Status, setup};
use crate::budget::{self, Admitted, Place};
use crate::exit;
use crate::gate::{self, Job, inside_job, inside_perf, named_job_running};
use crate::identity;
use crate::limit;
use crate::log::log;
use crate::mode::{Mode, read_mode_quietly};
use crate::run;
use crate::size::Size;
use crate::state::{Owner, Paths, with_perf_mutex};

pub fn job(
    what: Option<String>,
    size: Option<Size>,
    command: &[OsString],
) -> Result<Status, Status> {
    let paths = setup()?;
    // Already covered (a build script wrapping its own steps, or a job run by
    // a measurement): registering again would deadlock against a measurement
    // waiting on the outer entry. Only a process that is part of the job is
    // covered; one that left it (closed `GATR_JOB_FD`) registers, and if the
    // outer job waits for it while a measurement drains, both wait until the
    // measurement's `--drain` gives up.
    let covered = inside_job(&paths)
        .map(|id| format!("job {id}"))
        .or_else(|| inside_perf(&paths).map(|id| format!("measurement {id}")));
    if let Some(outer) = covered {
        if let Some(size) = size {
            log!("ignoring --size {size}: this is part of {outer}");
        }
        return Ok(run::run_direct(command));
    }
    // Started from inside a job this process is no longer part of: it
    // registers, but its parent holds the place (see `Owner::nested_in`).
    let nested_in = named_job_running(&paths);
    let size = match (&nested_in, size) {
        (Some(parent), size) => {
            log!(
                "nested in job {parent}, which this process has left: \
                 it holds no place in a lane, and waits for none{}",
                size.map_or_else(String::new, |size| format!(" (ignoring --size {size})"))
            );
            None
        }
        (None, None) => {
            let size = Size::default();
            log!("no --size given (small, medium or large): running as {size}");
            Some(size)
        }
        (None, size) => size,
    };
    let host = identity::host();
    let id = identity::new_id(&host);
    let owner = Owner {
        cpus: limit::own_cpus(),
        size,
        nested_in,
        ..identity::owner(id.clone(), host, what, command)
    };
    let Admitted { job: entry, place } = gate::enter_job(&paths, &owner).map_err(|err| {
        log!("cannot register the job: {err}");
        Status::from(exit::USAGE)
    })?;
    // The command keeps the entry alive too, so that it outlives this
    // process if it is killed, for as long as the command runs.
    let status = run::run(command, |cmd| {
        cmd.env("GATR_JOB_ID", &id);
        start_in_mode(&paths, &entry, &owner, place, cmd);
        // Beside others: their shares narrow as this one takes its own.
        if place.is_some_and(|p| p.sharing > 1) {
            limit::rebalance_normal(&paths);
        }
        entry.share(cmd)
    });
    drop(entry);
    if place.is_some() {
        limit::rebalance_normal(&paths);
    }
    Ok(status)
}

/// In low compute mode, limit the job before its command starts; in normal
/// mode, cap its parallelism at a medium or large job's share of the CPUs, or
/// at a small one's [`budget::SMALL_PARALLELISM`]. A nested job keeps what its
/// parent's environment says. Read once registered, so that `gatr mode`
/// turning it on from here on finds the entry; and under the `perf.lock` mutex
/// `gatr mode` switches under, so that a switch back to normal either comes
/// first (the job starts in normal mode) or finds the job already limited, and
/// lifts it. Nothing is logged until the mutex is let go: a write to a stderr
/// nobody reads could block, and every measurement, switch and job with it.
fn start_in_mode(
    paths: &Paths,
    entry: &Job,
    owner: &Owner,
    place: Option<Place>,
    cmd: &mut Command,
) {
    let mut apply = || -> Vec<String> {
        let (mode, warning) = read_mode_quietly(paths);
        let mut said: Vec<String> = warning.into_iter().collect();
        match (mode, place) {
            (Mode::LowCompute, _) => said.push(limit::job_start(entry, cmd)),
            (Mode::Normal, Some(place)) => {
                let cpus = limit::cpu_count(owner.cpus.as_deref());
                let n = budget::parallelism(cpus, place.sharing);
                let parallelism = limit::cap_parallelism(cmd, n);
                said.push(format!(
                    "{} job: {} of {} running, {parallelism}",
                    place.lane, place.running, place.limit
                ));
            }
            (Mode::Normal, None) => {
                if let Some(size) = owner.job_size() {
                    let parallelism = limit::cap_parallelism(cmd, budget::SMALL_PARALLELISM);
                    said.push(format!("{size} job: {parallelism}"));
                }
            }
        }
        said
    };
    let said = with_perf_mutex(paths, || Ok(apply())).unwrap_or_else(|err| {
        log!(
            "cannot take {} ({err}): a switch of mode just now may miss this job",
            paths.perf_mutex.display()
        );
        apply()
    });
    for line in said {
        log!("{line}");
    }
}
