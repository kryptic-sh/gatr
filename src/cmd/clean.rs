//! `gatr clean`: remove what processes that ended left behind. Anything whose
//! lock is held belongs to a live process and is never touched.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

use super::{Status, paths};
use crate::exit;
use crate::gate::{JobState, scan_jobs};
use crate::log::log;
use crate::queue::scan_queue;
use crate::state::{PerfRecord, is_tmp_name, read_json, remove_if_exists, with_perf_mutex};

/// Seconds after which a temporary file is left over: a record is written and
/// renamed in well under a second, so one this old belongs to a writer that
/// died in between.
const TMP_STALE_SECS: u64 = 60;

pub fn clean() -> Result<Status, Status> {
    let paths = paths()?;
    if !paths.dir.exists() {
        return Ok(0);
    }
    let mut failed = false;
    let mut report = |what: String, result: io::Result<()>| {
        if let Err(err) = result {
            log!("{what}: {err}");
            failed = true;
        }
    };

    match scan_jobs(&paths, true) {
        Ok(jobs) => {
            for job in jobs.iter().filter(|j| j.state == JobState::Ended) {
                log!("removed the entry of ended job {}", job.describe());
            }
        }
        Err(err) => report(format!("cannot read {}", paths.jobs.display()), Err(err)),
    }

    match scan_queue(&paths, true) {
        Ok(tickets) => {
            for ticket in tickets.iter().filter(|t| !t.live) {
                log!("removed the ticket of gone waiter {}", ticket.describe());
            }
        }
        Err(err) => report(format!("cannot read {}", paths.queue.display()), Err(err)),
    }

    // A measurement record with nobody holding `gate` was left by one that
    // died. Holding `gate` shared while removing it keeps a new measurement
    // from taking the lock and writing its own record meanwhile.
    match OpenOptions::new().read(true).open(&paths.gate) {
        Ok(gate) => {
            if gate.try_lock_shared().is_ok() {
                let removed = with_perf_mutex(&paths, || {
                    let record = read_json::<PerfRecord>(&paths.perf).ok().flatten();
                    if paths.perf.exists() {
                        remove_if_exists(&paths.perf)?;
                    }
                    Ok(record)
                });
                match removed {
                    Ok(Some(record)) => log!(
                        "removed the record of ended measurement {}",
                        record.owner.describe()
                    ),
                    Ok(None) => {}
                    Err(err) => report(format!("cannot remove {}", paths.perf.display()), Err(err)),
                }
                crate::state::unlock(&gate, &paths.gate);
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => report(format!("cannot open {}", paths.gate.display()), Err(err)),
    }

    match fs::remove_file(&paths.old_budget) {
        Ok(()) => log!(
            "removed the job budget an older gatr set, which nothing reads any more: \
             set `gatr limit medium N` and `gatr limit large N` instead"
        ),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => report(
            format!("cannot remove {}", paths.old_budget.display()),
            Err(err),
        ),
    }

    if let Err(err) = remove_unlocked(&paths.perf_locks) {
        report(
            format!("cannot clean {}", paths.perf_locks.display()),
            Err(err),
        );
    }

    for dir in [&paths.dir, &paths.jobs, &paths.queue, &paths.perf_locks] {
        if let Err(err) = remove_old_tmp(dir) {
            report(format!("cannot clean {}", dir.display()), Err(err));
        }
    }

    Ok(if failed { exit::USAGE.into() } else { 0 })
}

/// Remove the measurements' own locks (`perf/<id>.lock`) that nobody holds:
/// left by measurements that were killed. A measurement holds its own from
/// before it becomes visible (see `state::create_locked`), so one that is free
/// belongs to no live measurement.
fn remove_unlocked(dir: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    for entry in entries {
        let entry = entry?;
        let lock = entry
            .file_name()
            .to_str()
            .is_some_and(|n| n.ends_with(".lock") && !is_tmp_name(n));
        if !lock || !entry.file_type()?.is_file() {
            continue;
        }
        remove_if_free(&entry.path())?;
    }
    Ok(())
}

/// Remove the file at `path` if nobody holds its lock exclusive, holding it
/// shared meanwhile. Shared, so that it never makes a probe of a
/// measurement's own lock (`gate::measurement_live`, shared too) take a free
/// lock for a held one: every holder these files have holds them exclusive.
fn remove_if_free(path: &Path) -> io::Result<()> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    match file.try_lock_shared() {
        Ok(()) => {
            remove_if_exists(path)?;
            crate::state::unlock(&file, path);
            Ok(())
        }
        Err(TryLockError::WouldBlock) => Ok(()),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

/// Remove the temporary files in `dir` older than [`TMP_STALE_SECS`] whose
/// lock nobody holds.
fn remove_old_tmp(dir: &Path) -> io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let cutoff = SystemTime::now() - Duration::from_secs(TMP_STALE_SECS);
    for entry in entries {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(is_tmp_name) {
            continue;
        }
        let meta = entry.metadata()?;
        if !meta.is_file() || meta.modified()? >= cutoff {
            continue;
        }
        // A lock file is locked before it is renamed into place: one still
        // held belongs to a live job, measurement or waiter, however old it
        // is.
        remove_if_free(&entry.path())?;
    }
    Ok(())
}
