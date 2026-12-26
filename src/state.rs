//! The state directory: where it is, what is in it, and how its records are
//! read and written.
//!
//! - `gate`: the turnstile lock (see `gate.rs`). Its modification time is the
//!   deadline of the measurement holding it (see [`set_gate_deadline`]).
//! - `perf.json`: the current measurement's record, rewritten only under the
//!   `perf.lock` mutex.
//! - `perf/<id>.lock`: held by measurement `<id>` for as long as it holds
//!   `gate`, so that its record and its id are known to be its own.
//! - `jobs/<id>.lock` + `jobs/<id>.json`: one pair per running job.
//! - `queue/<id>.<kind>.lock` + `queue/<id>.<kind>.json`: one pair per waiter,
//!   `<kind>` `job` for a job waiting for a measurement, `measurement` for a
//!   measurement waiting to take `gate`. The lock file's modification time is
//!   when the waiter counts as stalled unless it looks again (see `queue.rs`).
//! - `mode`: present while low compute mode is on (see `mode.rs`);
//!   `mode.lock`: the mutex a switch of mode holds until the running jobs
//!   follow it (see [`with_switch_mutex`]).
//! - `medium-limit`, `large-limit`: how many jobs of that size may run at
//!   once, on one line, each present while it is set; `budget.lock`: the mutex
//!   every job's admission and every change of a limit take (see `budget.rs`).
//! - `disk-limit`: `on` or `off`, whether jobs wait while their disk is busy,
//!   present once that is set (see `hold.rs`), changed under `budget.lock` too.
//! - `budget`: the job budget of gatr 0.2.0 and older, ignored; `clean`
//!   removes it.
//! - `last-served.json`: when each session was last served a job of each size
//!   and graphics card (`rank.rs`), written under `budget.lock` too.
//! - `.NAME.tmp`: a record being written, renamed over `NAME` when complete.

use std::borrow::Cow;
use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::gpu::Gpu;
use crate::rank::{FairnessKey, Priority};
use crate::size::{Lane, Size};
use crate::time;

/// Minutes a measurement's deadline may pass before jobs stop honouring it.
pub const STALE_MARGIN_MIN: u32 = 30;

/// Default minutes a measurement holds the lock, counted from the end of its
/// drain.
pub const PERF_EXPIRES_MIN: u32 = 60;

/// Default minutes a measurement waits for running jobs before it gives up.
/// New jobs wait all through the drain, so it is short against
/// [`PERF_EXPIRES_MIN`], while still outlasting a typical build or test run.
pub const DRAIN_MIN: u32 = 30;

/// Paths inside the state directory.
#[derive(Debug, Clone)]
pub struct Paths {
    pub dir: PathBuf,
    pub gate: PathBuf,
    pub perf: PathBuf,
    pub perf_mutex: PathBuf,
    /// Held by a switch of mode (see [`with_switch_mutex`]).
    pub switch_mutex: PathBuf,
    /// The measurements' own locks, `perf/<id>.lock`.
    pub perf_locks: PathBuf,
    pub jobs: PathBuf,
    /// The waiters' tickets (see `queue.rs`).
    pub queue: PathBuf,
    pub mode: PathBuf,
    /// The job budget gatr 0.2.0 and older kept: only `clean` looks at it.
    pub old_budget: PathBuf,
    pub budget_mutex: PathBuf,
    /// Whether a busy disk holds jobs back (see `hold.rs`).
    pub disk_limit: PathBuf,
    /// When each session was last served (see `turns.rs`).
    pub last_served: PathBuf,
}

/// Why the state directory could not be found.
#[derive(Debug)]
pub struct NoHome;

impl fmt::Display for NoHome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if cfg!(windows) {
            f.write_str("cannot find the state directory: set GATR_DIR, USERPROFILE or HOME")
        } else {
            f.write_str("cannot find the state directory: set GATR_DIR or HOME")
        }
    }
}

