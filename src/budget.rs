//! The job budget: how many jobs of each size may run at once, and admitting
//! a job into it.
//!
//! **Lanes.** Medium and large jobs each run in a [`Lane`] of their own, with
//! a limit on how many run at once. Neither lane waits for the other's places,
//! so a queue of test suites holds up no lint. Small jobs run in no lane:
//! nothing limits how many run, and they wait only for measurements.
//!
//! A lane's limit is the one set (`gatr limit medium N`, a file in the state
//! directory with the count on one line), else [`default_limit`]. Low compute
//! mode holds each lane to [`LOW_COMPUTE_LANE_LIMIT`] whatever is set.
//!
//! A job counts in the lane of the size its entry records, medium when it
//! records none ([`Owner::lane`]). A live entry whose description cannot be
//! read fills every lane, so that a damaged entry never lets more jobs in.
//! Entries whose job ended count nowhere, and neither does work run inside a
//! measurement, which registers no entry at all, nor a nested job
//! ([`Owner::nested_in`]): its parent holds the place, and making it wait for
//! one could wait for itself.
//!
//! **Admission.** A medium or large job starts only while fewer jobs than the
//! limit run in its lane, and no job of the lane queued before it still waits.
//! One that has to wait takes a job ticket in the queue (`queue.rs`), and looks
//! again on every poll.
//!
//! Every admission happens holding the `budget.lock` mutex, from its read of
//! the limits to its entry being in place ([`admit`]), and `gatr limit`
//! changes a limit under the same mutex. So admissions are serialized from
//! their look to their registration: each one reads the entries of every job
//! admitted before it, and an entry is removed only once its job has ended.
//! The jobs it counts are therefore never fewer than those running, and two
//! admitted at the same instant cannot exceed a limit together. The admission
//! also holds `gate` shared, as every registration does (`gate.rs`); the mutex
//! is taken after `gate` and never the other way round, nothing waits for
//! anything while holding it, and nothing is written to stderr until it is let
//! go (what a look has to say, and a half-made entry or ticket whose removal
//! may log, are handed back to the caller). A job that has to wait lets go of
//! both, and waits holding neither.
//!
//! **Measurements.** A measurement that has taken `gate` lets go for every job
//! queued before it, whatever its lane and whether or not it can start yet, and
//! not for a job queued after it ([`jobs_first`]). It waits outside `gate`
//! while those get their places, which its drain would have waited for anyway.
//! No job waits for a measurement that is still queued, only for one that holds
//! `gate`: a later job starts meanwhile where its lane has room, so that no
//! lane stands idle. Such jobs cannot hold the measurement back: once the
//! earlier ones have started it takes `gate`, and drains whatever runs.
//! `--drain` bounds the wait and the drain together, on one clock (see
//! `Measurement::acquire` in `gate.rs`).
//!
//! Lowering or setting a limit stops nothing: it applies to admissions from
//! then on, and `status` says when more jobs run than it allows.

use std::fs;
use std::io;

use crate::gate::{Job, JobState, JobView, Unregistered, scan_jobs_quietly};
use crate::log::log;
use crate::mode::{LOW_COMPUTE_LANE_LIMIT, Mode, read_mode_quietly};
use crate::queue::{self, Key, Ticket, TicketView, WaiterKind, Watched, last_before, queued_jobs};
use crate::size::Lane;
use crate::state::{Owner, Paths, remove_if_exists, with_budget_mutex, write_atomic};

/// The desktop's part of the CPUs: one in this many, rounded down.
const CPUS_PER_DESKTOP_CPU: usize = 16;

/// The least CPUs the desktop's part is.
const DESKTOP_MIN_CPUS: usize = 1;

/// The CPUs set aside for the small jobs, all of them together.
const SMALL_CPUS: usize = 2;

/// The least CPUs medium and large jobs may be left with for any to be set
/// aside from them.
const SHARED_MIN_CPUS: usize = 6;

/// The least CPUs a medium job is meant to have.
const MEDIUM_MIN_CPUS: usize = 2;

