//! The CPUs and the priority a job's processes run with: what a job takes on
//! as it starts, by its size or for low compute mode, and what `gatr mode`
//! changes on jobs already running.
//!
//! A job's CPUs ([`share::cpus_of`]) are set once, before its command starts,
//! and only a switch of mode changes them while it runs. Up to 0.2.0 running
//! jobs were moved as others started and ended. That can crash a program which
//! asks for its CPUs more than once: rust-lld sizes its per-thread memory by
//! one answer and its threads by a later one, and writes out of bounds when
//! the set grew in between. The scheduler divides the CPUs that jobs have in
//! common, by their niceness or priority class.
//!
//! - **Linux:** CPU affinity and niceness, and in low compute mode the lowest
//!   best-effort I/O priority too, all per thread. A switch moves only the
//!   threads on exactly the CPUs `gatr` put the job on, so one that chose its
//!   own keeps them.
//! - **macOS:** niceness, and in low compute mode the background band
//!   (`PRIO_DARWIN_BG`). There is no CPU affinity API.
//! - **Windows:** the job object holds the job to its CPUs and its priority
//!   class.
//!
//! A job's command inherits what `gatr` set on itself before spawning it (on
//! Windows, the job object's limits), so nothing runs between `gatr` and the
//! command. A limit the system refuses (a container, seccomp, a privilege) is
//! logged, and the job runs without it.

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::process::Command;

use crate::gate::{Job, JobState, JobView, named_job_running, scan_jobs_quietly};
#[cfg(not(target_os = "macos"))]
use crate::log::log;
#[cfg(not(target_os = "macos"))]
use crate::mode::LOW_COMPUTE_CPUS;
use crate::mode::{Mode, capped_env};
#[cfg(not(target_os = "macos"))]
use crate::share::{self, highest};
use crate::size::Size;
use crate::state::{Owner, Paths, env_nonempty};
use crate::sys;

/// The CPUs set in an affinity mask, ascending.
#[cfg(any(windows, test))]
pub fn mask_cpus(mask: usize) -> Vec<usize> {
    (0..usize::BITS as usize)
        .filter(|&cpu| mask & (1 << cpu) != 0)
        .collect()
}

/// The affinity mask of `cpus`.
#[cfg(any(windows, test))]
pub fn cpus_mask(cpus: &[usize]) -> usize {
    cpus.iter().fold(0, |mask, &cpu| mask | (1 << cpu))
}

/// `0-3,8`, as the kernel writes them.
#[cfg(any(not(target_os = "macos"), test))]
fn cpu_list(cpus: &[usize]) -> String {
    cpus.chunk_by(|a, b| a + 1 == *b)
        .map(|run| match run {
            [first, .., last] => format!("{first}-{last}"),
            _ => run[0].to_string(),
        })
        .collect::<Vec<_>>()
        .join(",")
}

/// The niceness a job of `size` runs at; `None` leaves it as it is.
#[cfg(unix)]
fn niceness(size: Size) -> Option<i32> {
    match size {
        Size::Small => None,
        Size::Medium => Some(5),
        Size::Large => Some(10),
    }
}

/// The priority class a job of `size` is held to; `None` leaves it as it is.
#[cfg(windows)]
fn priority_class(size: Size) -> Option<sys::PriorityClass> {
    match size {
        Size::Small => None,
        Size::Medium => Some(sys::PriorityClass::BelowNormal),
        Size::Large => Some(sys::PriorityClass::Idle),
    }
}

/// Limit the job `owner` describes, before its command starts, as it is to
/// run in `mode`: this process (on Windows, the job's job object), so that the
/// command inherits it. Returns what was applied and what was refused, for the
/// caller to log once it holds no lock.
///
/// In normal mode a nested job is left as it is: it has what its parent has.
pub fn job_start(job: &Job, owner: &Owner, mode: Mode) -> Vec<String> {
    match (mode, owner.job_size()) {
        (Mode::Normal, None) => Vec::new(),
        (Mode::Normal, Some(size)) => limit_start(job, owner, Some(size)),
        (Mode::LowCompute, _) => limit_start(job, owner, None),
    }
}