/// An environment variable's value, if it is set and not empty.
pub fn env_nonempty(name: &str) -> Option<OsString> {
    env::var_os(name).filter(|v| !v.is_empty())
}

impl Paths {
    /// `GATR_DIR`, else `$XDG_CACHE_HOME/gatr` (Unix, when set to an absolute
    /// path), else `~/.cache/gatr` with `~` from `HOME` (Unix) or
    /// `USERPROFILE`, then `HOME` (Windows).
    pub fn resolve() -> Result<Paths, NoHome> {
        let dir = if let Some(dir) = env_nonempty("GATR_DIR") {
            PathBuf::from(dir)
        } else {
            default_dir().ok_or(NoHome)?
        };
        Ok(Paths::at(dir))
    }

    /// The paths inside `dir`.
    pub fn at(dir: PathBuf) -> Paths {
        Paths {
            gate: dir.join("gate"),
            perf: dir.join("perf.json"),
            perf_mutex: dir.join("perf.lock"),
            switch_mutex: dir.join("mode.lock"),
            perf_locks: dir.join("perf"),
            jobs: dir.join("jobs"),
            queue: dir.join("queue"),
            mode: dir.join("mode"),
            old_budget: dir.join("budget"),
            budget_mutex: dir.join("budget.lock"),
            disk_limit: dir.join("disk-limit"),
            last_served: dir.join("last-served.json"),
            dir,
        }
    }

    /// Create the directories if they are missing.
    pub fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(&self.jobs)?;
        fs::create_dir_all(&self.queue)?;
        fs::create_dir_all(&self.perf_locks)
    }

    pub fn job_lock(&self, id: &str) -> PathBuf {
        self.jobs.join(format!("{id}.lock"))
    }

    pub fn job_json(&self, id: &str) -> PathBuf {
        self.jobs.join(format!("{id}.json"))
    }

    /// The limit set on `lane` (see `budget.rs`).
    pub fn limit(&self, lane: Lane) -> PathBuf {
        self.dir.join(format!("{lane}-limit"))
    }

    /// Measurement `id`'s own lock.
    pub fn perf_lock(&self, id: &str) -> PathBuf {
        self.perf_locks.join(format!("{id}.lock"))
    }

    /// The gate file, opened for locking (created if missing).
    pub fn open_gate(&self) -> io::Result<File> {
        open_lock_file(&self.gate)
    }
}

#[cfg(unix)]
fn default_dir() -> Option<PathBuf> {
    if let Some(cache) = env_nonempty("XDG_CACHE_HOME").map(PathBuf::from)
        && cache.is_absolute()
    {
        return Some(cache.join("gatr"));
    }
    env_nonempty("HOME").map(|home| PathBuf::from(home).join(".cache").join("gatr"))
}

#[cfg(windows)]
fn default_dir() -> Option<PathBuf> {
    env_nonempty("USERPROFILE")
        .or_else(|| env_nonempty("HOME"))
        .map(|home| PathBuf::from(home).join(".cache").join("gatr"))
}

/// Open (creating if missing) a file that exists only to be locked.
pub fn open_lock_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
}

/// Create the file `path` locked exclusive by this process: created and locked
/// under [`tmp_path`], then renamed into place, so that a file anyone finds at
/// `path` is locked by a live holder or was left by one that ended, and
/// whoever can take its lock may remove it.
pub fn create_locked(path: &Path) -> io::Result<File> {
    create_locked_with(path, |_| Ok(()))
}