/// The least CPUs a large job is meant to have.
const LARGE_MIN_CPUS: usize = 4;

/// The least CPUs a medium or large job gets of the even split between them,
/// on a machine that has as many.
pub const NORMAL_MIN_CPUS_PER_JOB: usize = MEDIUM_MIN_CPUS;

/// The parallelism a small job's command is capped at.
pub const SMALL_PARALLELISM: usize = 1;

/// The limit a damaged limit file reads as: a damaged file must not lift the
/// limit it held.
const DAMAGED_LIMIT: u32 = 1;

/// How many of `cpus` logical CPUs the medium and large jobs share: all but
/// the desktop's and the small jobs', or all of them where that would leave
/// fewer than [`SHARED_MIN_CPUS`].
fn shared_cpus(cpus: usize) -> usize {
    let desktop = (cpus / CPUS_PER_DESKTOP_CPU).max(DESKTOP_MIN_CPUS);
    cpus.checked_sub(desktop + SMALL_CPUS)
        .filter(|&shared| shared >= SHARED_MIN_CPUS)
        .unwrap_or(cpus)
}

/// `lane`'s limit when none is set, on a machine with `cpus` logical CPUs:
/// half the [`shared_cpus`] over the least a job of the lane is meant to have,
/// at least 1.
pub fn default_limit(lane: Lane, cpus: usize) -> u32 {
    let least = match lane {
        Lane::Medium => MEDIUM_MIN_CPUS,
        Lane::Large => LARGE_MIN_CPUS,
    };
    u32::try_from((shared_cpus(cpus) / 2 / least).max(1)).unwrap_or(u32::MAX)
}

/// The limit in force on `lane` under `mode`, where `set` is the one set.
pub fn effective_limit(lane: Lane, set: Option<u32>, mode: Mode, cpus: usize) -> u32 {
    match mode {
        Mode::Normal => set.unwrap_or_else(|| default_limit(lane, cpus)),
        Mode::LowCompute => LOW_COMPUTE_LANE_LIMIT,
    }
}

/// The limit set on `lane`: `None` without a file (so [`default_limit`]
/// applies), or when it is gone by the time it is read. A file holding
/// anything but a positive count on one line, or one that cannot be read,
/// reads as [`DAMAGED_LIMIT`], with a warning.
pub fn read_limit(paths: &Paths, lane: Lane) -> Option<u32> {
    let (limit, warning) = read_limit_quietly(paths, lane);
    if let Some(warning) = warning {
        log!("{warning}");
    }
    limit
}

/// [`read_limit`], returning its warning rather than writing it: for a
/// caller holding the `budget.lock` mutex, which writes nothing until it has
/// let go.
pub fn read_limit_quietly(paths: &Paths, lane: Lane) -> (Option<u32>, Option<String>) {
    let path = paths.limit(lane);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (None, None),
        Err(err) => {
            return (
                Some(DAMAGED_LIMIT),
                Some(format!(
                    "cannot read {} ({err}): treating it as a limit of {DAMAGED_LIMIT}",
                    path.display()
                )),
            );
        }
    };
    match parse_limit(&bytes) {
        Some(n) => (Some(n), None),
        None => (
            Some(DAMAGED_LIMIT),
            Some(format!(
                "unexpected limit file {}: treating it as a limit of {DAMAGED_LIMIT}",
                path.display()
            )),
        ),
    }
}

/// A limit file's count: ASCII digits on one line, at least 1.
fn parse_limit(bytes: &[u8]) -> Option<u32> {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    parse_count(std::str::from_utf8(line).ok()?)
}

/// A count of jobs: ASCII digits only, at least 1, so a sign, a fraction or a
/// unit is refused rather than read as something else.
pub fn parse_count(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|&n| n >= 1)
}

