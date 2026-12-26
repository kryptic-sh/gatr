//! What a command runs inside: the job or the measurement that a `gatr job`
//! started here would be part of. `gatr job` acts by it, and `gatr status` says
//! by it whether one would start.

use std::fmt;

use crate::gate::{JobView, inside_job, inside_perf, named_job_running};
use crate::gpu::Gpu;
use crate::state::Paths;

/// A job or a measurement, by its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Outer {
    Job(String),
    Measurement(String),
}

impl fmt::Display for Outer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Job(id) => write!(f, "job {id}"),
            Self::Measurement(id) => write!(f, "measurement {id}"),
        }
    }
}

pub(super) struct Enclosing {
    /// The running job this process was started in, whether or not it is still
    /// part of it. A `gatr job` of one that has left it is nested
    /// (`Owner::nested_in`).
    pub(super) job: Option<JobView>,
    /// What this process is part of: a `gatr job` then only runs its command.
    pub(super) part_of: Option<Outer>,
}

impl Enclosing {
    pub(super) fn find(paths: &Paths) -> Self {
        Self {
            job: named_job_running(paths),
            part_of: inside_job(paths)
                .map(Outer::Job)
                .or_else(|| inside_perf(paths).map(Outer::Measurement)),
        }
    }

    /// The job that keeps a `gatr job` started here from taking `gpu`: the
    /// enclosing one, unless it is known to hold that already. A measurement is
    /// not asked: it runs alone, so it has every card.
    pub(super) fn without_gpu(&self, gpu: &Gpu) -> Option<&JobView> {
        // Not `JobView::gpu`: an entry that cannot be read keeps others from the
        // cards, but is no leave to use one that another job may hold.
        let held = |job: &JobView| {
            let held = job.owner.as_ref().and_then(|owner| owner.gpu.as_ref());
            held.is_some_and(|held| held.covers(gpu))
        };
        self.job.as_ref().filter(|job| !held(job))
    }
}