/// Cap the parallelism variables in `cmd`'s environment at `n`, and say so:
/// `parallelism N`, then a note on a `MAKEFLAGS` left uncapped.
pub fn cap_parallelism(cmd: &mut Command, n: usize) -> String {
    let get = |name: &str| -> Option<OsString> { env_nonempty(name) };
    let vars = capped_env(get, n);
    let makeflags = vars.iter().any(|(var, _)| *var == "MAKEFLAGS");
    for (var, value) in vars {
        cmd.env(var, value);
    }
    format!(
        "parallelism {n}{}",
        if makeflags {
            ""
        } else {
            " (MAKEFLAGS not capped: it is not UTF-8)"
        }
    )
}

/// How many CPUs a job's limits and share are counted from: those its
/// `gatr job` could use as it started (`recorded`, from [`cpus_to_record`]),
/// else, where none are recorded (macOS, which has no CPU affinity, or a
/// failed read), the parallelism the standard library says is available, else
/// one.
pub fn cpu_count(recorded: Option<&[usize]>) -> usize {
    recorded.map_or_else(
        || std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        <[usize]>::len,
    )
}

/// The [`cpu_count`] the default limits follow from, for a command that shows
/// or compares them. Inside a job it is that of the CPUs the job's `gatr`
/// could use, not of the job's part of them.
pub fn cpu_count_outside(paths: &Paths) -> usize {
    let parent = named_job_running(paths).and_then(|job| job.owner);
    let (cpus, _) = cpus_to_record(None, parent.as_ref());
    cpu_count(cpus.as_deref())
}

/// `done` when `result` is a success, else `not_done` with its error.
#[cfg(unix)]
fn said<T>(result: std::io::Result<T>, done: &str, not_done: &str) -> String {
    match result {
        Ok(_) => done.to_owned(),
        Err(err) => format!("{not_done} ({err})"),
    }
}

/// Put this process at `niceness`, or say why not.
#[cfg(unix)]
fn nice_self(niceness: i32) -> String {
    match sys::raise_niceness(None, niceness) {
        Ok(true) => format!("niceness {niceness}"),
        Ok(false) => format!("niceness unchanged (already {niceness} or higher)"),
        Err(err) => format!("niceness unchanged ({err})"),
    }
}

/// Limit this process as a job of `size`, or for low compute mode without one.
#[cfg(target_os = "linux")]
fn limit_start(_job: &Job, owner: &Owner, size: Option<Size>) -> Vec<String> {
    let mut done = Vec::new();
    if let Some(niceness) = size.map_or(Some(sys::LOWEST_NICENESS), niceness) {
        done.push(nice_self(niceness));
    }
    if size.is_none() {
        done.push(said(
            sys::linux::lowest_io_priority(0),
            "I/O priority best-effort 7",
            "I/O priority unchanged",
        ));
    }
    done.push(match start_cpus(owner, size) {
        Some(cpus) => said(
            sys::linux::pin(None, cpus),
            &format!("pinned to CPUs {}", cpu_list(cpus)),
            "not pinned to CPUs",
        ),
        None => NOT_RECORDED.to_owned(),
    });
    done
}

/// Limit this process as a job of `size`, or for low compute mode without one.
#[cfg(target_os = "macos")]
fn limit_start(_job: &Job, _owner: &Owner, size: Option<Size>) -> Vec<String> {
    let mut done = Vec::new();
    if let Some(niceness) = size.map_or(Some(sys::LOWEST_NICENESS), niceness) {
        done.push(nice_self(niceness));
    }
    if size.is_none() {
        done.push(said(
            sys::macos::background(0, true),
            "background band (efficiency cores, throttled I/O)",
            "not in the background band",
        ));
    }
    done.push("not pinned to CPUs (macOS has no affinity API)".to_owned());
    done
}

