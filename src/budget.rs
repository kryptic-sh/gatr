//! The job budget: how many job slots the running jobs may hold between them,
//! and admitting a job into it.
//!
//! The budget file `budget` in the state directory holds an explicit slot
//! override on one line (`gatr limit jobs N`). Without a `budget` file, normal
//! mode uses a dynamic default budget of `CPUs / 2` slots (at least 1,
//! reserving at least [`NORMAL_MIN_CPUS_PER_JOB`] logical CPUs per job), and
//! low compute mode caps the effective budget at [`LOW_COMPUTE_JOBS`] slots.
//! A job holds the slots it declares (`gatr job --slots K`, recorded in its
//! entry); an entry without them holds one, and a live entry whose description
//! cannot be read holds the whole budget, so that a damaged entry never lets
//! more jobs in. Entries whose job ended hold none, and neither does work run
//! inside a measurement, which registers no entry at all, nor a job started
//! from inside another job it is no longer part of (see [`Budgeted`]): its
//! parent holds the slots, and making it wait for them would wait for itself.
//!
//! **Admission.** A job starts only while the slots of the running jobs plus
//! its own fit in the budget, and no job queued before it still waits: jobs
//! go in arrival order, so a wide job is not overtaken by narrow ones that
//! arrived after it. A job wider than the whole budget runs once no other job
//! does. One that does not fit takes a job ticket in the queue (`queue.rs`),
//! and looks again on every poll.
//!
//! Every admission happens holding the `budget.lock` mutex, from its read of
//! the budget to its entry being in place ([`admit`]), and `gatr limit jobs`
//! changes the budget under the same mutex. So admissions are serialized from
//! their look to their registration: each one reads the entries of every job
//! admitted before it, and an entry is removed only once its job has ended.
//! The slots it counts are therefore never fewer than the running jobs hold,
//! and two jobs admitted at the same instant cannot exceed the budget
//! together. The admission also holds `gate` shared, as every registration
//! does (`gate.rs`); the mutex is taken after `gate` and never the other way
//! round, nothing waits for anything while holding it, and nothing is
//! written to stderr until it is let go (what a look has to say, and a
//! half-made entry or ticket whose removal may log, are handed back to the
//! caller). A job that has to wait lets go of both, and waits holding
//! neither.
//!
//! **Measurements.** Under a budget, jobs and measurements go in arrival
//! order across both kinds: a measurement that has taken `gate` lets go for
//! every job queued before it, whether or not that job fits yet, and not for
//! a job queued after it ([`jobs_first`]). So every job that queued during a
//! hold registers before a measurement that queued after it stores its
//! deadline, however many holds the slots take to free; and jobs that keep
//! arriving cannot hold a measurement back, since they queue after it. It
//! waits outside `gate` meanwhile, while the jobs queued before it get their
//! slots, which its drain would have waited for anyway; `--drain` bounds
//! that wait and the drain together, on one clock (see
//! `Measurement::acquire` in `gate.rs`).
//!
//! Lowering or setting the budget stops nothing: it applies to admissions
//! from then on, and `status` says when the running jobs hold more.

use std::fs;
use std::io;

use crate::gate::{Job, JobState, JobView, Unregistered, scan_jobs_quietly};
use crate::log::log;
use crate::mode::{LOW_COMPUTE_JOBS, Mode, read_mode_quietly};
use crate::queue::{self, Key, Ticket, TicketView, WaiterKind, Watched, queued_jobs};
use crate::state::{Owner, Paths, remove_if_exists, with_budget_mutex, write_atomic};

/// Minimum logical CPUs reserved per job slot under normal mode's default
/// dynamic budget.
pub const NORMAL_MIN_CPUS_PER_JOB: usize = 2;

/// The slots a job holds when it declares none: `gatr job` without
/// `--slots`, or an entry written before there were budgets.
pub const DEFAULT_SLOTS: u32 = 1;

/// The budget a damaged `budget` file reads as: a damaged file must not lift
/// the budget it held.
const DAMAGED_BUDGET: u32 = 1;

/// The explicit configured budget: `None` without a `budget` file (so normal
/// mode's dynamic default or low compute mode's 2-slot cap applies), or when
/// it is gone by the time it is read. A file holding anything but a positive
/// count on one line, or one that cannot be read, reads as [`DAMAGED_BUDGET`]
/// slots, with a warning.
pub fn read_budget(paths: &Paths) -> Option<u32> {
    let (budget, warning) = read_budget_quietly(paths);
    if let Some(warning) = warning {
        log!("{warning}");
    }
    budget
}

