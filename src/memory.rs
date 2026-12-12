//! The memory cap: how much memory the jobs may use between them, and putting
//! each job in the group that holds them to it.
//!
//! The cap is the file `memory` in the state directory, holding a number of
//! bytes on one line (`gatr limit memory SIZE`); no file is no cap. It is
//! written under the `budget.lock` mutex, as the budget is. A file that cannot
//! be read as a cap of at least [`MIN_CAP`] is no cap either, unlike a damaged
//! budget: read as the smallest cap it would kill every job, so each job says
//! instead that the cap does not apply, and why.
//!
//! **The group.** Every job started while a cap is set joins one group per
//! state directory before it registers, and its entry records whether it is
//! in it (`memory_capped`). Its command, and everything that starts, inherit
//! the membership:
//!
//! - **Linux:** a systemd user slice (`gatr_<group id>.slice`) with
//!   `MemoryMax` set to the cap and `MemorySwapMax=0`: the jobs' memory, page
//!   cache and the tmpfs pages they write included, may not pass the cap, and
//!   none of it may be swapped out, so past the cap the kernel's OOM killer
//!   kills the largest process in the slice. `gatr job` moves itself into a
//!   transient scope of its own in that slice, through the user manager
//!   (`busctl --user ... StartTransientUnit`), with `OOMPolicy=continue` so
//!   that one process killed does not stop the rest of the job. The user
//!   manager moves it even from a login session's scope, outside its
//!   delegated subtree, which `gatr` itself has no permission to do; from a
//!   system service it cannot, and the job says so without asking. After its
//!   command exits, the job says how many of its processes were killed for
//!   memory meanwhile, from its scope's `memory.events`. Without the cgroup v2
//!   hierarchy, a user manager (no user bus, no `systemctl`), or when the
//!   slice does not get the limit (a manager without the memory controller
//!   delegated), the job says the cap does not apply.
//! - **Windows:** a job object (`Local\gatr-memory-<group id>`) with a job
//!   memory limit of the cap, which every job's own job object nests in:
//!   `gatr job` joins it before it creates its own (see `gate.rs`), which
//!   then becomes its child. The limit counts committed memory, not resident
//!   memory, and an allocation that would take the jobs past it fails. Its
//!   name is in the logon session's namespace, as every job's job object is
//!   (`Global\` names need a privilege users do not have), so each logon
//!   session has a group and a cap of its own. Only a `gatr` that runs in no
//!   job object joins: one in a job object (a terminal, an IDE, a harness or
//!   a CI runner may run it in one) would make the group a child of that job,
//!   and every later job a member of it.
//! - **macOS:** there is no memory limit for a group of processes; each job
//!   says the cap does not apply.
//!
//! The group id is a hash of the state directory's path ([`group_id`]), so
//! two state directories (`GATR_DIR`) never share a group, as they never
//! share a budget.
//!
//! **Changing the cap.** `gatr limit memory` writes the file, then applies it
//! to the group, so it holds the jobs already running too: on Linux the
//! slice's limit changes in place (`off` reverts the slice to no limit, and
//! stops it when no job is in it; `gatr clean` stops it later), and on
//! Windows the job object's, while it exists (it lasts as long as a job runs
//! in it). A cap lowered below what the jobs use takes effect at once: on
//! Linux the kernel kills their processes until they fit, on Windows their
//! next allocations fail. Jobs that did not join (started while no cap was
//! set) stay outside it.
//!
//! Each join and each change applies what the file holds at that moment,
//! under the `memory.lock` mutex, so that whichever goes last leaves the
//! group at the cap the file holds. The mutex is not the budget's: joining
//! waits for the user manager, and nothing waits while holding that one.
//! Nothing is written to stderr while it is held.
//!
//! **Work that does not join.** A job inside another job is already in its
//! group, if that one joined. Work run inside a measurement is not in the
//! group, as it holds no job slots either: the measurement is the only work
//! then, and capping it would change what it measures. It says so when a cap
//! is set. A job started from inside a job it has left (see
//! `budget::Budgeted::Nested`) is still in that job's group when the job
//! joined one, and joins on its own otherwise.

use std::fs;
use std::io;

use crate::log::log;
use crate::state::{Paths, remove_if_exists, with_budget_mutex, with_memory_mutex, write_atomic};
#[cfg(windows)]
use crate::sys;

/// The smallest cap `gatr limit memory` sets: `gatr job` itself runs in the
/// group, and peaks at a few MiB resident (measured 2026-12-12 from `VmHWM`),
/// as does a shell; this leaves room for both and a small command
/// several times over. A smaller cap, or a size typed without its unit, would
/// have the kernel kill `gatr` and every job.
pub const MIN_CAP: u64 = 64 << 20;

/// The memory cap: `None` without a `memory` file (no cap), or when it is gone
/// by the time it is read, or when it cannot be read as a cap, which comes
/// with a warning (see the module doc).
pub fn read_cap_quietly(paths: &Paths) -> (Option<u64>, Option<String>) {
    let bytes = match fs::read(&paths.memory) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (None, None),
        Err(err) => {
            return (
                None,
                Some(format!(
                    "cannot read {} ({err}): no memory cap applies",
                    paths.memory.display()
                )),
            );
        }
    };
    match parse_cap_file(&bytes) {
        Some(n) => (Some(n), None),
        None => (
            None,
            Some(format!(
                "unexpected memory cap file {}: no memory cap applies",
                paths.memory.display()
            )),
        ),
    }
}

