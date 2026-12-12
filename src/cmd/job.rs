//! `gatr job`: run a command as heavy work.

use std::ffi::OsString;
use std::process::Command;

use super::{Status, setup};
use crate::budget::{self, Budgeted};
use crate::exit;
use crate::gate::{self, Job, inside_job, inside_perf, named_job_running};
use crate::identity;
use crate::limit;
use crate::log::log;
use crate::memory;
use crate::mode::{LOW_COMPUTE_CPUS, Mode, read_mode_quietly};
use crate::run;
use crate::state::{Owner, Paths, with_perf_mutex};

pub fn job(what: Option<String>, slots: u32, command: &[OsString]) -> Result<Status, Status> {
    let paths = setup()?;
    // Already covered (a build script wrapping its own steps, or a job run by
    // a measurement): registering again would deadlock against a measurement
    // waiting on the outer entry. Only a process that is part of the job is
    // covered; one that left it (closed `GATR_JOB_FD`) registers, and if the
    // outer job waits for it while a measurement drains, both wait until the
    // measurement's `--drain` gives up.
    if inside_job(&paths).is_some() {
        return Ok(run::run_direct(command));
    }
    if let Some(perf) = inside_perf(&paths) {
        memory::note_inside_measurement(&paths, &perf);
        return Ok(run::run_direct(command));
    }
    // Started from inside a job this process is no longer part of: it
    // registers, but its parent holds the slots (see `Budgeted::Nested`).
    let budgeted = match named_job_running(&paths) {
        Some(parent) => {
            log!(
                "nested in job {parent}, which this process has left: \
                 it holds no job slots, and waits for none"
            );
            Budgeted::Nested
        }
        None => Budgeted::Yes,
    };
    let host = identity::host();
    let id = identity::new_id(&host);
    // Joined before it registers: on Windows the group's job object must be
    // this process's before its own job object is made, which nests in it.
    let membership = memory::join(&paths, &id);
    let owner = Owner {
        cpus: limit::own_cpus(),
        memory_capped: membership.capped,
        slots: Some(match budgeted {
            Budgeted::Yes => slots,
            Budgeted::Nested => 0,
        }),
        ..identity::owner(id.clone(), host, what, command)
    };
    let (entry, budget) = gate::enter_job(&paths, &owner, budgeted).map_err(|err| {
        log!("cannot register the job: {err}");
        Status::from(exit::USAGE)
    })?;
    let share = budget.map(|budget| Share {
        slots,
        budget,
        parallelism: budget::parallelism(limit::cpu_count(owner.cpus.as_deref()), slots, budget),
    });
    // The command keeps the entry alive too, so that it outlives this
    // process if it is killed, for as long as the command runs.
    let status = run::run(command, |cmd| {
        cmd.env("GATR_JOB_ID", &id);
        start_in_mode(&paths, &entry, share, cmd);
        entry.share(cmd)
    });
    membership.report_exit();
    drop(entry);
    Ok(status)
}

/// A job's share of the job budget it was admitted under.
#[derive(Clone, Copy)]
struct Share {
    slots: u32,
    budget: u32,
    /// Its share of the CPUs ([`budget::parallelism`]).
    parallelism: usize,
}

/// In low compute mode, limit the job before its command starts; and cap its
/// parallelism at the lower of low compute mode's and its `share` of a job
/// budget. Read once registered, so that `gatr mode` turning it on from here
/// on finds the entry; and under the `perf.lock` mutex `gatr mode` switches
/// under, so that a switch back to normal either comes first (the job starts
/// unlimited) or finds the job already limited, and lifts it. Nothing is
/// logged until the mutex is let go: a write to a stderr nobody reads could
/// block, and every measurement, switch and job with it.
fn start_in_mode(paths: &Paths, entry: &Job, share: Option<Share>, cmd: &mut Command) {
    let mut apply = || -> Vec<String> {
        let (mode, warning) = read_mode_quietly(paths);
        let mut said: Vec<String> = warning.into_iter().collect();
        let low = mode == Mode::LowCompute;
        let held = |s: Share| format!("{} of {} job slot(s)", s.slots, s.budget);
        match (low, share) {
            (true, None) => said.push(limit::job_start(entry, cmd, LOW_COMPUTE_CPUS, "")),
            // The lower cap wins, and the line says which it was.
            (true, Some(s)) if s.parallelism < LOW_COMPUTE_CPUS => {
                let why = format!(" (the share of {}, below low compute mode's cap)", held(s));
                said.push(limit::job_start(entry, cmd, s.parallelism, &why));
            }
            (true, Some(s)) => {
                let why = format!(
                    " (low compute mode's cap; the share of {} is {})",
                    held(s),
                    s.parallelism
                );
                said.push(limit::job_start(entry, cmd, LOW_COMPUTE_CPUS, &why));
            }
            (false, Some(s)) => {
                let parallelism = limit::cap_parallelism(cmd, s.parallelism, "");
                said.push(format!(
                    "job budget: {} of {} slot(s), {parallelism}",
                    s.slots, s.budget
                ));
            }
            (false, None) => {}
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