/// [`read_budget`], returning its warning rather than writing it: for a
/// caller holding the `budget.lock` mutex, which writes nothing until it has
/// let go.
pub fn read_budget_quietly(paths: &Paths) -> (Option<u32>, Option<String>) {
    let bytes = match fs::read(&paths.budget) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (None, None),
        Err(err) => {
            return (
                Some(DAMAGED_BUDGET),
                Some(format!(
                    "cannot read {} ({err}): treating it as a budget of {DAMAGED_BUDGET} slot(s)",
                    paths.budget.display()
                )),
            );
        }
    };
    match parse_budget(&bytes) {
        Some(n) => (Some(n), None),
        None => (
            Some(DAMAGED_BUDGET),
            Some(format!(
                "unexpected budget file {}: treating it as a budget of {DAMAGED_BUDGET} slot(s)",
                paths.budget.display()
            )),
        ),
    }
}

/// A budget file's count: ASCII digits on one line, at least 1.
fn parse_budget(bytes: &[u8]) -> Option<u32> {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    parse_count(std::str::from_utf8(line).ok()?)
}

/// A count of slots: ASCII digits only, at least 1, so a sign, a fraction or a
/// unit is refused rather than read as something else.
pub fn parse_count(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|&n| n >= 1)
}

/// The default job budget in normal mode on a machine with `cpus` logical
/// CPUs: `cpus / NORMAL_MIN_CPUS_PER_JOB`, at least 1 (clamped to `u32::MAX`).
pub fn normal_default_budget(cpus: usize) -> u32 {
    u32::try_from((cpus / NORMAL_MIN_CPUS_PER_JOB).max(1)).unwrap_or(u32::MAX)
}

/// The effective job budget under `mode`: in low compute mode, at most
/// [`LOW_COMPUTE_JOBS`] slots (whether or not a `budget` file is set); in
/// normal mode, the configured budget if set, else [`normal_default_budget`].
pub fn effective(configured: Option<u32>, mode: Mode, cpus: usize) -> u32 {
    match mode {
        Mode::Normal => configured.unwrap_or_else(|| normal_default_budget(cpus)),
        Mode::LowCompute => configured.map_or(LOW_COMPUTE_JOBS, |n| n.min(LOW_COMPUTE_JOBS)),
    }
}

/// Set the budget to `budget` slots, or remove it (`None`), under the
/// `budget.lock` mutex, so that every admission reads the old budget or the
/// new one whole, and decides on it before or after the change.
pub fn write_budget(paths: &Paths, budget: Option<u32>) -> io::Result<()> {
    match budget {
        None if !paths.dir.exists() => Ok(()),
        None => with_budget_mutex(paths, || remove_if_exists(&paths.budget)),
        Some(n) => {
            paths.ensure()?;
            with_budget_mutex(paths, || {
                write_atomic(&paths.budget, format!("{n}\n").as_bytes())
            })
        }
    }
}

/// The slots a job holds, by its description: [`DEFAULT_SLOTS`] for one that
/// declares none, or whose description cannot be read.
pub fn slots_of(owner: Option<&Owner>) -> u32 {
    owner.and_then(|o| o.slots).unwrap_or(DEFAULT_SLOTS)
}

/// The slots each running job among `jobs` holds under `budget`: an entry
/// whose lock cannot be tried counts, as it does for a drain, and one whose
/// description cannot be read (damaged, or written by a `gatr` that
/// registers without the mutex) holds the whole budget, failing closed.
/// Without a budget such an entry holds [`DEFAULT_SLOTS`], for display.
fn held(jobs: &[JobView], budget: Option<u32>) -> impl Iterator<Item = u64> + '_ {
    let unreadable = budget.unwrap_or(DEFAULT_SLOTS);
    jobs.iter()
        .filter(|j| j.state != JobState::Ended)
        .map(move |j| u64::from(j.owner.as_ref().map_or(unreadable, |o| slots_of(Some(o)))))
}

/// The slots the running jobs among `jobs` hold under `budget` (see
/// [`held`]).
pub fn in_use(jobs: &[JobView], budget: Option<u32>) -> u64 {
    held(jobs, budget).sum()
}

