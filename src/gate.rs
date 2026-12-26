//! The lock protocol, on the kernel's advisory file locks (`flock` on Unix,
//! `LockFileEx` on Windows), which are released when their holder exits
//! however it exits. Liveness is "is the lock held", never "is the pid alive";
//! on Windows a job's entry is also alive while its job object has processes.
//!
//! - **Job:** take `gate` shared (queued while a measurement holds it) →
//!   take the `budget.lock` mutex → look whether the job may start (see
//!   `budget.rs`); when it may not, release the mutex and `gate`, and wait
//!   (queued) holding neither, then start again; when only its disk can keep it
//!   waiting, release both to look at that, and start again at once (see
//!   `hold.rs`) → register an entry
//!   (`jobs/<id>.lock`, locked exclusive before it becomes visible, then
//!   `jobs/<id>.json`) → release the mutex, then `gate` → run the command,
//!   which keeps the entry alive → remove the entry once nothing of the job
//!   runs (or leave it for the next drain or `clean`, when something the
//!   command started still does).
//! - **Measurement:** take `gate` exclusive, in its turn (see the queue,
//!   below) → store its deadline in `gate` ([`state::set_gate_deadline`]) →
//!   lock `perf/<id>.lock` → write `perf.json` (draining) → wait until every
//!   entry's lock can be taken (each one taken is a job that ended: its files
//!   are removed) → restamp `perf.json` and the deadline with its expiry →
//!   run → release (`perf/<id>.lock` first, then `gate`).
//!
//! They cannot overlap: a job registers only while holding `gate` shared and a
//! measurement drains only while holding it exclusive, so when a drain starts
//! every job past the gate already has its entry, and no new one can
//! register.
//!
//! **The queue.** Waiters take turns through tickets in `queue/` (see
//! `queue.rs`), not by whoever looks first once `gate` is let go. A job takes
//! one when it first has to wait or to look at its disk, and gives it back once
//! registered; a measurement takes one before it first tries `gate`, and gives
//! it back once it holds `gate` or gives up.
//!
//! A ticket holds others back only while it counts: its waiter is alive and
//! still looking ([`TicketView::counts`]). One whose waiter stopped looking (a
//! stopped process), as the waiter it holds back watched it, is stalled, and
//! holds nobody back until it looks again.
//!
//! Who goes before whom is `rank.rs`'s to say, of what `turns.rs` reads: a
//! waiter's priority, which rises as it waits, then its arrival, and for a job
//! also when its session was last served. A waiter of gatr 0.2.0 goes by its
//! arrival alone, so none of this version of its kind waits behind it.
//!
//! 1. A measurement lets the queued jobs that go before it start first,
//!    whatever their size and whether or not they can start yet, every nested
//!    job among them, as its parent may be waiting for it, and no others
//!    ([`Turns::jobs_first`]): once it has taken `gate` exclusive it looks at
//!    the queue before it stores its deadline, and lets go and waits again
//!    while the ticket of such a job counts. So it may take `gate` while jobs
//!    that go after it still wait. Jobs never wait for a queued measurement,
//!    only for the one holding `gate`, so any other may start meanwhile (see
//!    `budget.rs`).
//! 2. Measurements go in their own order: one tries `gate` only while no
//!    measurement that goes before it counts ([`Turns::measurement_ahead`]),
//!    and looks again once it holds `gate`, for one whose record landed
//!    meanwhile.
//! 3. Neither starves the other, as both rise to high as they wait: a queued
//!    job waits for the measurements that go before it, for the jobs of its
//!    lane that do and for a place in the lane (see `budget.rs`), for a
//!    graphics card if it takes one (see `turns.rs`), and for a limited time
//!    while its disk is busy (see `hold.rs`); and a measurement for the
//!    measurements and jobs that go before it, none of which its disk holds
//!    back. From then on it holds `gate`, and no job starts. A stopped waiter of
//!    either kind stops counting once it is stalled. A measurement's `--drain`
//!    bounds only its wait for the running jobs, from when no queued job goes
//!    before it any more: its wait in the queue stops no job, as they keep
//!    starting until it takes `gate`.
//! 4. Jobs still go past a lapsed measurement, and give their ticket back
//!    once registered.
//! 5. `perf-extend` refuses to move a hold's expiry later while a job ticket
//!    counts ([`exit::QUEUED`]).
//!
//! The one exception is a measurement past its deadline
//! ([`PerfRecord::deadline`]): it is alive (else the kernel would have freed
//! `gate`) but stuck or forgotten, and jobs register past it without `gate`.
//! See [`Job::register`] for why that cannot let a job overlap a measurement
//! that still holds.
//!
//! **GPU jobs** (`gatr job --gpu`) do not start in low compute mode. One looks
//! at the mode on every look while it waits, and once more after its entry is in
//! place ([`enter_job`]). A switch of mode writes the mode before it looks at
//! the entries, so either the job sees the new mode there and gives up, or the
//! switch finds its entry and names it as a job that goes on.
//!
//! `perf.json` is the holder's only while `perf/<id>.lock` is held: a record a
//! killed measurement left names an id whose lock is free (see [`holder`]).
//! The deadline is in `gate` itself, written before anything else, so a
//! measurement stopped before it writes its record, or whose record is
//! damaged, still holds jobs back only until a known time.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
#[cfg(unix)]
use std::os::fd::OwnedFd;
use std::process::Command;
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::budget::{Admission, Admitted, Machine, Waiting, admit};
use crate::exit;
use crate::gpu::Gpu;
use crate::hold::Holding;
use crate::limit::cpu_count;
use crate::log::log;
use crate::mode::{Mode, read_mode, read_mode_quietly};
use crate::queue::{Ticket, TicketView, WaiterKind, Watcher, now_nanos};
use crate::state::{
    self, Owner, Paths, PerfKind, PerfRecord, read_json, remove_if_exists, set_gate_deadline,
    with_budget_mutex, with_perf_mutex, write_json,
};
use crate::sys;
use crate::time;
use crate::turns::Turns;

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