/// Limit the job's job object as for `size`, or for low compute mode without
/// one.
#[cfg(windows)]
fn limit_start(job: &Job, owner: &Owner, size: Option<Size>) -> Vec<String> {
    let Some(object) = job.job_object() else {
        return vec!["not limited (the job runs without a job object)".to_owned()];
    };
    let cpus = start_cpus(owner, size);
    let priority = size.map_or(Some(sys::PriorityClass::Idle), priority_class);
    let limits = sys::JobLimits {
        affinity: cpus.map(cpus_mask),
        priority,
    };
    if let Err(err) = object.limit(&limits) {
        return vec![format!("not limited ({err})")];
    }
    let class = priority.map(|class| format!("{} priority class", class_name(class)));
    let pinned = cpus.map_or_else(
        || NOT_RECORDED.to_owned(),
        |cpus| format!("pinned to CPUs {}", cpu_list(cpus)),
    );
    class.into_iter().chain([pinned]).collect()
}

/// A priority class as Windows' own tools name it.
#[cfg(windows)]
fn class_name(class: sys::PriorityClass) -> &'static str {
    match class {
        sys::PriorityClass::BelowNormal => "Below normal",
        sys::PriorityClass::Idle => "Idle",
    }
}

/// What a job says whose CPUs could not be read as it started.
#[cfg(not(target_os = "macos"))]
const NOT_RECORDED: &str = "not pinned to CPUs (those it may use are unknown)";

/// The CPUs a job starts on: those of its size, or without one low compute
/// mode's.
#[cfg(not(target_os = "macos"))]
fn start_cpus(owner: &Owner, size: Option<Size>) -> Option<&[usize]> {
    match size {
        Some(_) => owner.job_cpus.as_deref(),
        None => owner.cpus.as_deref().map(low_cpus),
    }
}

/// The CPUs every job runs on in low compute mode, of the `cpus` one may use.
#[cfg(not(target_os = "macos"))]
fn low_cpus(cpus: &[usize]) -> &[usize] {
    highest(cpus, LOW_COMPUTE_CPUS)
}

/// What a job about to start records as [`Owner::cpus`] and
/// [`Owner::job_cpus`]: the CPUs this process may use, and those of `size`.
///
/// A nested job (no size) that has the CPUs its `parent`'s record names, in
/// either mode, records the same as the parent, so that a switch of mode
/// moves both alike. One on other CPUs has chosen them.
#[cfg(not(target_os = "macos"))]
pub fn cpus_to_record(
    size: Option<Size>,
    parent: Option<&Owner>,
) -> (Option<Vec<usize>>, Option<Vec<usize>>) {
    let Some(own) = own_cpus() else {
        return (None, None);
    };
    if let Some(size) = size {
        let job_cpus = share::cpus_of(size, &own, core_siblings);
        return (Some(own), Some(job_cpus));
    }
    if let Some((cpus, job_cpus)) = parent.and_then(recorded_cpus)
        && (own == job_cpus || own == low_cpus(&cpus))
    {
        return (Some(cpus), Some(job_cpus));
    }
    (Some(own.clone()), Some(own))
}

/// macOS has no CPU affinity to record.
#[cfg(target_os = "macos")]
pub fn cpus_to_record(
    _size: Option<Size>,
    _parent: Option<&Owner>,
) -> (Option<Vec<usize>>, Option<Vec<usize>>) {
    (None, None)
}

/// The logical CPUs of a CPU's core, for [`share::cpus_of`].
#[cfg(target_os = "linux")]
use crate::sys::linux::core_siblings;

/// Not asked for: Windows numbers the logical CPUs of a core one after
/// another, so the lowest CPUs are whole cores already.
#[cfg(windows)]
fn core_siblings(_cpu: usize) -> Vec<usize> {
    Vec::new()
}

/// The CPUs a record names: all the job may use, and those it runs on in
/// normal mode, all of them where a gatr before job sizes wrote it. Anyone can
/// write a record, and a number of [`MAX_CPUS`] or more panics or wraps where
/// it is used: a record with one counts as naming none.
#[cfg(not(target_os = "macos"))]
fn recorded_cpus(owner: &Owner) -> Option<(Vec<usize>, Vec<usize>)> {
    let cpus = owner.cpus.clone()?;
    let job_cpus = owner.job_cpus.clone().unwrap_or_else(|| cpus.clone());
    cpus.iter()
        .chain(&job_cpus)
        .all(|&cpu| cpu < MAX_CPUS)
        .then_some((cpus, job_cpus))
}

