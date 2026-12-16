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
use crate::mode::{LOW_COMPUTE_PARALLELISM, Mode, read_mode_quietly};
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
    if inside_job(&paths).is_some() || inside_perf(&paths).is_some() {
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
    let owner = Owner {
        cpus: limit::own_cpus(),
        slots: Some(match budgeted {
            Budgeted::Yes => slots,
            Budgeted::Nested => 0,
        }),
        ..identity::owner(id.clone(), host, what, command)
    };
    let (entry, configured, active_slots) =
        gate::enter_job(&paths, &owner, budgeted).map_err(|err| {
            log!("cannot register the job: {err}");
            Status::from(exit::USAGE)
        })?;
    let cpus = limit::cpu_count(owner.cpus.as_deref());
    let share = match budgeted {
        Budgeted::Nested => None,
        Budgeted::Yes => Some(match configured {
            Some(budget) => Share::Fixed {
                slots,
                budget,
                parallelism: budget::parallelism(cpus, slots, budget),
            },
            None => Share::Dynamic {
                slots,
                budget: budget::normal_default_budget(cpus),
                active_slots,
                parallelism: budget::dynamic_parallelism(cpus, slots, active_slots),
            },
        }),
    };
    // The command keeps the entry alive too, so that it outlives this
    // process if it is killed, for as long as the command runs.
    let status = run::run(command, |cmd| {
        cmd.env("GATR_JOB_ID", &id);
        if start_in_mode(&paths, &entry, share, cmd) {
            limit::rebalance_normal(&paths);
        }
        entry.share(cmd)
    });
    drop(entry);
    if budgeted == Budgeted::Yes {
        limit::rebalance_normal(&paths);
    }
    Ok(status)
}

/// A job's share of the job budget it was admitted under.
#[derive(Clone, Copy)]
enum Share {
    /// Explicit `gatr limit jobs N` configured budget.
    Fixed {
        slots: u32,
        budget: u32,
        /// Its share of the CPUs ([`budget::parallelism`]).
        parallelism: usize,
    },
    /// Normal mode's dynamic default (`configured == None`).
    Dynamic {
        slots: u32,
        budget: u32,
        active_slots: u64,
        /// Its dynamic share of the CPUs ([`budget::dynamic_parallelism`]).
        parallelism: usize,
    },
}

/// In low compute mode, limit the job before its command starts and cap its
/// parallelism at [`LOW_COMPUTE_PARALLELISM`]; in normal mode, cap it at its
/// `share` of the configured or dynamic job budget. Read once registered, so
/// that `gatr mode` turning it on from here on finds the entry; and under the
/// `perf.lock` mutex `gatr mode` switches under, so that a switch back to
/// normal either comes first (the job starts in normal mode) or finds the job
/// already limited, and lifts it. Nothing is logged until the mutex is let go:
/// a write to a stderr nobody reads could block, and every measurement, switch
/// and job with it.
///
/// Returns `true` when the job started in normal dynamic mode beside other
/// running jobs, so the caller should rebalance CPU affinity after releasing
/// `perf.lock` and before spawning the command.
fn start_in_mode(paths: &Paths, entry: &Job, share: Option<Share>, cmd: &mut Command) -> bool {
    let mut apply = || -> (Vec<String>, bool) {
        let (mode, warning) = read_mode_quietly(paths);
        let mut said: Vec<String> = warning.into_iter().collect();
        let low = mode == Mode::LowCompute;
        let mut rebalance = false;
        match (low, share) {
            (true, None | Some(Share::Dynamic { .. })) => {
                said.push(limit::job_start(entry, cmd, LOW_COMPUTE_PARALLELISM, ""));
            }
            (
                true,
                Some(Share::Fixed {
                    slots,
                    budget,
                    parallelism,
                }),
            ) => {
                let why = format!(
                    " (low compute mode's cap; the share of {slots} of {budget} job slot(s) is {parallelism})"
                );
                said.push(limit::job_start(entry, cmd, LOW_COMPUTE_PARALLELISM, &why));
            }
            (
                false,
                Some(Share::Fixed {
                    slots,
                    budget,
                    parallelism,
                }),
            ) => {
                let parallelism = limit::cap_parallelism(cmd, parallelism, "");
                said.push(format!(
                    "job budget: {slots} of {budget} slot(s), {parallelism}"
                ));
            }
            (
                false,
                Some(Share::Dynamic {
                    slots,
                    budget,
                    active_slots,
                    parallelism,
                }),
            ) => {
                let parallelism = limit::cap_parallelism(cmd, parallelism, "");
                said.push(format!(
                    "dynamic budget: {slots} of {budget} slot(s), {active_slots} active, {parallelism}"
                ));
                rebalance = active_slots > u64::from(slots);
            }
            (false, None) => {}
        }
        (said, rebalance)
    };
    let (said, rebalance) = match with_perf_mutex(paths, || Ok(apply())) {
        Ok(res) => res,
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
    rebalance
}