/// Whether a job holds the lock of its entry `file`. When none does, this
/// process now holds it shared, until `file` is dropped or unlocked.
///
/// Probed shared: only the job ever holds an entry's lock exclusive, so any
/// number of processes may look at once, and only the job makes a look find it
/// held. Probed exclusive, a look would take another one for the job, and a job
/// that ends while somebody looks would leave its entry behind.
fn lock_held_elsewhere(file: &File) -> io::Result<bool> {
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

/// Whether a measurement holds `gate`. Takes it shared for an instant when
/// none does.
pub fn gate_held(paths: &Paths) -> io::Result<bool> {
    let (held, warning) = gate_held_quietly(paths)?;
    if let Some(warning) = warning {
        log!("{warning}");
    }
    Ok(held)
}

/// [`gate_held`], returning what it would log (a failure to let go of the
/// instant's hold) rather than writing it: for a caller holding a lock,
/// which writes nothing until it has let go.
pub fn gate_held_quietly(paths: &Paths) -> io::Result<(bool, Option<String>)> {
    let gate = match OpenOptions::new().read(true).open(&paths.gate) {
        Ok(gate) => gate,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((false, None)),
        Err(err) => return Err(err),
    };
    match gate.try_lock_shared() {
        Ok(()) => {
            let warning = gate
                .unlock()
                .err()
                .map(|err| format!("cannot unlock {}: {err}", paths.gate.display()));
            Ok((false, warning))
        }
        Err(TryLockError::WouldBlock) => Ok((true, None)),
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
    read_perf_checked(paths).ok().flatten()
}

/// [`read_perf`], with the error of a record that still cannot be read or
/// parsed after the retries.
fn read_perf_checked(paths: &Paths) -> io::Result<Option<PerfRecord>> {
    retry_read(|| read_json(&paths.perf))
}

/// `read`'s record, asking up to [`READ_ATTEMPTS`] times while it fails.
fn retry_read<T>(mut read: impl FnMut() -> io::Result<Option<T>>) -> io::Result<Option<T>> {
    for _ in 1..READ_ATTEMPTS {
        match read() {
            Ok(record) => return Ok(record),
            Err(_) => thread::sleep(READ_RETRY),
        }
    }
    read()
}

/// Whether measurement `id` holds the lock: its `perf/<id>.lock` is held
/// exclusive, which it is from before it writes its record until it lets go
/// of `gate`.
///
/// Asked only about another process's measurement: by a job's look at the
/// [`holder`] (and `status`'s, and a measurement's while it waits for `gate`,
/// before it holds a lock of its own), by `perf-extend` and `perf-release`,
/// which run as their own commands, and by the inside check of `gatr job`,
/// `perf` and `perf-acquire` ([`inside_perf`]). A measurement never needs to
/// ask about itself.
///
/// Probed shared, for an instant: only the measurement ever holds this file
/// exclusive once it has a name (`clean` removes one holding it shared too),
/// so any number of processes may probe at once, and only the measurement
/// itself makes a probe find the lock held.
pub fn measurement_live(paths: &Paths, id: &str) -> io::Result<bool> {
    let (live, warning) = measurement_live_quietly(paths, id)?;
    if let Some(warning) = warning {
        log!("{warning}");
    }
    Ok(live)
}

/// [`measurement_live`], returning what it would log (a failure to let go of
/// the probe's hold) rather than writing it: for a caller holding the
/// `perf.lock` mutex, which writes nothing until it has let go.
pub fn measurement_live_quietly(paths: &Paths, id: &str) -> io::Result<(bool, Option<String>)> {
    if !state::valid_id(id) {
        return Ok((false, None));
    }
    let path = paths.perf_lock(id);
    let file = match OpenOptions::new().read(true).open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((false, None)),
        Err(err) => return Err(err),
    };
    match file.try_lock_shared() {
        Ok(()) => {
            let warning = file
                .unlock()
                .err()
                .map(|err| format!("cannot unlock {}: {err}", path.display()));
            Ok((false, warning))
        }
        Err(TryLockError::WouldBlock) => Ok((true, None)),
        Err(TryLockError::Error(err)) => Err(err),
    }
}

/// The measurement holding `gate`, as a job waiting for it sees it.
#[derive(Debug, Clone)]
pub struct Holder {
    /// Its record, if it can be read and is the holder's own (its
    /// measurement's lock is held): not one a killed measurement left.
    pub record: Option<PerfRecord>,
    /// Why `perf.json` cannot be read or parsed, when it cannot.
    pub unreadable: Option<String>,
    /// When jobs stop waiting for it: its record's, else the one stored in
    /// `gate` ([`state::gate_deadline`]).
    pub deadline: u64,
}

impl Holder {
    /// Whether jobs may now go ahead past it.
    pub fn lapsed(&self, now: u64) -> bool {
        now > self.deadline
    }

    /// Who it is, for messages.
    pub fn describe(&self) -> String {
        match &self.record {
            Some(r) => r.owner.describe(),
            None if self.unreadable.is_some() => {
                "a measurement whose record cannot be read".to_owned()
            }
            None => "a measurement with no record yet".to_owned(),
        }
    }
}

/// Look at the measurement holding `gate`, for a caller that found it held.
///
/// A record whose measurement's lock cannot be tried counts as the holder's,
/// and a deadline `gate` cannot tell is taken as far off: both keep jobs
/// waiting rather than let them past a measurement that may still run.
pub fn holder(paths: &Paths) -> Holder {
    let (record, unreadable) = match read_perf_checked(paths) {
        Ok(record) => (record, None),
        Err(err) => (None, Some(err.to_string())),
    };
    let record = record.filter(|r| measurement_live(paths, &r.owner.id).unwrap_or(true));
    let deadline = record.as_ref().map_or_else(
        || state::gate_deadline(paths).unwrap_or(u64::MAX),
        PerfRecord::deadline,
    );
    Holder {
        record,
        unreadable,
        deadline,
    }
}

/// A job's registration: its entry lock (held exclusive by this process, and
/// on Unix by its command too: see [`Job::share`]) and its description.
/// Dropping it lets go of this process's hold on the entry, then removes the
/// entry if nothing of the job runs any more.
pub struct Job {
    /// The entry lock; `Some` until the job is dropped.
    lock: Option<File>,
    paths: Paths,
    id: String,
    /// The job object its command runs in (Windows); see [`job_object_name`].
    #[cfg(windows)]
    job_object: Option<sys::JobObject>,
}

impl Job {
    /// Register `owner` as a running job.
    ///
    /// The entry's lock file is created under a temporary name, locked, and
    /// only then renamed into place, so every `jobs/<id>.lock` anyone can see
    /// is locked by a live job or was left by one that ended: whoever can
    /// take its lock may remove it, with no grace period and no race.
    ///
    /// On Windows this process then joins the job's job object (see
    /// [`sys::JobObject`]), whose name the description records.
    ///
    /// Called holding `gate` shared, or past a lapsed measurement: then the
    /// caller looks at the [`holder`] again once this returns, and backs off
    /// unless it is still lapsed. A measurement stores its deadline in `gate`
    /// before it drains, so one whose deadline this second look did not see
    /// drains after the entry was in place, and waits for it.
    ///
    /// Called holding the `budget.lock` mutex too (see `budget.rs`), which
    /// writes nothing until it has let go: what this has to say comes back
    /// with the registration, and on a failure the entry made so far comes
    /// back with the error ([`Unregistered`]), to be dropped (which may log)
    /// once the mutex is let go.
    pub fn register(paths: &Paths, owner: &Owner) -> (Result<Job, Unregistered>, Vec<String>) {
        let lock = match state::create_locked(&paths.job_lock(&owner.id)) {
            Ok(lock) => lock,
            Err(err) => return (Err(Unregistered { err, entry: None }), Vec::new()),
        };
        #[cfg(windows)]
        let (job_object, said) = join_job_object(&owner.id);
        #[cfg(unix)]
        let said = Vec::new();
        let job = Job {
            lock: Some(lock),
            paths: paths.clone(),
            id: owner.id.clone(),
            #[cfg(windows)]
            job_object,
        };
        let record = Owner {
            admitted: Some(time::now()),
            #[cfg(windows)]
            job_object: job.job_object.as_ref().map(|_| job_object_name(&owner.id)),
            ..owner.clone()
        };
        let registered = match write_json(&paths.job_json(&owner.id), &record) {
            Ok(()) => Ok(job),
            Err(err) => Err(Unregistered {
                err,
                entry: Some(Box::new(job)),
            }),
        };
        (registered, said)
    }

    /// Prepare `cmd` to keep this entry alive for as long as it, or anything
    /// it starts that keeps the copy, runs: a copy of the entry lock's
    /// descriptor that it inherits, its number in `GATR_JOB_FD`. Keep the
    /// returned descriptor until `cmd` has been spawned, then drop it.
    ///
    /// The copy shares the lock's open file description, which is what
    /// `flock` locks belong to, so the lock stays held until the last process
    /// holding the description exits or closes it. A copy that cannot be made
    /// is logged, and the entry then ends with this process.
    #[cfg(unix)]
    pub fn share(&self, cmd: &mut Command) -> Option<OwnedFd> {
        use std::os::fd::AsRawFd;
        match self.lock.as_ref().map(sys::inheritable_dup)? {
            Ok(fd) => {
                cmd.env("GATR_JOB_FD", fd.as_raw_fd().to_string());
                Some(fd)
            }
            Err(err) => {
                log!(
                    "cannot share the job's entry lock with its command ({err}): \
                     the entry ends with this process, not with the command"
                );
                None
            }
        }
    }

    /// The job object the job runs in, if it could be made.
    #[cfg(windows)]
    pub fn job_object(&self) -> Option<&sys::JobObject> {
        self.job_object.as_ref()
    }

    /// Nothing to prepare on Windows: a lock there belongs to the process
    /// that took it alone, so the command keeps the entry alive through the
    /// job object this process joined in [`register`](Self::register), whose
    /// membership the command inherits.
    #[cfg(windows)]
    pub fn share(&self, _cmd: &mut Command) {}

    /// Remove the entry, once this process has let go of it, unless something
    /// of the job still runs, with `pause` between the looks that tell.
    fn remove_if_ended(&self, pause: impl FnMut()) {
        let mut said = Vec::new();
        let last_look = || {
            said.clear();
            look(&self.paths, &self.id, true, &mut said).map(|view| view.state)
        };
        look_until_ended(last_look, pause);
        for line in said {
            log!("{line}");
        }
    }
}

/// A registration that failed: why, and the entry made so far, if any.
pub struct Unregistered {
    pub err: io::Error,
    /// Dropping it removes the entry again, and may log.
    pub entry: Option<Box<Job>>,
}

impl Drop for Job {
    fn drop(&mut self) {
        #[cfg(windows)]
        drop(self.job_object.take());
        if let Some(lock) = self.lock.take() {
            // On Unix the command shares this lock's open file description,
            // and unlocking it would free the entry for every process of the
            // job still running: only this copy is closed. On Windows the lock
            // is this process's alone, and a closed handle's lock is freed
            // late (see `state::unlock`), so it is unlocked first.
            if cfg!(windows) {
                state::unlock(&lock, &self.paths.job_lock(&self.id));
            }
            drop(lock);
        }
        // Removed now if nothing of the job runs any more; otherwise by the
        // first drain or `clean` after the rest of it has ended. On Windows
        // this process is itself a member of the job object: while its name
        // outlives the handle closed above (a process of the job holds one,
        // or someone is looking), this process counts as running.
        self.remove_if_ended(|| thread::sleep(LAST_LOOK_RETRY_DELAY));
    }
}

/// Looks an ending job takes at its own entry before it leaves it behind.
const LAST_LOOK_ATTEMPTS: u32 = 5;
const LAST_LOOK_RETRY_DELAY: Duration = Duration::from_millis(2);

/// `look` at the entry of a job that ends, again after a `pause` while it says
/// that the job runs. Somebody else's look can make it seem so for an instant:
/// on Windows by the handle it has to the job object, anywhere if it is an
/// older gatr's, which probes the entry's lock exclusive. Only for a moment, as
/// a process the job left running looks the same, and `gatr` is not to wait for
/// that one.
fn look_until_ended(mut look: impl FnMut() -> Option<JobState>, mut pause: impl FnMut()) {
    for _ in 1..LAST_LOOK_ATTEMPTS {
        if look() != Some(JobState::Running) {
            return;
        }
        pause();
    }
    look();
}

/// The name of job `id`'s job object, in the session's namespace.
#[cfg(windows)]
fn job_object_name(id: &str) -> String {
    format!(r"Local\gatr-job-{id}")
}

/// Create job `id`'s job object and join it, with what to log. On a failure
/// the job runs without one: its entry then ends with this process.
#[cfg(windows)]
fn join_job_object(id: &str) -> (Option<sys::JobObject>, Vec<String>) {
    let name = job_object_name(id);
    match sys::JobObject::create_and_join(&name) {
        Ok(object) => (Some(object), Vec::new()),
        Err(err) => (
            None,
            vec![format!(
                "cannot run the job in job object {name} ({err}): \
                 its entry ends with this process, not with the command"
            )],
        ),
    }
}

/// Whether entry `id` lives on past its lock being free: on Windows, while
/// its job object can be opened and still has processes. Its name lasts while
/// a handle to it is open, and those are held by the job's own processes (and
/// for an instant by whoever looks), so it goes once they are gone. On Unix
/// the command shares the lock itself, so a free lock is the whole answer.
#[cfg(windows)]
fn outlives_lock(id: &str) -> io::Result<bool> {
    sys::job_object_running(&job_object_name(id))
}

/// See the Windows version: on Unix a free lock is the whole answer.
#[cfg(unix)]
fn outlives_lock(_id: &str) -> io::Result<bool> {
    Ok(false)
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
        self.owner.as_ref().map_or_else(
            || format!("{} (registering)", state::sanitize(&self.id)),
            Owner::describe,
        )
    }

    /// The graphics cards the job holds while it runs: every one when its
    /// description cannot be read, failing closed.
    pub fn gpu(&self) -> Option<&Gpu> {
        const EVERY: &Gpu = &Gpu::Every;
        self.owner
            .as_ref()
            .map_or(Some(EVERY), |owner| owner.gpu.as_ref())
    }
}