/// The CPUs this process may run on.
#[cfg(target_os = "linux")]
fn own_cpus() -> Option<Vec<usize>> {
    sys::linux::allowed_cpus(None)
        .inspect_err(|err| log!("cannot read the CPUs this job may use: {err}"))
        .ok()
}

/// The CPUs of this process's affinity mask. Windows gives an empty one to a
/// process with threads in several processor groups: those are unknown.
#[cfg(windows)]
fn own_cpus() -> Option<Vec<usize>> {
    sys::process_affinity()
        .map(mask_cpus)
        .inspect_err(|err| log!("cannot read the CPUs this job may use: {err}"))
        .ok()
        .filter(|cpus| !cpus.is_empty())
}

/// The CPU numbers an affinity set (Linux) or mask (Windows) holds are those
/// below this.
#[cfg(target_os = "linux")]
const MAX_CPUS: usize = rustix::thread::CpuSet::MAX_CPU;
#[cfg(windows)]
const MAX_CPUS: usize = usize::BITS as usize;

/// A registered job whose processes `gatr mode` changes.
struct Running {
    id: String,
    /// The pid its record names: its `gatr job`, which may have died.
    #[cfg(target_os = "macos")]
    pid: Option<u32>,
    /// When its record was written (Unix seconds), after its `gatr job`
    /// started: a process given that pid later started after it.
    #[cfg(target_os = "macos")]
    started: u64,
    /// Its [`recorded_cpus`].
    #[cfg(any(target_os = "linux", windows))]
    cpus: Option<(Vec<usize>, Vec<usize>)>,
    /// Its size, unless it is nested or an older gatr recorded none: those
    /// are held to no priority in normal mode.
    #[cfg(windows)]
    size: Option<Size>,
    #[cfg(windows)]
    job_object: Option<String>,
}

/// The jobs registered and not ended, a nested one before the job it was
/// started from: put back first, it is on its own CPUs again when that one's
/// turn comes, which then leaves it alone.
fn running_jobs(paths: &Paths, said: &mut Vec<String>) -> Vec<Running> {
    let mut jobs = match scan_jobs_quietly(paths, false) {
        Ok((jobs, looks)) => {
            said.extend(looks);
            jobs
        }
        Err(err) => {
            said.push(format!("cannot read {}: {err}", paths.jobs.display()));
            return Vec::new();
        }
    };
    let depths: BTreeMap<String, usize> = jobs
        .iter()
        .map(|j| (j.id.clone(), depth(&jobs, j)))
        .collect();
    jobs.sort_by_key(|j| Reverse(depths[&j.id]));
    jobs.into_iter()
        .filter(|j| j.state != JobState::Ended)
        .map(|j| Running {
            #[cfg(target_os = "macos")]
            pid: j.owner.as_ref().map(|o| o.pid),
            #[cfg(target_os = "macos")]
            started: j.owner.as_ref().map_or(0, |o| o.started),
            #[cfg(any(target_os = "linux", windows))]
            cpus: j.owner.as_ref().and_then(recorded_cpus),
            #[cfg(windows)]
            size: j.owner.as_ref().and_then(|o| o.size),
            #[cfg(windows)]
            job_object: j.owner.as_ref().and_then(|o| o.job_object.clone()),
            id: j.id,
        })
        .collect()
}

/// How deep job `job` is nested: the nested ones among it and the `jobs` it is
/// in, one in another. A nested job of gatr 0.2.0 does not name the job it is
/// in, and counts as one all the same. Bounded by the number of `jobs`: anyone
/// can write a record, and so a circle of them.
fn depth(jobs: &[JobView], job: &JobView) -> usize {
    let parent = |job: &JobView| {
        let id = job.owner.as_ref()?.nested_in.as_ref()?;
        jobs.iter().find(|j| j.id == *id)
    };
    std::iter::successors(Some(job), |job| parent(job))
        .take(jobs.len())
        .filter(|job| job.owner.as_ref().is_some_and(Owner::is_nested))
        .count()
}