/// Set `lane`'s limit, or remove it (`None`), under the `budget.lock` mutex,
/// so that every admission reads the old limit or the new one whole, and
/// decides on it before or after the change.
pub fn write_limit(paths: &Paths, lane: Lane, limit: Option<u32>) -> io::Result<()> {
    let path = paths.limit(lane);
    match limit {
        None if !paths.dir.exists() => Ok(()),
        None => with_budget_mutex(paths, || remove_if_exists(&path)),
        Some(n) => {
            paths.ensure()?;
            with_budget_mutex(paths, || write_atomic(&path, format!("{n}\n").as_bytes()))
        }
    }
}

/// How many places of `lane` the running jobs among `jobs` hold under a limit
/// of `limit`. An entry whose lock cannot be tried counts, as it does for a
/// drain, and one whose description cannot be read (damaged, or written by a
/// `gatr` that registers without the mutex) holds every place, failing closed.
pub fn running(jobs: &[JobView], lane: Lane, limit: u32) -> u64 {
    jobs.iter()
        .filter(|j| j.state != JobState::Ended)
        .map(|j| match &j.owner {
            Some(owner) => u64::from(owner.lane() == Some(lane)),
            None => u64::from(limit),
        })
        .sum()
}

/// Whether a running job takes a share of the CPUs in normal mode: a medium or
/// large one does, and so does one whose description cannot be read.
pub fn takes_share(owner: Option<&Owner>) -> bool {
    owner.is_none_or(|o| o.lane().is_some())
}

/// The parallelism of a medium or large job in normal mode, `sharing` of them
/// running with it included, on `cpus` logical CPUs: an even share, rounded
/// down, at least [`NORMAL_MIN_CPUS_PER_JOB`] where there are as many.
pub fn parallelism(cpus: usize, sharing: usize) -> usize {
    let most = cpus.max(1);
    (cpus / sharing.max(1)).clamp(NORMAL_MIN_CPUS_PER_JOB.min(most), most)
}

/// Why a job waits to be admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    /// Behind a job of its lane queued before it that still waits: its
    /// ticket's id and description.
    Behind { id: String, describe: String },
    /// For a place in its lane: `running` jobs hold those `limit` allows.
    Full {
        lane: Lane,
        running: u64,
        limit: u32,
    },
}

/// A job's place in its lane, as it was admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub lane: Lane,
    /// The jobs running in the lane, this one included.
    pub running: u64,
    /// The limit it was admitted under.
    pub limit: u32,
    /// The jobs that take a share of the CPUs ([`takes_share`]), this one
    /// included.
    pub sharing: usize,
}

/// An admitted job.
pub struct Admitted {
    /// The job's registration. Boxed: a registration is large against the
    /// reason to wait.
    pub job: Box<Job>,
    /// Its place in its lane; `None` for a small or nested job.
    pub place: Option<Place>,
}

/// What a job's look at the budget found.
pub enum Admission {
    /// Registered.
    Admitted(Admitted),
    /// It waits.
    Waiting(Waiting),
}

/// The job of `lane` queued last before `key` that still waits, to a reader
/// that has `watched`: the one a job of the lane waits behind.
pub fn ahead_in_lane<'a>(
    queue: &'a [TicketView],
    lane: Lane,
    key: &Key,
    watched: Option<Watched>,
) -> Option<&'a TicketView> {
    last_before(queue, key, watched, |t| {
        t.kind == WaiterKind::Job && t.record.as_ref().and_then(|r| r.owner.lane()) == Some(lane)
    })
}

/// What a job has to wait for, or that it may start.
enum Look {
    /// It may start, in its place if it has one.
    Start(Option<Place>),
    Wait(Waiting),
}

/// What [`admit`] made under the mutex that may only be dropped, or said,
/// once it is let go: dropping a half-made entry or ticket removes it, and
/// may log.
#[derive(Default)]
struct Deferred {
    said: Vec<String>,
    entry: Option<Box<Job>>,
    ticket: Option<Box<Ticket>>,
}