/// Look at every entry under `jobs/`. With `remove_ended`, the files of every
/// entry whose job ended are removed (and its view says [`JobState::Ended`]),
/// as are descriptions left without a lock file.
pub fn scan_jobs(paths: &Paths, remove_ended: bool) -> io::Result<Vec<JobView>> {
    let (views, said) = scan_jobs_quietly(paths, remove_ended)?;
    for line in said {
        log!("{line}");
    }
    Ok(views)
}

/// [`scan_jobs`], returning what the looks would log rather than writing it:
/// for a caller holding the `budget.lock` mutex, which writes nothing until it
/// has let go.
pub fn scan_jobs_quietly(
    paths: &Paths,
    remove_ended: bool,
) -> io::Result<(Vec<JobView>, Vec<String>)> {
    let dir = match fs::read_dir(&paths.jobs) {
        Ok(dir) => dir,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), Vec::new())),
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
    let mut said = Vec::new();
    let views = locks
        .iter()
        .filter_map(|id| look(paths, id, remove_ended, &mut said))
        .collect();
    if remove_ended {
        // Looked at again, as a listing can miss a file created while it ran.
        // A description is written after its lock file and removed before
        // it, so one whose lock file is gone now belongs to no live job.
        for id in jsons.difference(&locks) {
            let json_path = paths.job_json(id);
            if !paths.job_lock(id).exists()
                && let Err(err) = remove_if_exists(&json_path)
            {
                said.push(format!("cannot remove {}: {err}", json_path.display()));
            }
        }
    }
    Ok((views, said))
}

