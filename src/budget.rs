//! The job budget: how many jobs of each size may run at once, and admitting
//! a job into it.
//!
//! **Lanes.** Medium and large jobs each run in a [`Lane`] of their own, with
//! a limit on how many run at once. Neither lane waits for the other's places,
//! so a queue of test suites holds up no lint. Small jobs run in no lane:
//! nothing limits how many run, and they wait only for measurements, and for a
//! graphics card if they take one.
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
//! one could wait for itself. An unreadable entry holds every card too.
//!
//! **Admission.** A medium or large job starts only while fewer jobs than the
//! limit run in its lane, and no job of the lane that goes before it still
//! waits: the lane's queue is served by priority, then in turns between the
//! sessions, then by arrival (`rank.rs`, applied by `turns.rs`). A job of any
//! size that takes a graphics card also waits until no running job holds it and
//! no waiting one goes before it for it ([`Turns::obstacle`]), and gets its
//! place and the card in one step or neither. One that has to wait takes a job
//! ticket in the queue (`queue.rs`), and looks again on every poll. Whoever is
//! admitted, a small job too, is noted as its session's last service.
//!
//! The order moves with time, so a job judges it by one reading of the clock.
//! Two jobs that read it an instant apart can disagree, which lets one overtake
//! the other as it ages, but never leaves both waiting: the later look sees
//! the order as it is by then.
//!
//! Every admission happens holding the `budget.lock` mutex, from its read of
//! the limits to its entry being in place ([`admit`]), and `gatr limit`
//! changes a limit, and `gatr priority` a ticket, under the same mutex. So
//! admissions are serialized from their look to their registration: each one
//! reads the entries of every job admitted before it, and an entry is removed
//! only once its job has ended. The jobs it counts are therefore never fewer
//! than those running, and two admitted at the same instant cannot exceed a
//! limit together. The admission also holds `gate` shared, as every
//! registration does (`gate.rs`); the mutex is taken after `gate` and never the
//! other way round, nothing waits for anything while holding it, and nothing is
//! written to stderr until it is let go (what a look has to say, and a
//! half-made entry or ticket whose removal may log, are handed back to the
//! caller). A job that has to wait lets go of both, and waits holding neither.
//!
//! **The disk.** A job that nothing of this keeps waiting can still be held back
//! while its disk is busy, for a limited time: `hold.rs` says whom, and why
//! [`admit`] may first answer that the disk has to be looked at.
//!
//! **Measurements.** A measurement that has taken `gate` lets go for every
//! queued job that goes before it, whatever its lane and whether or not it can
//! start yet, and for no other ([`Turns::jobs_first`]): a nested one always,
//! else one of a higher priority than its own by then, or of the same one that
//! aged longer. It waits outside `gate` while those get their places. No job
//! waits for a measurement that is still queued, only for one that holds
//! `gate`: any other job starts meanwhile where its lane has room, so that no
//! lane stands idle, and none of them can hold the measurement back. Once those
//! before it have started it takes `gate`, and drains whatever runs, which is
//! all that `--drain` bounds.
//!
//! Lowering or setting a limit stops nothing: it applies to admissions from
//! then on, and `status` says when more jobs run than it allows.

use std::fs;
use std::io;
use std::time::Duration;

use crate::disk::Busy;
use crate::gate::{Job, JobState, JobView, Unregistered};
use crate::gpu::Gpu;
use crate::hold::{Asking, DiskLimit, DiskRule};
use crate::log::log;
use crate::memory_limit::{LARGE_JOB_BYTES, MEDIUM_JOB_BYTES, lower_to_memory, total_bytes};
use crate::mode::{LOW_COMPUTE_LANE_LIMIT, Mode, read_mode_quietly};
use crate::queue::{Ticket, WaiterKind, Watched, rewrite_record};
use crate::rank::Waiter;
use crate::share::{least_cpus, shared_cpus, weight};
use crate::size::Lane;
use crate::state::{Owner, Paths, remove_if_exists, with_budget_mutex, write_atomic};
use crate::time;
use crate::turns::{Obstacle, Turns};

/// The limit a damaged limit file reads as: a damaged file must not lift the
/// limit it held.
const DAMAGED_LIMIT: u32 = 1;