/// [`create_locked`], running `prepare` on the locked file before it is
/// renamed into place, so that what it sets is there when anyone sees it.
pub fn create_locked_with(
    path: &Path,
    prepare: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<File> {
    let tmp = tmp_path(path);
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let placed = match file.try_lock() {
        Ok(()) => prepare(&file).and_then(|()| fs::rename(&tmp, path)),
        Err(TryLockError::WouldBlock) => Err(io::Error::other(
            "a new lock file was locked by another process",
        )),
        Err(TryLockError::Error(err)) => Err(err),
    };
    if let Err(err) = placed {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(file)
}

/// The latest deadline [`set_gate_deadline`] stores, 9999-12-31T23:59:59Z:
/// every OS can represent it, where a later one could overflow `SystemTime`.
/// A deadline that late holds jobs back as long as any later one would.
pub const LATEST_DEADLINE: u64 = 253_402_300_799;

/// Make `deadline` (Unix seconds) the deadline anyone can read with
/// [`gate_deadline`], through `gate`, an open handle to the gate file.
///
/// It is the file's modification time, not its content: on Windows a
/// measurement's exclusive lock on `gate` denies every other process reads of
/// the content, but not of the file's times. A measurement sets it through
/// the handle it holds `gate` with.
pub fn set_gate_deadline(gate: &File, deadline: u64) -> io::Result<()> {
    gate.set_modified(UNIX_EPOCH + Duration::from_secs(deadline.min(LATEST_DEADLINE)))
}

/// The deadline [`set_gate_deadline`] last stored: once past it, jobs stop
/// waiting for whoever holds `gate`. Until a measurement has stored its own, the
/// one its predecessor left stands, or the time the file was created.
pub fn gate_deadline(paths: &Paths) -> io::Result<u64> {
    let modified = fs::metadata(&paths.gate)?.modified()?;
    Ok(modified
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs()))
}

/// The temporary name `path` is written under before it is renamed into place:
/// `.NAME.tmp` beside it, which no reader looks at.
pub fn tmp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map_or_else(OsString::new, |n| n.to_os_string());
    let mut tmp = OsString::from(".");
    tmp.push(name);
    tmp.push(".tmp");
    path.with_file_name(tmp)
}

/// Whether a directory entry's name is one [`tmp_path`] makes.
pub fn is_tmp_name(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".tmp")
}

/// Write `bytes` to `path` whole: to [`tmp_path`] first, then renamed over
/// `path`, so a reader sees the old content or the new, never part of it.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = tmp_path(path);
    // No fsync: a record describes live processes, which a crash ends too.
    let written = File::create(&tmp).and_then(|mut f| f.write_all(bytes));
    if let Err(err) = written {
        // Only a file this call created is removed: a directory in the way
        // (or anything else) is left for the person to see.
        if fs::symlink_metadata(&tmp).is_ok_and(|m| m.is_file()) {
            let _ = fs::remove_file(&tmp);
        }
        return Err(err);
    }
    fs::rename(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// Write `value` as JSON with [`write_atomic`].
pub fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    write_atomic(path, &bytes)
}

/// Read a JSON record: `None` when the file does not exist, an error when it
/// cannot be read or parsed.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Remove a file, treating one that is already gone as removed.
pub fn remove_if_exists(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Release `file`'s lock now rather than when it is closed: Windows frees
/// the lock of a closed handle only after a delay that "depends upon
/// available system resources" (`LockFileEx` documentation), and the next
/// holder should not wait for it. A failure is logged; closing the file still
/// releases the lock, later.
pub fn unlock(file: &File, path: &Path) {
    if let Err(err) = file.unlock() {
        crate::log::log!("cannot unlock {}: {err}", path.display());
    }
}

/// Run `f` holding the `perf.lock` mutex, which every rewrite of `perf.json`
/// takes so that two read-modify-writes never interleave. It is a kernel
/// lock, so a holder that dies frees it.
pub fn with_perf_mutex<T>(paths: &Paths, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    with_mutex(&paths.perf_mutex, f)
}

/// Run `f` holding the `budget.lock` mutex, which every job's admission takes
/// from its look at the lanes to its entry being in place, and every change
/// of a lane's limit or of a waiter's ticket takes, as does a measurement's
/// look at the queue (see `budget.rs`).
pub fn with_budget_mutex<T>(paths: &Paths, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    with_mutex(&paths.budget_mutex, f)
}

/// How long a switch of mode waits for another to finish. Far longer than one
/// takes, so that running into it means the other is stopped.
const SWITCH_WAIT: Duration = Duration::from_secs(10);

/// How often a waiting switch looks again.
const SWITCH_POLL: Duration = Duration::from_millis(20);

/// Run `f` holding the `mode.lock` mutex, which a switch of mode holds from
/// writing the mode until the running jobs follow it, so that the jobs end up
/// in the mode written last. `perf.lock` is taken inside it, never the other
/// way round, and nothing but a switch takes it: one stopped while it holds
/// this one alone keeps no job and no measurement waiting. Another switch gives
/// up after [`SWITCH_WAIT`], having changed nothing.
pub fn with_switch_mutex<T>(paths: &Paths, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let path = &paths.switch_mutex;
    let mutex = open_lock_file(path)?;
    let start = Instant::now();
    loop {
        match mutex.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if start.elapsed() < SWITCH_WAIT => {
                thread::sleep(SWITCH_POLL);
            }
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "another `gatr mode` has not finished after {} seconds (it holds {}): \
                         if it is stopped, resume or end it, and try again",
                        SWITCH_WAIT.as_secs(),
                        path.display()
                    ),
                ));
            }
            Err(TryLockError::Error(err)) => return Err(err),
        }
    }
    let result = f();
    unlock(&mutex, path);
    result
}