/// Make every running job follow the mode: `low` puts low compute mode's
/// limits on each; off lifts those that can be lifted. Called holding the
/// `mode.lock` mutex, so it logs nothing: it returns how many jobs were found,
/// and what to say, a line for each job changed.
pub fn follow_mode(paths: &Paths, low: bool) -> (usize, Vec<String>) {
    let mut said = Vec::new();
    let jobs = running_jobs(paths, &mut said);
    for job in &jobs {
        follow_job(paths, job, low, &mut said);
    }
    (jobs.len(), said)
}

/// The pids of a job's processes among `procs`: those holding its entry lock
/// as members ([`sys::ProcInfo::member`]), `recorded` (its `gatr job`, whose
/// identity the caller checked) if that holds the lock at all, and every
/// descendant of those.
///
/// `procs` is read one process at a time, so a parent may have died and its
/// pid gone to a new process by the time that is read: a child counts only if
/// it started no earlier than the process its `ppid` now names, which a
/// child of the dead parent did not.
#[cfg(unix)]
pub fn job_members(procs: &[sys::ProcInfo], recorded: Option<u32>) -> Vec<&sys::ProcInfo> {
    use std::collections::BTreeSet;
    let mut children: BTreeMap<u32, Vec<&sys::ProcInfo>> = BTreeMap::new();
    for p in procs {
        children.entry(p.ppid).or_default().push(p);
    }
    let mut todo: Vec<&sys::ProcInfo> = procs
        .iter()
        .filter(|p| p.member || (p.holds && recorded == Some(p.pid)))
        .collect();
    let mut seen = BTreeSet::new();
    let mut members = Vec::new();
    while let Some(p) = todo.pop() {
        if seen.insert(p.pid) {
            members.push(p);
            todo.extend(
                children
                    .get(&p.pid)
                    .into_iter()
                    .flatten()
                    .filter(|child| child.start >= p.start),
            );
        }
    }
    members.sort_by_key(|p| p.pid);
    members
}

/// What changing one process did.
#[cfg(unix)]
#[derive(Default)]
struct Outcome {
    changed: bool,
    refused: Vec<String>,
}

/// Times the processes of a job are looked for again, while the last look
/// changed something: a process forked from one not yet limited, after the
/// look before, escaped that look.
#[cfg(unix)]
const MAX_LOOKS: usize = 5;

/// How the processes of a job fared: each counts once, by how the last
/// look that met it went.
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
struct Tally {
    /// Processes found in the job, on any look.
    found: usize,
    /// Whether anything about any of them changed.
    changed: bool,
    /// Processes every limit was applied to.
    done: usize,
    /// `pid N: what (why)` for each process a limit was refused for.
    refused: Vec<String>,
}

/// Change every process of a job that `look` lists, through `change`,
/// looking again while a look changed something.
#[cfg(unix)]
fn change_members(
    mut look: impl FnMut() -> std::io::Result<Vec<sys::ProcInfo>>,
    recorded: impl Fn(&[sys::ProcInfo]) -> Option<u32>,
    mut change: impl FnMut(&sys::ProcInfo) -> Option<Outcome>,
) -> std::io::Result<Tally> {
    let mut last = BTreeMap::new();
    let mut found = std::collections::BTreeSet::new();
    let mut any_changed = false;
    for _ in 0..MAX_LOOKS {
        let procs = look()?;
        let mut changed = false;
        for p in job_members(&procs, recorded(&procs)) {
            found.insert(p.pid);
            // `None`: it ended (or its pid went to another process) first.
            if let Some(outcome) = change(p) {
                changed |= outcome.changed;
                last.insert(p.pid, outcome.refused);
            }
        }
        any_changed |= changed;
        if !changed {
            break;
        }
    }
    Ok(Tally {
        found: found.len(),
        changed: any_changed,
        done: last.values().filter(|r| r.is_empty()).count(),
        refused: last
            .iter()
            .filter(|(_, r)| !r.is_empty())
            .map(|(pid, r)| format!("pid {pid}: {}", r.join(", ")))
            .collect(),
    })
}

