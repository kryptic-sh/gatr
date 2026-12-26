//! The queue of waiters, `queue/` in the state directory: who waits for the
//! lock, and in what order.
//!
//! A waiter holds a ticket: `queue/<id>.<kind>.lock`, locked exclusive before
//! it becomes visible ([`state::create_locked_with`]), then
//! `queue/<id>.<kind>.json`, its [`TicketRecord`]. The kind is in the name, so
//! it is known from the instant the ticket can be seen.
//!
//! A ticket counts only while its lock is held, so one a killed waiter left
//! counts for nothing: the next look that removes what it finds ended
//! ([`scan_queue`] with `remove_dead`) removes it, as does `clean`. Its owner
//! removes it once it is done waiting.
//!
//! A ticket also counts only while its waiter keeps looking. The lock file's
//! modification time is its deadline: stamped before the ticket becomes
//! visible, and again on every look ([`Ticket::stamp`]), to
//! [`stall_allowance`] ahead, which the record keeps. A waiter that stops
//! looking (a stopped process) is stalled once a reader has itself watched it
//! miss that deadline ([`Watched`]): it holds nobody back, but keeps its
//! ticket, and counts again from its next look. Judged by the wall clock
//! alone, a suspend of the machine or a clock step would make every ticket
//! look stalled at once on resume, before any waiter had a chance to look.
//!
//! A record is written again in these cases, all under the `budget.lock` mutex
//! ([`rewrite_record`]): `gatr priority` changes its priority, a waiter that
//! finds its own arrival ahead of the clock, which was set back, sets it to now
//! ([`Ticket::look`]), and a job that its disk holds back says until when, for
//! `gatr status` (`budget::admit`). So a waiter goes by its record, not by what
//! it first wrote.
//!
//! Looks probe a ticket's lock shared, for an instant: only its owner ever
//! holds it exclusive, so any number of processes may look at once, and only
//! the owner makes a look find it held.
//!
//! The rules the queue serves are in `gate.rs`, and the order in `rank.rs`.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::gate;
use crate::log::log;
use crate::rank::Waiter;
use crate::state::{
    self, Owner, Paths, read_json, remove_if_exists, with_budget_mutex, write_json,
};

/// Looks a waiter may miss before its ticket counts as stalled.
pub const STALL_LOOKS: u32 = 10;

/// The least time a waiter may go without looking before its ticket counts as
/// stalled, however short its poll: on a busy machine a look can come late.
pub const STALL_MIN: Duration = Duration::from_secs(5);

/// How long this process's ticket counts after a look: [`STALL_LOOKS`] of its
/// own poll intervals ([`gate::poll`]), at least [`STALL_MIN`]. Each waiter
/// stamps its own, so readers need not know another's `GATR_POLL`.
pub fn stall_allowance() -> Duration {
    allowance_for(gate::poll())
}

/// [`stall_allowance`] for a poll interval of `poll`, the longest `Duration`
/// when that many polls would not fit in one.
fn allowance_for(poll: Duration) -> Duration {
    poll.checked_mul(STALL_LOOKS)
        .unwrap_or(Duration::MAX)
        .max(STALL_MIN)
}

/// What a reader of the queue has watched up to its previous look: when that
/// look was, and when its unbroken run of looks began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watched {
    since: SystemTime,
    prev: SystemTime,
}

impl Watched {
    /// The wall clock's judgement at `now`, as if watched forever: for a
    /// reader with no run of looks of its own (`status`, `perf-extend`).
    pub fn wall_clock(now: SystemTime) -> Watched {
        Watched {
            since: UNIX_EPOCH,
            prev: now,
        }
    }

    /// Whether a ticket with `deadline` whose waiter stamps `allowance`
    /// ahead was seen stalled: past its deadline at the previous look, and
    /// watched through a whole allowance by then, so its waiter had all of it
    /// to look again.
    fn saw_stall(self, deadline: SystemTime, allowance: Duration) -> bool {
        let watched_long_enough = self
            .since
            .checked_add(allowance)
            .is_some_and(|t| t < self.prev);
        deadline < self.prev && watched_long_enough
    }
}

/// How far the wall clock and the monotonic clock may disagree over the gap
/// between two looks before the run of looks restarts. Both are read together
/// at each look, so without a step or a suspend they differ only by slew and
/// jitter, far less than this; and this is far less than [`STALL_MIN`], so a
/// step it misses leaves a waiter nearly all its allowance.
pub const CLOCK_SLACK: Duration = Duration::from_secs(1);