/// Run `f` holding the kernel lock on `path` exclusive, waiting for it.
fn with_mutex<T>(path: &Path, f: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let mutex = open_lock_file(path)?;
    mutex.lock()?;
    let result = f();
    unlock(&mutex, path);
    result
}

/// Who changed a waiter's priority (`gatr priority`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedBy {
    pub agent: String,
    pub session: String,
    pub repo: String,
}

/// Who holds a lock and what for: the part of a record that describes a job
/// or a measurement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    pub id: String,
    pub agent: String,
    pub session: String,
    pub host: String,
    pub repo: String,
    pub cwd: String,
    pub what: String,
    /// The command's words, as given.
    pub command: Vec<String>,
    /// Display only: liveness is the lock, never the pid.
    pub pid: u32,
    /// Unix seconds.
    pub started: u64,
    /// Unix seconds when a job was registered to run, which is later than
    /// [`started`](Self::started) if it had to wait. Only in a job's entry, and
    /// not in one of gatr 0.2.0 or older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admitted: Option<u64>,
    /// A job's job object (Windows), when it runs in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_object: Option<String>,
    /// The CPUs a job's `gatr` could use as it started (Linux, Windows), of
    /// which low compute mode takes the highest. A nested job that inherited
    /// its CPUs from its parent has its parent's here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<Vec<usize>>,
    /// Those of [`cpus`](Self::cpus) the job runs on in normal mode, from its
    /// size, which `gatr mode normal` puts it back on. A job of gatr 0.2.0 or
    /// older records none: all of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_cpus: Option<Vec<usize>>,
    /// A job's size (`gatr job --size`). `None` for a measurement, a nested
    /// job, and a job recorded by gatr 0.2.0 or older: see
    /// [`job_size`](Self::job_size).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<Size>,
    /// How soon it is needed (`--priority`, or `gatr priority` since): normal
    /// for a nested job, which has none of its own. `None` for one recorded by
    /// gatr 0.2.0 or older, which goes by arrival (see `turns.rs`), and stays
    /// so when the record is written again: see [`priority`](Self::priority()).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
    /// Who set that priority, when it was another session than its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority_set_by: Option<ChangedBy>,
    /// The running job a nested one was started from inside, and is no longer
    /// part of (a process that closed the inherited `GATR_JOB_FD`, as
    /// Python's `close_fds` does). Its parent already holds a place in a
    /// lane, and waiting for one could wait for itself: it holds none and
    /// waits for none (see `budget.rs`). A process that left a job and kept
    /// its `GATR_JOB_ID` (a daemon it started) is nested the same way for as
    /// long as that job runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nested_in: Option<String>,
    /// The graphics cards a job takes (`gatr job --gpu`). `None` for none, and
    /// for a job recorded by gatr 0.2.0 or older.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<Gpu>,
    /// The job slots gatr 0.2.0 recorded in place of a size, read and never
    /// written: 0 for a nested job, which it marked in no other way.
    #[serde(default, skip_serializing)]
    pub slots: Option<u32>,
}