/// Whether the running jobs among `jobs` hold more than `budget`, as they do
/// when it was set or lowered under them: no job starts until they fit. Not
/// a job wider than the budget running alone, as it may, beside jobs that
/// hold no slots.
pub fn over(jobs: &[JobView], budget: u32) -> bool {
    let holding = held(jobs, Some(budget)).filter(|&n| n > 0).count();
    holding > 1 && in_use(jobs, Some(budget)) > u64::from(budget)
}

/// Whether a job of `slots` fits a budget of `budget` while `in_use` are
/// held: within it, or alone when it is wider than the whole budget.
pub fn fits(in_use: u64, slots: u32, budget: u32) -> bool {
    in_use == 0 || in_use.saturating_add(u64::from(slots)) <= u64::from(budget)
}

/// The parallelism of a job of `slots` under a budget of `budget`, on `cpus`
/// CPUs: its share of them, `cpus × slots / budget` rounded down, at least 1
/// and at most `cpus` (a job wider than the budget runs alone).
pub fn parallelism(cpus: usize, slots: u32, budget: u32) -> usize {
    let cpus = cpus as u128;
    let share = cpus * u128::from(slots.min(budget)) / u128::from(budget.max(1));
    usize::try_from(share).unwrap_or(usize::MAX).max(1)
}

/// The dynamic parallelism of a job holding `slots` in normal mode when no
/// explicit budget is configured, with `active_slots` total running slots
/// (including this job) on `cpus` logical CPUs:
/// `cpus × slots / max(active_slots, slots, 1)` rounded down, clamped to
/// `[min(NORMAL_MIN_CPUS_PER_JOB, max(cpus, 1)), max(cpus, 1)]`.
pub fn dynamic_parallelism(cpus: usize, slots: u32, active_slots: u64) -> usize {
    let max_p = cpus.max(1);
    let min_p = NORMAL_MIN_CPUS_PER_JOB.min(max_p);
    let denom = u128::from(active_slots.max(u64::from(slots)).max(1));
    let share = (cpus as u128) * u128::from(slots) / denom;
    let share = usize::try_from(share).unwrap_or(usize::MAX);
    share.clamp(min_p, max_p)
}

/// Why a job waits for the budget.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waiting {
    /// Behind a job queued before it that still waits: its ticket's id and
    /// description.
    Behind { id: String, describe: String },
    /// For slots: `in_use` of `budget` are held, and it needs `slots`.
    Slots {
        in_use: u64,
        budget: u32,
        slots: u32,
    },
}

/// A job admitted into the budget.
pub struct Admitted {
    /// The job's registration. Boxed: a registration is large against the
    /// reason to wait.
    pub job: Box<Job>,
    /// The configured budget read at admission (`None`: no budget file, or
    /// not [`Budgeted`]). A low compute mode cap or normal-mode dynamic
    /// default is not returned here.
    pub configured: Option<u32>,
    /// Total active slots including this job (`0` for [`Budgeted::Nested`]).
    pub active_slots: u64,
}

/// What a job's look at the budget found.
pub enum Admission {
    /// Registered.
    Admitted(Admitted),
    /// It waits.
    Waiting(Waiting),
}

/// Whether a job counts against the budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Budgeted {
    /// It does, and waits for its slots.
    Yes,
    /// It was started from inside running job `GATR_JOB_ID` names, but is no
    /// longer part of it (a process that closed the inherited `GATR_JOB_FD`,
    /// as Python's `close_fds` does): its parent already holds the slots, and
    /// waiting for them would wait for itself. It registers holding none
    /// (`slots` 0) and waits for no budget. A process that left a job and
    /// kept its `GATR_JOB_ID` (a daemon it started) is admitted the same way
    /// for as long as that job runs.
    Nested,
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
        let (registered, said) = Job::register(paths, owner);
        self.said.extend(said);
        registered
            .map(Box::new)
            .map_err(|Unregistered { err, entry }| {
                self.entry = entry;
                err
            })
    }
}