/// Look at entry `id`: `None` if its lock file is gone. With `remove_ended`,
/// its files are removed if its job ended. What it has to say goes to `said`.
fn look(paths: &Paths, id: &str, remove_ended: bool, said: &mut Vec<String>) -> Option<JobView> {
    let lock_path = paths.job_lock(id);
    let json_path = paths.job_json(id);
    let view = |state| JobView {
        id: id.to_owned(),
        state,
        // A damaged description shows as registering rather than being
        // logged on every look of a drain.
        owner: read_json::<Owner>(&json_path).ok().flatten(),
    };
    let file = match OpenOptions::new().read(true).open(&lock_path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return None,
        Err(err) => {
            said.push(format!("cannot open {}: {err}", lock_path.display()));
            return Some(view(JobState::Unknown));
        }
    };
    // Whether this look took the lock: then it holds it until it lets go.
    let (state, taken) = match lock_held_elsewhere(&file) {
        Ok(true) => (JobState::Running, false),
        Ok(false) => match outlives_lock(id) {
            Ok(true) => (JobState::Running, true),
            Ok(false) => (JobState::Ended, true),
            Err(err) => {
                said.push(format!("cannot tell whether job {id} still runs: {err}"));
                (JobState::Unknown, true)
            }
        },
        Err(err) => {
            said.push(format!(
                "cannot try the lock of {}: {err}",
                lock_path.display()
            ));
            (JobState::Unknown, false)
        }
    };
    let view = view(state);
    if state == JobState::Ended && remove_ended {
        // Still holding its lock shared: the job, which would hold it
        // exclusive, is gone for good, and other lookers only remove too.
        for path in [&json_path, &lock_path] {
            if let Err(err) = remove_if_exists(path) {
                said.push(format!("cannot remove {}: {err}", path.display()));
            }
        }
    }
    if taken && let Err(err) = file.unlock() {
        said.push(format!("cannot unlock {}: {err}", lock_path.display()));
    }
    Some(view)
}

/// Whether this process runs inside the job `GATR_JOB_ID` names: it must be
/// part of that job, not merely carry its id (a daemon that left the job keeps
/// its environment). On Unix that means holding the entry lock's descriptor
/// the job's command inherited, numbered in `GATR_JOB_FD`, while its lock is
/// held; on Windows, running in the job's job object. Either still holds after
/// the job's `gatr` died, while its command runs.
pub fn inside_job(paths: &Paths) -> Option<String> {
    let id = env_job_id()?;
    member_of_job(paths, &id).ok()?.then_some(id)
}

/// The job `GATR_JOB_ID` names, if it is running, whether or not this process
/// is part of it.
pub fn named_job_running(paths: &Paths) -> Option<JobView> {
    running_job(paths, &env_job_id()?)
}

/// Job `id`, if it is running.
fn running_job(paths: &Paths, id: &str) -> Option<JobView> {
    let mut said = Vec::new();
    let view = look(paths, id, false, &mut said);
    for line in said {
        log!("{line}");
    }
    view.filter(|view| view.state == JobState::Running)
}

/// `GATR_JOB_ID`, if it is an id `gatr` makes.
fn env_job_id() -> Option<String> {
    let id = state::env_nonempty("GATR_JOB_ID")?.into_string().ok()?;
    state::valid_id(&id).then_some(id)
}

/// Whether this process holds job `id`'s inherited entry lock, still locked.
#[cfg(unix)]
fn member_of_job(paths: &Paths, id: &str) -> io::Result<bool> {
    let path = paths.job_lock(id);
    let fd = state::env_nonempty("GATR_JOB_FD")
        .and_then(|fd| fd.to_str()?.parse().ok())
        .ok_or_else(|| io::Error::other("GATR_JOB_FD names no descriptor"))?;
    // Before opening the entry: that could take a closed descriptor's number.
    if !sys::fd_is_file(fd, &path)? {
        return Ok(false);
    }
    let file = OpenOptions::new().read(true).open(&path)?;
    let held = lock_held_elsewhere(&file)?;
    if !held {
        state::unlock(&file, &path);
    }
    Ok(held)
}

/// Whether this process runs in job `id`'s job object. A job that runs without
/// one (its `gatr` could not make it) has no members.
#[cfg(windows)]
fn member_of_job(_paths: &Paths, id: &str) -> io::Result<bool> {
    sys::in_job_object(&job_object_name(id))
}

/// Whether `GATR_PERF_ID` names the measurement holding the lock (its
/// `perf/<id>.lock` is held): then this process runs inside it. Not the
/// record: a process left running by a killed measurement carries an id that
/// a record left behind may still name while a new measurement takes the lock.
pub fn inside_perf(paths: &Paths) -> Option<String> {
    let id = state::env_nonempty("GATR_PERF_ID")?.into_string().ok()?;
    measurement_live(paths, &id).ok()?.then_some(id)
}