/// How changing `job`'s processes to `what` went; `None` when they were as
/// they should be.
#[cfg(unix)]
fn report(job: &Running, what: &str, tally: std::io::Result<Tally>) -> Option<String> {
    let id = &job.id;
    match tally {
        // A running job always has a process holding its entry lock (its
        // `gatr job`, or its command): finding none means this OS hides
        // them from the look, which must not pass for a job left alone.
        Ok(Tally { found: 0, .. }) => Some(format!(
            "job {id}: WARNING: none of its processes could be found, so none was changed"
        )),
        Ok(Tally { done, refused, .. }) if !refused.is_empty() => Some(format!(
            "job {id}: {done} process(es) {what}; refused for {}",
            refused.join("; ")
        )),
        Ok(Tally { changed, done, .. }) => {
            changed.then(|| format!("job {id}: {done} process(es) {what}"))
        }
        Err(err) => Some(format!("cannot list the processes of job {id}: {err}")),
    }
}

/// Note a refusal in `outcome`, unless it says the thread or process ended.
#[cfg(unix)]
fn refused(outcome: &mut Outcome, what: &str, err: std::io::Error) {
    if err.raw_os_error() != Some(libc::ESRCH) {
        outcome.refused.push(format!("{what} ({err})"));
    }
}

#[cfg(target_os = "linux")]
fn follow_job(paths: &Paths, job: &Running, low: bool, said: &mut Vec<String>) {
    use std::os::unix::fs::MetadataExt;
    let Some(lock) = std::fs::canonicalize(paths.job_lock(&job.id))
        .and_then(|path| std::fs::metadata(&path).map(|meta| (path, meta.ino())))
        .ok()
    else {
        // Ended since it was listed.
        return;
    };
    let cpus = job.cpus.as_ref();
    if cpus.is_none() {
        said.push(format!(
            "job {}: its CPUs are not recorded, so they are left as they are",
            job.id
        ));
    }
    if !low && cpus.is_none() {
        return;
    }
    let what = if low {
        "now at niceness 19 and I/O priority best-effort 7, on the highest CPUs"
    } else {
        "back on the CPUs the job had"
    };
    let moved = cpus.map(|(all, job_cpus)| {
        let low_cpus = low_cpus(all);
        if low {
            (job_cpus.as_slice(), low_cpus)
        } else {
            (low_cpus, job_cpus.as_slice())
        }
    });
    let tally = change_members(
        || sys::linux::processes(&lock.0, lock.1),
        |_| None,
        |p| change_process(p, low, moved, said),
    );
    said.extend(report(job, what, tally));
}

/// A change of CPUs: from the first set to the second.
#[cfg(target_os = "linux")]
type Move<'a> = (&'a [usize], &'a [usize]);

/// Make process `p`, every thread of it, follow a change of mode, as
/// [`change_thread`] does one. `None` if it ended, or is no longer the process
/// looked at (its start time differs). Each thread is checked to belong to `p`
/// just before it is changed, and again after, which says whether its id went
/// to another thread meanwhile.
#[cfg(target_os = "linux")]
fn change_process(
    p: &sys::ProcInfo,
    low: bool,
    moved: Option<Move>,
    said: &mut Vec<String>,
) -> Option<Outcome> {
    use sys::linux;
    if linux::start_time(p.pid) != Some(p.start) {
        return None;
    }
    let tids = linux::threads(p.pid).ok()?;
    let mut outcome = Outcome::default();
    for tid in tids {
        let Some(start) = linux::thread_start_time(p.pid, tid) else {
            continue;
        };
        change_thread(tid, low, moved, &mut outcome);
        if linux::thread_start_time(p.pid, tid) != Some(start)
            && std::path::Path::new(&format!("/proc/{}", tid.as_raw_nonzero())).exists()
        {
            said.push(format!(
                "thread {} of pid {} ended while it was changed, and its id now names \
                 another thread, which may have been changed instead",
                tid.as_raw_nonzero(),
                p.pid
            ));
        }
    }
    Some(outcome)
}

