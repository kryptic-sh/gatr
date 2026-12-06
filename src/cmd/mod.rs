//! The subcommands. Each returns the process's exit status; a failure that
//! ends one early is an `Err` holding the status, so `?` carries it out.

mod acquire;
mod clean;
mod job;
mod perf;
mod status;

use crate::cli::Command;
use crate::exit;
use crate::log::log;
use crate::state::Paths;

/// An exit status: the wrapped command's own, or one from [`exit`].
pub type Status = i32;

/// Run `cmd` and return the exit status.
pub fn run(cmd: Command) -> Status {
    let result = match cmd {
        Command::Job { what, command } => job::job(what, &command),
        Command::Perf { opts, command } => perf::perf(opts, &command),
        Command::PerfAcquire { opts } => acquire::perf_acquire(opts),
        Command::Hold { opts } => acquire::hold(opts),
        Command::PerfExtend { id, expires } => acquire::perf_extend(&id, expires),
        Command::PerfRelease { id } => acquire::perf_release(&id),
        Command::Status { json } => status::status(json),
        Command::Clean => clean::clean(),
        Command::Mode { .. } => {
            log!("mode is not implemented in this build");
            Err(exit::USAGE.into())
        }
    };
    result.unwrap_or_else(|status| status)
}

/// The state directory's paths, without creating anything.
fn paths() -> Result<Paths, Status> {
    Paths::resolve().map_err(|err| {
        log!("{err}");
        Status::from(exit::USAGE)
    })
}

/// The state directory's paths, creating the directories if missing.
fn setup() -> Result<Paths, Status> {
    let paths = paths()?;
    paths.ensure().map_err(|err| {
        log!("cannot create {}: {err}", paths.jobs.display());
        Status::from(exit::USAGE)
    })?;
    Ok(paths)
}

/// Refuse a measurement started inside a job: it would wait for that job to
/// drain, which never happens while it waits. Any running job its
/// `GATR_JOB_ID` names counts, not only one this process is part of: a
/// script that closed `GATR_JOB_FD` still runs under that job, and would wait
/// for it until `--drain` gives up.
fn refuse_inside_job(paths: &Paths) -> Result<(), Status> {
    match crate::gate::named_job_running(paths) {
        Some(id) => {
            log!("a measurement inside job {id} would wait for that job forever");
            Err(exit::USAGE.into())
        }
        None => Ok(()),
    }
}
