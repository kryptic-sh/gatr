//! Process limits for low compute mode and normal-mode dynamic CPU pinning:
//! the limits a job takes on as it starts, turning low compute limits on and
//! off for jobs already running, and dynamically partitioning/widening CPU
//! affinity across running jobs in normal mode when no explicit job budget is
//! set.
//!
//! - **Linux:** low compute mode applies the [`LOW_COMPUTE_CPUS`] highest CPUs
//!   of the allowed set, niceness 19, and the lowest best-effort I/O priority,
//!   per thread; normal-mode dynamic pinning partitions running jobs into
//!   disjoint contiguous CPU slices without moving threads that chose custom
//!   affinity.
//! - **macOS:** niceness 19 and the background band (`PRIO_DARWIN_BG`). There
//!   is no CPU affinity API, so dynamic CPU rebalancing is a no-op.
//! - **Windows:** low compute mode holds the job's job object to the Idle
//!   priority class on the [`LOW_COMPUTE_CPUS`] highest CPUs of this
//!   process's affinity mask; normal-mode dynamic pinning updates the job
//!   object's CPU affinity mask without changing its priority class.
//!
//! A job's command inherits what `gatr` set on itself before spawning it (on
//! Windows, the job object's limits), so nothing runs between `gatr` and the
//! command. A limit the system refuses (a container, seccomp, a privilege) is
//! logged, and the job runs without it.

use std::ffi::OsString;
use std::process::Command;

#[cfg(any(not(target_os = "macos"), test))]
use crate::budget::NORMAL_MIN_CPUS_PER_JOB;
#[cfg(not(target_os = "macos"))]
use crate::budget::read_budget_quietly;
use crate::gate::{Job, JobState, scan_jobs};
use crate::log::log;
#[cfg(any(not(target_os = "macos"), test))]
use crate::mode::LOW_COMPUTE_CPUS;
use crate::mode::capped_env;
#[cfg(not(target_os = "macos"))]
use crate::mode::{Mode, read_mode_quietly};
use crate::state::{Paths, env_nonempty};
use crate::sys;

/// The `n` highest of `cpus` (ascending), so every job gets the same ones.
/// Not on macOS, which has no CPU affinity.
#[cfg(any(not(target_os = "macos"), test))]
pub fn highest(cpus: &[usize], n: usize) -> &[usize] {
    &cpus[cpus.len().saturating_sub(n)..]
}

/// Partition `cpus` into `count` disjoint contiguous slices, returning the
/// slice for `index` (0-based).
///
/// For `count <= 1` (or empty `cpus`), returns all of `cpus`. Otherwise each
/// slice has length `(cpus.len() / count).max(NORMAL_MIN_CPUS_PER_JOB).min(cpus.len())`,
/// taking non-overlapping chunks from the front and clamping to the tail slice
/// if `index * len + len > cpus.len()`.
#[cfg(any(not(target_os = "macos"), test))]
pub fn partition_cpus(cpus: &[usize], index: usize, count: usize) -> &[usize] {
    if cpus.is_empty() || count <= 1 {
        return cpus;
    }
    let len = (cpus.len() / count)
        .max(NORMAL_MIN_CPUS_PER_JOB)
        .min(cpus.len());
    let start = index.saturating_mul(len);
    if start.saturating_add(len) > cpus.len() {
        &cpus[cpus.len() - len..]
    } else {
        &cpus[start..start + len]
    }
}

/// Whether a thread's current affinity `now` is one `gatr` itself may have
/// assigned (or left untouched from `original`): `original`, the low compute
/// slice `highest(original, LOW_COMPUTE_CPUS)`, or a contiguous slice of
/// `original` of length at least [`NORMAL_MIN_CPUS_PER_JOB`] (when `original`
/// is at least that wide). A thread that chose its own custom single-CPU
/// affinity is never matched.
#[cfg(any(target_os = "linux", test))]
fn is_gatr_affinity(now: &[usize], original: &[usize]) -> bool {
    if now == original || now == highest(original, LOW_COMPUTE_CPUS) {
        return true;
    }
    original.len() >= NORMAL_MIN_CPUS_PER_JOB
        && now.len() >= NORMAL_MIN_CPUS_PER_JOB
        && original.windows(now.len()).any(|w| w == now)
}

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