/// `lane`'s limit when none is set, on a machine with `cpus` logical CPUs and
/// `memory` bytes of memory, if that is known: half the [`shared_cpus`] over
/// the lane's [`least_cpus`], at least 1, and no more than the memory has room
/// for ([`lower_to_memory`]).
fn default_limit(lane: Lane, cpus: usize, memory: Option<u64>) -> u32 {
    let job_bytes = match lane {
        Lane::Medium => MEDIUM_JOB_BYTES,
        Lane::Large => LARGE_JOB_BYTES,
    };
    let by_cpus = (shared_cpus(cpus) / 2 / least_cpus(lane)).max(1);
    lower_to_memory(
        u32::try_from(by_cpus).unwrap_or(u32::MAX),
        memory,
        job_bytes,
    )
}

/// What the limits in force follow from beside the files: made only by
/// [`with_cpus`](Self::with_cpus), so that nobody leaves out the memory.
#[derive(Debug, Clone, Copy)]
pub struct Machine {
    cpus: usize,
    memory: Option<u64>,
}

impl Machine {
    /// This machine, reading its memory, for a `gatr` that counts `cpus`
    /// logical CPUs. May log, so for a caller holding no lock.
    pub fn with_cpus(cpus: usize) -> Self {
        Self {
            cpus,
            memory: total_bytes(),
        }
    }

    /// The limit in force on `lane` under `mode`, where `set` is the one set.
    pub fn limit(self, lane: Lane, set: Option<u32>, mode: Mode) -> u32 {
        effective_limit(lane, set, mode, self.cpus, self.memory)
    }
}