/// Move thread `tid` as `moved` says, if it is on the CPUs `gatr` put it on:
/// one on any others chose them, and keeps them. With `low`, lower its
/// priorities too. Each limit is changed on its own, so that one refused does
/// not keep the others from applying.
#[cfg(target_os = "linux")]
fn change_thread(tid: rustix::process::Pid, low: bool, moved: Option<Move>, outcome: &mut Outcome) {
    use sys::linux;
    if let Some((from, to)) = moved.filter(|(from, to)| from != to) {
        match linux::allowed_cpus(Some(tid)) {
            Ok(now) if now == from => match linux::pin(Some(tid), to) {
                Ok(()) => outcome.changed = true,
                Err(err) => refused(outcome, "CPUs", err),
            },
            Ok(_) => {}
            Err(err) => refused(outcome, "CPUs", err),
        }
    }
    if !low {
        return;
    }
    match sys::raise_niceness(Some(tid), sys::LOWEST_NICENESS) {
        Ok(niced) => outcome.changed |= niced,
        Err(err) => refused(outcome, "niceness", err),
    }
    if let Err(err) = linux::lowest_io_priority(tid.as_raw_nonzero().get()) {
        refused(outcome, "I/O priority", err);
    }
}

/// On macOS only turning the mode on changes running jobs: niceness cannot
/// be lowered again unprivileged, and the background band is left as it is,
/// since a process may have put itself there.
#[cfg(target_os = "macos")]
fn follow_job(paths: &Paths, job: &Running, low: bool, said: &mut Vec<String>) {
    if !low {
        return;
    }
    let Ok(lock) = sys::macos::FileId::of(&paths.job_lock(&job.id)) else {
        // Ended since it was listed.
        return;
    };
    // The recorded pid is the job's `gatr job` only if that process started
    // no later than the record was written (to the second). Saturating:
    // anyone can write a record.
    let started_by = job.started.saturating_add(1).saturating_mul(1_000_000);
    let tally = change_members(
        || sys::macos::processes(lock),
        |procs| {
            job.pid
                .filter(|pid| procs.iter().any(|p| p.pid == *pid && p.start < started_by))
        },
        |p| change_process(p, said),
    );
    let what = "now at niceness 19 in the background band";
    said.extend(report(job, what, tally));
}

/// Put process `p` at niceness 19 in the background band, each on its own.
/// `None` if it ended, or is no longer the process looked at.
#[cfg(target_os = "macos")]
fn change_process(p: &sys::ProcInfo, said: &mut Vec<String>) -> Option<Outcome> {
    use sys::macos;
    if macos::start_time(p.pid) != Some(p.start) {
        return None;
    }
    let raw = libc::pid_t::try_from(p.pid).ok()?;
    let pid = rustix::process::Pid::from_raw(raw)?;
    let mut outcome = Outcome::default();
    match sys::raise_niceness(Some(pid), sys::LOWEST_NICENESS) {
        Ok(niced) => outcome.changed |= niced,
        Err(err) => refused(&mut outcome, "niceness", err),
    }
    if macos::in_background(p.pid) != Some(true) {
        match macos::background(raw, true) {
            Ok(()) => outcome.changed = true,
            Err(err) => refused(&mut outcome, "background band", err),
        }
    }
    if macos::start_time(p.pid).is_some_and(|start| start != p.start) {
        said.push(format!(
            "pid {} ended while it was changed, and now names another process, \
             which may have been changed instead",
            p.pid
        ));
    }
    Some(outcome)
}

