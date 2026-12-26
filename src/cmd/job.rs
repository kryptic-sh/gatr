//! `gatr job`: run a command as heavy work.

use std::ffi::OsString;
use std::process::Command;

use super::{Status, setup};
use crate::budget::{Admitted, Place};
use crate::exit;
use crate::gate::{self, Job, JobView, inside_job, inside_perf, named_job_running};
use crate::gpu::Gpu;
use crate::identity;
use crate::limit;
use crate::log::log;
use crate::mode::{LOW_COMPUTE_PARALLELISM, Mode, read_mode_quietly};
use crate::rank::Priority;
use crate::run;
use crate::share;
use crate::size::Size;
use crate::state::{Owner, Paths, with_perf_mutex};

pub fn job(
    what: Option<String>,
    size: Option<Size>,
    priority: Option<Priority>,
    gpu: Option<Gpu>,
    command: &[OsString],
) -> Result<Status, Status> {
    let paths = setup()?;
    let outer = named_job_running(&paths);
    // Not asked of a measurement: it runs alone, so it has every card.
    if let (Some(gpu), Some(outer)) = (&gpu, &outer) {
        refuse_uncovered(gpu, outer)?;
    }
    // Already covered (a build script wrapping its own steps, or a job run by
    // a measurement): registering again would deadlock against a measurement
    // waiting on the outer entry. Only a process that is part of the job is
    // covered; one that left it (closed `GATR_JOB_FD`) registers, and if the
    // outer job waits for it while a measurement drains, both wait until the
    // measurement's `--drain` gives up.
    let covered = inside_job(&paths)
        .map(|id| format!("job {id}"))
        .or_else(|| inside_perf(&paths).map(|id| format!("measurement {id}")));
    // What a job that is part of another gives for nothing.
    let ignored = [
        size.map(|size| format!("--size {size}")),
        priority.map(|priority| format!("--priority {priority}")),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ");
    if let Some(outer) = covered {
        if !ignored.is_empty() {
            log!("ignoring {ignored}: this is part of {outer}");
        }
        return Ok(run::run_direct(command));
    }
    // Started from inside a job this process is no longer part of: it
    // registers, but its parent holds the place (see `Owner::nested_in`).
    let parent = outer;
    let priority = match &parent {
        Some(_) => Priority::default(),
        None => priority.unwrap_or_default(),
    };
    let size = match (&parent, size) {
        (Some(JobView { id: parent, .. }), _) => {
            log!(
                "nested in job {parent}, which this process has left: \
                 it holds no place in a lane, and waits for none{}",
                if ignored.is_empty() {
                    String::new()
                } else {
                    format!(" (ignoring {ignored})")
                }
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
    let (cpus, job_cpus) =
        limit::cpus_to_record(size, parent.as_ref().and_then(|p| p.owner.as_ref()));
    let owner = Owner {
        cpus,
        job_cpus,
        size,
        priority: Some(priority),
        gpu,
        nested_in: parent.map(|p| p.id),
        ..identity::owner(id.clone(), host, what, command)
    };
    let Admitted { job: entry, place } = gate::enter_job(&paths, &owner)?;
    // The command keeps the entry alive too, so that it outlives this
    // process if it is killed, for as long as the command runs.
    let status = run::run(command, |cmd| {
        cmd.env("GATR_JOB_ID", &id);
        start_in_mode(&paths, &entry, &owner, place, cmd);
        entry.share(cmd)
    });
    drop(entry);
    Ok(status)
}

/// Refuse a job that takes `gpu`, started from inside job `outer`, unless that
/// one is known to hold it already. Run anyway, it would use a card somebody
/// else may hold; waiting for it, it could wait for a job that waits for `outer`
/// in the same way.
fn refuse_uncovered(gpu: &Gpu, outer: &JobView) -> Result<(), Status> {
    // Not `JobView::gpu`: an entry that cannot be read keeps others from the
    // cards, but is no leave to use one that another job may hold.
    let held = outer.owner.as_ref().and_then(|owner| owner.gpu.as_ref());
    if held.is_some_and(|held| held.covers(gpu)) {
        return Ok(());
    }
    // One that holds another card needs both.
    let flag = if held.is_some() { &Gpu::Every } else { gpu }.flag();
    let why = if outer.owner.is_some() {
        "does not hold"
    } else {
        "has an unreadable entry, so may not hold"
    };
    log!(
        "this runs inside job {}, which {why} the GPU ({gpu}): \
         start that job with `{flag}` instead",
        outer.id
    );
    Err(exit::USAGE.into())
}

/// Limit the job before its command starts, as [`limit::job_start`] does, and
/// cap its parallelism: at [`LOW_COMPUTE_PARALLELISM`] in low compute mode, and
/// in normal mode at a medium or large job's share of the CPUs, or a small
/// one's [`share::SMALL_PARALLELISM`]. In normal mode a nested job keeps what
/// it has from its parent. The mode is read once registered, so that
/// `gatr mode` turning it on from here on finds the entry; and under the
/// `perf.lock` mutex `gatr mode` switches under, so that a switch either comes
/// first (the job starts in the new mode) or finds the job already limited,
/// and changes it. Nothing is logged until the mutex is let go: a write to a
/// stderr nobody reads could block, and every measurement, switch and job with
/// it.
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
        let (start, parallelism) = match (mode, place, owner.job_size()) {
            (Mode::LowCompute, ..) => ("low compute mode: ".to_owned(), LOW_COMPUTE_PARALLELISM),
            (Mode::Normal, Some(place), _) => (
                format!(
                    "{} job: {} of {} running, ",
                    place.lane, place.running, place.limit
                ),
                share::parallelism(
                    place.lane,
                    limit::cpu_count(owner.cpus.as_deref()),
                    place.total_weight,
                ),
            ),
            (Mode::Normal, None, Some(size)) => (format!("{size} job: "), share::SMALL_PARALLELISM),
            (Mode::Normal, None, None) => return said,
        };
        let mut applied = vec![limit::cap_parallelism(cmd, parallelism)];
        applied.extend(limit::job_start(entry, owner, mode));
        said.push(format!("{start}{}", applied.join(", ")));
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