impl Owner {
    /// The size of the job this describes: medium for one that records none.
    /// `None` for a nested job, which is part of its parent.
    pub fn job_size(&self) -> Option<Size> {
        (!self.is_nested()).then(|| self.size.unwrap_or_default())
    }

    /// Whether this describes a nested job (see [`nested_in`](Self::nested_in)),
    /// one of gatr 0.2.0 included.
    pub fn is_nested(&self) -> bool {
        self.nested_in.is_some() || self.slots == Some(0)
    }

    /// Its priority: normal for one that records none.
    pub fn priority(&self) -> Priority {
        self.priority.unwrap_or_default()
    }

    /// The lane the job this describes runs in, if it is in one.
    pub fn lane(&self) -> Option<Lane> {
        self.job_size().and_then(Size::lane)
    }

    /// Who it is counted for among the waiters (see `rank.rs`).
    pub fn fairness_key(&self) -> FairnessKey {
        FairnessKey::new(&self.session, &self.repo)
    }

    /// `AGENT (ID, session SESSION) in REPO on HOST: WHAT`, [`sanitize`]d for
    /// a terminal: every part of it comes from a record anyone could write.
    pub fn describe(&self) -> String {
        format!(
            "{} ({}, session {}) in {} on {}: {}",
            sanitize(&self.agent),
            sanitize(&self.id),
            sanitize(&self.session),
            sanitize(&self.repo),
            sanitize(&self.host),
            sanitize(&self.what)
        )
    }

