//! `gatr priority`: change the priority of a waiting job or measurement.

use std::env;
use std::io;

use super::{Status, setup};
use crate::exit;
use crate::gate::{JobState, measurement_live_quietly, read_perf, scan_jobs_quietly};
use crate::identity;
use crate::log::log;
use crate::queue::{WaiterKind, rewrite_record, scan_queue_quietly};
use crate::rank::{FairnessKey, Priority};
use crate::state::{ChangedBy, Paths, sanitize, with_budget_mutex};

/// What `gatr priority` found under the mutex.
enum Found {
    /// Nobody with the id waits, or holds anything.
    Unknown,
    /// It has started: there is no turn left to change.
    Started,
    /// Its ticket has no readable record.
    Unreadable,
    /// It is of gatr 0.2.0 or older, which knows no priorities.
    ByArrival,
    /// It is part of the job with this id, and has no priority of its own.
    Nested(String),
    /// It waits, and had this priority.
    Waiting { describe: String, was: Priority },
}

pub fn priority(id: &str, level: Priority) -> Result<Status, Status> {
    let paths = setup()?;
    let caller = ChangedBy {
        agent: identity::agent(),
        session: identity::session(),
        repo: identity::repo(&env::current_dir().unwrap_or_default()),
    };
    // Logged once the mutex is let go.
    let mut said = Vec::new();
    // An admission holds the mutex too: a job found waiting here is either
    // admitted after this change, or was not waiting any more. A measurement
    // can be past its last look at the queue, and still have its ticket for an
    // instant: then the change comes too late to matter. A ticket given back
    // between the read and the write of its record leaves the record behind,
    // which holds nobody back, and which the next measurement or `clean`
    // removes.
    let found = with_budget_mutex(&paths, || change(&paths, id, level, caller, &mut said));
    for line in said {
        log!("{line}");
    }
    let shown = format!("\"{}\"", sanitize(id));
    let refused = match found {
        Ok(Found::Waiting { describe, was }) if was == level => {
            log!("the priority of {describe} is {level} already");
            return Ok(0);
        }
        Ok(Found::Waiting { describe, was }) => {
            log!("the priority of {describe} is now {level} (it was {was})");
            return Ok(0);
        }
        Ok(Found::Unknown) => format!("no job or measurement {shown} waits (see `gatr status`)"),
        Ok(Found::Started) => {
            format!("{shown} has started already: a priority only orders those that wait")
        }
        Ok(Found::Unreadable) => {
            format!("the ticket of {shown} has no readable record (yet): try again")
        }
        Ok(Found::ByArrival) => format!(
            "{shown} was queued by gatr 0.2.0 or older, which goes by arrival whatever its priority"
        ),
        Ok(Found::Nested(parent)) => format!(
            "{shown} is part of job {}, and has no priority of its own",
            sanitize(&parent)
        ),
        Err(err) => format!("cannot change the priority of {shown}: {err}"),
    };
    log!("{refused}");
    Err(exit::USAGE.into())
}

/// Find `id` and give it `level`, noting `caller` if it is of another session.
fn change(
    paths: &Paths,
    id: &str,
    level: Priority,
    caller: ChangedBy,
    said: &mut Vec<String>,
) -> io::Result<Found> {
    // Before the queue: a job that was just admitted, or a measurement that
    // just took the lock, can still have its ticket.
    let (jobs, looks) = scan_jobs_quietly(paths, false)?;
    said.extend(looks);
    if jobs
        .iter()
        .any(|j| j.id == id && j.state != JobState::Ended)
    {
        return Ok(Found::Started);
    }
    if read_perf(paths).is_some_and(|r| r.owner.id == id) {
        let (live, warning) = measurement_live_quietly(paths, id)?;
        said.extend(warning);
        if live {
            return Ok(Found::Started);
        }
    }
    let (queue, looks) = scan_queue_quietly(paths, false)?;
    said.extend(looks);
    let Some(ticket) = queue.iter().find(|t| t.id == id && t.live) else {
        return Ok(Found::Unknown);
    };
    let Some(record) = &ticket.record else {
        return Ok(Found::Unreadable);
    };
    if ticket.goes_by_arrival() {
        return Ok(Found::ByArrival);
    }
    let owner = &record.owner;
    if ticket.kind == WaiterKind::Job && owner.job_size().is_none() {
        return Ok(Found::Nested(owner.nested_in.clone().unwrap_or_default()));
    }
    let found = Found::Waiting {
        describe: owner.describe(),
        was: owner.priority(),
    };
    if owner.priority() != level {
        let own = FairnessKey::new(&caller.session, &caller.repo) == owner.fairness_key();
        rewrite_record(paths, id, ticket.kind, |record| {
            record.owner.priority = Some(level);
            record.owner.priority_set_by = (!own).then_some(caller);
        })?;
    }
    Ok(found)
}