impl Deferred {
    /// Register `owner` under the mutex, keeping what it says, and the
    /// entry made so far if it fails.
    fn register(&mut self, paths: &Paths, owner: &Owner) -> io::Result<Box<Job>> {
        #[cfg(test)]
        tests::registering();
        let (registered, said) = Job::register(paths, owner);
        self.said.extend(said);
        registered
            .map(Box::new)
            .map_err(|Unregistered { err, entry }| {
                self.entry = entry;
                err
            })
    }

    /// Look whether `owner`'s job, whose place in the queue is `key`, may
    /// start, keeping what the look says.
    fn look(
        &mut self,
        paths: &Paths,
        owner: &Owner,
        key: &Key,
        watched: Option<Watched>,
    ) -> io::Result<Look> {
        let Some(lane) = owner.lane() else {
            return Ok(Look::Start(None));
        };
        let (queue, looks) = queue::scan_queue_quietly(paths, false)?;
        self.said.extend(looks);
        if let Some(ahead) = ahead_in_lane(&queue, lane, key, watched) {
            return Ok(Look::Wait(Waiting::Behind {
                id: ahead.id.clone(),
                describe: ahead.describe(),
            }));
        }
        let (set, warning) = read_limit_quietly(paths, lane);
        self.said.extend(warning);
        let (mode, warning) = read_mode_quietly(paths);
        self.said.extend(warning);
        let cpus = crate::limit::cpu_count(owner.cpus.as_deref());
        let limit = effective_limit(lane, set, mode, cpus);
        let (jobs, looks) = scan_jobs_quietly(paths, false)?;
        self.said.extend(looks);
        let running = running(&jobs, lane, limit);
        if running >= u64::from(limit) {
            return Ok(Look::Wait(Waiting::Full {
                lane,
                running,
                limit,
            }));
        }
        let sharing = jobs
            .iter()
            .filter(|j| j.state != JobState::Ended && takes_share(j.owner.as_ref()))
            .count();
        Ok(Look::Start(Some(Place {
            lane,
            running: running + 1,
            limit,
            sharing: sharing + 1,
        })))
    }
}

/// Admit job `owner`, or say why it waits, all under the `budget.lock` mutex
/// (see the module doc). Called holding `gate` shared, or past a lapsed
/// measurement.
///
/// `ticket` is the job's place in the queue: its key orders it against the
/// jobs queued before it, and one is taken here, under the mutex, on the
/// first look that has to wait, unless `queued` says one was tried already
/// (as [`Ticket::join`] does, it then waits without one). Taken under the
/// mutex, a ticket is in the queue before the next admission looks, so a job
/// that arrives later always queues behind it. Without a ticket yet, the job
/// arrives now.
///
/// Returns what it would log, for the caller to write once it holds no lock.
pub fn admit(
    paths: &Paths,
    owner: &Owner,
    ticket: &mut Option<Ticket>,
    queued: &mut bool,
    watched: Option<Watched>,
) -> (io::Result<Admission>, Vec<String>) {
    let mut deferred = Deferred::default();
    let mut decide = |deferred: &mut Deferred| -> io::Result<Admission> {
        let key = ticket
            .as_ref()
            .map_or_else(|| Key::now(&owner.id), |t| t.key().clone());
        let waiting = match deferred.look(paths, owner, &key, watched)? {
            Look::Start(place) => {
                return Ok(Admission::Admitted(Admitted {
                    job: deferred.register(paths, owner)?,
                    place,
                }));
            }
            Look::Wait(waiting) => waiting,
        };
        if !*queued {
            let joined = Ticket::join_quietly(paths, owner, WaiterKind::Job);
            *ticket = joined.ticket;
            *queued = true;
            deferred.said.extend(joined.said);
            deferred.ticket = joined.leftover;
        }
        Ok(Admission::Waiting(waiting))
    };
    let decided = with_budget_mutex(paths, || decide(&mut deferred));
    // The mutex is let go: what was made and not kept may go now.
    let Deferred {
        said,
        entry,
        ticket: leftover,
    } = deferred;
    drop((entry, leftover));
    (decided, said)
}