/// `0,1,5`.
#[cfg(any(not(target_os = "macos"), test))]
fn cpu_list(cpus: &[usize]) -> String {
    cpus.iter()
        .map(usize::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

/// Prepare a job that starts in low compute mode: limit this process (on
/// Windows, the job's job object) so that the command inherits it, and cap
/// the parallelism variables in `cmd`'s environment at `n` (in low compute
/// mode, [`crate::mode::LOW_COMPUTE_PARALLELISM`]), `why` saying which set it.
/// Returns the line saying what was applied, for the caller to log once it
/// holds no lock.
pub fn job_start(job: &Job, cmd: &mut Command, n: usize, why: &str) -> String {
    let parallelism = cap_parallelism(cmd, n, why);
    let applied = limit_job_start(job);
    format!("low compute mode: {}, {parallelism}", applied.join(", "))
}

/// Cap the parallelism variables in `cmd`'s environment at `n`, and say so:
/// `parallelism N`, then `why` (which cap set it, if that needs saying), then
/// a note on a `MAKEFLAGS` left uncapped.
pub fn cap_parallelism(cmd: &mut Command, n: usize, why: &str) -> String {
    let get = |name: &str| -> Option<OsString> { env_nonempty(name) };
    let vars = capped_env(get, n);
    let makeflags = vars.iter().any(|(var, _)| *var == "MAKEFLAGS");
    for (var, value) in vars {
        cmd.env(var, value);
    }
    format!(
        "parallelism {n}{why}{}",
        if makeflags {
            ""
        } else {
            " (MAKEFLAGS not capped: it is not UTF-8)"
        }
    )
}

/// How many CPUs a job's share of the budget is counted from: those its
/// `gatr job` could use as it started (`recorded`, from [`own_cpus`]), else,
/// where none are recorded (macOS, which has no CPU affinity, or a failed
/// read), the parallelism the standard library says is available, else one.
pub fn cpu_count(recorded: Option<&[usize]>) -> usize {
    recorded.map_or_else(
        || std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        <[usize]>::len,
    )
}

/// `done` when `result` is a success, else `not_done` with its error.
#[cfg(unix)]
fn said<T>(result: std::io::Result<T>, done: &str, not_done: &str) -> String {
    match result {
        Ok(_) => done.to_owned(),
        Err(err) => format!("{not_done} ({err})"),
    }
}

#[cfg(target_os = "linux")]
fn limit_job_start(_job: &Job) -> Vec<String> {
    let pinned = sys::linux::allowed_cpus(None).and_then(|cpus| {
        let pick = highest(&cpus, LOW_COMPUTE_CPUS).to_vec();
        sys::linux::pin(None, &pick).map(|()| pick)
    });
    let pinned = match pinned {
        Ok(cpus) => format!("pinned to CPUs {}", cpu_list(&cpus)),
        Err(err) => format!("not pinned to CPUs ({err})"),
    };
    vec![
        said(
            sys::lowest_niceness(None),
            "niceness 19",
            "niceness unchanged",
        ),
        said(
            sys::linux::lowest_io_priority(0),
            "I/O priority best-effort 7",
            "I/O priority unchanged",
        ),
        pinned,
    ]
}

#[cfg(target_os = "macos")]
fn limit_job_start(_job: &Job) -> Vec<String> {
    vec![
        said(
            sys::lowest_niceness(None),
            "niceness 19",
            "niceness unchanged",
        ),
        said(
            sys::macos::background(0, true),
            "background band (efficiency cores, throttled I/O)",
            "not in the background band",
        ),
        "not pinned to CPUs (macOS has no affinity API)".to_owned(),
    ]
}

#[cfg(windows)]
fn limit_job_start(job: &Job) -> Vec<String> {
    let Some(object) = job.job_object() else {
        return vec!["not limited (the job runs without a job object)".to_owned()];
    };
    let limited = sys::process_affinity().and_then(|process| {
        let cpus = highest(&mask_cpus(process), LOW_COMPUTE_CPUS).to_vec();
        object.limit_low_compute(cpus_mask(&cpus)).map(|()| cpus)
    });
    match limited {
        Ok(cpus) => vec![
            "Idle priority class".to_owned(),
            format!("pinned to CPUs {}", cpu_list(&cpus)),
        ],
        Err(err) => vec![format!("not limited ({err})")],
    }
}

/// The CPUs this process may run on, recorded in a job's entry as it
/// starts: what `gatr mode normal` puts its threads back on.
#[cfg(target_os = "linux")]
pub fn own_cpus() -> Option<Vec<usize>> {
    sys::linux::allowed_cpus(None)
        .inspect_err(|err| log!("cannot read the CPUs this job may use: {err}"))
        .ok()
}

/// The CPUs of this process's affinity mask, recorded in a job's entry as it
/// starts: what `gatr mode normal` gives its job object back.
#[cfg(windows)]
pub fn own_cpus() -> Option<Vec<usize>> {
    sys::process_affinity()
        .map(mask_cpus)
        .inspect_err(|err| log!("cannot read the CPUs this job may use: {err}"))
        .ok()
}

/// macOS has no CPU affinity to record.
#[cfg(target_os = "macos")]
pub fn own_cpus() -> Option<Vec<usize>> {
    None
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
    /// The CPUs its `gatr job` could use as it started, each below
    /// [`MAX_CPUS`].
    #[cfg(any(target_os = "linux", windows))]
    cpus: Option<Vec<usize>>,
    /// The job slots it holds (`0` for nested jobs).
    #[cfg(any(target_os = "linux", windows))]
    slots: u32,
    #[cfg(windows)]
    job_object: Option<String>,
}

/// The jobs registered and not ended.
fn running_jobs(paths: &Paths) -> Vec<Running> {
    let jobs = match scan_jobs(paths, false) {
        Ok(jobs) => jobs,
        Err(err) => {
            log!("cannot read {}: {err}", paths.jobs.display());
            return Vec::new();
        }
    };
    jobs.into_iter()
        .filter(|j| j.state != JobState::Ended)
        .map(|j| Running {
            #[cfg(target_os = "macos")]
            pid: j.owner.as_ref().map(|o| o.pid),
            #[cfg(target_os = "macos")]
            started: j.owner.as_ref().map_or(0, |o| o.started),
            // Anyone can write a record, and a number of `MAX_CPUS` or more
            // panics or wraps where it is used: such a list counts as none.
            #[cfg(any(target_os = "linux", windows))]
            cpus: j
                .owner
                .as_ref()
                .and_then(|o| o.cpus.clone())
                .filter(|cpus| cpus.iter().all(|&cpu| cpu < MAX_CPUS)),
            #[cfg(any(target_os = "linux", windows))]
            slots: crate::budget::slots_of(j.owner.as_ref()),
            #[cfg(windows)]
            job_object: j.owner.as_ref().and_then(|o| o.job_object.clone()),
            id: j.id,
        })
        .collect()
}

/// Make every running job follow a change of mode: `low` puts low compute
/// mode's limits on each; off lifts those that can be lifted. Logs one line
/// per job changed, and returns how many jobs were found.
pub fn follow_mode(paths: &Paths, low: bool) -> usize {
    let jobs = running_jobs(paths);
    for job in &jobs {
        follow_job(paths, job, low);
    }
    jobs.len()
}

/// Whether `paths` is currently in normal mode with no explicit job budget
/// configured (the dynamic normal-mode default).
#[cfg(not(target_os = "macos"))]
fn in_normal_dynamic(paths: &Paths) -> bool {
    read_mode_quietly(paths).0 == Mode::Normal && read_budget_quietly(paths).0.is_none()
}

/// Rebalance CPU affinity across all running budgeted jobs when in normal mode
/// with no explicit job budget configured. Never called while holding
/// `perf.lock` or `budget.lock`.
#[cfg(not(target_os = "macos"))]
pub fn rebalance_normal(paths: &Paths) {
    if !in_normal_dynamic(paths) {
        return;
    }
    let mut jobs: Vec<Running> = running_jobs(paths)
        .into_iter()
        .filter(|j| j.slots > 0)
        .collect();
    if jobs.is_empty() {
        return;
    }
    jobs.sort_by(|a, b| a.id.cmp(&b.id));
    let count = jobs.len();
    for (index, job) in jobs.iter().enumerate() {
        if !in_normal_dynamic(paths) {
            return;
        }
        rebalance_job(paths, job, index, count);
        if read_mode_quietly(paths).0 == Mode::LowCompute {
            follow_job(paths, job, true);
            return;
        }
    }
}

/// Widen all running budgeted jobs back to their original CPUs when in normal
/// mode (for example when an explicit `gatr limit jobs N` override replaces
/// normal mode's dynamic pinning). Never called while holding `perf.lock` or
/// `budget.lock`.
#[cfg(not(target_os = "macos"))]
pub fn widen_normal(paths: &Paths) {
    if read_mode_quietly(paths).0 != Mode::Normal {
        return;
    }
    let jobs: Vec<Running> = running_jobs(paths)
        .into_iter()
        .filter(|j| j.slots > 0)
        .collect();
    for job in &jobs {
        if read_mode_quietly(paths).0 != Mode::Normal {
            return;
        }
        widen_job(paths, job);
        if read_mode_quietly(paths).0 == Mode::LowCompute {
            follow_job(paths, job, true);
            return;
        }
    }
}

/// macOS has no CPU affinity API, so dynamic CPU rebalancing is a no-op.
#[cfg(target_os = "macos")]
pub fn rebalance_normal(_paths: &Paths) {}

/// macOS has no CPU affinity API, so widening normal-mode CPU affinity is a
/// no-op.
#[cfg(target_os = "macos")]
pub fn widen_normal(_paths: &Paths) {}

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
    use std::collections::{BTreeMap, BTreeSet};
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
    let mut last = std::collections::BTreeMap::new();
    let mut found = std::collections::BTreeSet::new();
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
        if !changed {
            break;
        }
    }
    Ok(Tally {
        found: found.len(),
        done: last.values().filter(|r| r.is_empty()).count(),
        refused: last
            .iter()
            .filter(|(_, r)| !r.is_empty())
            .map(|(pid, r)| format!("pid {pid}: {}", r.join(", ")))
            .collect(),
    })
}