/// Says what a waiter is waiting for, again only when it is something else.
#[derive(Default)]
pub struct WaitLog {
    last: Option<String>,
    /// [`hint`](Self::hint) was said.
    hinted: bool,
}

/// `; 2 waiting job(s) go before this one`, the end of a waiting job's message.
fn ahead_said(ahead: usize) -> String {
    match ahead {
        0 => "; no waiting job goes before this one".to_owned(),
        n => format!("; {n} waiting job(s) go before this one"),
    }
}

impl WaitLog {
    /// Waiting for the measurement that is `holder`. `ahead` counts the waiting
    /// jobs that go before a job, if that is known: asked once for each
    /// measurement, so that nobody reads the queue on every look beside it.
    pub fn holder(&mut self, holder: &Holder, ahead: impl FnOnce() -> Option<usize>) {
        let key = holder
            .record
            .as_ref()
            .map_or_else(|| holder.deadline.to_string(), |r| r.owner.id.clone());
        if self.last.as_ref() == Some(&key) {
            return;
        }
        let ahead = ahead().map(ahead_said).unwrap_or_default();
        match &holder.record {
            Some(r) => log!(
                "waiting: perf lock held by {} {}{ahead}",
                r.owner.describe(),
                r.held_until()
            ),
            None if holder.unreadable.is_some() => log!(
                "waiting: perf lock held, owner unknown (its record cannot be read; jobs go ahead after {}){ahead}",
                time::iso8601(holder.deadline)
            ),
            None => log!(
                "waiting: perf lock is being taken (jobs go ahead after {}){ahead}",
                time::iso8601(holder.deadline)
            ),
        }
        self.last = Some(key);
    }

    /// A measurement waiting for `ahead`, which goes before it.
    pub fn ahead(&mut self, ahead: &TicketView) {
        let key = format!("ahead {}", ahead.id);
        if self.last.as_ref() == Some(&key) {
            return;
        }
        log!("waiting: queued behind measurement {}", ahead.describe());
        self.last = Some(key);
    }

    /// A job waiting to be admitted, while no measurement holds the lock.
    /// Behind other waiters it says so once, whoever they are by then: a long
    /// queue moves all the time, and `gatr status` shows how it stands.
    pub fn admission(&mut self, why: &Waiting) {
        let ahead = why.ahead();
        let key = match why {
            Waiting::Behind { .. } => "behind".to_owned(),
            Waiting::Full { running, limit, .. } => format!("full {running} {limit}"),
            // It may be next for the card, and says when that changes.
            Waiting::CardHeld { id, .. } => format!("held {id} {}", ahead == 0),
            Waiting::CardAwaited { .. } => "awaited".to_owned(),
            // The figures differ on every look.
            Waiting::DiskBusy { .. } => "disk".to_owned(),
        };
        if self.last.as_ref() == Some(&key) {
            return;
        }
        let ahead = ahead_said(ahead);
        match why {
            Waiting::Behind { describe, .. } => {
                log!("waiting: queued behind job {describe}{ahead}");
            }
            Waiting::Full {
                lane,
                running,
                limit,
            } => log!("waiting: {running} of {limit} {lane} job(s) running{ahead}"),
            Waiting::CardHeld { gpu, describe, .. } => {
                log!("waiting: the GPU ({gpu}) is held by job {describe}{ahead}");
            }
            Waiting::CardAwaited { gpu, describe, .. } => {
                log!("waiting: queued for the GPU ({gpu}) behind job {describe}{ahead}");
            }
            Waiting::DiskBusy { busy, left } => log!(
                "waiting: the disk of {} is busy ({}); \
                 this job waits for it for {} at most{ahead}",
                busy.directory,
                busy.load,
                time::at_most(time::whole_secs(*left))
            ),
        }
        self.last = Some(key);
    }

    /// Say, once, how the job `owner` describes can see the queue, and move in
    /// it if it has a `ticket` and a priority of its own.
    pub fn hint(&mut self, owner: &Owner, ticket: Option<&Ticket>) {
        if self.hinted {
            return;
        }
        if ticket.is_some() && owner.job_size().is_some() {
            log!(
                "`gatr status` shows the queue; `gatr priority {} LEVEL` \
                 (high, normal or low) changes this job's priority",
                owner.id
            );
        } else {
            log!("`gatr status` shows the queue");
        }
        self.hinted = true;
    }

    /// A measurement letting the queued `jobs` go first.
    pub fn jobs_first(&mut self, jobs: &[&TicketView]) {
        let ids: Vec<_> = jobs.iter().map(|j| j.id.as_str()).collect();
        let key = format!("jobs {}", ids.join(" "));
        if self.last.as_ref() == Some(&key) {
            return;
        }
        log!("waiting: {} queued job(s) go first:", jobs.len());
        for job in jobs {
            log!("  {}", job.describe());
        }
        self.last = Some(key);
    }
}

/// Register a job, waiting while a measurement holds the lock and going past
/// one that lapsed, and while it may not start yet (see `budget.rs`). Queued
/// (see the module doc) from the first look that has to wait until it has
/// registered. Returns its registration and its place in its lane.
///
/// A GPU job is refused while low compute mode is on, and gives up when it comes
/// on before the job is registered, both with [`exit::LOW_COMPUTE`]. Once this
/// returns it counts as running, and goes on in any mode (see the module doc).
pub fn enter_job(paths: &Paths, owner: &Owner) -> Result<Admitted, Refusal> {
    // Part of a GPU job that runs, a nested one goes on with it.
    let may_start = |why| match (&owner.gpu, &owner.nested_in) {
        (None, _) => Ok(()),
        (Some(_), Some(parent)) if running_job(paths, parent).is_some() => Ok(()),
        (Some(_), _) => low_compute(paths, why),
    };
    may_start("low compute mode is on: no GPU jobs until the user runs `gatr mode normal`")?;
    let gave_way = || may_start("low compute mode came on: giving up; nothing was run");
    let admitted = wait_for_admission(paths, owner, &gave_way)?;
    gave_way()?;
    Ok(admitted)
}