/// A cap file's size: ASCII digits on one line, at least [`MIN_CAP`].
fn parse_cap_file(bytes: &[u8]) -> Option<u64> {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let line = std::str::from_utf8(line).ok()?;
    if line.is_empty() || !line.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    line.parse().ok().filter(|&n| n >= MIN_CAP)
}

/// Set the cap to `cap` bytes, or remove it (`None`), under the `budget.lock`
/// mutex, as the budget is set.
pub fn write_cap(paths: &Paths, cap: Option<u64>) -> io::Result<()> {
    match cap {
        None if !paths.dir.exists() => Ok(()),
        None => with_budget_mutex(paths, || remove_if_exists(&paths.memory)),
        Some(n) => {
            paths.ensure()?;
            with_budget_mutex(paths, || {
                write_atomic(&paths.memory, format!("{n}\n").as_bytes())
            })
        }
    }
}

/// The units a size may end in, and the power of 1024 each stands for, as
/// systemd's `MemoryMax` reads them.
const UNITS: [(char, u32); 4] = [('K', 1), ('M', 2), ('G', 3), ('T', 4)];

/// A size as `gatr limit memory` takes it: ASCII digits, then one of `K`,
/// `M`, `G` or `T` (either case) for that power of 1024. The unit is
/// required: `16` meaning 16 bytes, where `16G` was meant, would kill every
/// job. A sign, a fraction, a space or a `B` suffix is refused rather than
/// read as something else. Whether it is at least [`MIN_CAP`] is the
/// caller's to check.
pub fn parse_size(s: &str) -> Option<u64> {
    let unit = s.chars().last()?.to_ascii_uppercase();
    let (_, power) = UNITS.iter().find(|(u, _)| *u == unit)?;
    let digits = &s[..s.len() - 1];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = digits.parse().ok()?;
    n.checked_mul(1024u64.checked_pow(*power)?)
}

/// `bytes` in the largest unit of [`UNITS`] that divides it exactly, else in
/// bytes: for a cap, what [`parse_size`] reads back as the same size.
pub fn format_size(bytes: u64) -> String {
    UNITS
        .iter()
        .rev()
        .find_map(|&(unit, power)| {
            let size = 1024u64.pow(power);
            let exact = bytes >= size && bytes.is_multiple_of(size);
            exact.then(|| format!("{}{unit}", bytes / size))
        })
        .unwrap_or_else(|| bytes.to_string())
}

/// `bytes` to one decimal in `M`, or in `G` from 1 GiB: for a reading, such
/// as the memory a group uses, which is rarely an exact size.
pub fn format_reading(bytes: u64) -> String {
    const MIB: f64 = (1u64 << 20) as f64;
    const GIB: f64 = (1u64 << 30) as f64;
    let bytes = bytes as f64;
    if bytes >= GIB {
        format!("{:.1}G", bytes / GIB)
    } else {
        format!("{:.1}M", bytes / MIB)
    }
}

/// FNV-1a, 64-bit (Fowler, Noll and Vo; the offset basis and prime are the
/// published 64-bit ones): stable across builds and platforms, unlike `std`'s
/// hashers, so every `gatr` names a state directory's group the same.
#[cfg(any(target_os = "linux", windows, test))]
fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    bytes.iter().fold(OFFSET_BASIS, |hash, &b| {
        (hash ^ u64::from(b)).wrapping_mul(PRIME)
    })
}

/// The id of the state directory's memory group: the [`fnv1a64`] hash of its
/// canonical path (as given when it cannot be resolved), in hex.
#[cfg(any(target_os = "linux", windows, test))]
fn group_id(paths: &Paths) -> String {
    let dir = fs::canonicalize(&paths.dir).unwrap_or_else(|_| paths.dir.clone());
    format!("{:016x}", fnv1a64(dir.as_os_str().as_encoded_bytes()))
}

/// The group's name, as the job's log line and `limit memory` name it.
#[cfg(target_os = "linux")]
fn group_name(paths: &Paths) -> String {
    group::slice_name(&group_id(paths))
}

#[cfg(windows)]
fn group_name(paths: &Paths) -> String {
    format!(r"Local\gatr-memory-{}", group_id(paths))
}

/// What a job's join of the memory group found, kept for as long as it runs.
pub struct Membership {
    /// For the job's entry: `None` without a cap, else whether it applies.
    pub capped: Option<bool>,
    /// The group, to look at once the command exits.
    #[cfg(target_os = "linux")]
    group: Option<group::Joined>,
    /// The group's job object, whose name lasts while a handle is open: its
    /// handle is inheritable, so the command keeps it too.
    #[cfg(windows)]
    _group: Option<sys::MemoryGroup>,
}

impl Membership {
    fn uncapped() -> Membership {
        Membership {
            capped: None,
            #[cfg(target_os = "linux")]
            group: None,
            #[cfg(windows)]
            _group: None,
        }
    }

    fn not_applied() -> Membership {
        let mut membership = Membership::uncapped();
        membership.capped = Some(false);
        membership
    }