    /// The command, quoted for a POSIX shell, each word [`sanitize`]d for a
    /// terminal first: for reading, not for pasting into a shell.
    pub fn command_line(&self) -> String {
        self.command
            .iter()
            .map(|w| shell_quote(&sanitize(w)))
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// A character a terminal could act on rather than show: C0 and C1 controls
/// (ESC starts escape sequences, and the C1 CSI one), DEL, and the Unicode
/// BiDi embeddings, overrides and isolates, which reorder what follows them.
fn is_disallowed_control(c: char) -> bool {
    matches!(
        c,
        '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

/// `text` safe to print to a terminal: tabs and line breaks become spaces, and
/// every other [`is_disallowed_control`] character is dropped. Borrowed when
/// there is nothing to change. As hudr's `format::sanitize_text` does.
pub fn sanitize(text: &str) -> Cow<'_, str> {
    if !text.chars().any(is_disallowed_control) {
        return Cow::Borrowed(text);
    }
    Cow::Owned(
        text.chars()
            .filter_map(|c| match c {
                '\t' | '\n' | '\r' => Some(' '),
                c if is_disallowed_control(c) => None,
                c => Some(c),
            })
            .collect(),
    )
}

/// `json`, a whole JSON text, with every [`is_disallowed_control`] character in
/// its strings escaped: it parses to the same value. serde has escaped those
/// below a space, so the ones left there are the line breaks of the layout.
pub fn escape_json(json: &str) -> String {
    let mut escaped = String::with_capacity(json.len());
    for c in json.chars() {
        if c > ' ' && is_disallowed_control(c) {
            escaped.push_str(&format!("\\u{:04x}", u32::from(c)));
        } else {
            escaped.push(c);
        }
    }
    escaped
}

/// `word` as a POSIX shell would need it written: bare when it holds only
/// characters no shell treats specially, else in single quotes.
pub fn shell_quote(word: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// How the measurement holding the lock was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PerfKind {
    /// `gatr perf`: released when its command exits.
    Perf,
    /// `gatr perf-acquire`: held by a detached holder until `perf-release`.
    PerfAcquire,
}

/// The current measurement's record, `perf.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PerfRecord {
    #[serde(flatten)]
    pub owner: Owner,
    pub kind: PerfKind,
    /// Still waiting for running jobs to finish.
    pub draining: bool,
    /// Unix seconds when the drain gives up.
    pub drain_until: u64,
    /// Minutes the lock holds once the drain ends.
    pub expires_min: u32,
    /// Unix seconds when the lock expires; set when the drain ends.
    pub expires: Option<u64>,
    /// `perf-release` asked the holder to let go.
    pub released: bool,
}

impl PerfRecord {
    /// When the lock stops holding jobs back: [`STALE_MARGIN_MIN`] past the
    /// end of the drain while draining, past the expiry after.
    pub fn deadline(&self) -> u64 {
        let end = match (self.draining, self.expires) {
            (false, Some(expires)) => expires,
            _ => self.drain_until,
        };
        time::after_minutes(end, STALE_MARGIN_MIN)
    }

    /// Whether jobs may now go ahead past this measurement.
    pub fn lapsed(&self, now: u64) -> bool {
        now > self.deadline()
    }

    /// How long it holds, for messages: `while it waits for its jobs to drain
    /// (it gives up at T; jobs go ahead after D)` or `until T (jobs go ahead
    /// after D)`.
    pub fn held_until(&self) -> String {
        let deadline = time::iso8601(self.deadline());
        match (self.draining, self.expires) {
            (false, Some(expires)) => format!(
                "until {} (jobs go ahead after {deadline})",
                time::iso8601(expires)
            ),
            _ => format!(
                "while it waits for its jobs to drain (it gives up at {}; jobs go ahead after {deadline})",
                time::iso8601(self.drain_until)
            ),
        }
    }
}

/// Whether `id` is one `gatr` makes: ASCII letters, digits, `.`, `_` and `-`,
/// not starting with `.`. Only such an id is ever joined into a path.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(draining: bool, expires: Option<u64>) -> PerfRecord {
        PerfRecord {
            owner: Owner {
                id: "id".into(),
                agent: "a".into(),
                session: "-".into(),
                host: "h".into(),
                repo: "o/r".into(),
                cwd: "/".into(),
                what: String::new(),
                command: vec!["true".into()],
                pid: 1,
                started: 0,
                admitted: None,
                job_object: None,
                cpus: None,
                job_cpus: None,
                size: None,
                priority: Some(Priority::default()),
                priority_set_by: None,
                nested_in: None,
                gpu: None,
                slots: None,
            },
            kind: PerfKind::Perf,
            draining,
            drain_until: 1000,
            expires_min: 60,
            expires,
            released: false,
        }
    }

    #[test]
    fn deadline_counts_the_margin_from_the_drain_or_the_expiry() {
        let margin = u64::from(STALE_MARGIN_MIN) * time::MINUTE;
        let draining = record(true, None);
        assert_eq!(draining.deadline(), 1000 + margin);
        assert!(!draining.lapsed(1000 + margin));
        assert!(draining.lapsed(1001 + margin));

        let measuring = record(false, Some(5000));
        assert_eq!(measuring.deadline(), 5000 + margin);
        assert!(!measuring.lapsed(5000 + margin));
        assert!(measuring.lapsed(5001 + margin));
    }

    #[test]
    fn perf_record_round_trips_as_flat_json() {
        let rec = record(false, Some(5000));
        let json = serde_json::to_value(&rec).unwrap();
        assert_eq!(json["id"], "id");
        assert_eq!(json["kind"], "perf");
        assert_eq!(json["expires"], 5000);
        let back: PerfRecord = serde_json::from_value(json).unwrap();
        assert_eq!(back, rec);
    }

    #[test]
    fn shell_quote_leaves_plain_words_bare() {
        assert_eq!(shell_quote("cargo"), "cargo");
        assert_eq!(shell_quote("--jobs=4"), "--jobs=4");
        assert_eq!(shell_quote(""), "''");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(shell_quote("$HOME"), "'$HOME'");
    }