/// A reader's run of looks at the queue, for [`Watched`].
#[derive(Debug, Default)]
pub struct Watcher {
    run: Option<Watched>,
    /// The monotonic time of the previous look.
    prev_mono: Option<Instant>,
}

impl Watcher {
    /// Note a look at wall-clock `now` and monotonic `mono`, and return what
    /// was watched before it. `None` on the first look, and on the first of a
    /// new run, which starts after a gap longer than this process's own
    /// [`stall_allowance`] (a long suspend, or a stall of this process), after
    /// a wall clock that went back, or when the two clocks disagree about the
    /// gap by more than [`CLOCK_SLACK`]: a clock step, or a suspend that
    /// [`Instant`] does not count. Whether it counts one is unspecified: std
    /// today uses clocks that stop in a suspend on Linux and macOS, and one
    /// that runs through it on Windows.
    pub fn look(&mut self, now: SystemTime, mono: Instant) -> Option<Watched> {
        let allowance = stall_allowance();
        let before = self.run.zip(self.prev_mono).and_then(|(w, prev_mono)| {
            let wall_gap = now.duration_since(w.prev).ok()?;
            let mono_gap = mono.saturating_duration_since(prev_mono);
            let disagree = wall_gap.abs_diff(mono_gap) > CLOCK_SLACK;
            (wall_gap <= allowance && !disagree).then_some(w)
        });
        self.run = Some(Watched {
            since: before.map_or(now, |w| w.since),
            prev: now,
        });
        self.prev_mono = Some(mono);
        before
    }
}

/// What a waiter waits to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WaiterKind {
    /// `gatr job`, waiting for a measurement, for a place in its lane or for a
    /// graphics card.
    Job,
    /// `gatr perf` or `perf-acquire`, waiting to take `gate`.
    Measurement,
}

impl WaiterKind {
    /// Its name in a ticket's file names and in messages.
    pub fn name(self) -> &'static str {
        match self {
            WaiterKind::Job => "job",
            WaiterKind::Measurement => "measurement",
        }
    }

    fn from_name(name: &str) -> Option<WaiterKind> {
        match name {
            "job" => Some(WaiterKind::Job),
            "measurement" => Some(WaiterKind::Measurement),
            _ => None,
        }
    }
}

fn lock_path(paths: &Paths, id: &str, kind: WaiterKind) -> PathBuf {
    paths.queue.join(format!("{id}.{}.lock", kind.name()))
}

fn json_path(paths: &Paths, id: &str, kind: WaiterKind) -> PathBuf {
    paths.queue.join(format!("{id}.{}.json", kind.name()))
}

/// The id and kind in a ticket file's name without its extension: `ID.KIND`.
fn split_name(stem: &str) -> Option<(String, WaiterKind)> {
    let (id, kind) = stem.rsplit_once('.')?;
    Some((id.to_owned(), WaiterKind::from_name(kind)?))
}

pub const NANOS_PER_SEC: u64 = 1_000_000_000;

/// Nanoseconds since the Unix epoch (0 if the clock reads before it, the
/// largest `u64` past 2554).
pub fn now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// A ticket's record, `queue/<id>.<kind>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TicketRecord {
    #[serde(flatten)]
    pub owner: Owner,
    /// Unix seconds when it started waiting.
    pub since: u64,
    /// Nanoseconds since the Unix epoch when it started waiting.
    pub arrived: u64,
    /// Milliseconds its deadline is stamped ahead of each look
    /// ([`stall_allowance`]).
    pub stall_ms: u64,
    /// Unix seconds until when a busy disk may hold the job back; `None` until
    /// one first does (`hold.rs`). For `gatr status`, which cannot know what the
    /// job saw of its disk: the job itself goes by its own clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_until: Option<u64>,
}

impl TicketRecord {
    /// Set when it started waiting to `nanos`.
    fn arrive(&mut self, nanos: u64) {
        self.arrived = nanos;
        self.since = nanos / NANOS_PER_SEC;
    }
}