/// Log how changing `job`'s processes to `what` went.
#[cfg(unix)]
fn report(job: &Running, what: &str, tally: std::io::Result<Tally>) {
    match tally {
        // A running job always has a process holding its entry lock (its
        // `gatr job`, or its command): finding none means this OS hides
        // them from the look, which must not pass for a job left alone.
        Ok(Tally { found: 0, .. }) => log!(
            "job {}: WARNING: none of its processes could be found, so none was changed",
            job.id
        ),
        Ok(Tally { done, refused, .. }) if refused.is_empty() => {
            log!("job {}: {done} process(es) {what}", job.id);
        }
        Ok(Tally { done, refused, .. }) => log!(
            "job {}: {done} process(es) {what}; refused for {}",
            job.id,
            refused.join("; ")
        ),
        Err(err) => log!("cannot list the processes of job {}: {err}", job.id),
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
fn follow_job(paths: &Paths, job: &Running, low: bool) {
    use std::os::unix::fs::MetadataExt;
    let Some(lock) = std::fs::canonicalize(paths.job_lock(&job.id))
        .and_then(|path| std::fs::metadata(&path).map(|meta| (path, meta.ino())))
        .ok()
    else {
        // Ended since it was listed.
        return;
    };
    let original = job.cpus.as_deref();
    if original.is_none() {
        log!(
            "job {}: its CPUs are not recorded, so they are left as they are",
            job.id
        );
    }
    if !low && original.is_none() {
        return;
    }
    let what = if low {
        "now at niceness 19 and I/O priority best-effort 7, on the highest CPUs"
    } else {
        "back on the CPUs the job started with"
    };
    let tally = change_members(
        || sys::linux::processes(&lock.0, lock.1),
        |_| None,
        |p| change_process(p, low, original),
    );
    report(job, what, tally);
}

/// Limit (`low`) or widen process `p`, every thread of it. `None` if it
/// ended, or is no longer the process looked at (its start time differs).
/// Each thread is checked to belong to `p` just before it is changed, and
/// again after, which says whether its id went to another thread meanwhile.
#[cfg(target_os = "linux")]
fn change_process(p: &sys::ProcInfo, low: bool, original: Option<&[usize]>) -> Option<Outcome> {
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
        change_thread(tid, low, original, &mut outcome);
        if linux::thread_start_time(p.pid, tid) != Some(start)
            && std::path::Path::new(&format!("/proc/{}", tid.as_raw_nonzero())).exists()
        {
            log!(
                "thread {} of pid {} ended while it was changed, and its id now names \
                 another thread, which may have been changed instead",
                tid.as_raw_nonzero(),
                p.pid
            );
        }
    }
    Some(outcome)
}

/// Limit (`low`) or widen thread `tid`, each limit on its own, so that one
/// refused does not keep the others from applying. Its CPUs change only
/// while they are what low compute mode leaves them as: `original`, the
/// job's (the highest of them, to widen). A thread that chose its own CPUs
/// keeps them either way.
#[cfg(target_os = "linux")]
fn change_thread(
    tid: rustix::process::Pid,
    low: bool,
    original: Option<&[usize]>,
    outcome: &mut Outcome,
) {
    use sys::linux;
    if let Some(original) = original {
        let pick = highest(original, LOW_COMPUTE_CPUS);
        let to = if low { pick } else { original };
        match linux::allowed_cpus(Some(tid)) {
            Ok(now)
                if now != to
                    && ((low && is_gatr_affinity(&now, original)) || (!low && now == pick)) =>
            {
                match linux::pin(Some(tid), to) {
                    Ok(()) => outcome.changed = true,
                    Err(err) => refused(outcome, "CPUs", err),
                }
            }
            Ok(_) => {}
            Err(err) => refused(outcome, "CPUs", err),
        }
    }
    if !low {
        return;
    }
    match sys::lowest_niceness(Some(tid)) {
        Ok(niced) => outcome.changed |= niced,
        Err(err) => refused(outcome, "niceness", err),
    }
    if let Err(err) = linux::lowest_io_priority(tid.as_raw_nonzero().get()) {
        refused(outcome, "I/O priority", err);
    }
}

/// Re-pin `job`'s threads to its normal-mode dynamic CPU slice (`index` of
/// `count`), leaving alone any thread that chose its own custom CPU affinity.
#[cfg(target_os = "linux")]
fn rebalance_job(paths: &Paths, job: &Running, index: usize, count: usize) {
    let Some(original) = job.cpus.as_deref() else {
        return;
    };
    let target = partition_cpus(original, index, count);
    pin_job_slice(paths, job, original, target, || in_normal_dynamic(paths));
}

/// Widen `job`'s threads back to its `original` CPUs while still in normal
/// mode, leaving alone any thread that chose its own custom CPU affinity.
#[cfg(target_os = "linux")]
fn widen_job(paths: &Paths, job: &Running) {
    let Some(original) = job.cpus.as_deref() else {
        return;
    };
    pin_job_slice(paths, job, original, original, || {
        read_mode_quietly(paths).0 == Mode::Normal
    });
}

#[cfg(target_os = "linux")]
fn pin_job_slice(
    paths: &Paths,
    job: &Running,
    original: &[usize],
    target: &[usize],
    still_valid: impl Fn() -> bool,
) {
    use std::os::unix::fs::MetadataExt;
    let Ok(lock) = std::fs::canonicalize(paths.job_lock(&job.id))
        .and_then(|path| std::fs::metadata(&path).map(|meta| (path, meta.ino())))
    else {
        return;
    };
    let _ = change_members(
        || sys::linux::processes(&lock.0, lock.1),
        |_| None,
        |p| rebalance_process(p, original, target, &still_valid),
    );
}

#[cfg(target_os = "linux")]
fn rebalance_process(
    p: &sys::ProcInfo,
    original: &[usize],
    target: &[usize],
    still_valid: &dyn Fn() -> bool,
) -> Option<Outcome> {
    use sys::linux;
    if !still_valid() || linux::start_time(p.pid) != Some(p.start) {
        return None;
    }
    let tids = linux::threads(p.pid).ok()?;
    let mut outcome = Outcome::default();
    for tid in tids {
        let Some(start) = linux::thread_start_time(p.pid, tid) else {
            continue;
        };
        if let Ok(now) = linux::allowed_cpus(Some(tid))
            && now != target
            && is_gatr_affinity(&now, original)
        {
            if !still_valid() {
                return None;
            }
            if linux::pin(Some(tid), target).is_ok() {
                outcome.changed = true;
            }
        }
        if linux::thread_start_time(p.pid, tid) != Some(start)
            && std::path::Path::new(&format!("/proc/{}", tid.as_raw_nonzero())).exists()
        {
            log!(
                "thread {} of pid {} ended while it was rebalanced, and its id now names \
                 another thread, which may have been changed instead",
                tid.as_raw_nonzero(),
                p.pid
            );
        }
    }
    Some(outcome)
}

/// On macOS only turning the mode on changes running jobs: niceness cannot
/// be lowered again unprivileged, and the background band is left as it is,
/// since a process may have put itself there.
#[cfg(target_os = "macos")]
fn follow_job(paths: &Paths, job: &Running, low: bool) {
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
        change_process,
    );
    report(job, "now at niceness 19 in the background band", tally);
}

