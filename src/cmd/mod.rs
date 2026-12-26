//! The subcommands. Each returns the process's exit status; a failure that
//! ends one early is an `Err` holding the status, so `?` carries it out.

mod acquire;
mod clean;
mod disk_load;
mod enclosing;
mod job;
mod limit;
mod mode;
mod perf;
mod priority;
mod status;

use std::path::Path;

use crate::cli::Command;
use crate::exit;
use crate::gate::{JobView, named_job_running};
use crate::gpu::Gpu;
use crate::log::log;
use crate::state::Paths;
use crate::sys;

/// An exit status: the wrapped command's own, or one from [`exit`].
pub type Status = i32;

/// Run `cmd` and return the exit status.
pub fn run(cmd: Command) -> Status {
    let result = match cmd {
        Command::Job {
            what,
            size,
            priority,
            gpu,
            command,
        } => job::job(what, size, priority, gpu.map(Gpu::from), &command),
        Command::Perf { opts, command } => perf::perf(opts, &command),
        Command::PerfAcquire { opts } => acquire::perf_acquire(opts),
        Command::Hold { opts } => acquire::hold(opts),
        Command::PerfExtend { id, expires } => acquire::perf_extend(&id, expires),
        Command::PerfRelease { id } => acquire::perf_release(&id),
        Command::Priority { id, level } => priority::priority(&id, level),
        Command::Status { json } => status::status(json),
        Command::Clean => clean::clean(),
        Command::Mode { mode } => mode::mode(mode),
        Command::Limit { limit } => limit::limit(limit),
    };
    result.unwrap_or_else(|status| status)
}

/// The state directory's paths, without creating anything, warning when it
/// is on a network filesystem.
fn paths() -> Result<Paths, Status> {
    let paths = resolve()?;
    warn_if_network(&paths.dir);
    Ok(paths)
}

/// The state directory's paths, without a word about its filesystem: for the
/// `perf-acquire` holder, whose `perf-acquire` has said it already.
fn resolve() -> Result<Paths, Status> {
    Paths::resolve().map_err(|err| {
        log!("{err}");
        Status::from(exit::USAGE)
    })
}

/// The state directory's paths, creating the directories if missing.
fn setup() -> Result<Paths, Status> {
    ensure(paths()?)
}

/// Create `paths`' directories if missing.
fn ensure(paths: Paths) -> Result<Paths, Status> {
    paths.ensure().map_err(|err| {
        log!("cannot create {}: {err}", paths.jobs.display());
        Status::from(exit::USAGE)
    })?;
    Ok(paths)
}

/// Say so when `dir` (or, before it exists, the nearest directory above it
/// that does) is on a network filesystem: the file locks everything here
/// rests on may not hold there. Called once per run.
fn warn_if_network(dir: &Path) {
    let Some(existing) = dir
        .ancestors()
        .map(|p| {
            if p.as_os_str().is_empty() {
                Path::new(".")
            } else {
                p
            }
        })
        .find(|p| p.exists())
    else {
        return;
    };
    match sys::network_fs(existing) {
        Ok(Some(kind)) => log!(
            "WARNING: the state directory {} is on {kind}, where file locks may \
             not hold; set GATR_DIR to a local directory (see \
             https://github.com/kryptic-sh/gatr/blob/main/docs/locking.md#network-filesystems)",
            dir.display()
        ),
        Ok(None) => {}
        Err(err) => log!(
            "cannot tell whether {} is on a network filesystem: {err}",
            existing.display()
        ),
    }
}

/// Refuse a measurement started inside a job: it would wait for that job to
/// drain, which never happens while it waits. Any running job its
/// `GATR_JOB_ID` names counts, not only one this process is part of: a
/// script that closed `GATR_JOB_FD` still runs under that job, and would wait
/// for it until `--drain` gives up.
fn refuse_inside_job(paths: &Paths) -> Result<(), Status> {
    match named_job_running(paths) {
        Some(JobView { id, .. }) => {
            log!("a measurement inside job {id} would wait for that job forever");
            Err(exit::USAGE.into())
        }
        None => Ok(()),
    }
}