    /// Once the command has exited: say how many of the job's processes
    /// were killed for memory meanwhile, and under what cap (Linux; the other
    /// systems have nothing to say).
    pub fn report_exit(&self) {
        #[cfg(target_os = "linux")]
        if let Some(group) = &self.group
            && let Some(line) = group.report()
        {
            log!("{line}");
        }
    }
}

/// Put this process in the memory group when a cap is set, so that the
/// command it starts next is in it too, and say how that went. Logs its lines
/// once it holds no lock.
pub fn join(paths: &Paths, id: &str) -> Membership {
    let (cap, warning) = read_cap_quietly(paths);
    if let Some(warning) = warning {
        log!("{warning}");
        log!("memory cap: does not apply to this job (the cap cannot be read)");
        return Membership::not_applied();
    }
    if cap.is_none() {
        return Membership::uncapped();
    }
    let mut said = Vec::new();
    let joined = with_memory_mutex(paths, || Ok(join_locked(paths, id, &mut said)));
    let membership = joined.unwrap_or_else(|err| {
        said.push(format!(
            "memory cap: does not apply to this job (cannot take {}: {err})",
            paths.memory_mutex.display()
        ));
        Membership::not_applied()
    });
    for line in said {
        log!("{line}");
    }
    membership
}

/// [`join`], holding the `memory.lock` mutex: read the cap again, apply it to
/// the group, and join it.
#[cfg(target_os = "linux")]
fn join_locked(paths: &Paths, id: &str, said: &mut Vec<String>) -> Membership {
    let (cap, warning) = read_cap_quietly(paths);
    said.extend(warning);
    // Lifted since the first look: no cap, then.
    let Some(cap) = cap else {
        return Membership::uncapped();
    };
    let slice = group_name(paths);
    match group::join(&slice, cap, id) {
        Ok((joined, lines)) => {
            said.extend(lines);
            Membership {
                capped: Some(true),
                group: Some(joined),
            }
        }
        Err(why) => {
            said.push(format!("memory cap: does not apply to this job ({why})"));
            Membership::not_applied()
        }
    }
}

#[cfg(windows)]
fn join_locked(paths: &Paths, _id: &str, said: &mut Vec<String>) -> Membership {
    let (cap, warning) = read_cap_quietly(paths);
    said.extend(warning);
    let Some(cap) = cap else {
        return Membership::uncapped();
    };
    let name = group_name(paths);
    let joined = join_job_object(&name, cap)
        .unwrap_or_else(|err| Err(format!("cannot join job object {name}: {err}")));
    match joined {
        Ok(group) => {
            said.push(format!(
                "memory cap: {} of committed memory for all jobs together, in job object \
                 {name}: an allocation past it fails",
                format_size(cap)
            ));
            Membership {
                capped: Some(true),
                _group: Some(group),
            }
        }
        Err(why) => {
            said.push(format!("memory cap: does not apply to this job ({why})"));
            Membership::not_applied()
        }
    }
}

/// Hold job object `name` to `cap` and join it, unless this process is in it
/// already: the group, or why the cap does not apply.
#[cfg(windows)]
fn join_job_object(name: &str, cap: u64) -> io::Result<Result<sys::MemoryGroup, String>> {
    // A job started from inside a job in the group is in it already.
    if sys::in_job_object(name)? {
        let group = sys::MemoryGroup::open_or_create(name)?;
        group.set_limit(Some(cap))?;
        return Ok(Ok(group));
    }
    if sys::in_any_job_object()? {
        return Ok(Err(format!(
            "this process runs in a job object already (a terminal, an IDE, a harness or \
             a CI runner may run it in one): joining {name} from there would put every \
             job under that job object"
        )));
    }
    let group = sys::MemoryGroup::open_or_create(name)?;
    group.set_limit(Some(cap))?;
    group.join()?;
    Ok(Ok(group))
}

#[cfg(target_os = "macos")]
fn join_locked(_paths: &Paths, _id: &str, said: &mut Vec<String>) -> Membership {
    said.push(
        "memory cap: does not apply to this job (macOS has no memory limit for a group \
         of processes)"
            .to_owned(),
    );
    Membership::not_applied()
}

/// Apply the cap the file holds now to the jobs' group, for `gatr limit
/// memory`, under the `memory.lock` mutex: returns what to log.
pub fn apply(paths: &Paths) -> String {
    let applied = with_memory_mutex(paths, || {
        let (cap, warning) = read_cap_quietly(paths);
        let line = apply_locked(paths, cap);
        Ok(match warning {
            Some(warning) => format!("{warning}; {line}"),
            None => line,
        })
    });
    applied.unwrap_or_else(|err| {
        format!(
            "cannot take {} ({err}): the running jobs' memory group is left as it was",
            paths.memory_mutex.display()
        )
    })
}