/// Admit job `owner`, or say why it waits, all under the `budget.lock` mutex
/// (see the module doc). Called holding `gate` shared, or past a lapsed
/// measurement. A [`Budgeted::Nested`] job is registered under the mutex
/// without a look at the budget.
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
    budgeted: Budgeted,
    ticket: &mut Option<Ticket>,
    queued: &mut bool,
    watched: Option<Watched>,
) -> (io::Result<Admission>, Vec<String>) {
    let mut deferred = Deferred::default();
    let mut decide = |deferred: &mut Deferred| -> io::Result<Admission> {
        if budgeted == Budgeted::Nested {
            return Ok(Admission::Admitted(Admitted {
                job: deferred.register(paths, owner)?,
                configured: None,
                active_slots: 0,
            }));
        }
        let (configured, warning) = read_budget_quietly(paths);
        deferred.said.extend(warning);
        let (mode, warning) = read_mode_quietly(paths);
        deferred.said.extend(warning);
        let cpus = crate::limit::cpu_count(owner.cpus.as_deref());
        let budget = effective(configured, mode, cpus);
        let (jobs, looks) = scan_jobs_quietly(paths, false)?;
        deferred.said.extend(looks);
        let (queue, looks) = queue::scan_queue_quietly(paths, false)?;
        deferred.said.extend(looks);
        let key = ticket
            .as_ref()
            .map_or_else(|| Key::now(&owner.id), |t| t.key().clone());
        let in_use = in_use(&jobs, Some(budget));
        let slots = slots_of(Some(owner));
        let waiting = match queue::ahead_of_kind(&queue, WaiterKind::Job, &key, watched) {
            Some(ahead) => Waiting::Behind {
                id: ahead.id.clone(),
                describe: ahead.describe(),
            },
            None if fits(in_use, slots, budget) => {
                return Ok(Admission::Admitted(Admitted {
                    job: deferred.register(paths, owner)?,
                    configured,
                    active_slots: in_use.saturating_add(u64::from(slots)),
                }));
            }
            None => Waiting::Slots {
                in_use,
                budget,
                slots,
            },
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
/// place in the queue is `key`: without a budget, every job queued; under
/// one (`budgeted`), every job queued before it, fitting or not (see the
/// module doc). A job ticket without a record yet has no known place: it
/// counts as queued before, for the instant until its record lands.
pub fn jobs_first<'a>(
    queue: &'a [TicketView],
    key: &Key,
    budgeted: bool,
    watched: Option<Watched>,
) -> Vec<&'a TicketView> {
    queued_jobs(queue, watched)
        .into_iter()
        .filter(|t| !budgeted || t.record.as_ref().is_none_or(|r| &r.key() < key))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    /// A job's description, holding `slots`.
    fn owner(id: &str, slots: Option<u32>) -> Owner {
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
            slots,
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
        write_budget(&paths, Some(1)).unwrap();
        let (admitted, registered) = waits_for_the_mutex(
            &paths,
            || {
                let job = owner("j", Some(1));
                let (admission, _) =
                    admit(&paths, &job, Budgeted::Yes, &mut None, &mut false, None);
                let admitted = matches!(admission, Ok(Admission::Admitted(..)));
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

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn a_change_of_budget_waits_for_the_budget_mutex() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        paths.ensure().unwrap();
        let written = waits_for_the_mutex(
            &paths,
            || write_budget(&paths, Some(2)).is_ok(),
            || {
                assert!(
                    !paths.budget.exists(),
                    "the budget changed under the held mutex"
                )
            },
        );
        assert!(written);
        assert_eq!(fs::read(&paths.budget).unwrap(), b"2\n");
    }

    #[test]
    fn budget_files_hold_a_positive_count_on_one_line() {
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
            assert_eq!(parse_budget(bytes), want, "{bytes:?}");
        }
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn the_budget_file_reads_writes_and_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        assert_eq!(read_budget(&paths), None, "no file is no budget");
        write_budget(&paths, None).unwrap();
        assert!(!paths.dir.exists(), "removing no budget created the state");
        write_budget(&paths, Some(3)).unwrap();
        assert_eq!(fs::read(&paths.budget).unwrap(), b"3\n");
        assert_eq!(read_budget_quietly(&paths), (Some(3), None));
        fs::write(&paths.budget, "three\n").unwrap();
        let (budget, warning) = read_budget_quietly(&paths);
        assert_eq!(budget, Some(DAMAGED_BUDGET));
        assert!(warning.unwrap().contains("unexpected budget file"));
        write_budget(&paths, None).unwrap();
        assert!(!paths.budget.exists());
        assert_eq!(read_budget(&paths), None);
        // A directory in its place cannot be read, and is no lifted budget.
        fs::create_dir(&paths.budget).unwrap();
        assert_eq!(read_budget_quietly(&paths).0, Some(DAMAGED_BUDGET));
    }

    #[test]
    fn a_job_fits_within_the_budget_or_alone() {
        assert!(fits(0, 1, 4));
        assert!(fits(3, 1, 4));
        assert!(!fits(4, 1, 4));
        assert!(!fits(3, 2, 4));
        assert!(fits(2, 2, 4));
        // Wider than the whole budget: alone, and only alone.
        assert!(fits(0, 9, 4));
        assert!(!fits(1, 9, 4));
        // Over the budget (it was lowered under running jobs): nothing fits.
        assert!(!fits(6, 1, 4));
        assert!(!fits(u64::MAX, u32::MAX, u32::MAX));
    }

    #[test]
    fn parallelism_is_the_jobs_share_of_the_cpus() {
        assert_eq!(parallelism(16, 1, 4), 4);
        assert_eq!(parallelism(16, 2, 4), 8);
        assert_eq!(parallelism(16, 3, 4), 12);
        assert_eq!(parallelism(10, 1, 4), 2, "rounded down");
        assert_eq!(parallelism(2, 1, 8), 1, "at least one");
        assert_eq!(parallelism(16, 4, 4), 16);
        assert_eq!(parallelism(16, 9, 4), 16, "a wide job runs alone");
        assert_eq!(parallelism(0, 1, 4), 1);
        assert_eq!(parallelism(usize::MAX, u32::MAX, u32::MAX), usize::MAX);
    }

    #[test]
    fn slots_default_to_one() {
        assert_eq!(slots_of(None), DEFAULT_SLOTS);
        let view = |state, slots: Option<Option<u32>>| JobView {
            id: "j".into(),
            state,
            owner: slots.map(|slots| owner("j", slots)),
        };
        let jobs = [
            view(JobState::Running, Some(Some(3))),
            view(JobState::Running, Some(None)),
            view(JobState::Unknown, None),
            view(JobState::Ended, Some(Some(5))),
        ];
        assert_eq!(
            in_use(&jobs, Some(7)),
            3 + 1 + 7,
            "an unreadable entry holds the whole budget, an ended one nothing"
        );
        assert_eq!(in_use(&jobs, None), 3 + 1 + 1);
        assert!(over(&jobs[..2], 3));
        assert!(!over(&jobs[..2], 4));
        // A nested job holds nothing, and puts no one over.
        let nested = [
            view(JobState::Running, Some(Some(5))),
            view(JobState::Running, Some(Some(0))),
        ];
        assert_eq!(in_use(&nested, Some(2)), 5);
        assert!(!over(&nested, 2));
        // One job wider than the budget, alone, is as it may be.
        assert!(!over(&jobs[..1], 2));
        assert!(!over(&[], 1));
    }

    #[test]
    fn normal_default_budget_scales_with_cpus() {
        assert_eq!(normal_default_budget(0), 1);
        assert_eq!(normal_default_budget(1), 1);
        assert_eq!(normal_default_budget(2), 1);
        assert_eq!(normal_default_budget(3), 1);
        assert_eq!(normal_default_budget(4), 2);
        assert_eq!(normal_default_budget(8), 4);
        assert_eq!(normal_default_budget(16), 8);
        assert_eq!(normal_default_budget(32), 16);
        assert_eq!(normal_default_budget(usize::MAX), u32::MAX);
    }

    #[test]
    fn dynamic_parallelism_scales_with_active_slots() {
        // 32-thread machine, 1-slot jobs: 1 -> 32, 2 -> 16, 4 -> 8, 8 -> 4, 16 -> 2.
        assert_eq!(dynamic_parallelism(32, 1, 1), 32);
        assert_eq!(dynamic_parallelism(32, 1, 2), 16);
        assert_eq!(dynamic_parallelism(32, 1, 4), 8);
        assert_eq!(dynamic_parallelism(32, 1, 8), 4);
        assert_eq!(dynamic_parallelism(32, 1, 16), 2);
        // Over-subscribed still floors at NORMAL_MIN_CPUS_PER_JOB.
        assert_eq!(dynamic_parallelism(32, 1, 20), NORMAL_MIN_CPUS_PER_JOB);
        // Multi-slot jobs get a proportional share.
        assert_eq!(dynamic_parallelism(32, 2, 4), 16);
        assert_eq!(dynamic_parallelism(32, 3, 2), 32, "active_slots < slots");
        // Small / degenerate CPU counts.
        assert_eq!(dynamic_parallelism(1, 1, 1), 1);
        assert_eq!(dynamic_parallelism(1, 1, 4), 1);
        assert_eq!(dynamic_parallelism(0, 1, 1), 1);
        // Overflow safety.
        assert_eq!(
            dynamic_parallelism(usize::MAX, u32::MAX, u64::from(u32::MAX)),
            usize::MAX
        );
        assert_eq!(
            dynamic_parallelism(32, 1, u64::MAX),
            NORMAL_MIN_CPUS_PER_JOB
        );
    }

    #[test]
    fn effective_budget_caps_in_low_compute_mode() {
        assert_eq!(effective(None, Mode::Normal, 32), 16);
        assert_eq!(effective(None, Mode::Normal, 2), 1);
        assert_eq!(effective(Some(4), Mode::Normal, 32), 4);
        assert_eq!(effective(None, Mode::LowCompute, 32), LOW_COMPUTE_JOBS);
        assert_eq!(effective(Some(4), Mode::LowCompute, 32), LOW_COMPUTE_JOBS);
        assert_eq!(effective(Some(2), Mode::LowCompute, 32), 2);
        assert_eq!(effective(Some(1), Mode::LowCompute, 32), 1);
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn admit_in_low_compute_enforces_cap_and_returns_configured_budget() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        crate::mode::write_mode(&paths, Mode::LowCompute).unwrap();

        let (a, _) = admit(
            &paths,
            &owner("a", Some(1)),
            Budgeted::Yes,
            &mut None,
            &mut false,
            None,
        );
        let Admission::Admitted(Admitted {
            job: job_a,
            configured: cfg_a,
            active_slots: active_a,
        }) = a.unwrap()
        else {
            panic!("first job was not admitted");
        };
        assert_eq!(cfg_a, None, "no budget file: configured budget is None");
        assert_eq!(active_a, 1);

        let (b, _) = admit(
            &paths,
            &owner("b", Some(1)),
            Budgeted::Yes,
            &mut None,
            &mut false,
            None,
        );
        let Admission::Admitted(Admitted {
            job: job_b,
            configured: cfg_b,
            active_slots: active_b,
        }) = b.unwrap()
        else {
            panic!("second job was not admitted");
        };
        assert_eq!(cfg_b, None);
        assert_eq!(active_b, 2);

        let mut ticket = None;
        let mut queued = false;
        let (c, _) = admit(
            &paths,
            &owner("c", Some(1)),
            Budgeted::Yes,
            &mut ticket,
            &mut queued,
            None,
        );
        assert!(matches!(
            c.unwrap(),
            Admission::Waiting(Waiting::Slots {
                in_use: 2,
                budget: LOW_COMPUTE_JOBS,
                slots: 1,
            })
        ));
        drop((ticket, job_a, job_b));

        // With a higher configured budget, admit still enforces LOW_COMPUTE_JOBS
        // while returning the configured budget.
        write_budget(&paths, Some(4)).unwrap();
        let (d, _) = admit(
            &paths,
            &owner("d", Some(1)),
            Budgeted::Yes,
            &mut None,
            &mut false,
            None,
        );
        let Admission::Admitted(Admitted {
            job: job_d,
            configured: cfg_d,
            active_slots: active_d,
        }) = d.unwrap()
        else {
            panic!("job d was not admitted");
        };
        assert_eq!(cfg_d, Some(4));
        assert_eq!(active_d, 1);

        let (e, _) = admit(
            &paths,
            &owner("e", Some(1)),
            Budgeted::Yes,
            &mut None,
            &mut false,
            None,
        );
        let Admission::Admitted(Admitted {
            job: job_e,
            configured: cfg_e,
            active_slots: active_e,
        }) = e.unwrap()
        else {
            panic!("job e was not admitted");
        };
        assert_eq!(cfg_e, Some(4));
        assert_eq!(active_e, 2);

        let mut ticket_f = None;
        let mut queued_f = false;
        let (f, _) = admit(
            &paths,
            &owner("f", Some(1)),
            Budgeted::Yes,
            &mut ticket_f,
            &mut queued_f,
            None,
        );
        assert!(matches!(
            f.unwrap(),
            Admission::Waiting(Waiting::Slots {
                in_use: 2,
                budget: LOW_COMPUTE_JOBS,
                slots: 1,
            })
        ));
        drop((ticket_f, job_d, job_e));
    }
}