/// Rewrite the record of ticket `id` of `kind` with `change`. An error of the
/// kind `NotFound` when it has none (any more). The caller holds the
/// `budget.lock` mutex, so that no two rewrites interleave and every admission
/// reads the old record or the new one.
pub fn rewrite_record(
    paths: &Paths,
    id: &str,
    kind: WaiterKind,
    change: impl FnOnce(&mut TicketRecord),
) -> io::Result<()> {
    let path = json_path(paths, id, kind);
    let mut record = read_json::<TicketRecord>(&path)?.ok_or(io::ErrorKind::NotFound)?;
    change(&mut record);
    write_json(&path, &record)
}

/// Stamp `lock` with when its ticket stops counting unless stamped again.
fn stamp_file(lock: &File) -> io::Result<()> {
    lock.set_modified(deadline_after(SystemTime::now(), stall_allowance()))
}

/// `allowance` after `now`, no later than [`state::LATEST_DEADLINE`], the
/// latest time every OS can store, as `gate`'s deadline is.
fn deadline_after(now: SystemTime, allowance: Duration) -> SystemTime {
    let latest = UNIX_EPOCH + Duration::from_secs(state::LATEST_DEADLINE);
    now.checked_add(allowance).map_or(latest, |d| d.min(latest))
}

/// A ticket held by this process. Dropping it removes it from the queue.
pub struct Ticket {
    lock: File,
    paths: Paths,
    kind: WaiterKind,
    id: String,
    /// When it arrived, as its record last said.
    arrived: u64,
    /// A stamp failed and was said: later failures are not.
    stamp_failed: bool,
    /// Setting a future arrival to now failed and was said, as above.
    arrival_failed: bool,
}

impl Ticket {
    /// Queue `owner` as a waiter of `kind` that arrived at `arrived`
    /// (nanoseconds). On a failure a ticket made so far comes back with the
    /// error, for the caller to drop (which removes it, and may log).
    fn place(
        paths: &Paths,
        owner: &Owner,
        kind: WaiterKind,
        arrived: u64,
    ) -> Result<Ticket, Unplaced> {
        let lock = state::create_locked_with(&lock_path(paths, &owner.id, kind), stamp_file)
            .map_err(|err| Unplaced { err, ticket: None })?;
        // From here the ticket is visible: dropped on failure, it removes
        // itself again.
        let ticket = Ticket {
            lock,
            paths: paths.clone(),
            kind,
            id: owner.id.clone(),
            arrived,
            stamp_failed: false,
            arrival_failed: false,
        };
        let record = TicketRecord {
            owner: owner.clone(),
            since: arrived / NANOS_PER_SEC,
            arrived,
            stall_ms: u64::try_from(stall_allowance().as_millis()).unwrap_or(u64::MAX),
            held_until: None,
        };
        match write_json(&json_path(paths, &owner.id, kind), &record) {
            Ok(()) => Ok(ticket),
            Err(err) => Err(Unplaced {
                err,
                ticket: Some(Box::new(ticket)),
            }),
        }
    }

    /// Queue `owner` as a waiter of `kind`, arriving now
    /// ([`place`](Self::place)), or `None` with the failure logged: the waiter
    /// then waits without a place in the queue, as it would have before there
    /// was one.
    pub fn join(paths: &Paths, owner: &Owner, kind: WaiterKind) -> Option<Ticket> {
        let joined = Ticket::join_quietly(paths, owner, kind, now_nanos());
        drop(joined.leftover);
        if let Some(said) = joined.said {
            log!("{said}");
        }
        joined.ticket
    }

    /// [`join`](Self::join) for a waiter that arrived at `arrived`
    /// (nanoseconds), returning what it would log rather than writing it: for
    /// a caller holding the `budget.lock` mutex, which writes nothing until it
    /// has let go. A ticket made before a failure comes back as
    /// [`Joined::leftover`], for the caller to drop once it has let go.
    pub fn join_quietly(paths: &Paths, owner: &Owner, kind: WaiterKind, arrived: u64) -> Joined {
        match Ticket::place(paths, owner, kind, arrived) {
            Ok(ticket) => Joined {
                ticket: Some(ticket),
                said: None,
                leftover: None,
            },
            Err(Unplaced { err, ticket }) => Joined {
                ticket: None,
                said: Some(format!(
                    "cannot queue in {} ({err}): waiting without a place in the queue",
                    paths.queue.display()
                )),
                leftover: ticket,
            },
        }
    }

    /// When it arrived, in nanoseconds since the Unix epoch.
    pub fn arrived(&self) -> u64 {
        self.arrived
    }