#[cfg(target_os = "linux")]
fn apply_locked(paths: &Paths, cap: Option<u64>) -> String {
    let slice = group_name(paths);
    let Some(cap) = cap else {
        return match group::lift(&slice) {
            Ok(true) => format!("the jobs' memory group, systemd slice {slice}, is stopped"),
            Ok(false) => format!(
                "the jobs' memory group, systemd slice {slice}, has no cap now; jobs still \
                 run in it, and `gatr clean` stops it once they have ended"
            ),
            Err(err) => format!("cannot lift the cap from systemd slice {slice} ({err})"),
        };
    };
    if let Err(err) = group::set_limit(&slice, cap) {
        return format!(
            "cannot set the cap on systemd slice {slice} ({err}): the running jobs keep \
             the cap they had, and each job that starts says whether the cap applies to it"
        );
    }
    match group::limit_in_force(&slice) {
        Ok(Some(limit)) if limit <= cap => format!(
            "the jobs' memory group, systemd slice {slice}, now holds them to {}",
            format_size(cap)
        ),
        Ok(_) => format!(
            "set the cap on systemd slice {slice}, but the slice's memory limit is not in \
             force: the user manager may not have the memory controller"
        ),
        Err(None) => format!(
            "set the cap on systemd slice {slice}; no job runs in it now, and the jobs that \
             start from now on say whether it applies to them"
        ),
        Err(Some(err)) => format!(
            "set the cap on systemd slice {slice}, but cannot read the limit in force: {err}"
        ),
    }
}

#[cfg(windows)]
fn apply_locked(paths: &Paths, cap: Option<u64>) -> String {
    let name = group_name(paths);
    let changed =
        sys::MemoryGroup::open(&name).and_then(|group| group.map(|g| g.set_limit(cap)).transpose());
    match (changed, cap) {
        (Ok(Some(())), Some(cap)) => format!(
            "the jobs' memory group, job object {name}, now holds them to {} of committed \
             memory",
            format_size(cap)
        ),
        (Ok(Some(())), None) => {
            format!("the jobs' memory group, job object {name}, has no cap now")
        }
        (Ok(None), Some(_)) => format!(
            "no job runs in the jobs' memory group, job object {name}: the cap applies to \
             the jobs that start from now on"
        ),
        (Ok(None), None) => format!("no job runs in the jobs' memory group, job object {name}"),
        (Err(err), _) => format!(
            "cannot change job object {name} ({err}): the running jobs keep the cap they had"
        ),
    }
}

#[cfg(target_os = "macos")]
fn apply_locked(_paths: &Paths, cap: Option<u64>) -> String {
    match cap {
        Some(_) => "macOS has no memory limit for a group of processes: \
                    every job will say the cap does not apply"
            .to_owned(),
        None => "macOS has no memory limit for a group of processes".to_owned(),
    }
}

/// The memory the jobs' group uses now, where the system can say: on Linux
/// the slice's `memory.current`, tmpfs pages its jobs left behind included.
/// `None` elsewhere, or when no job runs in it.
#[cfg(target_os = "linux")]
pub fn in_use(paths: &Paths) -> Option<u64> {
    group::usage(&group_name(paths))
}

#[cfg(not(target_os = "linux"))]
pub fn in_use(_paths: &Paths) -> Option<u64> {
    None
}

/// For `gatr clean`: with no cap set, stop the jobs' slice once no job is in
/// it (Linux), as `limit memory off` does when it finds none. Returns the
/// slice's name when it stopped it. Asks the user manager, and takes the
/// `memory.lock` mutex, only when no cap is set and the slice's cgroup is
/// there (see `group::present`), and looks at both again holding it. Nothing
/// to do elsewhere.
#[cfg(target_os = "linux")]
pub fn clean(paths: &Paths) -> io::Result<Option<String>> {
    let slice = group_name(paths);
    let stray = || read_cap_quietly(paths).0.is_none() && group::present(&slice);
    if !stray() {
        return Ok(None);
    }
    with_memory_mutex(paths, || {
        if !stray() {
            return Ok(None);
        }
        Ok(group::lift(&slice)?.then(|| slice.clone()))
    })
}

#[cfg(not(target_os = "linux"))]
pub fn clean(_paths: &Paths) -> io::Result<Option<String>> {
    Ok(None)
}

/// Say, when a cap is set, that work run inside measurement `id` is not under
/// it (see the module doc).
pub fn note_inside_measurement(paths: &Paths, id: &str) {
    if read_cap_quietly(paths).0.is_some() {
        log!(
            "memory cap: does not apply (this runs inside measurement {id}, \
             which is the only work then)"
        );
    }
}

/// The systemd user slice and scopes that make the group on Linux.
#[cfg(target_os = "linux")]
mod group {
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::thread;
    use std::time::{Duration, Instant};

    use super::format_size;

    /// Where the cgroup v2 hierarchy is mounted, alone (not hybrid).
    const CGROUP_ROOT: &str = "/sys/fs/cgroup";

    /// How long a `systemctl`, `busctl` or `loginctl` call may take before
    /// it is killed and counted as failed: a user bus that does not answer
    /// must not hold a job, or the `memory.lock` mutex, for long.
    const COMMAND_TIMEOUT: Duration = Duration::from_secs(10);

    /// How long a job waits for the user manager to move it into its scope:
    /// `StartTransientUnit` returns once the move is queued, not done.
    const JOIN_TIMEOUT: Duration = Duration::from_secs(10);

    /// How often a wait above looks.
    const POLL: Duration = Duration::from_millis(10);

    /// The slice of group `id`. An `_`, not a `-`, which systemd would read
    /// as a parent slice (`gatr.slice`) left loaded after this one stops.
    pub fn slice_name(id: &str) -> String {
        format!("gatr_{id}.slice")
    }

    /// Job `id`'s scope.
    fn scope_name(id: &str) -> String {
        format!("gatr-job-{id}.scope")
    }