/// The queued jobs a measurement that has taken `gate` lets go first (rule 1
/// in `gate.rs`), to a reader that has `watched`, for a measurement whose
/// place in the queue is `key`: every job queued before it, whatever its lane
/// and whether or not it can start yet (see the module doc). A job ticket
/// without a record yet has no known place: it counts as queued before, for
/// the instant until its record lands.
pub fn jobs_first<'a>(
    queue: &'a [TicketView],
    key: &Key,
    watched: Option<Watched>,
) -> Vec<&'a TicketView> {
    queued_jobs(queue, watched)
        .into_iter()
        .filter(|t| t.record.as_ref().is_none_or(|r| &r.key() < key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::size::Size;
    use std::cell::RefCell;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    /// A job's description, recording `size`.
    fn owner(id: &str, size: Option<Size>) -> Owner {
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
            job_object: None,
            cpus: None,
            size,
            nested_in: None,
            slots: None,
        }
    }

    /// How long a call is watched not to finish while the mutex is held.
    const HELD: Duration = Duration::from_millis(300);

    /// How long a call may take once the mutex is let go.
    const RELEASED: Duration = Duration::from_secs(10);

    /// Run `f` on a second thread while this one holds the `budget.lock`
    /// mutex: it must not finish while the mutex is held (`while_held`
    /// checks what it left meanwhile), and must once it is let go. Returns
    /// what it returned.
    fn waits_for_the_mutex<T: Send>(
        paths: &Paths,
        f: impl FnOnce() -> T + Send,
        while_held: impl FnOnce(),
    ) -> T {
        thread::scope(|s| {
            // Made inside the scope: a failing check drops the sender as it
            // unwinds, which lets the holder go, so the scope can end.
            let (release, released) = mpsc::channel::<()>();
            let (held_tx, held) = mpsc::channel();
            s.spawn(move || {
                with_budget_mutex(paths, || {
                    held_tx.send(()).unwrap();
                    let _ = released.recv();
                    Ok(())
                })
                .unwrap();
            });
            held.recv().unwrap();
            let (done_tx, done) = mpsc::channel();
            s.spawn(move || done_tx.send(f()).unwrap());
            assert!(
                done.recv_timeout(HELD).is_err(),
                "it went ahead while the budget mutex was held"
            );
            while_held();
            release.send(()).unwrap();
            done.recv_timeout(RELEASED)
                .expect("it did not go ahead once the budget mutex was let go")
        })
    }

    /// How many entries are registered: `jobs/*.lock`.
    fn entries(paths: &Paths) -> usize {
        fs::read_dir(&paths.jobs)
            .unwrap()
            .filter(|e| {
                let name = e.as_ref().unwrap().file_name();
                let name = name.to_string_lossy();
                name.ends_with(".lock") && !name.starts_with('.')
            })
            .count()
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn an_admission_waits_for_the_budget_mutex() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        write_limit(&paths, Lane::Medium, Some(1)).unwrap();
        let (admitted, registered) = waits_for_the_mutex(
            &paths,
            || {
                let (admission, _) = look(&paths, &owner("j", Some(Size::Medium)), &mut None);
                let admitted = matches!(admission, Admission::Admitted(..));
                (admitted, entries(&paths))
            },
            || assert_eq!(entries(&paths), 0, "a job registered under the held mutex"),
        );
        assert!(
            admitted,
            "the job was not admitted once the mutex was let go"
        );
        assert_eq!(registered, 1);
    }

    thread_local! {
        /// What this thread's next registration runs first ([`registering`]).
        static BEFORE_REGISTERING: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    }

    /// Called by [`Deferred::register`], after the look that let the job
    /// start and before its entry exists.
    pub(super) fn registering() {
        if let Some(run) = BEFORE_REGISTERING.take() {
            run();
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn no_job_looks_between_the_look_and_the_registration_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        write_limit(&paths, Lane::Medium, Some(1)).unwrap();
        let (rival_tx, rival) = mpsc::channel();
        let rival_paths = paths.clone();
        BEFORE_REGISTERING.set(Some(Box::new(move || {
            let (looked_tx, looked) = mpsc::channel();
            let rival = thread::spawn(move || {
                let rival = owner("rival", Some(Size::Medium));
                let (admission, _) = look(&rival_paths, &rival, &mut None);
                // Nobody listens once the check below is over.
                let _ = looked_tx.send(());
                match admission {
                    Admission::Admitted(_) => None,
                    Admission::Waiting(why) => Some(why),
                }
            });
            assert!(
                looked.recv_timeout(HELD).is_err(),
                "a second job looked before the first one had registered"
            );
            rival_tx.send(rival).unwrap();
        })));
        let _first = admitted(&paths, &owner("first", Some(Size::Medium)));
        let rival = rival.try_recv().expect("the registration ran the check");
        let full = Waiting::Full {
            lane: Lane::Medium,
            running: 1,
            limit: 1,
        };
        assert_eq!(rival.join().unwrap(), Some(full));
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn a_change_of_a_limit_waits_for_the_budget_mutex() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        paths.ensure().unwrap();
        let written = waits_for_the_mutex(
            &paths,
            || write_limit(&paths, Lane::Large, Some(2)).is_ok(),
            || {
                assert!(
                    !paths.limit(Lane::Large).exists(),
                    "the limit changed under the held mutex"
                )
            },
        );
        assert!(written);
        assert_eq!(fs::read(paths.limit(Lane::Large)).unwrap(), b"2\n");
    }

    #[test]
    fn limit_files_hold_a_positive_count_on_one_line() {
        for (bytes, want) in [
            (&b"4\n"[..], Some(4)),
            (b"4", Some(4)),
            (b"12\r\n", Some(12)),
            (b"0\n", None),
            (b"", None),
            (b"-1\n", None),
            (b"+3\n", None),
            (b"3 \n", None),
            (b"3\n\n", None),
            (b"off\n", None),
            (b"99999999999\n", None),
        ] {
            assert_eq!(parse_limit(bytes), want, "{bytes:?}");
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn a_limit_file_reads_writes_and_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        let lane = Lane::Medium;
        assert_eq!(read_limit(&paths, lane), None, "no file is no limit set");
        write_limit(&paths, lane, None).unwrap();
        assert!(!paths.dir.exists(), "removing no limit created the state");
        write_limit(&paths, lane, Some(3)).unwrap();
        assert_eq!(fs::read(paths.limit(lane)).unwrap(), b"3\n");
        assert_eq!(read_limit_quietly(&paths, lane), (Some(3), None));
        assert_eq!(read_limit(&paths, Lane::Large), None, "the other lane's");
        fs::write(paths.limit(lane), "three\n").unwrap();
        let (limit, warning) = read_limit_quietly(&paths, lane);
        assert_eq!(limit, Some(DAMAGED_LIMIT));
        assert!(warning.unwrap().contains("unexpected limit file"));
        write_limit(&paths, lane, None).unwrap();
        assert!(!paths.limit(lane).exists());
        assert_eq!(read_limit(&paths, lane), None);
        // A directory in its place cannot be read, and is no lifted limit.
        fs::create_dir(paths.limit(lane)).unwrap();
        assert_eq!(read_limit_quietly(&paths, lane).0, Some(DAMAGED_LIMIT));
    }

    #[test]
    fn cpus_are_set_aside_only_where_enough_are_left() {
        // The desktop's 1 up to 31 CPUs, 2 from 32, and the small jobs' 2.
        for (cpus, shared) in [
            (0, 0),
            (1, 1),
            (3, 3),
            (8, 8),
            (9, 6),
            (16, 13),
            (31, 28),
            (32, 28),
            (64, 58),
        ] {
            assert_eq!(shared_cpus(cpus), shared, "{cpus} CPUs");
        }
    }

    #[test]
    fn default_limits_follow_the_shared_cpus() {
        for (cpus, medium, large) in [
            (0, 1, 1),
            (1, 1, 1),
            (3, 1, 1),
            (8, 2, 1),
            (9, 1, 1),
            (16, 3, 1),
            (32, 7, 3),
            (64, 14, 7),
        ] {
            assert_eq!(default_limit(Lane::Medium, cpus), medium, "{cpus} CPUs");
            assert_eq!(default_limit(Lane::Large, cpus), large, "{cpus} CPUs");
        }
        assert_eq!(default_limit(Lane::Medium, usize::MAX), u32::MAX);
    }

    #[test]
    fn low_compute_mode_holds_each_lane_to_one_job() {
        for lane in [Lane::Medium, Lane::Large] {
            for set in [None, Some(1), Some(4)] {
                assert_eq!(effective_limit(lane, set, Mode::LowCompute, 32), 1);
            }
            assert_eq!(effective_limit(lane, Some(4), Mode::Normal, 32), 4);
        }
        assert_eq!(effective_limit(Lane::Medium, None, Mode::Normal, 32), 7);
    }

    #[test]
    fn running_jobs_count_in_the_lane_of_their_size() {
        let view = |state, owner| JobView {
            id: "j".into(),
            state,
            owner,
        };
        let nested = Owner {
            nested_in: Some("parent".into()),
            ..owner("n", None)
        };
        let nested_in_0_2_0 = Owner {
            slots: Some(0),
            ..owner("n2", None)
        };
        let live = |owner| view(JobState::Running, Some(owner));
        let mut jobs = vec![
            live(owner("s", Some(Size::Small))),
            live(owner("m", Some(Size::Medium))),
            live(owner("old", None)),
            live(owner("l", Some(Size::Large))),
            live(nested),
            live(nested_in_0_2_0),
            view(JobState::Ended, Some(owner("e", Some(Size::Large)))),
        ];
        assert_eq!(running(&jobs, Lane::Medium, 7), 2, "no size is medium");
        assert_eq!(running(&jobs, Lane::Large, 3), 1);
        let sharing = |jobs: &[JobView]| {
            jobs.iter()
                .map(|j| takes_share(j.owner.as_ref()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sharing(&jobs),
            [false, true, true, true, false, false, true]
        );
        jobs.push(view(JobState::Unknown, None));
        assert_eq!(
            running(&jobs, Lane::Medium, 7),
            2 + 7,
            "an unreadable entry fills the lane"
        );
        assert_eq!(running(&jobs, Lane::Large, 3), 1 + 3);
        assert!(takes_share(None));
    }

    #[test]
    fn parallelism_is_an_even_share_of_the_cpus() {
        for (sharing, want) in [(1, 32), (2, 16), (3, 10), (8, 4), (16, 2)] {
            assert_eq!(parallelism(32, sharing), want, "{sharing} jobs");
        }
        assert_eq!(parallelism(32, 20), NORMAL_MIN_CPUS_PER_JOB);
        assert_eq!(parallelism(32, 0), 32);
        assert_eq!(parallelism(1, 4), 1);
        assert_eq!(parallelism(0, 1), 1);
    }

    /// One look of job `owner` past `gate`, with what it says.
    fn look(paths: &Paths, owner: &Owner, ticket: &mut Option<Ticket>) -> (Admission, Vec<String>) {
        let mut queued = ticket.is_some();
        let (admission, said) = admit(paths, owner, ticket, &mut queued, None);
        (admission.unwrap(), said)
    }

    /// The job `owner` describes, which must be admitted.
    fn admitted(paths: &Paths, owner: &Owner) -> Admitted {
        match look(paths, owner, &mut None).0 {
            Admission::Admitted(admitted) => admitted,
            Admission::Waiting(why) => panic!("{} waits: {why:?}", owner.id),
        }
    }

    /// Why the job `owner` describes waits, as it must, with its ticket.
    fn waits(paths: &Paths, owner: &Owner) -> (Waiting, Ticket) {
        let mut ticket = None;
        match look(paths, owner, &mut ticket).0 {
            Admission::Admitted(_) => panic!("{} was admitted", owner.id),
            Admission::Waiting(why) => (why, ticket.expect("a waiting job has a ticket")),
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn low_compute_mode_admits_one_job_a_lane_and_any_small_ones() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        crate::mode::write_mode(&paths, Mode::LowCompute).unwrap();
        for set in [None, Some(4)] {
            write_limit(&paths, Lane::Medium, set).unwrap();
            write_limit(&paths, Lane::Large, set).unwrap();
            let mut held = Vec::new();
            for (size, lane) in [(Size::Medium, Lane::Medium), (Size::Large, Lane::Large)] {
                let first = admitted(&paths, &owner(&format!("{size}1"), Some(size)));
                let place = first.place.unwrap();
                assert_eq!((place.lane, place.running, place.limit), (lane, 1, 1));
                held.push(first);
                let (why, _) = waits(&paths, &owner(&format!("{size}2"), Some(size)));
                let full = Waiting::Full {
                    lane,
                    running: 1,
                    limit: 1,
                };
                assert_eq!(why, full);
            }
            for i in 0..3 {
                let small = admitted(&paths, &owner(&format!("small{i}"), Some(Size::Small)));
                assert_eq!(small.place, None);
                held.push(small);
            }
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn the_default_limits_hold_the_next_job_back() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        paths.ensure().unwrap();
        let on_32_cpus = |id: String, size| Owner {
            cpus: Some((0..32).collect()),
            ..owner(&id, Some(size))
        };
        let mut held = Vec::new();
        for (size, lane, limit) in [
            (Size::Medium, Lane::Medium, 7),
            (Size::Large, Lane::Large, 3),
        ] {
            for i in 0..limit {
                held.push(admitted(&paths, &on_32_cpus(format!("{size}{i}"), size)));
            }
            let (why, _) = waits(&paths, &on_32_cpus(format!("{size}-next"), size));
            let full = Waiting::Full {
                lane,
                running: limit.into(),
                limit,
            };
            assert_eq!(why, full);
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn medium_and_large_jobs_share_the_cpus_with_each_other() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        write_limit(&paths, Lane::Medium, Some(4)).unwrap();
        write_limit(&paths, Lane::Large, Some(4)).unwrap();
        let mut held = Vec::new();
        for (id, size, sharing) in [
            ("a", Size::Large, Some(1)),
            ("b", Size::Small, None),
            ("c", Size::Medium, Some(2)),
            ("d", Size::Large, Some(3)),
        ] {
            let job = admitted(&paths, &owner(id, Some(size)));
            assert_eq!(job.place.map(|place| place.sharing), sharing, "{id}");
            held.push(job);
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn an_unreadable_live_entry_fills_both_lanes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        write_limit(&paths, Lane::Medium, Some(2)).unwrap();
        write_limit(&paths, Lane::Large, Some(2)).unwrap();
        let _running = admitted(&paths, &owner("s", Some(Size::Small)));
        let whole = fs::read_to_string(paths.job_json("s")).unwrap();
        assert!(whole.contains("\"small\""), "{whole}");
        // Damaged, and a size this gatr does not know.
        for unreadable in ["", &whole.replace("\"small\"", "\"huge\"")] {
            fs::write(paths.job_json("s"), unreadable).unwrap();
            for size in [Size::Medium, Size::Large] {
                let (why, _) = waits(&paths, &owner("j", Some(size)));
                assert!(matches!(why, Waiting::Full { running: 2, .. }), "{why:?}");
            }
            admitted(&paths, &owner("other", Some(Size::Small)));
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn a_queued_measurement_holds_no_job_back() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        paths.ensure().unwrap();
        let _measurement =
            Ticket::join(&paths, &owner("m", None), WaiterKind::Measurement).unwrap();
        for size in [Size::Small, Size::Medium, Size::Large] {
            admitted(&paths, &owner("late", Some(size)));
        }
    }
}
