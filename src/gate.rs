//! The lock protocol, on the kernel's advisory file locks (`flock` on Unix,
//! `LockFileEx` on Windows), which are released when their holder exits
//! however it exits. Liveness is "is the lock held", never "is the pid alive".
//!
//! - **Job:** take `gate` shared → register an entry (`jobs/<id>.lock`,
//!   locked exclusive before it becomes visible, then `jobs/<id>.json`) →
//!   release `gate` → run the command → remove the entry.
//! - **Measurement:** take `gate` exclusive → write `perf.json` (draining) →
//!   wait until every entry's lock can be taken (each one taken is a job that
//!   ended: its files are removed) → restamp `perf.json` with its expiry →
//!   run → release.
//!
//! They cannot overlap: a job registers only while holding `gate` shared and a
//! measurement drains only while holding it exclusive, so when a drain starts
//! every job past the gate already has its entry, and no new one can
//! register.
//!
//! The one exception is a measurement past its deadline
//! ([`PerfRecord::deadline`]): it is alive (else the kernel would have freed
//! `gate`) but stuck or forgotten, and jobs register past it without `gate`.
//! See [`Job::register`] for why that cannot let a job overlap a measurement
//! that still holds.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use crate::exit;
use crate::log::log;
use crate::state::{
    self, Owner, Paths, PerfKind, PerfRecord, read_json, remove_if_exists, with_perf_mutex,
    write_json,
};
use crate::time;

/// Seconds between looks while waiting, unless `GATR_POLL` says otherwise.
/// Each look is a few system calls, so it can be short.
pub const POLL_SECS: f64 = 1.0;

/// How long to wait between looks: `GATR_POLL` seconds (fractions allowed),
/// else [`POLL_SECS`].
pub fn poll() -> Duration {
    static POLL: OnceLock<Duration> = OnceLock::new();
    *POLL.get_or_init(|| {
        let default = Duration::from_secs_f64(POLL_SECS);
        let Some(raw) = state::env_nonempty("GATR_POLL") else {
            return default;
        };
        let parsed = raw
            .to_str()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .and_then(|secs| Duration::try_from_secs_f64(secs).ok())
            .filter(|d| !d.is_zero());
        parsed.unwrap_or_else(|| {
            log!(
                "ignoring GATR_POLL={}: not a positive number of seconds",
                raw.to_string_lossy()
            );
            default
        })
    })
}

pub fn sleep() {
    thread::sleep(poll());
}