    /// Run `program ARGS`, returning what it wrote to stdout, or an error
    /// naming why when it does not succeed within [`COMMAND_TIMEOUT`]: what
    /// it wrote to stderr, else its exit status.
    fn run(program: &str, args: &[&str]) -> io::Result<String> {
        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| io::Error::new(err.kind(), format!("cannot run {program}: {err}")))?;
        let end = Instant::now() + COMMAND_TIMEOUT;
        loop {
            if child.try_wait()?.is_some() {
                break;
            }
            if Instant::now() > end {
                let _ = child.kill();
                let _ = child.wait();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{program} did not answer within {COMMAND_TIMEOUT:?}"),
                ));
            }
            thread::sleep(POLL);
        }
        // Read once it has exited: what these print fits a pipe's buffer.
        let out = child.wait_with_output()?;
        if out.status.success() {
            return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
        }
        let stderr = String::from_utf8_lossy(&out.stderr);
        let why = stderr.trim();
        Err(io::Error::other(if why.is_empty() {
            format!("{program} exited with {}", out.status)
        } else {
            format!("{program}: {}", why.replace('\n', "; "))
        }))
    }

    /// Hold `slice` to `cap` bytes of memory and none of swap, for the jobs
    /// in it now and from now on. `--runtime`: nothing is written outside
    /// `$XDG_RUNTIME_DIR`, and each job applies the cap again as it joins, so
    /// a reboot loses nothing.
    pub fn set_limit(slice: &str, cap: u64) -> io::Result<()> {
        run(
            "systemctl",
            &[
                "--user",
                "set-property",
                "--runtime",
                slice,
                &format!("MemoryMax={cap}"),
                "MemorySwapMax=0",
            ],
        )
        .map(drop)
    }

    /// Drop every limit gatr set on `slice`, and stop it when no process is
    /// in it, since systemd keeps an empty slice loaded: whether it stopped
    /// it. Called holding the `memory.lock` mutex, which every join takes
    /// too, so no job joins between the look and the stop.
    pub fn lift(slice: &str) -> io::Result<bool> {
        run("systemctl", &["--user", "revert", slice])?;
        let Some(dir) = control_group(slice)? else {
            return Ok(false);
        };
        let events = fs::read_to_string(dir.join("cgroup.events"))?;
        if !events.lines().any(|line| line == "populated 0") {
            return Ok(false);
        }
        run("systemctl", &["--user", "stop", slice])?;
        Ok(true)
    }

    /// Where the user manager puts `slice`'s cgroup in the usual layout,
    /// under `user@UID.service`: read without asking it, so that a user bus
    /// that does not answer holds nothing up. A manager whose subtree is
    /// elsewhere has no slice found here.
    fn manager_dir(slice: &str) -> PathBuf {
        let uid = rustix::process::getuid().as_raw();
        cgroup_dir(&format!(
            "/user.slice/user-{uid}.slice/user@{uid}.service/{slice}"
        ))
    }

    /// Whether `slice` is running, by its cgroup ([`manager_dir`]).
    pub fn present(slice: &str) -> bool {
        manager_dir(slice).is_dir()
    }

    /// The directory of `slice`'s cgroup, `None` while it is not running.
    fn control_group(slice: &str) -> io::Result<Option<PathBuf>> {
        let cgroup = run(
            "systemctl",
            &[
                "--user",
                "show",
                "--value",
                "--property=ControlGroup",
                slice,
            ],
        )?;
        let cgroup = cgroup.trim();
        Ok((!cgroup.is_empty()).then(|| cgroup_dir(cgroup)))
    }

    /// The memory limit in force on `slice` (`None` for none): `Err(None)`
    /// while the slice is not running.
    pub fn limit_in_force(slice: &str) -> Result<Option<u64>, Option<io::Error>> {
        let dir = control_group(slice).map_err(Some)?.ok_or(None)?;
        limit_of(&dir).map_err(Some)
    }

    /// The memory `slice` uses now, `None` when it is not running or cannot
    /// be read: from its cgroup ([`manager_dir`]), so `status` never waits
    /// on the user manager.
    pub fn usage(slice: &str) -> Option<u64> {
        let text = fs::read_to_string(manager_dir(slice).join("memory.current")).ok()?;
        text.trim().parse().ok()
    }

    /// Ask the user manager to move this process into a new scope `scope`
    /// in `slice`. `OOMPolicy=continue`: a process of the job killed for
    /// memory does not stop the scope, and with it `gatr` and the rest of the
    /// job. A manager older than that property for scopes (systemd 253)
    /// refuses it; it never stops a scope then, and is asked again without.
    fn start_scope(slice: &str, scope: &str) -> io::Result<()> {
        let pid = std::process::id().to_string();
        let call = |oom_policy: bool| {
            let mut args = vec![
                "--user",
                "call",
                "org.freedesktop.systemd1",
                "/org/freedesktop/systemd1",
                "org.freedesktop.systemd1.Manager",
                "StartTransientUnit",
                "ssa(sv)a(sa(sv))",
                scope,
                "fail",
                if oom_policy { "4" } else { "3" },
                "PIDs",
                "au",
                "1",
                &pid,
                "Slice",
                "s",
                slice,
                "CollectMode",
                "s",
                "inactive-or-failed",
            ];
            if oom_policy {
                args.extend(["OOMPolicy", "s", "continue"]);
            }
            // No auxiliary units.
            args.push("0");
            run("busctl", &args).map(drop)
        };
        call(true).or_else(|err| {
            if err.to_string().contains("OOMPolicy") {
                call(false)
            } else {
                Err(err)
            }
        })
    }

    /// Whether the cgroup v2 hierarchy is mounted alone, with the memory
    /// controller: on a v1 or hybrid system a slice's `MemoryMax` is not
    /// what this module reads, so nothing is moved there.
    fn unified() -> Result<(), String> {
        let path = Path::new(CGROUP_ROOT).join("cgroup.controllers");
        match fs::read_to_string(&path) {
            Ok(c) if c.split_whitespace().any(|c| c == "memory") => Ok(()),
            Ok(_) => Err("the cgroup v2 hierarchy has no memory controller".to_owned()),
            Err(_) => Err(format!(
                "no cgroup v2 hierarchy at {CGROUP_ROOT} alone (cgroup v1, or hybrid)"
            )),
        }
    }

    /// This process's cgroup, as `/proc/self/cgroup` names it on the v2
    /// hierarchy (`0::/...`).
    fn own_cgroup() -> io::Result<String> {
        let text = fs::read_to_string("/proc/self/cgroup")?;
        text.lines()
            .find_map(|line| line.strip_prefix("0::"))
            .map(str::to_owned)
            .ok_or_else(|| io::Error::other("this process is not on a cgroup v2 hierarchy"))
    }

    /// Where a process in cgroup `path` runs, for user `uid`'s manager to
    /// move it from.
    #[derive(Debug, PartialEq, Eq)]
    pub enum Origin {
        /// Under the user manager already (a terminal it started, a user
        /// service).
        Manager,
        /// In one of the user's login sessions (a TTY, SSH, a desktop
        /// session's own scope).
        Session,
    }

    /// Where cgroup `path` is for user `uid`: under its manager, in one of
    /// its sessions, or elsewhere (a system service, a container), whence
    /// the manager cannot move a process, and why.
    pub fn origin(path: &str, uid: u32) -> Result<Origin, String> {
        let user = format!("/user.slice/user-{uid}.slice/");
        let rest = path.strip_prefix(&user);
        let first = rest.and_then(|rest| rest.split('/').next());
        match first {
            Some(f) if f == format!("user@{uid}.service") => Ok(Origin::Manager),
            Some(f) if f.starts_with("session-") && f.ends_with(".scope") => Ok(Origin::Session),
            _ => Err(format!(
                "this process is in cgroup {path}, outside this user's login sessions and \
                 user manager (a system service, or a container), so the user manager \
                 cannot move it"
            )),
        }
    }

    /// The directory of cgroup `path` (as [`own_cgroup`] names one).
    fn cgroup_dir(path: &str) -> PathBuf {
        Path::new(CGROUP_ROOT).join(path.trim_start_matches('/'))
    }

    /// The part of cgroup `path` up to and including `slice`, if it is in it.
    pub fn within(path: &str, slice: &str) -> Option<String> {
        let at = path.split('/').position(|part| part == slice)?;
        Some(path.split('/').take(at + 1).collect::<Vec<_>>().join("/"))
    }

    /// A cgroup's `memory.max`: `None` for no limit (`max`).
    fn limit_of(dir: &Path) -> io::Result<Option<u64>> {
        let text = fs::read_to_string(dir.join("memory.max"))?;
        match text.trim() {
            "max" => Ok(None),
            n => n
                .parse()
                .map(Some)
                .map_err(|_| io::Error::other(format!("unexpected memory.max {n:?}"))),
        }
    }

    /// The `oom_kill` count of a cgroup's `memory.events`: the processes in
    /// it, or below it, the kernel killed for lack of memory.
    pub fn oom_kills(events: &str) -> Option<u64> {
        events
            .lines()
            .find_map(|line| line.strip_prefix("oom_kill "))
            .and_then(|n| n.trim().parse().ok())
    }

    /// Whether user `uid` lingers: its manager keeps running once its last
    /// session ends. `None` when `loginctl` cannot say.
    fn lingers(uid: u32) -> Option<bool> {
        let uid = uid.to_string();
        let out = run(
            "loginctl",
            &["show-user", &uid, "--property=Linger", "--value"],
        )
        .ok()?;
        parse_linger(&out)
    }

    /// `loginctl`'s `Linger` value: `yes` or `no`, else `None`.
    pub fn parse_linger(value: &str) -> Option<bool> {
        match value.trim() {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }

    /// A job's place in the group.
    pub struct Joined {
        /// The cgroup this process is in: its own scope, or the one of the
        /// job it was started from.
        dir: PathBuf,
        /// Whether `dir` is this job's own scope, whose kills are its own.
        own: bool,
        /// The slice's cgroup.
        slice: PathBuf,
        /// [`oom_kills`] in `dir` as it joined.
        kills_at_start: u64,
    }

    impl Joined {
        /// The kills in its cgroup since it joined, under the slice's limit
        /// now: what to log, if any happened.
        pub fn report(&self) -> Option<String> {
            let kills = fs::read_to_string(self.dir.join("memory.events"))
                .ok()
                .and_then(|events| oom_kills(&events))?
                .saturating_sub(self.kills_at_start);
            if kills == 0 {
                return None;
            }
            let cap = match limit_of(&self.slice) {
                Ok(Some(cap)) => format_size(cap),
                Ok(None) => "lifted since".to_owned(),
                Err(err) => format!("unknown ({err})"),
            };
            let whose = if self.own {
                "of this job were"
            } else {
                "were, in the scope this job shares with the job it was started from,"
            };
            Some(format!(
                "memory cap: {kills} process(es) {whose} killed for lack of memory while \
                 the jobs together were held to the memory cap (now {cap}; \
                 `gatr limit memory`)"
            ))
        }
    }

    /// Hold `slice` to `cap` and join it in a scope of job `id`'s own, unless
    /// this process is in it already. Returns its place and the lines saying
    /// so, or why the cap does not apply.
    pub fn join(slice: &str, cap: u64, id: &str) -> Result<(Joined, Vec<String>), String> {
        unified()?;
        let before = own_cgroup().map_err(|err| err.to_string())?;
        let nested = within(&before, slice).is_some();
        let uid = rustix::process::getuid().as_raw();
        let origin = if nested {
            Origin::Manager
        } else {
            origin(&before, uid)?
        };
        set_limit(slice, cap).map_err(|err| format!("cannot set the slice's limit: {err}"))?;
        let path = if nested {
            before
        } else {
            let scope = scope_name(id);
            match start_scope(slice, &scope) {
                Ok(()) => wait_for_move(&scope)?,
                // Killed at its timeout, the call may still have queued the
                // move: wait for it as usual, and say what happened.
                Err(err) if err.kind() == io::ErrorKind::TimedOut => wait_for_move(&scope)
                    .map_err(|why| format!("cannot start scope {scope}: {err}; {why}"))?,
                Err(err) => return Err(format!("cannot start scope {scope}: {err}")),
            }
        };
        let slice_path = within(&path, slice)
            .ok_or_else(|| format!("this process is in {path}, outside the slice {slice}"))?;
        let slice_dir = cgroup_dir(&slice_path);
        // The limit is only in force where the user manager has the memory
        // controller: without it the slice has no `memory.max` at all.
        match limit_of(&slice_dir) {
            Ok(Some(limit)) if limit <= cap => {}
            Ok(_) => {
                return Err(format!(
                    "systemd slice {slice} did not take the cap as its memory limit"
                ));
            }
            Err(err) => {
                return Err(format!(
                    "systemd slice {slice} has no memory limit ({err}): the user manager \
                     may not have the memory controller"
                ));
            }
        }
        let swap = match fs::read_to_string(slice_dir.join("memory.swap.max")) {
            Ok(max) if max.trim() == "0" => "",
            Ok(_) => "; swap is not held to 0, so jobs past the cap swap rather than end",
            Err(_) => "; this kernel does not account swap, so jobs past the cap may swap",
        };
        let dir = cgroup_dir(&path);
        let kills_at_start = fs::read_to_string(dir.join("memory.events"))
            .ok()
            .and_then(|events| oom_kills(&events))
            .unwrap_or(0);
        let mut lines = vec![format!(
            "memory cap: {} for all jobs together, in systemd slice {slice}{swap}",
            format_size(cap)
        )];
        if origin == Origin::Session && lingers(uid) == Some(false) {
            lines.push(
                "memory cap: WARNING: this job now runs under the user manager, which \
                 ends it when this user's last session ends (linger is off: \
                 `loginctl enable-linger`)"
                    .to_owned(),
            );
        }
        Ok((
            Joined {
                dir,
                own: !nested,
                slice: slice_dir,
                kills_at_start,
            },
            lines,
        ))
    }

    /// Wait until this process is in `scope`, and return its cgroup.
    fn wait_for_move(scope: &str) -> Result<String, String> {
        let end = Instant::now() + JOIN_TIMEOUT;
        loop {
            let path = own_cgroup().map_err(|err| err.to_string())?;
            if path.rsplit('/').next() == Some(scope) {
                return Ok(path);
            }
            if Instant::now() > end {
                return Err(format!(
                    "the user manager did not move this process into {scope} within \
                     {JOIN_TIMEOUT:?}; it is in {path}"
                ));
            }
            thread::sleep(POLL);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_parse_with_a_unit_in_powers_of_1024() {
        for (s, want) in [
            ("1K", Some(1024)),
            ("1k", Some(1024)),
            ("512M", Some(512 * 1024 * 1024)),
            ("16G", Some(16 * 1024 * 1024 * 1024)),
            ("16g", Some(17_179_869_184)),
            ("2T", Some(2_199_023_255_552)),
            ("16777215T", Some(16_777_215 * (1u64 << 40))),
            ("0G", Some(0)),
            // Past what a u64 holds.
            ("16777216T", None),
            // A unit is required.
            ("1", None),
            ("67108864", None),
            ("", None),
            ("G", None),
            ("-1G", None),
            ("+1G", None),
            ("1.5G", None),
            ("1 G", None),
            ("1GB", None),
            ("1GiB", None),
            ("1P", None),
            ("off", None),
            ("１G", None),
            ("1Ｇ", None),
        ] {
            assert_eq!(parse_size(s), want, "{s:?}");
        }
    }

    #[test]
    fn caps_format_in_the_largest_exact_unit_and_read_back() {
        for (bytes, want) in [
            (1024, "1K"),
            (512 * 1024 * 1024, "512M"),
            (1024 * 1024 * 1024, "1G"),
            (3 * (1u64 << 40), "3T"),
            (MIN_CAP, "64M"),
        ] {
            assert_eq!(format_size(bytes), want, "{bytes}");
            assert_eq!(parse_size(want), Some(bytes), "{want}");
        }
        // Not a whole unit: in bytes.
        assert_eq!(format_size(1536), "1536");
        assert_eq!(format_size(u64::MAX), "18446744073709551615");
    }

    #[test]
    fn readings_format_to_one_decimal() {
        assert_eq!(format_reading(0), "0.0M");
        assert_eq!(format_reading(12_900_000), "12.3M");
        assert_eq!(format_reading(1 << 30), "1.0G");
        assert_eq!(format_reading(3 << 29), "1.5G");
    }

    #[test]
    fn cap_files_hold_a_cap_of_at_least_the_minimum_on_one_line() {
        for (bytes, want) in [
            (&b"67108864\n"[..], Some(MIN_CAP)),
            (b"17179869184", Some(16 << 30)),
            (b"67108864\r\n", Some(MIN_CAP)),
            (b"67108863\n", None),
            (b"16\n", None),
            (b"0\n", None),
            (b"", None),
            (b"64M\n", None),
            (b"-1\n", None),
            (b"67108864 \n", None),
            (b"67108864\n\n", None),
            (b"18446744073709551616\n", None),
        ] {
            assert_eq!(parse_cap_file(bytes), want, "{bytes:?}");
        }
    }

    #[test]
    fn fnv1a64_matches_the_published_test_vectors() {
        // From the FNV reference test suite (draft-eastlake-fnv).
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    #[cfg_attr(
        miri,
        ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
    )]
    fn the_cap_file_reads_writes_and_is_no_cap_when_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        assert_eq!(read_cap_quietly(&paths), (None, None), "no file is no cap");
        write_cap(&paths, None).unwrap();
        assert!(!paths.dir.exists(), "removing no cap created the state");
        write_cap(&paths, Some(MIN_CAP)).unwrap();
        assert_eq!(fs::read(&paths.memory).unwrap(), b"67108864\n");
        assert_eq!(read_cap_quietly(&paths), (Some(MIN_CAP), None));
        fs::write(&paths.memory, "64M\n").unwrap();
        let (cap, warning) = read_cap_quietly(&paths);
        assert_eq!(cap, None);
        assert!(warning.unwrap().contains("unexpected memory cap file"));
        write_cap(&paths, None).unwrap();
        assert!(!paths.memory.exists());
        assert_eq!(read_cap_quietly(&paths), (None, None));
        // A directory in its place cannot be read, and says so.
        fs::create_dir(&paths.memory).unwrap();
        let (cap, warning) = read_cap_quietly(&paths);
        assert_eq!(cap, None);
        assert!(warning.unwrap().contains("cannot read"));
    }

    #[test]
    fn group_ids_differ_by_state_directory_and_are_stable() {
        let a = Paths::at("/nonexistent/gatr-a".into());
        let b = Paths::at("/nonexistent/gatr-b".into());
        assert_eq!(group_id(&a), group_id(&a));
        assert_ne!(group_id(&a), group_id(&b));
        assert_eq!(group_id(&a).len(), 16);
        assert_eq!(
            group_id(&a),
            format!("{:016x}", fnv1a64(b"/nonexistent/gatr-a"))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_cgroup_is_in_the_slice_by_a_whole_component() {
        let slice = "gatr_0123.slice";
        let manager = "/user.slice/user-1000.slice/user@1000.service";
        let path = format!("{manager}/gatr_0123.slice/gatr-job-x.scope");
        assert_eq!(
            group::within(&path, slice),
            Some(format!("{manager}/gatr_0123.slice"))
        );
        assert_eq!(group::within("/user.slice/session-3.scope", slice), None);
        assert_eq!(group::within("/gatr_0123.slice.x/s.scope", slice), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_manager_moves_only_from_the_users_sessions_and_its_own_subtree() {
        use group::{Origin, origin};
        let user = "/user.slice/user-1000.slice";
        assert_eq!(
            origin(&format!("{user}/session-3.scope"), 1000),
            Ok(Origin::Session)
        );
        assert_eq!(
            origin(&format!("{user}/user@1000.service/app.slice/x.scope"), 1000),
            Ok(Origin::Manager)
        );
        for elsewhere in [
            "/system.slice/actions.runner.service",
            "/user.slice/user-1001.slice/session-3.scope",
            "/user.slice/user-1000.slice/user@1001.service/app.slice",
            "/user.slice/user-1000.slice/session-3.scopex",
            "/",
        ] {
            assert!(origin(elsewhere, 1000).is_err(), "{elsewhere}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linger_reads_yes_or_no() {
        assert_eq!(group::parse_linger("yes\n"), Some(true));
        assert_eq!(group::parse_linger("no\n"), Some(false));
        for other in ["", "\n", "Yes", "1", "no no", "yes\nno\n"] {
            assert_eq!(group::parse_linger(other), None, "{other:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn oom_kills_are_read_from_memory_events() {
        let events = "low 0\nhigh 0\nmax 3\noom 1\noom_kill 2\noom_group_kill 0\n";
        assert_eq!(group::oom_kills(events), Some(2));
        assert_eq!(group::oom_kills("low 0\n"), None);
    }
}