/// Put process `p` at niceness 19 in the background band, each on its own.
/// `None` if it ended, or is no longer the process looked at.
#[cfg(target_os = "macos")]
fn change_process(p: &sys::ProcInfo) -> Option<Outcome> {
    use sys::macos;
    if macos::start_time(p.pid) != Some(p.start) {
        return None;
    }
    let raw = libc::pid_t::try_from(p.pid).ok()?;
    let pid = rustix::process::Pid::from_raw(raw)?;
    let mut outcome = Outcome::default();
    match sys::lowest_niceness(Some(pid)) {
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
        log!(
            "pid {} ended while it was changed, and now names another process, \
             which may have been changed instead",
            p.pid
        );
    }
    Some(outcome)
}

#[cfg(windows)]
fn follow_job(_paths: &Paths, job: &Running, low: bool) {
    let Some(name) = &job.job_object else {
        log!("job {}: not changed: it runs without a job object", job.id);
        return;
    };
    // The CPUs its `gatr job` had as it started, both ways: what its
    // processes were given. This process's own only for an entry that did
    // not record them.
    let original = match &job.cpus {
        Some(cpus) => Ok(cpus_mask(cpus)),
        None => sys::process_affinity(),
    };
    let limits = original.map(|original| {
        if low {
            let cpus = highest(&mask_cpus(original), LOW_COMPUTE_CPUS).to_vec();
            (
                sys::JobLimits::Low(cpus_mask(&cpus)),
                format!("now at the Idle priority class on CPUs {}", cpu_list(&cpus)),
            )
        } else {
            (
                sys::JobLimits::Lifted(original),
                format!(
                    "back at the Normal priority class on CPUs {}",
                    cpu_list(&mask_cpus(original))
                ),
            )
        }
    });
    let result =
        limits.and_then(|(limits, said)| sys::follow_mode(name, limits).map(|c| (c, said)));
    match result {
        Ok((Some(true), said)) => log!("job {}: {said}", job.id),
        Ok((Some(false), _)) => log!("job {}: had no limits to lift", job.id),
        Ok((None, _)) => log!(
            "job {}: not changed: its job object {name} cannot be found (it may run in \
             another Windows session, whose Local\\ names this one cannot see)",
            job.id
        ),
        Err(err) => log!("job {}: cannot change its job object {name}: {err}", job.id),
    }
}

