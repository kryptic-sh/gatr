//! The state directory: where it is, what is in it, and how its records are
//! read and written.
//!
//! - `gate`: the turnstile lock (see `gate.rs`).
//! - `perf.json`: the current measurement's record, rewritten only under the
//!   `perf.lock` mutex.
//! - `jobs/<id>.lock` + `jobs/<id>.json`: one pair per running job.
//! - `.NAME.tmp`: a record being written, renamed over `NAME` when complete.

use std::env;
use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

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
    pub jobs: PathBuf,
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
            jobs: dir.join("jobs"),
            dir,
        }
    }

    /// Create the directories if they are missing.
    pub fn ensure(&self) -> io::Result<()> {
        fs::create_dir_all(&self.jobs)
    }

    pub fn job_lock(&self, id: &str) -> PathBuf {
        self.jobs.join(format!("{id}.lock"))
    }

    pub fn job_json(&self, id: &str) -> PathBuf {
        self.jobs.join(format!("{id}.json"))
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
    let mutex = open_lock_file(&paths.perf_mutex)?;
    mutex.lock()?;
    let result = f();
    unlock(&mutex, &paths.perf_mutex);
    result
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
    /// A job's job object (Windows), when it runs in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_object: Option<String>,
}

impl Owner {
    /// `AGENT (ID, session SESSION) in REPO on HOST: WHAT`.
    pub fn describe(&self) -> String {
        format!(
            "{} ({}, session {}) in {} on {}: {}",
            self.agent, self.id, self.session, self.repo, self.host, self.what
        )
    }

    /// The command, quoted for a POSIX shell.
    pub fn command_line(&self) -> String {
        self.command
            .iter()
            .map(|w| shell_quote(w))
            .collect::<Vec<_>>()
            .join(" ")
    }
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

/// The compute mode. Phase 02 has no mode file yet, so it is always
/// [`Mode::Normal`]; `gatr mode` and low compute mode come in phase 04.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Normal,
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mode::Normal => f.write_str("normal"),
        }
    }
}

/// The current compute mode; always normal until phase 04 adds the mode file.
pub fn read_mode(_paths: &Paths) -> Mode {
    Mode::Normal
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
                job_object: None,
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