    /// What this waiter does before every look, holding no lock: say that it
    /// is still looking, and set its arrival to now if that is ahead of the
    /// clock, which went back. Left as it is, it would stand behind everyone
    /// who arrives until the clock gets there.
    pub fn look(&mut self) {
        self.stamp();
        let path = json_path(&self.paths, &self.id, self.kind);
        // One that cannot be read leaves what it said last.
        if let Ok(Some(record)) = read_json::<TicketRecord>(&path) {
            self.arrived = record.arrived;
        }
        let now = now_nanos();
        if self.arrived <= now {
            return;
        }
        self.arrived = now;
        let rewritten = with_budget_mutex(&self.paths, || {
            rewrite_record(&self.paths, &self.id, self.kind, |r| r.arrive(now))
        });
        match rewritten {
            Ok(()) => self.arrival_failed = false,
            Err(err) if !self.arrival_failed => {
                log!(
                    "cannot rewrite {} ({err}): this waiter keeps an arrival ahead of the clock",
                    path.display()
                );
                self.arrival_failed = true;
            }
            Err(_) => {}
        }
    }

    /// Say that this waiter is still looking. The first failure is logged;
    /// the ticket then counts as stalled until a stamp succeeds.
    fn stamp(&mut self) {
        match stamp_file(&self.lock) {
            Ok(()) => self.stamp_failed = false,
            Err(err) if !self.stamp_failed => {
                log!(
                    "cannot stamp {} ({err}): this waiter may count as stalled",
                    lock_path(&self.paths, &self.id, self.kind).display()
                );
                self.stamp_failed = true;
            }
            Err(_) => {}
        }
    }
}

/// A ticket that could not be placed: why, and the ticket made so far.
struct Unplaced {
    err: io::Error,
    ticket: Option<Box<Ticket>>,
}

/// What [`Ticket::join_quietly`] made.
pub struct Joined {
    /// The ticket, if it could be placed.
    pub ticket: Option<Ticket>,
    /// Why it could not, to log.
    pub said: Option<String>,
    /// A ticket made before the failure: dropping it removes it, and may log.
    pub leftover: Option<Box<Ticket>>,
}

impl Drop for Ticket {
    fn drop(&mut self) {
        // The record first, as a look takes a record without its lock file
        // for one a waiter left.
        let id = &self.id;
        let lock = lock_path(&self.paths, id, self.kind);
        for path in [json_path(&self.paths, id, self.kind), lock.clone()] {
            if let Err(err) = remove_if_exists(&path) {
                log!("cannot remove {}: {err}", path.display());
            }
        }
        state::unlock(&self.lock, &lock);
    }
}

/// One ticket under `queue/`.
#[derive(Debug, Clone)]
pub struct TicketView {
    pub id: String,
    pub kind: WaiterKind,
    /// Its lock is held, or could not be tried: its waiter is waiting.
    pub live: bool,
    /// When it stops counting unless its waiter looks again: its lock file's
    /// modification time, if that can be read.
    pub deadline: Option<SystemTime>,
    /// Its record; `None` while its waiter writes it, or if it was damaged.
    pub record: Option<TicketRecord>,
}

impl TicketView {
    /// Whether `watched` saw its live waiter stall. Never on a reader's
    /// first look (`None`), nor for a ticket whose deadline cannot be read: it
    /// then holds others back, as a live one should. One without a readable
    /// record gets the reader's own [`stall_allowance`].
    pub fn stalled(&self, watched: Option<Watched>) -> bool {
        let allowance = self
            .record
            .as_ref()
            .map_or_else(stall_allowance, |r| Duration::from_millis(r.stall_ms));
        match (watched, self.deadline) {
            (Some(w), Some(deadline)) => self.live && w.saw_stall(deadline, allowance),
            _ => false,
        }
    }

    /// Whether it holds anyone back, to a reader that has `watched`: live and
    /// not seen stalled.
    pub fn counts(&self, watched: Option<Watched>) -> bool {
        self.live && !self.stalled(watched)
    }