/// Whether another process holds `file`'s lock exclusive or shared. When none
/// does, this process now holds it, until `file` is dropped or unlocked.
fn lock_held_elsewhere(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

/// Whether a measurement holds `gate`. Takes it shared for an instant when
/// none does.
pub fn gate_held(paths: &Paths) -> io::Result<bool> {
    let gate = match OpenOptions::new().read(true).open(&paths.gate) {
        Ok(gate) => gate,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    match gate.try_lock_shared() {
        Ok(()) => {
            state::unlock(&gate, &paths.gate);
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

/// Reads [`read_perf`] makes of a record that fails to read before taking it
/// as absent.
const READ_ATTEMPTS: u32 = 5;
const READ_RETRY: Duration = Duration::from_millis(10);

/// The current measurement record, read without the mutex.
///
/// A missing record is absent at once. Any other failure is tried again a
/// few times first: on Windows a reader may fail to open a file in the instant
/// it is being replaced (not seen here, but not ruled out either), and taking
/// that for "no record" would report a live measurement as LOST. One that
/// still cannot be read or parsed reads as absent, silently: this is asked on
/// every look while waiting, and `status` is where a damaged record is
/// reported.
pub fn read_perf(paths: &Paths) -> Option<PerfRecord> {
    retry_read(|| read_json(&paths.perf))
}

/// `read`'s record, asking up to [`READ_ATTEMPTS`] times while it fails.
fn retry_read<T>(mut read: impl FnMut() -> io::Result<Option<T>>) -> Option<T> {
    for _ in 1..READ_ATTEMPTS {
        match read() {
            Ok(record) => return record,
            Err(_) => thread::sleep(READ_RETRY),
        }
    }
    read().ok().flatten()
}

/// A job's registration: its entry lock (held exclusive by this process) and
/// its description. Dropping it removes both, then releases the lock.
pub struct Job {
    lock: File,
    lock_path: PathBuf,
    json_path: PathBuf,
}

impl Job {
    /// Register `owner` as a running job.
    ///
    /// The entry's lock file is created under a temporary name, locked, and
    /// only then renamed into place, so every `jobs/<id>.lock` anyone can see
    /// is locked by a live job or was left by one that ended: whoever can
    /// take its lock may remove it, with no grace period and no race.
    ///
    /// Called holding `gate` shared, or past a lapsed measurement: then the
    /// caller reads `perf.json` again once this returns, and backs off unless
    /// the same record is still lapsed. A measurement writes its record
    /// before it drains, so one whose record this second read did not see
    /// drains after the entry was in place, and waits for it.
    pub fn register(paths: &Paths, owner: &Owner) -> io::Result<Job> {
        let lock_path = paths.job_lock(&owner.id);
        let tmp = state::tmp_path(&lock_path);
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        let placed = match lock.try_lock() {
            Ok(()) => fs::rename(&tmp, &lock_path),
            Err(TryLockError::WouldBlock) => Err(io::Error::other(
                "a new entry was locked by another process",
            )),
            Err(TryLockError::Error(err)) => Err(err),
        };
        if let Err(err) = placed {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        let job = Job {
            lock,
            lock_path,
            json_path: paths.job_json(&owner.id),
        };
        write_json(&job.json_path, owner)?;
        Ok(job)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        // The description first: a description without its lock file is
        // garbage, a lock file without a description reads as registering.
        for path in [&self.json_path, &self.lock_path] {
            if let Err(err) = remove_if_exists(path) {
                log!("cannot remove {}: {err}", path.display());
            }
        }
        state::unlock(&self.lock, &self.lock_path);
    }
}

/// What looking at one `jobs/<id>.lock` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    /// Its lock is held: the job runs.
    Running,
    /// Its lock was free: the job ended or died.
    Ended,
    /// Its lock could not be tried; counted as running.
    Unknown,
}

/// One entry under `jobs/`.
#[derive(Debug, Clone)]
pub struct JobView {
    pub id: String,
    pub state: JobState,
    /// Its description; `None` while it registers, or if it was damaged.
    pub owner: Option<Owner>,
}

impl JobView {
    pub fn describe(&self) -> String {
        self.owner
            .as_ref()
            .map_or_else(|| format!("{} (registering)", self.id), Owner::describe)
    }
}

/// Look at every entry under `jobs/`. With `remove_ended`, the files of every
/// entry whose job ended are removed (and its view says [`JobState::Ended`]),
/// as are descriptions left without a lock file.
pub fn scan_jobs(paths: &Paths, remove_ended: bool) -> io::Result<Vec<JobView>> {
    let dir = match fs::read_dir(&paths.jobs) {
        Ok(dir) => dir,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err),
    };
    let mut locks = BTreeSet::new();
    let mut jsons = BTreeSet::new();
    for entry in dir {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else { continue };
        if state::is_tmp_name(name) {
            continue;
        }
        if let Some(id) = name.strip_suffix(".lock") {
            locks.insert(id.to_owned());
        } else if let Some(id) = name.strip_suffix(".json") {
            jsons.insert(id.to_owned());
        }
    }
    let mut views = Vec::new();
    for id in &locks {
        let lock_path = paths.job_lock(id);
        let json_path = paths.job_json(id);
        let file = match OpenOptions::new().read(true).open(&lock_path) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            Err(err) => {
                log!("cannot open {}: {err}", lock_path.display());
                views.push(JobView {
                    id: id.clone(),
                    state: JobState::Unknown,
                    owner: None,
                });
                continue;
            }
        };
        let state = match lock_held_elsewhere(&file) {
            Ok(true) => JobState::Running,
            Ok(false) => JobState::Ended,
            Err(err) => {
                log!("cannot try the lock of {}: {err}", lock_path.display());
                JobState::Unknown
            }
        };
        // A damaged description shows as registering rather than being
        // logged on every look of a drain.
        let owner = read_json::<Owner>(&json_path).ok().flatten();
        if state == JobState::Ended && remove_ended {
            // Still holding its lock, so no one else is removing it under us.
            for path in [&json_path, &lock_path] {
                if let Err(err) = remove_if_exists(path) {
                    log!("cannot remove {}: {err}", path.display());
                }
            }
        }
        if state == JobState::Ended {
            state::unlock(&file, &lock_path);
        }
        views.push(JobView {
            id: id.clone(),
            state,
            owner,
        });
    }
    if remove_ended {
        // Looked at again, as a listing can miss a file created while it ran.
        // A description is written after its lock file and removed before
        // it, so one whose lock file is gone now belongs to no live job.
        for id in jsons.difference(&locks) {
            let json_path = paths.job_json(id);
            if !paths.job_lock(id).exists()
                && let Err(err) = remove_if_exists(&json_path)
            {
                log!("cannot remove {}: {err}", json_path.display());
            }
        }
    }
    Ok(views)
}

/// Whether `GATR_JOB_ID` names a job that is running: then this process runs
/// inside it.
pub fn inside_job(paths: &Paths) -> Option<String> {
    let id = state::env_nonempty("GATR_JOB_ID")?.into_string().ok()?;
    if !state::valid_id(&id) {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .open(paths.job_lock(&id))
        .ok()?;
    let path = paths.job_lock(&id);
    let held = lock_held_elsewhere(&file).ok()?;
    if !held {
        state::unlock(&file, &path);
    }
    held.then_some(id)
}

/// Whether `GATR_PERF_ID` names the measurement holding the lock: then this
/// process runs inside it.
pub fn inside_perf(paths: &Paths) -> Option<String> {
    let id = state::env_nonempty("GATR_PERF_ID")?.into_string().ok()?;
    let record = read_perf(paths)?;
    (record.owner.id == id && gate_held(paths).ok()?).then_some(id)
}

/// Says once per measurement who a waiter is waiting for.
#[derive(Default)]
pub struct WaitLog {
    last: Option<String>,
}

impl WaitLog {
    pub fn holder(&mut self, record: Option<&PerfRecord>) {
        let key = record.map_or_else(String::new, |r| r.owner.id.clone());
        if self.last.as_ref() == Some(&key) {
            return;
        }
        match record {
            Some(r) => log!(
                "waiting: perf lock held by {} {}",
                r.owner.describe(),
                r.held_until()
            ),
            None => log!("waiting: perf lock is being taken"),
        }
        self.last = Some(key);
    }
}

/// Register a job, waiting while a measurement holds the lock and going past
/// one that lapsed.
pub fn enter_job(paths: &Paths, owner: &Owner) -> io::Result<Job> {
    let gate = paths.open_gate()?;
    let mut waiting = WaitLog::default();
    loop {
        match gate.try_lock_shared() {
            Ok(()) => {
                let job = Job::register(paths, owner);
                gate.unlock()?;
                return job;
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(err)) => return Err(err),
        }
        let record = read_perf(paths);
        if let Some(lapsed) = record.as_ref().filter(|r| r.lapsed(time::now())) {
            let job = Job::register(paths, owner)?;
            let still = read_perf(paths);
            if still
                .as_ref()
                .is_some_and(|r| r.owner.id == lapsed.owner.id && r.lapsed(time::now()))
            {
                log!(
                    "bypassing: the perf lock of {} lapsed at {}; running anyway",
                    lapsed.owner.describe(),
                    time::iso8601(lapsed.deadline())
                );
                return Ok(job);
            }
            // The record changed while registering: look again from the start.
            drop(job);
            continue;
        }
        waiting.holder(record.as_ref());
        sleep();
    }
}

/// How a measurement ended without measuring, as an exit status.
pub type Refusal = i32;

/// A measurement holding the lock.
pub struct Measurement {
    paths: Paths,
    gate: File,
    pub id: String,
}

/// Report that measurement `id` lost its lock `when`, and give the status.
fn lost(id: &str, when: &str) -> Refusal {
    log!("LOST: perf lock {id} lapsed {when}");
    exit::LOST.into()
}

impl Measurement {
    /// Take the lock for `owner`: wait for `gate`, then for the running jobs
    /// to drain (at most `drain_min` minutes), then start the expiry of
    /// `expires_min` minutes. `gone` is asked between looks and gives up
    /// (status [`exit::USAGE`]) when it says the requester has gone.
    pub fn acquire(
        paths: &Paths,
        owner: Owner,
        kind: PerfKind,
        drain_min: u32,
        expires_min: u32,
        gone: &dyn Fn() -> bool,
    ) -> Result<Measurement, Refusal> {
        let fail = |what: &str, err: io::Error| -> Refusal {
            log!("{what}: {err}");
            exit::USAGE.into()
        };
        let gate = paths
            .open_gate()
            .map_err(|e| fail("cannot open the gate", e))?;
        let mut waiting = WaitLog::default();
        loop {
            match gate.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(err)) => return Err(fail("cannot lock the gate", err)),
            }
            // Held shared only means jobs are registering, for an instant:
            // nothing to say. Held exclusive is another measurement.
            if gate.try_lock_shared().is_ok() {
                gate.unlock()
                    .map_err(|e| fail("cannot unlock the gate", e))?;
            } else {
                waiting.holder(read_perf(paths).as_ref());
            }
            if gone() {
                return Err(exit::USAGE.into());
            }
            sleep();
        }
        let id = owner.id.clone();
        let record = PerfRecord {
            owner,
            kind,
            draining: true,
            drain_until: time::after_minutes(time::now(), drain_min),
            expires_min,
            expires: None,
            released: false,
        };
        if let Err(err) = with_perf_mutex(paths, || write_json(&paths.perf, &record)) {
            state::unlock(&gate, &paths.gate);
            return Err(fail(&format!("cannot write {}", paths.perf.display()), err));
        }
        let measurement = Measurement {
            paths: paths.clone(),
            gate,
            id,
        };
        match measurement.drain(gone) {
            Ok(()) => Ok(measurement),
            Err(code) => {
                measurement.release();
                Err(code)
            }
        }
    }

    /// Wait for the running jobs to end, then start the expiry. The record
    /// is read again on every look, as the jobs read it: what they see is
    /// what counts.
    fn drain(&self, gone: &dyn Fn() -> bool) -> Result<(), Refusal> {
        let nothing = "while it waited for the jobs to drain; nothing was measured";
        let mut last = BTreeSet::new();
        loop {
            let jobs = scan_jobs(&self.paths, true).map_err(|err| {
                log!("cannot read {}: {err}", self.paths.jobs.display());
                Refusal::from(exit::USAGE)
            })?;
            let running: Vec<_> = jobs.iter().filter(|j| j.state != JobState::Ended).collect();
            if running.is_empty() {
                break;
            }
            let now = time::now();
            let Some(record) = self.record().filter(|r| !r.lapsed(now)) else {
                return Err(lost(&self.id, nothing));
            };
            if now >= record.drain_until {
                log!(
                    "giving up: the jobs did not drain by {}; still running:",
                    time::iso8601(record.drain_until)
                );
                for job in &running {
                    log!("  {}", job.describe());
                }
                return Err(exit::DRAIN.into());
            }
            let ids: BTreeSet<_> = running.iter().map(|j| j.id.clone()).collect();
            if ids != last {
                log!(
                    "perf lock held; waiting for {} running job(s), until {} at most:",
                    running.len(),
                    time::iso8601(record.drain_until)
                );
                for job in &running {
                    log!("  {}", job.describe());
                }
                last = ids;
            }
            if gone() {
                return Err(exit::USAGE.into());
            }
            sleep();
        }
        let restamped = with_perf_mutex(&self.paths, || {
            let Some(mut current) = read_json::<PerfRecord>(&self.paths.perf)? else {
                return Ok(None);
            };
            let now = time::now();
            if current.owner.id != self.id || current.lapsed(now) {
                return Ok(None);
            }
            current.draining = false;
            current.expires = Some(time::after_minutes(now, current.expires_min));
            write_json(&self.paths.perf, &current)?;
            Ok(Some(current))
        });
        match restamped {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(lost(&self.id, nothing)),
            Err(err) => {
                log!("cannot rewrite {}: {err}", self.paths.perf.display());
                Err(exit::USAGE.into())
            }
        }
    }

    /// The lock's record, if it is still this measurement's.
    pub fn record(&self) -> Option<PerfRecord> {
        read_perf(&self.paths).filter(|r| r.owner.id == self.id)
    }

    /// Whether the lock lapsed (or changed hands), so that jobs may have run
    /// beside this measurement.
    pub fn lost(&self) -> bool {
        self.record().is_none_or(|r| r.lapsed(time::now()))
    }

    /// Let go: release `gate`, then remove the record if it is still ours.
    /// In that order, so that once the record is gone so is the lock, and
    /// `perf-release` can wait for the first by watching the second.
    pub fn release(self) {
        state::unlock(&self.gate, &self.paths.gate);
        drop(self.gate);
        let removed = with_perf_mutex(&self.paths, || {
            if read_json::<PerfRecord>(&self.paths.perf)?.is_some_and(|r| r.owner.id == self.id) {
                remove_if_exists(&self.paths.perf)?;
            }
            Ok(())
        });
        if let Err(err) = removed {
            log!("cannot remove {}: {err}", self.paths.perf.display());
        }
    }

    /// Release and report: `status` (the measured command's), or
    /// [`exit::LOST`] if the lock lapsed while it ran.
    pub fn finish(self, status: i32) -> i32 {
        let lapsed = self.lost();
        let id = self.id.clone();
        self.release();
        if lapsed {
            lost(
                &id,
                "while it measured: its numbers may come from a busy machine",
            )
        } else {
            status
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A reader that fails `failures` times, then finds `found`, counting
    /// its calls in `calls`.
    fn flaky(
        calls: &Cell<u32>,
        failures: u32,
        found: Option<u8>,
    ) -> impl FnMut() -> io::Result<Option<u8>> + '_ {
        move || {
            calls.set(calls.get() + 1);
            if calls.get() <= failures {
                Err(io::Error::other("replaced just now"))
            } else {
                Ok(found)
            }
        }
    }

    #[test]
    fn a_read_that_fails_for_a_moment_is_asked_again() {
        let calls = Cell::new(0);
        assert_eq!(
            retry_read(flaky(&calls, READ_ATTEMPTS - 1, Some(7))),
            Some(7)
        );
        assert_eq!(calls.get(), READ_ATTEMPTS);
    }

    #[test]
    fn a_missing_record_is_absent_at_once() {
        let calls = Cell::new(0);
        assert_eq!(retry_read(flaky(&calls, 0, None)), None);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn a_read_that_keeps_failing_reads_as_absent() {
        let calls = Cell::new(0);
        assert_eq!(retry_read(flaky(&calls, u32::MAX, Some(7))), None);
        assert_eq!(calls.get(), READ_ATTEMPTS);
    }
}