#[cfg(windows)]
fn follow_job(_paths: &Paths, job: &Running, low: bool, said: &mut Vec<String>) {
    let Some(name) = &job.job_object else {
        said.push(format!(
            "job {}: not changed: it runs without a job object",
            job.id
        ));
        return;
    };
    if job.cpus.is_none() {
        said.push(format!(
            "job {}: its CPUs are not recorded, so they are left as they are",
            job.id
        ));
    }
    let cpus = job.cpus.as_ref().map(|(all, job_cpus)| {
        if low {
            low_cpus(all)
        } else {
            job_cpus.as_slice()
        }
    });
    let priority = if low {
        Some(sys::PriorityClass::Idle)
    } else {
        job.size.and_then(priority_class)
    };
    let limits = sys::JobLimits {
        affinity: cpus.map(cpus_mask),
        priority,
    };
    match sys::limit_job_object(name, &limits) {
        // As it should be already.
        Ok(Some(false)) => {}
        Ok(Some(true)) => said.push(format!(
            "job {}: {} at the {} priority class{}",
            job.id,
            if low { "now" } else { "back" },
            priority.map_or("Normal", class_name),
            cpus.map_or_else(String::new, |cpus| format!(" on CPUs {}", cpu_list(cpus)))
        )),
        Ok(None) => said.push(format!(
            "job {}: not changed: its job object {name} cannot be found (it may run in \
             another Windows session, whose Local\\ names this one cannot see)",
            job.id
        )),
        Err(err) => said.push(format!(
            "job {}: cannot change its job object {name}: {err}",
            job.id
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_and_cpu_lists_convert() {
        assert_eq!(mask_cpus(0b1011), vec![0, 1, 3]);
        assert_eq!(cpus_mask(&[0, 1, 3]), 0b1011);
        assert_eq!(cpu_list(&[2, 3]), "2-3");
        assert_eq!(cpu_list(&[0, 2, 3, 4, 9]), "0,2-4,9");
        assert_eq!(cpu_list(&[]), "");
    }

    #[cfg(unix)]
    #[test]
    fn job_members_are_the_holders_and_their_descendants() {
        use sys::ProcInfo;
        let p = |pid, ppid, holds, member| ProcInfo {
            pid,
            ppid,
            start: 10,
            holds,
            member,
        };
        let procs = [
            p(1, 0, false, false),
            // Read as a child of 12, but started before it: its parent died
            // and 12 was given that pid.
            ProcInfo {
                start: 5,
                ..p(14, 12, false, false)
            },
            // The test runner, a parent of the job's gatr.
            p(10, 1, false, false),
            // gatr job, holding the locked description itself.
            p(11, 10, true, true),
            // Its command, with the inherited copy, and that one's child,
            // which closed it (still a descendant).
            p(12, 11, true, true),
            p(13, 12, false, false),
            // An orphan that kept the inherited copy.
            p(20, 1, true, true),
            // `gatr status` looking at the lock, and its child.
            p(30, 1, true, false),
            p(31, 30, false, false),
            // A process holding nothing.
            p(40, 1, false, false),
        ];
        let members = |recorded| {
            job_members(&procs, recorded)
                .into_iter()
                .map(|p| p.pid)
                .collect::<Vec<_>>()
        };
        assert_eq!(members(None), vec![11, 12, 13, 20]);
        // A recorded pid counts when it holds the lock, however: the caller
        // has checked that it is the job's (macOS, where descriptions cannot
        // be told apart).
        assert_eq!(members(Some(30)), vec![11, 12, 13, 20, 30, 31]);
        // A recorded pid that holds nothing is not a member.
        assert_eq!(members(Some(40)), vec![11, 12, 13, 20]);
    }

    #[cfg(unix)]
    #[test]
    fn each_process_counts_once_by_its_last_look() {
        use std::cell::Cell;
        use sys::ProcInfo;
        let p = |pid| ProcInfo {
            pid,
            ppid: 1,
            start: 0,
            holds: true,
            member: true,
        };
        let looks = Cell::new(0);
        let tally = change_members(
            || {
                looks.set(looks.get() + 1);
                Ok(vec![p(5), p(6), p(7)])
            },
            |_| None,
            |proc| {
                let first = looks.get() == 1;
                Some(match proc.pid {
                    // Refused at first, done on the second look.
                    5 => Outcome {
                        changed: first,
                        refused: if first {
                            vec!["CPUs (busy)".into()]
                        } else {
                            vec![]
                        },
                    },
                    // Refused on every look.
                    6 => Outcome {
                        changed: false,
                        refused: vec!["niceness (denied)".into()],
                    },
                    _ => Outcome::default(),
                })
            },
        )
        .unwrap();
        assert_eq!(
            looks.get(),
            2,
            "looked again after a look that changed something"
        );
        assert_eq!(
            tally,
            Tally {
                found: 3,
                changed: true,
                done: 2,
                refused: vec!["pid 6: niceness (denied)".to_owned()],
            }
        );
    }
}