    /// What its record says of its waiter, for `rank.rs`.
    pub fn waiter(&self) -> Option<Waiter<'_>> {
        self.record.as_ref().map(|r| Waiter {
            priority: r.owner.priority(),
            arrived_nanos: r.arrived,
            id: &self.id,
        })
    }

    /// Whether gatr 0.2.0 or older wrote it, which records no priority: its
    /// waiter goes by arrival, whatever its record says since.
    pub fn goes_by_arrival(&self) -> bool {
        self.record
            .as_ref()
            .is_some_and(|r| r.owner.priority.is_none())
    }

    pub fn describe(&self) -> String {
        self.record.as_ref().map_or_else(
            || format!("{} (queuing)", state::sanitize(&self.id)),
            |r| r.owner.describe(),
        )
    }
}

/// The jobs in `queue` that count to a reader that has `watched`.
pub fn queued_jobs(queue: &[TicketView], watched: Option<Watched>) -> Vec<&TicketView> {
    queue
        .iter()
        .filter(|t| t.counts(watched) && t.kind == WaiterKind::Job)
        .collect()
}

/// Look at every ticket under `queue/`, in the order they arrived (those
/// without a record last), with what the looks would log. With `remove_dead`,
/// the files of every ticket whose waiter is gone are removed, as are records
/// left without a lock file. A stalled ticket is never removed: its waiter is
/// alive.
///
/// For a caller holding the `perf.lock` mutex, which writes nothing until it
/// has let go; [`scan_queue`] logs instead.
pub fn scan_queue_quietly(
    paths: &Paths,
    remove_dead: bool,
) -> io::Result<(Vec<TicketView>, Vec<String>)> {
    let dir = match fs::read_dir(&paths.queue) {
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
        if let Some(ticket) = name.strip_suffix(".lock").and_then(split_name) {
            locks.insert(ticket);
        } else if let Some(ticket) = name.strip_suffix(".json").and_then(split_name) {
            jsons.insert(ticket);
        }
    }
    let mut said = Vec::new();
    let mut views: Vec<TicketView> = locks
        .iter()
        .filter_map(|(id, kind)| look(paths, id, *kind, remove_dead, &mut said))
        .collect();
    if remove_dead {
        // Looked at again, as a listing can miss a file created while it ran.
        // A record is written after its lock file and removed before it, so
        // one whose lock file is gone now belongs to no waiter.
        for (id, kind) in jsons.difference(&locks) {
            let json = json_path(paths, id, *kind);
            if !lock_path(paths, id, *kind).exists()
                && let Err(err) = remove_if_exists(&json)
            {
                said.push(format!("cannot remove {}: {err}", json.display()));
            }
        }
    }
    // By id already, which decides between arrivals at the same instant.
    views.sort_by_key(|v| v.record.as_ref().map_or(u64::MAX, |r| r.arrived));
    Ok((views, said))
}

/// [`scan_queue_quietly`], logging what it would say.
pub fn scan_queue(paths: &Paths, remove_dead: bool) -> io::Result<Vec<TicketView>> {
    let (views, said) = scan_queue_quietly(paths, remove_dead)?;
    for line in said {
        log!("{line}");
    }
    Ok(views)
}

/// Whether a failure to open a ticket's lock file means it is gone. On
/// Windows a file being removed while another process still has it open is
/// pending deletion, and opening it is refused as access denied. Taking a
/// refusal for some other cause (a genuine access-control error) as gone too
/// costs only order, never exclusion: the queue decides who goes first, while
/// `gate` alone keeps jobs and measurements apart. Such a ticket is also left
/// out of `status`, which lists only what it can open.
fn gone(err: &io::Error) -> bool {
    err.kind() == io::ErrorKind::NotFound
        || (cfg!(windows) && err.kind() == io::ErrorKind::PermissionDenied)
}