    #[test]
    fn damaged_records_read_as_errors_and_never_panic() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("record.json");
        let whole = serde_json::to_vec_pretty(&record(false, Some(5000))).unwrap();
        for len in 0..whole.len() {
            fs::write(&path, &whole[..len]).unwrap();
            assert!(
                read_json::<PerfRecord>(&path).is_err(),
                "a record cut at {len} bytes read as whole"
            );
            assert!(read_json::<Owner>(&path).is_err());
        }
        let deep = "[".repeat(100_000);
        let damaged: [&[u8]; 8] = [
            b"\xff\xfe\x00",
            b"null",
            b"[]",
            br#"{"id": 1}"#,
            br#"{"id":"i","agent":"a","session":"-","host":"h","repo":"r","cwd":"/","what":"","command":[],"pid":99999999999999999999,"started":0}"#,
            br#"{"id":"i","agent":"a","session":"-","host":"h","repo":"r","cwd":"/","what":"","command":[],"pid":1,"started":-1}"#,
            br#"{"id":"i","agent":"a","session":"-","host":"h","repo":"r","cwd":"/","what":"","command":[],"pid":1,"started":1e400}"#,
            deep.as_bytes(),
        ];
        for bytes in damaged {
            fs::write(&path, bytes).unwrap();
            assert!(read_json::<PerfRecord>(&path).is_err());
            assert!(read_json::<Owner>(&path).is_err());
        }
        fs::write(&path, &whole).unwrap();
        assert!(read_json::<PerfRecord>(&path).unwrap().is_some());
    }

    #[test]
    fn sanitize_borrows_clean_text_and_strips_what_a_terminal_acts_on() {
        assert!(matches!(sanitize("cargo test -p gatr"), Cow::Borrowed(_)));
        assert!(matches!(sanitize("é ünïcode ✓"), Cow::Borrowed(_)));
        // OSC 52 (set the clipboard), then an SGR colour.
        assert_eq!(
            sanitize("main\x1b]52;c;ZXZpbA==\x07\x1b[31m"),
            "main]52;c;ZXZpbA==[31m"
        );
        // C1 CSI, DEL, BiDi override and isolate, tab and line breaks.
        assert_eq!(
            sanitize("ok\u{9b}31m\u{7f}\u{202e}spoof\u{2066}end\t\r\n"),
            "ok31mspoofend   "
        );
    }

    #[test]
    fn describe_and_command_line_are_sanitized() {
        let mut owner = record(false, None).owner;
        owner.what = "bench\x1b[2J\u{202e}".into();
        owner.host = "h\nfake line".into();
        owner.command = vec!["echo".into(), "\x1b]0;title\x07".into()];
        let described = owner.describe();
        assert!(described.ends_with(": bench[2J"), "{described:?}");
        assert!(described.contains(" on h fake line:"), "{described:?}");
        assert_eq!(owner.command_line(), "echo ']0;title'");
    }

    #[test]
    fn tmp_paths_are_hidden_siblings() {
        let tmp = tmp_path(Path::new("/s/perf.json"));
        assert_eq!(tmp, Path::new("/s/.perf.json.tmp"));
        assert!(is_tmp_name(".perf.json.tmp"));
        assert!(!is_tmp_name("perf.json"));
    }

    #[test]
    fn ids_never_name_a_path_outside_the_state_dir() {
        assert!(valid_id("20261207T093000Z-host-42-0a1b2c3d"));
        for bad in ["", ".", "..", ".hidden", "a/b", r"a\b", "a b", "é"] {
            assert!(!valid_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn write_atomic_leaves_no_tmp_and_keeps_a_directory_in_the_way() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.json");
        write_atomic(&path, b"one").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"one");
        assert!(!tmp_path(&path).exists());

        fs::create_dir(tmp_path(&path)).unwrap();
        assert!(write_atomic(&path, b"two").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"one");
        assert!(tmp_path(&path).is_dir());
    }
}