/// Update `job`'s job object affinity mask to its normal-mode dynamic CPU
/// slice without touching its priority class (or lift the affinity limit when
/// the slice covers all `original` CPUs).
#[cfg(windows)]
fn rebalance_job(_paths: &Paths, job: &Running, index: usize, count: usize) {
    let Some(name) = &job.job_object else {
        return;
    };
    let Some(original) = job.cpus.as_deref() else {
        return;
    };
    let target = partition_cpus(original, index, count);
    if target.is_empty() {
        return;
    }
    let limits = if target == original {
        sys::JobLimits::LiftAffinity(cpus_mask(original))
    } else {
        sys::JobLimits::Affinity(cpus_mask(target))
    };
    let _ = sys::follow_mode(name, limits);
}

/// Lift normal-mode dynamic CPU affinity from `job`'s job object back to its
/// `original` CPUs.
#[cfg(windows)]
fn widen_job(_paths: &Paths, job: &Running) {
    let Some(name) = &job.job_object else {
        return;
    };
    let Some(original) = job.cpus.as_deref() else {
        return;
    };
    if original.is_empty() {
        return;
    }
    let _ = sys::follow_mode(name, sys::JobLimits::LiftAffinity(cpus_mask(original)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_cpus_are_picked() {
        assert_eq!(highest(&[0, 1, 2, 3], 2), &[2, 3]);
        assert_eq!(highest(&[0, 4, 9], 2), &[4, 9]);
        assert_eq!(highest(&[5], 2), &[5]);
        assert_eq!(highest(&[], 2), &[] as &[usize]);
    }

    #[test]
    fn partition_cpus_splits_disjoint_slices() {
        let cpus32: Vec<usize> = (0..32).collect();
        assert_eq!(partition_cpus(&cpus32, 0, 1), &cpus32[..]);
        assert_eq!(partition_cpus(&cpus32, 0, 2), &cpus32[0..16]);
        assert_eq!(partition_cpus(&cpus32, 1, 2), &cpus32[16..32]);
        assert_eq!(partition_cpus(&cpus32, 0, 4), &cpus32[0..8]);
        assert_eq!(partition_cpus(&cpus32, 1, 4), &cpus32[8..16]);
        assert_eq!(partition_cpus(&cpus32, 2, 4), &cpus32[16..24]);
        assert_eq!(partition_cpus(&cpus32, 3, 4), &cpus32[24..32]);
        for i in 0..16 {
            assert_eq!(partition_cpus(&cpus32, i, 16), &cpus32[i * 2..i * 2 + 2]);
        }
        // Tail clamp when count exceeds cpus / NORMAL_MIN_CPUS_PER_JOB.
        assert_eq!(partition_cpus(&[0, 1, 2, 3], 0, 3), &[0, 1]);
        assert_eq!(partition_cpus(&[0, 1, 2, 3], 1, 3), &[2, 3]);
        assert_eq!(partition_cpus(&[0, 1, 2, 3], 2, 3), &[2, 3]);
        // Small and empty CPU sets.
        assert_eq!(partition_cpus(&[5], 0, 2), &[5]);
        assert_eq!(partition_cpus(&[5], 1, 2), &[5]);
        assert_eq!(partition_cpus(&[], 0, 2), &[] as &[usize]);
    }

    #[test]
    fn is_gatr_affinity_protects_custom_pins() {
        let original: Vec<usize> = (0..8).collect();
        assert!(is_gatr_affinity(&original, &original));
        assert!(is_gatr_affinity(&[6, 7], &original));
        assert!(is_gatr_affinity(&[0, 1, 2, 3], &original));
        assert!(is_gatr_affinity(&[2, 3], &original));
        // Custom single-CPU pin is never touched.
        assert!(!is_gatr_affinity(&[0], &original));
        assert!(!is_gatr_affinity(&[7], &original));
        // Non-contiguous custom affinity is never touched.
        assert!(!is_gatr_affinity(&[0, 2, 4], &original));
    }

    #[test]
    fn masks_and_cpu_lists_convert() {
        assert_eq!(mask_cpus(0b1011), vec![0, 1, 3]);
        assert_eq!(cpus_mask(&[0, 1, 3]), 0b1011);
        assert_eq!(cpus_mask(highest(&mask_cpus(0xff), 2)), 0xc0);
        assert_eq!(cpu_list(&[2, 3]), "2,3");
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
                done: 2,
                refused: vec!["pid 6: niceness (denied)".to_owned()],
            }
        );
    }
}