/// Look at ticket `id` of `kind`: `None` if its lock file is gone.
/// With `remove_dead`, its files are removed if its waiter is gone.
fn look(
    paths: &Paths,
    id: &str,
    kind: WaiterKind,
    remove_dead: bool,
    said: &mut Vec<String>,
) -> Option<TicketView> {
    let lock = lock_path(paths, id, kind);
    let json = json_path(paths, id, kind);
    let view = |live| TicketView {
        id: id.to_owned(),
        kind,
        live,
        deadline: fs::metadata(&lock).and_then(|m| m.modified()).ok(),
        // A damaged record shows as queuing rather than being logged on
        // every look.
        record: read_json::<TicketRecord>(&json).ok().flatten(),
    };
    let file = match OpenOptions::new().read(true).open(&lock) {
        Ok(file) => file,
        Err(err) if gone(&err) => return None,
        Err(err) => {
            said.push(format!("cannot open {}: {err}", lock.display()));
            return Some(view(true));
        }
    };
    match file.try_lock_shared() {
        Ok(()) => {
            let view = view(false);
            if remove_dead {
                // Still holding its lock shared: its owner, who would hold
                // it exclusive, is gone, and other lookers only remove too.
                for path in [&json, &lock] {
                    if let Err(err) = remove_if_exists(path) {
                        said.push(format!("cannot remove {}: {err}", path.display()));
                    }
                }
            }
            if let Err(err) = file.unlock() {
                said.push(format!("cannot unlock {}: {err}", lock.display()));
            }
            Some(view)
        }
        Err(TryLockError::WouldBlock) => Some(view(true)),
        Err(TryLockError::Error(err)) => {
            said.push(format!("cannot try the lock of {}: {err}", lock.display()));
            Some(view(true))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rank::Priority;

    fn owner(id: &str) -> Owner {
        Owner {
            id: id.into(),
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
        }
    }

    /// A ticket for `owner` of `kind`, which must be placed.
    fn take(paths: &Paths, owner: &Owner, kind: WaiterKind) -> Ticket {
        match Ticket::place(paths, owner, kind, now_nanos()) {
            Ok(ticket) => ticket,
            Err(unplaced) => panic!("cannot place a ticket: {}", unplaced.err),
        }
    }

    fn queue_dir() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().to_owned());
        paths.ensure().unwrap();
        (dir, paths)
    }

    #[test]
    fn a_ticket_is_live_while_held_and_gone_once_dropped() {
        let (_dir, paths) = queue_dir();
        let first = take(&paths, &owner("first"), WaiterKind::Measurement);
        let second = take(&paths, &owner("second"), WaiterKind::Job);
        assert!(first.arrived() <= second.arrived());
        let views = scan_queue(&paths, true).unwrap();
        let seen: Vec<_> = views
            .iter()
            .map(|v| (v.id.as_str(), v.kind, v.counts(None)))
            .collect();
        assert_eq!(
            seen,
            [
                ("first", WaiterKind::Measurement, true),
                ("second", WaiterKind::Job, true),
            ]
        );
        assert_eq!(queued_jobs(&views, None).len(), 1);
        drop(first);
        drop(second);
        assert!(scan_queue(&paths, true).unwrap().is_empty());
        assert_eq!(fs::read_dir(&paths.queue).unwrap().count(), 0);
    }

    #[test]
    fn a_ticket_past_its_stamp_is_stalled_kept_and_counts_again_once_stamped() {
        let (_dir, paths) = queue_dir();
        let mut ticket = take(&paths, &owner("w"), WaiterKind::Job);
        ticket.lock.set_modified(UNIX_EPOCH).unwrap();
        let wall = Some(Watched::wall_clock(SystemTime::now()));
        let views = scan_queue(&paths, true).unwrap();
        assert!(views[0].stalled(wall), "{views:?}");
        assert!(queued_jobs(&views, wall).is_empty());
        assert!(lock_path(&paths, "w", WaiterKind::Job).exists());
        ticket.stamp();
        assert_eq!(
            queued_jobs(&scan_queue(&paths, true).unwrap(), wall).len(),
            1
        );
    }

    #[test]
    fn a_ticket_without_a_record_stalls_too() {
        let view = |deadline| TicketView {
            id: "w".into(),
            kind: WaiterKind::Job,
            live: true,
            deadline: Some(deadline),
            record: None,
        };
        let now = SystemTime::now();
        let wall = Some(Watched::wall_clock(now));
        assert!(view(UNIX_EPOCH).stalled(wall));
        assert!(!view(now + STALL_MIN).stalled(wall));
    }

    #[test]
    fn a_dead_ticket_is_removed_only_when_asked() {
        let (_dir, paths) = queue_dir();
        let kind = WaiterKind::Job;
        File::create(lock_path(&paths, "dead", kind)).unwrap();
        File::create(json_path(&paths, "dead", kind)).unwrap();
        File::create(json_path(&paths, "orphan", WaiterKind::Measurement)).unwrap();
        let views = scan_queue(&paths, false).unwrap();
        assert_eq!(views.len(), 1);
        let wall = Some(Watched::wall_clock(SystemTime::now()));
        assert!(!views[0].live && !views[0].stalled(wall) && views[0].record.is_none());
        assert!(queued_jobs(&views, None).is_empty());
        assert_eq!(fs::read_dir(&paths.queue).unwrap().count(), 3);
        scan_queue(&paths, true).unwrap();
        assert_eq!(fs::read_dir(&paths.queue).unwrap().count(), 0);
    }

    #[test]
    fn a_stall_counts_only_once_watched_through_a_whole_allowance() {
        let t = |secs| UNIX_EPOCH + Duration::from_secs(secs);
        let allowance = Duration::from_secs(10);
        let watched = |since, prev| Watched {
            since: t(since),
            prev: t(prev),
        };
        // A deadline past by now, but not before the previous look: the
        // waiter may still be about to look (a resume, a clock step).
        assert!(!watched(0, 100).saw_stall(t(100), allowance));
        assert!(!watched(0, 100).saw_stall(t(105), allowance));
        // Earlier than the previous look, watched for a whole allowance.
        assert!(watched(0, 100).saw_stall(t(99), allowance));
        // Earlier than the previous look, but the run of looks began too
        // recently for the waiter to have had its whole allowance.
        assert!(!watched(95, 100).saw_stall(t(50), allowance));
        assert!(watched(89, 100).saw_stall(t(50), allowance));
    }

    #[test]
    fn a_gap_a_backward_step_or_clocks_that_disagree_start_a_new_run() {
        let t = |secs| UNIX_EPOCH + Duration::from_secs(secs);
        let mono0 = Instant::now();
        let step = stall_allowance().min(Duration::from_secs(1));
        let run = |since, prev| Some(Watched { since, prev });
        let mut watcher = Watcher::default();
        assert_eq!(
            watcher.look(t(100), mono0),
            None,
            "a first look has watched nothing"
        );
        // Both clocks agree: the run goes on.
        assert_eq!(
            watcher.look(t(100) + step, mono0 + step),
            run(t(100), t(100))
        );

        // A gap longer than the allowance on both clocks (a stall of this
        // process).
        let gap = stall_allowance() + Duration::from_secs(1);
        let (wall, mono) = (t(100) + step + gap, mono0 + step + gap);
        assert_eq!(watcher.look(wall, mono), None, "a long gap is not watching");
        assert_eq!(watcher.look(wall, mono), run(wall, wall));

        // The wall clock went back.
        let back = wall - Duration::from_secs(1);
        assert_eq!(watcher.look(back, mono + step), None, "a backward step");
        assert_eq!(watcher.look(back + step, mono + 2 * step), run(back, back));

        // The wall clock moved on further than the monotonic one, by less
        // than the allowance: a short suspend, or a forward step.
        let (wall, mono) = (back + step, mono + 2 * step);
        let jump = CLOCK_SLACK + Duration::from_secs(1);
        assert!(jump < stall_allowance());
        let ahead = wall + step + jump;
        assert_eq!(
            watcher.look(ahead, mono + step),
            None,
            "clocks that disagree"
        );
        // Disagreeing by no more than the slack is jitter: the run goes on.
        let jitter = ahead + step + CLOCK_SLACK;
        assert_eq!(watcher.look(jitter, mono + 2 * step), run(ahead, ahead));
    }

    #[test]
    fn a_huge_poll_saturates_rather_than_overflows() {
        assert_eq!(allowance_for(Duration::MAX), Duration::MAX);
        assert_eq!(allowance_for(Duration::ZERO), STALL_MIN);
        let latest = UNIX_EPOCH + Duration::from_secs(state::LATEST_DEADLINE);
        assert_eq!(deadline_after(SystemTime::now(), Duration::MAX), latest);
        let five = Duration::from_secs(5);
        assert_eq!(deadline_after(UNIX_EPOCH, five), UNIX_EPOCH + five);
    }

    #[test]
    fn ticket_names_carry_id_and_kind() {
        assert_eq!(
            split_name("20261212T1-h-1-ab.measurement"),
            Some(("20261212T1-h-1-ab".to_owned(), WaiterKind::Measurement))
        );
        assert_eq!(
            split_name("a.b.job"),
            Some(("a.b".to_owned(), WaiterKind::Job))
        );
        assert_eq!(split_name("nokind"), None);
        assert_eq!(split_name("x.other"), None);
    }
}