/// The waiting of [`enter_job`], which asks `gave_way` before every look.
fn wait_for_admission(
    paths: &Paths,
    owner: &Owner,
    gave_way: &dyn Fn() -> Result<(), Refusal>,
) -> Result<Admitted, Refusal> {
    let fail = |err: io::Error| -> Refusal {
        log!("cannot register the job: {err}");
        exit::USAGE.into()
    };
    let gate = paths.open_gate().map_err(fail)?;
    let mut waiting = WaitLog::default();
    let mut said_once = SaidOnce::default();
    // When it tried to take a ticket, which is its arrival without one.
    let mut queued = None;
    let mut ticket: Option<Ticket> = None;
    let machine = Machine::with_cpus(cpu_count(owner.cpus.as_deref()));
    // Judges stalled jobs that go before this one by what this job itself
    // watched (see `queue.rs`).
    let mut watcher = Watcher::default();
    let mut holding = Holding::default();
    loop {
        gave_way()?;
        if let Some(ticket) = &mut ticket {
            ticket.look();
        }
        let watched = watcher.look(SystemTime::now(), Instant::now());
        // Taken on every look, whether or not it gets to ask: what it saw of the
        // disk before a measurement went ahead of it says nothing afterwards.
        let mut disk = holding.asking();
        match gate.try_lock_shared() {
            Ok(()) => {
                let (admitted, said) = admit(
                    paths,
                    owner,
                    &mut ticket,
                    &mut queued,
                    watched,
                    machine,
                    &mut disk,
                );
                holding.note(disk);
                match admitted {
                    Ok(Admission::Admitted(admitted)) => {
                        // Before `gate` is let go: a measurement that takes
                        // it next must not find the ticket of a job that has
                        // registered.
                        drop(ticket);
                        gate.unlock().map_err(fail)?;
                        said_once.log(said);
                        return Ok(admitted);
                    }
                    Ok(Admission::Waiting(why)) => {
                        gate.unlock().map_err(fail)?;
                        said_once.log(said);
                        wait_a_look(&why, owner, ticket.as_ref(), &mut waiting, &holding);
                        continue;
                    }
                    Ok(Admission::ReadDisk) => {
                        gate.unlock().map_err(fail)?;
                        said_once.log(said);
                        holding.read_disk();
                        continue;
                    }
                    Err(err) => {
                        state::unlock(&gate, &paths.gate);
                        said_once.log(said);
                        return Err(fail(err));
                    }
                }
            }
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(err)) => return Err(fail(err)),
        }
        if queued.is_none() {
            ticket = Ticket::join(paths, owner, WaiterKind::Job);
            queued = Some(ticket.as_ref().map_or_else(now_nanos, Ticket::arrived));
        }
        let held = holder(paths);
        if held.lapsed(time::now()) {
            let (admitted, said) = admit(
                paths,
                owner,
                &mut ticket,
                &mut queued,
                watched,
                machine,
                &mut disk,
            );
            holding.note(disk);
            said_once.log(said);
            let admitted = match admitted.map_err(fail)? {
                Admission::Admitted(admitted) => admitted,
                Admission::Waiting(why) => {
                    wait_a_look(&why, owner, ticket.as_ref(), &mut waiting, &holding);
                    continue;
                }
                Admission::ReadDisk => {
                    holding.read_disk();
                    continue;
                }
            };
            // `gate` let go meanwhile: the entry is in place, so whoever takes
            // it next drains after it. A plain registration, not a bypass.
            if gate.try_lock_shared().is_ok() {
                drop(ticket);
                gate.unlock().map_err(fail)?;
                return Ok(admitted);
            }
            // Still held, by the same lapsed measurement: a measurement that
            // stored its deadline after the first look drains after the entry
            // was in place.
            let again = holder(paths);
            let id = |h: &Holder| h.record.as_ref().map(|r| r.owner.id.clone());
            if again.lapsed(time::now()) && id(&again) == id(&held) {
                log!(
                    "bypassing: the perf lock of {} lapsed at {}; running anyway",
                    held.describe(),
                    time::iso8601(held.deadline)
                );
                return Ok(admitted);
            }
            // Another measurement, or a later deadline: look again from the
            // start, after the usual pause, so a record that keeps changing
            // cannot make this register and drop entries in a tight loop.
            drop(admitted);
            sleep();
            continue;
        }
        waiting.holder(&held, || {
            // A queue that cannot be read is reported once the job can start.
            let read = with_budget_mutex(paths, || Turns::read(paths, watched, false));
            let (turns, _) = read.ok()?;
            Some(turns.jobs_ahead(owner, turns.myself(owner, queued)))
        });
        waiting.hint(owner, ticket.as_ref());
        sleep();
    }
}

/// Say why the job `owner` describes waits, if it is news, and wait until its
/// next look.
fn wait_a_look(
    why: &Waiting,
    owner: &Owner,
    ticket: Option<&Ticket>,
    waiting: &mut WaitLog,
    holding: &Holding,
) {
    if let Some(pause) = holding.pause() {
        thread::sleep(pause);
        return;
    }
    waiting.admission(why);
    waiting.hint(owner, ticket);
    sleep();
}

/// What a waiter has said, so that a warning it meets on every look (a
/// damaged limit file, an entry it cannot open) is said once, not on every
/// poll.
#[derive(Default)]
struct SaidOnce(BTreeSet<String>);

impl SaidOnce {
    /// Log each of `lines` not said before.
    fn log(&mut self, lines: impl IntoIterator<Item = String>) {
        for line in lines {
            if !self.0.contains(&line) {
                log!("{line}");
                self.0.insert(line);
            }
        }
    }
}

/// What a measurement says, once, when it finds `gate` held shared: jobs
/// registering (or a look by `status` or `clean`), not another measurement.
const REGISTERING: &str = "waiting: jobs hold the perf lock shared as they register";

/// What a measurement says when low compute mode comes on before it measures.
const GAVE_WAY: &str = "low compute mode came on: giving up; nothing was measured";

/// What the end of a drain found.
enum Restamp {
    /// The record is stamped with its expiry: measure.
    Measuring,
    /// The record lapsed or is another's.
    Lost,
    /// Low compute mode came on, with the mode file's warning if it is
    /// damaged.
    LowCompute(Option<String>),
}

/// How a measurement ended without measuring, as an exit status.
pub type Refusal = i32;

/// A measurement holding the lock.
pub struct Measurement {
    paths: Paths,
    gate: File,
    /// `perf/<id>.lock`, held for as long as `gate` is.
    id_lock: File,
    pub id: String,
}

/// Whether `mode` refuses measurements and GPU jobs.
pub fn refused_in(mode: Mode) -> bool {
    mode == Mode::LowCompute
}

/// [`exit::LOW_COMPUTE`] with `why` said, if low compute mode is on.
fn low_compute(paths: &Paths, why: &str) -> Result<(), Refusal> {
    if refused_in(read_mode(paths)) {
        log!("{why}");
        return Err(exit::LOW_COMPUTE.into());
    }
    Ok(())
}