/// [`Machine::limit`], with `cpus` and `memory` as [`default_limit`] takes
/// them.
fn effective_limit(
    lane: Lane,
    set: Option<u32>,
    mode: Mode,
    cpus: usize,
    memory: Option<u64>,
) -> u32 {
    match mode {
        Mode::Normal => set.unwrap_or_else(|| default_limit(lane, cpus, memory)),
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

/// What a running job weighs as the shared CPUs are divided: the [`weight`] of
/// its lane, nothing for a small or nested one, and as much as any for one
/// whose description cannot be read.
fn share_weight(owner: Option<&Owner>) -> usize {
    owner.map_or(weight(Lane::Large), |o| o.lane().map_or(0, weight))
}

/// Why a job waits to be admitted.
#[derive(Debug, Clone, PartialEq)]
pub enum Waiting {
    /// Behind a job of its lane that goes before it and still waits: its
    /// ticket's id and description. `ahead` waiting jobs, that one included,
    /// go before it ([`Turns::jobs_ahead`]).
    Behind {
        id: String,
        describe: String,
        ahead: usize,
    },
    /// For a graphics card, `gpu`, that running job `id` holds.
    CardHeld {
        gpu: Gpu,
        id: String,
        describe: String,
        ahead: usize,
    },
    /// Behind waiting job `id`, which goes before it for a graphics card, `gpu`.
    CardAwaited {
        gpu: Gpu,
        id: String,
        describe: String,
        ahead: usize,
    },
    /// For a place in its lane, the next of which is its own: `running` jobs
    /// hold those `limit` allows.
    Full {
        lane: Lane,
        running: u64,
        limit: u32,
    },
    /// For its disk, which is busy, for as long as `left` at most (`hold.rs`).
    DiskBusy { busy: Busy, left: Duration },
}

impl Waiting {
    /// What the job `owner` describes says of `obstacle`, with `ahead` jobs
    /// going before it.
    fn behind(obstacle: Obstacle<'_>, owner: &Owner, ahead: usize) -> Self {
        let id = obstacle.id().to_owned();
        // Only a job that wants a card meets one that is taken.
        let gpu = || owner.gpu.clone().unwrap_or(Gpu::Every);
        match obstacle {
            Obstacle::Lane(last) => Self::Behind {
                id,
                describe: last.describe(),
                ahead,
            },
            Obstacle::CardHeld(holder) => Self::CardHeld {
                gpu: gpu(),
                id,
                describe: holder.describe(),
                ahead,
            },
            Obstacle::CardAwaited(last) => Self::CardAwaited {
                gpu: gpu(),
                id,
                describe: last.describe(),
                ahead,
            },
        }
    }

    /// How many waiting jobs go before it.
    pub fn ahead(&self) -> usize {
        match self {
            Self::Behind { ahead, .. }
            | Self::CardHeld { ahead, .. }
            | Self::CardAwaited { ahead, .. } => *ahead,
            Self::Full { .. } | Self::DiskBusy { .. } => 0,
        }
    }
}

/// A job's place in its lane, as it was admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub lane: Lane,
    /// The jobs running in the lane, this one included.
    pub running: u64,
    /// The limit it was admitted under.
    pub limit: u32,
    /// What the jobs sharing the CPUs weigh together ([`share_weight`]), this
    /// one included.
    pub total_weight: usize,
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
    /// Only its disk can keep it waiting: it has to look at that, holding no
    /// lock, and ask again (`hold.rs`). Not the answer to a job that has just
    /// looked.
    ReadDisk,
}

/// What a job has to wait for, or that it may start as far as the other jobs go:
/// its disk can still hold it back (`hold.rs`).
pub enum Look {
    /// It may start, in its place if it has one.
    Start(Option<Place>),
    Wait(Waiting),
}

/// Look whether `owner`'s job, `me` in the queue, may start as the `turns` are,
/// where `limit` says the limit in force on its lane. An admission decides by
/// it, and `status` says by it what would start.
pub fn look(owner: &Owner, me: Waiter<'_>, turns: &Turns, limit: impl FnOnce(Lane) -> u32) -> Look {
    if let Some(obstacle) = turns.obstacle(owner, me) {
        let ahead = turns.jobs_ahead(owner, me);
        return Look::Wait(Waiting::behind(obstacle, owner, ahead));
    }
    let Some(lane) = owner.lane() else {
        return Look::Start(None);
    };
    let limit = limit(lane);
    let running = running(&turns.jobs, lane, limit);
    if running >= u64::from(limit) {
        return Look::Wait(Waiting::Full {
            lane,
            running,
            limit,
        });
    }
    let others: usize = turns
        .jobs
        .iter()
        .filter(|j| j.state != JobState::Ended)
        .map(|j| share_weight(j.owner.as_ref()))
        .sum();
    Look::Start(Some(Place {
        lane,
        running: running + 1,
        limit,
        total_weight: others + weight(lane),
    }))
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

    /// The limit in force on `lane` of `machine`, keeping what reading it says.
    fn limit(&mut self, paths: &Paths, lane: Lane, machine: Machine) -> u32 {
        let (set, warning) = read_limit_quietly(paths, lane);
        self.said.extend(warning);
        let (mode, warning) = read_mode_quietly(paths);
        self.said.extend(warning);
        machine.limit(lane, set, mode)
    }

    /// Whether a busy disk holds jobs back, keeping what reading it says.
    fn disk_limit(&mut self, paths: &Paths) -> DiskLimit {
        let (limit, warning) = DiskLimit::read_quietly(paths);
        self.said.extend(warning);
        limit
    }
}

/// Admit job `owner`, or say why it waits, all under the `budget.lock` mutex
/// (see the module doc). Called holding `gate` shared, or past a lapsed
/// measurement.
///
/// `ticket` is the job's place in the queue: one is taken here, under the
/// mutex, on the first look that has to wait, unless `queued` says when one was
/// tried already (as [`Ticket::join`] does, it then waits without one, from
/// that time). Taken under the mutex, a ticket is in the queue before the next
/// admission looks, so none that has to go behind it overlooks it. Before that,
/// the job arrives now. `machine` is made from the CPUs that `owner` records, and
/// `disk` is what the job knows of its disk, and takes in what the answer means
/// for how long that may hold it back.
///
/// A job admitted past a lapsed measurement may be taken back (`enter_job` in
/// `gate.rs`); its session still counts as served then, and waits a turn.
///
/// Returns what it would log, for the caller to write once it holds no lock.
pub fn admit(
    paths: &Paths,
    owner: &Owner,
    ticket: &mut Option<Ticket>,
    queued: &mut Option<u64>,
    watched: Option<Watched>,
    machine: Machine,
    disk: &mut Asking,
) -> (io::Result<Admission>, Vec<String>) {
    let mut deferred = Deferred::default();
    let mut decide = |deferred: &mut Deferred| -> io::Result<Admission> {
        if owner.is_nested() && owner.gpu.is_none() {
            // It takes no place and no turn.
            return Ok(Admission::Admitted(Admitted {
                job: deferred.register(paths, owner)?,
                place: None,
            }));
        }
        let (turns, looks) = Turns::read(paths, watched, false)?;
        deferred.said.extend(looks);
        let me = turns.myself(owner, ticket.as_ref().map(Ticket::arrived).or(*queued));
        let answer = match look(owner, me, &turns, |lane| {
            deferred.limit(paths, lane, machine)
        }) {
            Look::Start(place) => {
                match disk.rule(owner, me, &turns, || deferred.disk_limit(paths)) {
                    DiskRule::Start => {
                        let job = deferred.register(paths, &turns.with_own_priority(owner))?;
                        deferred.said.extend(turns.serve(paths, owner));
                        return Ok(Admission::Admitted(Admitted { job, place }));
                    }
                    DiskRule::Read => Admission::ReadDisk,
                    DiskRule::Hold { busy, left } => {
                        Admission::Waiting(Waiting::DiskBusy { busy, left })
                    }
                }
            }
            Look::Wait(waiting) => {
                if matches!(
                    waiting,
                    Waiting::Behind { .. } | Waiting::CardAwaited { .. }
                ) {
                    // What is wrong with their files is said where they decide.
                    let mode = read_mode_quietly(paths).0;
                    let limit = |lane| machine.limit(lane, read_limit_quietly(paths, lane).0, mode);
                    disk.look_ahead(owner, me, &turns, limit, || {
                        DiskLimit::read_quietly(paths).0
                    });
                }
                Admission::Waiting(waiting)
            }
        };
        if queued.is_none() {
            let joined = Ticket::join_quietly(paths, owner, WaiterKind::Job, me.arrived_nanos);
            *ticket = joined.ticket;
            *queued = Some(me.arrived_nanos);
            deferred.said.extend(joined.said);
            deferred.ticket = joined.leftover;
        }
        // Said until when at first, and again where that was lost (an older gatr
        // that changed its priority left it out) or turns out to be later: its
        // time runs on while it waits for a place, and it may be kept apart only
        // after that. A second is what rounding makes of the same time.
        if let Admission::Waiting(Waiting::DiskBusy { left, .. }) = answer
            && let until = time::now().saturating_add(time::whole_secs(left))
            && turns
                .held_until(&owner.id)
                .is_none_or(|said| until > said.saturating_add(1))
            && ticket.is_some()
        {
            let written = rewrite_record(paths, &owner.id, WaiterKind::Job, |record| {
                record.held_until = Some(until);
            });
            deferred.said.extend(written.err().map(|err| {
                format!("cannot note in the queue that the disk holds this job back: {err}")
            }));
        }
        Ok(answer)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::new_test_id;
    use crate::queue::now_nanos;
    use crate::rank::{LastServed, Priority};
    use crate::size::Size;
    use crate::state::{read_json, tmp_path};
    use crate::turns::Kind;
    use std::cell::RefCell;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    /// The description of job `name`, recording `size`.
    fn owner(name: &str, size: Option<Size>) -> Owner {
        Owner {
            id: new_test_id(name),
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
            size,
            priority: Some(Priority::default()),
            priority_set_by: None,
            nested_in: None,
            gpu: None,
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
                    Admission::ReadDisk => unreachable!("it has looked"),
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
            assert_eq!(
                default_limit(Lane::Medium, cpus, None),
                medium,
                "{cpus} CPUs"
            );
            assert_eq!(default_limit(Lane::Large, cpus, None), large, "{cpus} CPUs");
        }
        assert_eq!(default_limit(Lane::Medium, usize::MAX, None), u32::MAX);
    }

    const GIB: u64 = 1 << 30;

    #[test]
    fn default_limits_are_lowered_to_what_the_memory_holds() {
        for (memory, medium, large) in [(15, 1, 1), (32, 4, 2), (60, 7, 3), (512, 7, 3)] {
            let memory = Some(memory * GIB);
            assert_eq!(
                default_limit(Lane::Medium, 32, memory),
                medium,
                "{memory:?}"
            );
            assert_eq!(default_limit(Lane::Large, 32, memory), large, "{memory:?}");
        }
    }

    #[test]
    fn low_compute_mode_holds_each_lane_to_one_job() {
        for lane in [Lane::Medium, Lane::Large] {
            for set in [None, Some(1), Some(4)] {
                assert_eq!(effective_limit(lane, set, Mode::LowCompute, 32, None), 1);
            }
            // One that is set is taken as it is, whatever the memory holds.
            let memory = Some(GIB);
            assert_eq!(effective_limit(lane, Some(4), Mode::Normal, 32, memory), 4);
        }
        assert_eq!(
            effective_limit(Lane::Medium, None, Mode::Normal, 32, None),
            7
        );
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
        let weights = |jobs: &[JobView]| {
            jobs.iter()
                .map(|j| share_weight(j.owner.as_ref()))
                .collect::<Vec<_>>()
        };
        assert_eq!(weights(&jobs), [0, 1, 1, 2, 0, 0, 2]);
        jobs.push(view(JobState::Unknown, None));
        assert_eq!(
            running(&jobs, Lane::Medium, 7),
            2 + 7,
            "an unreadable entry fills the lane"
        );
        assert_eq!(running(&jobs, Lane::Large, 3), 1 + 3);
        assert_eq!(share_weight(None), 2);
    }

    /// What a job knows that has looked at its disk and found it free.
    fn free_disk() -> Asking {
        Asking::after_a_look(None, None)
    }

    /// One look of job `owner` past `gate`, with what it says, on a machine
    /// whose memory is not known.
    fn look(paths: &Paths, owner: &Owner, ticket: &mut Option<Ticket>) -> (Admission, Vec<String>) {
        look_with(paths, owner, ticket, None)
    }

    /// [`look`] on a machine with `memory`.
    fn look_with(
        paths: &Paths,
        owner: &Owner,
        ticket: &mut Option<Ticket>,
        memory: Option<u64>,
    ) -> (Admission, Vec<String>) {
        let mut queued = ticket.as_ref().map(Ticket::arrived);
        let machine = Machine {
            cpus: crate::limit::cpu_count(owner.cpus.as_deref()),
            memory,
        };
        let (admission, said) = admit(
            paths,
            owner,
            ticket,
            &mut queued,
            None,
            machine,
            &mut free_disk(),
        );
        (admission.unwrap(), said)
    }

    /// The job `owner` describes, which must be admitted.
    fn admitted(paths: &Paths, owner: &Owner) -> Admitted {
        match look(paths, owner, &mut None).0 {
            Admission::Admitted(admitted) => admitted,
            Admission::Waiting(why) => panic!("{} waits: {why:?}", owner.id),
            Admission::ReadDisk => unreachable!("it has looked"),
        }
    }

    /// Why the job `owner` describes waits, as it must, with its ticket.
    fn waits(paths: &Paths, owner: &Owner) -> (Waiting, Ticket) {
        let mut ticket = None;
        match look(paths, owner, &mut ticket).0 {
            Admission::Admitted(_) => panic!("{} was admitted", owner.id),
            Admission::Waiting(why) => (why, ticket.expect("a waiting job has a ticket")),
            Admission::ReadDisk => unreachable!("it has looked"),
        }
    }

    /// So many CPUs that the memory of any machine lowers what they allow.
    #[test]
    #[cfg_attr(miri, ignore = "reads the machine's memory")]
    fn the_limits_in_force_follow_the_memory_of_the_machine() {
        let cpus = 1_000_000;
        let memory = crate::sys::total_memory().unwrap();
        for (lane, job_bytes) in [
            (Lane::Medium, MEDIUM_JOB_BYTES),
            (Lane::Large, LARGE_JOB_BYTES),
        ] {
            let limit = Machine::with_cpus(cpus).limit(lane, None, Mode::Normal);
            assert_eq!(limit, lower_to_memory(u32::MAX, Some(memory), job_bytes));
            assert!(limit < default_limit(lane, cpus, None), "{lane}");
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
        for (memory, medium, large) in [(None, 7, 3), (Some(15 * GIB), 1, 1)] {
            let dir = tempfile::tempdir().unwrap();
            let paths = Paths::at(dir.path().join("state"));
            paths.ensure().unwrap();
            let on_32_cpus = |name: String, size| Owner {
                cpus: Some((0..32).collect()),
                ..owner(&name, Some(size))
            };
            let mut held = Vec::new();
            for (size, lane, limit) in [
                (Size::Medium, Lane::Medium, medium),
                (Size::Large, Lane::Large, large),
            ] {
                for i in 0..limit {
                    let job = on_32_cpus(format!("{size}{i}"), size);
                    match look_with(&paths, &job, &mut None, memory).0 {
                        Admission::Admitted(admitted) => held.push(admitted),
                        Admission::Waiting(why) => panic!("{} waits: {why:?}", job.id),
                        Admission::ReadDisk => unreachable!("it has looked"),
                    }
                }
                let next = on_32_cpus(format!("{size}-next"), size);
                let full = Waiting::Full {
                    lane,
                    running: limit.into(),
                    limit,
                };
                match look_with(&paths, &next, &mut None, memory).0 {
                    Admission::Admitted(_) => panic!("{} was admitted", next.id),
                    Admission::Waiting(why) => assert_eq!(why, full),
                    Admission::ReadDisk => unreachable!("it has looked"),
                }
            }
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
        for (name, size, total_weight) in [
            ("a", Size::Large, Some(2)),
            ("b", Size::Small, None),
            ("c", Size::Medium, Some(3)),
            ("d", Size::Large, Some(5)),
        ] {
            let job = admitted(&paths, &owner(name, Some(size)));
            assert_eq!(
                job.place.map(|place| place.total_weight),
                total_weight,
                "{name}"
            );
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
        let running = owner("s", Some(Size::Small));
        let _running = admitted(&paths, &running);
        let entry = paths.job_json(&running.id);
        let whole = fs::read_to_string(&entry).unwrap();
        assert!(whole.contains("\"small\""), "{whole}");
        // Damaged, and a size this gatr does not know.
        for unreadable in ["", &whole.replace("\"small\"", "\"huge\"")] {
            fs::write(&entry, unreadable).unwrap();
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

    /// When the session of `owner` was last served, by the file.
    fn served(paths: &Paths, owner: &Owner) -> Option<u64> {
        let served: LastServed<Kind> = read_json(&paths.last_served).unwrap().unwrap_or_default();
        served.time(&Kind::of(owner)?, &owner.fairness_key(), now_nanos())
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn a_job_whose_ticket_cannot_be_written_keeps_its_arrival() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        write_limit(&paths, Lane::Medium, Some(1)).unwrap();
        let running = admitted(&paths, &owner("running", Some(Size::Medium)));
        let first = owner("first", Some(Size::Medium));
        // In the way of its record.
        let record = format!("{}.job.json", first.id);
        fs::create_dir(tmp_path(&paths.queue.join(record))).unwrap();
        let (mut ticket, mut queued) = (None, None);
        let machine = Machine::with_cpus(1);
        let mut look_first = || {
            let (admission, _) = admit(
                &paths,
                &first,
                &mut ticket,
                &mut queued,
                None,
                machine,
                &mut free_disk(),
            );
            assert!(ticket.is_none());
            admission.unwrap()
        };
        assert!(matches!(look_first(), Admission::Waiting(_)));
        let (_, _second) = waits(&paths, &owner("second", Some(Size::Medium)));
        drop(running);
        assert!(
            matches!(look_first(), Admission::Admitted(_)),
            "it arrived anew behind the second"
        );
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn every_admission_but_a_nested_one_is_its_sessions_last_service() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        write_limit(&paths, Lane::Medium, Some(1)).unwrap();
        let nested = Owner {
            nested_in: Some("parent".into()),
            ..owner("nested", None)
        };
        let _nested = admitted(&paths, &nested);
        assert!(!paths.last_served.exists(), "a nested job took a turn");
        let mut held = Vec::new();
        for size in [Size::Small, Size::Medium, Size::Large] {
            let job = owner(&size.to_string(), Some(size));
            held.push(admitted(&paths, &job));
            assert!(served(&paths, &job).is_some(), "{size}");
        }
        let before = fs::read(&paths.last_served).unwrap();
        waits(&paths, &owner("next", Some(Size::Medium)));
        let after = fs::read(&paths.last_served).unwrap();
        assert_eq!(before, after, "a job that waits was served");
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn a_damaged_last_served_file_is_replaced_and_one_that_cannot_be_written_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        paths.ensure().unwrap();
        fs::write(&paths.last_served, "[{").unwrap();
        let first = owner("first", Some(Size::Small));
        let (admission, said) = look(&paths, &first, &mut None);
        assert!(matches!(admission, Admission::Admitted(_)));
        assert!(said.concat().contains("taking no session as served"));
        assert!(served(&paths, &first).is_some(), "it was not replaced");

        // In the way of the new file, before it takes the place of the old.
        let before = fs::read(&paths.last_served).unwrap();
        fs::create_dir(tmp_path(&paths.last_served)).unwrap();
        for name in ["second", "third"] {
            let (admission, said) = look(&paths, &owner(name, Some(Size::Small)), &mut None);
            assert!(matches!(admission, Admission::Admitted(_)));
            let said = said.concat();
            for want in ["last-served.json", "can hold a measurement back"] {
                assert!(said.contains(want), "{name} does not say {want:?}: {said}");
            }
            assert_eq!(fs::read(&paths.last_served).unwrap(), before);
        }
    }
}