/// Report that measurement `id` lost its lock `when`, and give the status.
fn lost(id: &str, when: &str) -> Refusal {
    log!("LOST: perf lock {id} lapsed {when}");
    exit::LOST.into()
}

impl Measurement {
    /// Take the lock for `owner`: wait for `gate` in its turn (see the
    /// module doc), then for the running jobs to drain, then start the expiry
    /// of `expires_min` minutes. `gone` is asked between looks and gives up
    /// (status [`exit::USAGE`]) when it says the requester has gone.
    ///
    /// `drain_min` bounds the wait for the running jobs, from when this
    /// measurement holds `gate` with no queued job going before it (rule 1):
    /// it gives up with [`exit::DRAIN`] when that runs out, naming the jobs
    /// still running. Its wait in the queue has no bound, and stops no job.
    ///
    /// Refused while low compute mode is on, and given up (releasing what it
    /// holds) when it comes on before the drain has ended; both with
    /// [`exit::LOW_COMPUTE`].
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
        low_compute(
            paths,
            "low compute mode is on: no measurements until the user runs `gatr mode normal`",
        )?;
        let gate = paths
            .open_gate()
            .map_err(|e| fail("cannot open the gate", e))?;
        let mut waiting = WaitLog::default();
        let mut said_once = SaidOnce::default();
        // Given back (dropped) once `gate` is held, or on giving up.
        let mut ticket = Ticket::join(paths, &owner, WaiterKind::Measurement);
        let arrived = ticket.as_ref().map_or_else(now_nanos, Ticket::arrived);
        let read_turns = |watched, said_once: &mut SaidOnce| -> Result<Turns, Refusal> {
            let (turns, said) = with_budget_mutex(paths, || Turns::read(paths, watched, true))
                .map_err(|err| fail("cannot tell whose turn it is", err))?;
            said_once.log(said);
            Ok(turns)
        };
        // Judges stalled waiters by what this measurement itself watched, not
        // by the wall clock alone (see `queue.rs`).
        let mut watcher = Watcher::default();
        // `owner`, with the priority it has by the time it holds `gate`.
        let owner = loop {
            low_compute(paths, GAVE_WAY)?;
            if let Some(ticket) = &mut ticket {
                ticket.look();
            }
            let arrived = ticket.as_ref().map_or(arrived, Ticket::arrived);
            let watched = watcher.look(SystemTime::now(), Instant::now());
            let turns = read_turns(watched, &mut said_once)?;
            if let Some(ahead) = turns.measurement_ahead(turns.myself(&owner, Some(arrived))) {
                waiting.ahead(ahead);
            } else {
                match gate.try_lock() {
                    Ok(()) => {
                        // Looked at again holding `gate`, before the deadline
                        // is stored: until then no job takes this measurement
                        // for one holding. Rule 2 again, for a measurement
                        // whose record landed since the look above; then rule
                        // 1.
                        let turns = read_turns(watched, &mut said_once).inspect_err(|_| {
                            state::unlock(&gate, &paths.gate);
                        })?;
                        let me = turns.myself(&owner, Some(arrived));
                        let ahead = turns.measurement_ahead(me);
                        let jobs = turns.jobs_first(me);
                        if ahead.is_none() && jobs.is_empty() {
                            break turns.with_own_priority(&owner);
                        }
                        gate.unlock()
                            .map_err(|e| fail("cannot unlock the gate", e))?;
                        match ahead {
                            Some(ahead) => waiting.ahead(ahead),
                            None => waiting.jobs_first(&jobs),
                        }
                    }
                    Err(TryLockError::WouldBlock) => {
                        // Held shared only means jobs are registering, for an
                        // instant: said once. Held exclusive is another
                        // measurement.
                        if gate.try_lock_shared().is_ok() {
                            gate.unlock()
                                .map_err(|e| fail("cannot unlock the gate", e))?;
                            said_once.log([REGISTERING.to_owned()]);
                        } else {
                            waiting.holder(&holder(paths), || None);
                        }
                    }
                    Err(TryLockError::Error(err)) => {
                        return Err(fail("cannot lock the gate", err));
                    }
                }
            }
            if gone() {
                return Err(exit::USAGE.into());
            }
            sleep();
        };
        drop(ticket);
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
        // The deadline first: until this measurement has written its record,
        // it is all a job can read of it.
        if let Err(err) = set_gate_deadline(&gate, record.deadline()) {
            state::unlock(&gate, &paths.gate);
            return Err(fail(
                &format!("cannot store the deadline in {}", paths.gate.display()),
                err,
            ));
        }
        let id_lock = match state::create_locked(&paths.perf_lock(&id)) {
            Ok(file) => file,
            Err(err) => {
                state::unlock(&gate, &paths.gate);
                return Err(fail(
                    &format!("cannot lock {}", paths.perf_lock(&id).display()),
                    err,
                ));
            }
        };
        let measurement = Measurement {
            paths: paths.clone(),
            gate,
            id_lock,
            id,
        };
        if let Err(err) = with_perf_mutex(paths, || write_json(&paths.perf, &record)) {
            measurement.release();
            return Err(fail(&format!("cannot write {}", paths.perf.display()), err));
        }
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
            low_compute(&self.paths, GAVE_WAY)?;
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
        // Under the mutex `gatr mode` switches under too: a measurement it
        // saw draining as it turned the mode on sees the mode here.
        let restamped = with_perf_mutex(&self.paths, || {
            let Some(mut current) = read_json::<PerfRecord>(&self.paths.perf)? else {
                return Ok(Restamp::Lost);
            };
            let now = time::now();
            if current.owner.id != self.id || current.lapsed(now) {
                return Ok(Restamp::Lost);
            }
            // Its warning is logged once the mutex is let go.
            if let (Mode::LowCompute, warning) = read_mode_quietly(&self.paths) {
                return Ok(Restamp::LowCompute(warning));
            }
            current.draining = false;
            current.expires = Some(time::after_minutes(now, current.expires_min));
            set_gate_deadline(&self.gate, current.deadline())?;
            write_json(&self.paths.perf, &current)?;
            Ok(Restamp::Measuring)
        });
        match restamped {
            Ok(Restamp::Measuring) => Ok(()),
            Ok(Restamp::LowCompute(warning)) => {
                if let Some(warning) = warning {
                    log!("{warning}");
                }
                log!("{GAVE_WAY}");
                Err(exit::LOW_COMPUTE.into())
            }
            Ok(Restamp::Lost) => Err(lost(&self.id, nothing)),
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

    /// Let go: this measurement's own lock, then `gate`, then remove the
    /// record if it is still ours. The own lock first, so that nothing counts
    /// as inside this measurement once another can take `gate`; the record
    /// last, so that once it is gone so is the lock, and `perf-release` can
    /// wait for the first by watching the second.
    ///
    /// All of it under the `perf.lock` mutex, which `perf-extend` holds from
    /// its look at this measurement's lock to its new deadline in `gate`: so
    /// it never stores a deadline in a `gate` this measurement has let go of.
    /// What goes wrong is logged once the mutex is let go.
    pub fn release(self) {
        let Measurement {
            paths,
            gate,
            id_lock,
            id,
        } = self;
        let let_go = || -> Vec<String> {
            let mut failed = Vec::new();
            let id_lock_path = paths.perf_lock(&id);
            if let Err(err) = id_lock.unlock() {
                failed.push(format!("cannot unlock {}: {err}", id_lock_path.display()));
            }
            // Free now, so whoever removes it first (here, or `clean`) may.
            if let Err(err) = remove_if_exists(&id_lock_path) {
                failed.push(format!("cannot remove {}: {err}", id_lock_path.display()));
            }
            if let Err(err) = gate.unlock() {
                failed.push(format!("cannot unlock {}: {err}", paths.gate.display()));
            }
            let ours =
                read_json::<PerfRecord>(&paths.perf).map(|r| r.is_some_and(|r| r.owner.id == id));
            if let Err(err) = ours.and_then(|ours| {
                if ours {
                    remove_if_exists(&paths.perf)
                } else {
                    Ok(())
                }
            }) {
                failed.push(format!("cannot remove {}: {err}", paths.perf.display()));
            }
            failed
        };
        let failed = with_perf_mutex(&paths, || Ok(let_go())).unwrap_or_else(|err| {
            let mut failed = vec![format!(
                "cannot take {} ({err}): letting go without it",
                paths.perf_mutex.display()
            )];
            failed.extend(let_go());
            failed
        });
        drop((id_lock, gate));
        for line in failed {
            log!("{line}");
        }
    }

    /// Release and report: `status` (the measured command's), or
    /// [`exit::LOST`] if the lock had `lapsed` ([`lost`](Self::lost)) when the
    /// command ended.
    pub fn finish(self, status: i32, lapsed: bool) -> i32 {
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
    #[cfg_attr(
        miri,
        ignore = "thousands of file locks from 8 threads: too slow under Miri"
    )]
    fn probes_of_a_measurement_lock_never_take_each_other_for_its_holder() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().to_owned());
        paths.ensure().unwrap();
        // A killed measurement's lock: nobody holds it.
        File::create(paths.perf_lock("dead")).unwrap();
        let live = AtomicUsize::new(0);
        thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..500 {
                        if measurement_live(&paths, "dead").unwrap() {
                            live.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                });
            }
        });
        assert_eq!(
            live.load(Ordering::Relaxed),
            0,
            "a probe took another for a live measurement"
        );
        // Held exclusive, as its measurement holds it: live to every probe.
        let held = File::open(paths.perf_lock("dead")).unwrap();
        held.lock().unwrap();
        assert!(measurement_live(&paths, "dead").unwrap());
        held.unlock().unwrap();
        assert!(!measurement_live(&paths, "dead").unwrap());
        assert!(!measurement_live(&paths, "missing").unwrap());
        assert!(!measurement_live(&paths, "../escape").unwrap());
    }

    /// Job `id` as it is once it has let go of its lock, with its files.
    fn ending_job(paths: &Paths, id: &str) -> Job {
        paths.ensure().unwrap();
        File::create(paths.job_lock(id)).unwrap();
        fs::write(paths.job_json(id), "{}").unwrap();
        Job {
            lock: None,
            paths: paths.clone(),
            id: id.to_owned(),
            #[cfg(windows)]
            job_object: None,
        }
    }

    #[test]
    fn a_job_that_ends_while_somebody_looks_removes_its_entry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().to_owned());
        let job = ending_job(&paths, "ended");
        let looker = File::open(paths.job_lock("ended")).unwrap();
        assert!(!lock_held_elsewhere(&looker).unwrap());
        drop(job);
        assert!(!paths.job_json("ended").exists(), "its description is left");
        assert!(!paths.job_lock("ended").exists(), "its lock file is left");
    }

    /// As an older gatr looks: its probe is exclusive.
    #[test]
    fn a_job_that_seems_to_run_for_a_moment_removes_its_entry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().to_owned());
        let job = ending_job(&paths, "ended");
        let looker = File::open(paths.job_lock("ended")).unwrap();
        looker.lock().unwrap();
        job.remove_if_ended(|| looker.unlock().unwrap());
        assert!(!paths.job_json("ended").exists(), "its description is left");
        assert!(!paths.job_lock("ended").exists(), "its lock file is left");
    }

    #[test]
    fn a_job_that_something_still_runs_of_keeps_its_entry() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().to_owned());
        let job = ending_job(&paths, "left");
        let held = File::open(paths.job_lock("left")).unwrap();
        held.lock().unwrap();
        drop(job);
        assert!(paths.job_json("left").exists(), "its description is gone");
        assert!(running_job(&paths, "left").is_some());
        held.unlock().unwrap();
        assert!(running_job(&paths, "left").is_none());
    }

    #[test]
    fn an_ending_job_looks_again_only_while_it_seems_to_run() {
        let running = Some(JobState::Running);
        for (seen, looks) in [
            (vec![None], 1),
            (vec![Some(JobState::Ended)], 1),
            (vec![Some(JobState::Unknown)], 1),
            (vec![running, running, Some(JobState::Ended)], 3),
            (vec![running; 100], LAST_LOOK_ATTEMPTS),
        ] {
            let calls = Cell::new(0);
            let mut states = seen.iter().copied();
            let look = || {
                calls.set(calls.get() + 1);
                states.next().unwrap()
            };
            look_until_ended(look, || {});
            assert_eq!(calls.get(), looks, "{seen:?}");
        }
    }

    #[test]
    fn a_read_that_fails_for_a_moment_is_asked_again() {
        let calls = Cell::new(0);
        assert_eq!(
            retry_read(flaky(&calls, READ_ATTEMPTS - 1, Some(7))).unwrap(),
            Some(7)
        );
        assert_eq!(calls.get(), READ_ATTEMPTS);
    }

    #[test]
    fn a_missing_record_is_absent_at_once() {
        let calls = Cell::new(0);
        assert_eq!(retry_read(flaky(&calls, 0, None)).unwrap(), None);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn a_read_that_keeps_failing_is_an_error() {
        let calls = Cell::new(0);
        assert!(retry_read(flaky(&calls, u32::MAX, Some(7))).is_err());
        assert_eq!(calls.get(), READ_ATTEMPTS);
    }
}
