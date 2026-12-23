//! The lock protocol end to end: the built `gatr` against a temporary state
//! directory with a short `GATR_POLL`. The commands it wraps are this test
//! binary itself, re-run as [`helper`] in a role named by environment
//! variables, so the suite needs no shell and runs unchanged on Windows.
//!
//! Ported from the dotfiles' `.github/scripts/test-agent-lock.sh`, case by
//! case (`case_X` there):
//!
//! | bash case                          | here                                                  |
//! | ---------------------------------- | ----------------------------------------------------- |
//! | jobs_run_together                  | `jobs_run_together`                                   |
//! | job_waits_for_perf                 | `job_waits_for_perf`                                  |
//! | perf_waits_for_job                 | `perf_waits_for_job`                                  |
//! | perf_excludes_perf                 | `perf_excludes_perf`                                  |
//! | killed_job_is_cleaned              | `killed_wrapper_leaves_the_job_to_its_command` (1)    |
//! | host_is_display_only               | `liveness_is_the_lock_not_the_pid` (2)                |
//! | live_job_past_expiry_is_kept       | `liveness_is_the_lock_not_the_pid` (2, 3)             |
//! | pid_reuse_reads_dead               | `liveness_is_the_lock_not_the_pid` (2)                |
//! | unknown_liveness_is_alive          | `liveness_is_the_lock_not_the_pid` (2)                |
//! | lost_lock_is_reported              | `lapsed_measurement_is_bypassed_and_lost` (4)         |
//! | drain_outlasts_expiry              | `expiry_counts_from_the_end_of_the_drain` (4)         |
//! | lost_during_drain                  | `lost_during_drain`, `lapsed_drain_measures_nothing`  |
//! | killed_perf_is_removed             | `killed_perf_frees_its_lock_at_once` (1)              |
//! | perf_acquire_killed_mid_drain      | `perf_acquire_killed_mid_drain`                       |
//! | drain_limit                        | `drain_limit`                                         |
//! | perf_acquire_unprinted_id          | `perf_acquire_unprinted_id` (5)                       |
//! | exit_status_and_release            | `exit_status_and_release`                             |
//! | sigterm_releases                   | `sigterm_is_forwarded_and_releases` (Unix; 6)         |
//! | sigint_releases                    | `sigint_to_the_group_releases` (Unix)                 |
//! | nested_job_in_job                  | `nested_job_in_job`                                   |
//! | nested_job_in_perf                 | `nested_job_in_perf`                                  |
//! | perf_in_job_is_refused             | `perf_in_job_is_refused`                              |
//! | perf_extend_keeps_owner            | `perf_extend_keeps_owner` (4)                         |
//! | perf_extend_write_failure          | `perf_extend_write_failure`                           |
//! | fresh_state_dir                    | `fresh_state_dir`                                     |
//! | stale_mutex                        | none (7)                                              |
//! | clean_removes_old_tmp              | `clean_removes_old_tmp`                               |
//! | iso_times                          | `times_are_utc_iso8601` (8)                           |
//! | status_counts_stale                | `status_counts_stale`                                 |
//! | status_reads_well                  | `status_reads_well` (adds `--json`)                   |
//! | mode_*, low_compute_*              | phase 04                                              |
//!
//! 1. The entry of a killed `gatr job` is kept alive by its command: a
//!    measurement waits until the command ends, then runs. Once nothing holds
//!    it, the kernel frees it, and `clean` removes the files. A killed
//!    measurement's lock is freed at once.
//! 2. No pid liveness any more: an entry whose lock is held is kept whatever
//!    its pid, host or age say, and one whose lock is free is removed.
//! 3. Jobs have no expiry (`job --expires` is a usage error, in tests/cli.rs).
//! 4. Expiry no longer lets anyone take a lock: a measurement past its
//!    deadline is bypassed by jobs, and says LOST (exit 3) when it notices.
//! 5. The unprintable stdout is a pipe whose reader was closed before
//!    `perf-acquire` started, on every OS, rather than `/dev/full` or a closed
//!    descriptor.
//! 6. SIGTERM is now passed on to the command, so the job ends at once
//!    (status 143) instead of waiting for its command.
//! 7. No `mkdir` mutex any more; the one mutex left (`perf.lock`) is a kernel
//!    lock, freed when its holder dies, which the killed-holder cases cover.
//! 8. Times are UTC (`...Z`), not local time with an offset; the date
//!    arithmetic has known-value unit tests in `src/time.rs`.
//!
//! New: `stopped_measurer_past_its_deadline_lets_jobs_through` (Unix),
//! `two_measurements_never_overlap_even_when_one_lapsed`,
//! `perf_release_waits_for_the_holder`, `lapsed_holder_lets_go`,
//! `perf_release_of_a_perf_is_refused`,
//! `perf_acquire_passes_options_that_look_like_options`,
//! `env_ids_are_honoured_only_when_live`, `missing_command_exits_127`,
//! `a_lock_outlives_its_taker_only_on_unix`,
//! `a_grandchild_keeps_the_job_while_it_holds_the_entry`,
//! `a_grandchild_that_closed_the_entry_does_not_keep_the_job` (Unix),
//! `nested_job_in_a_job_whose_wrapper_died`,
//! `carrying_a_job_id_is_not_being_in_the_job`,
//! `a_nested_job_after_closing_the_entry_registers` (Unix),
//! `perf_after_closing_the_entry_is_still_refused` (Unix).
//!
//! Phase 05: `an_orphan_of_a_killed_measurement_is_not_inside_the_next`,
//! `a_measurement_stopped_before_its_record_holds_jobs_until_its_deadline`,
//! `a_damaged_record_reads_as_held_owner_unknown`,
//! `damaged_job_records_never_panic`, `status_sanitises_what_it_prints`,
//! `clean_removes_unlocked_measurement_locks`,
//! `an_untried_measurement_lock_is_named_and_refused` (Unix).
//!
//! Phase 07, the fair queue: `a_waiting_job_goes_before_the_next_measurement`
//! (the starvation repro), `measurements_go_in_arrival_order`,
//! `a_killed_waiters_ticket_holds_nobody_back`, `status_lists_the_queue`,
//! `perf_extend_is_refused_while_a_job_waits`,
//! `a_stalled_queued_job_holds_nobody_back`,
//! `a_stalled_measurement_ahead_holds_nobody_back` (Unix).
//!
//! Phase 08, the job budget:
//! `over_budget_the_next_job_queues_and_starts_when_slots_free`,
//! `wide_and_narrow_jobs_keep_arrival_order`,
//! `a_job_wider_than_the_budget_runs_alone`,
//! `concurrent_admissions_never_exceed_the_budget`,
//! `parallelism_follows_the_budget_share`,
//! `limit_jobs_off_restores_dynamic_default`,
//! `a_measurement_lets_jobs_queued_before_it_have_their_slots`,
//! `jobs_queued_during_a_hold_go_before_the_next_measurement_under_a_budget`,
//! `a_nested_job_that_left_its_parent_waits_for_no_slots` (Unix),
//! `a_measurement_behind_jobs_that_cannot_start_gives_up_after_its_drain`,
//! `waiting_on_another_measurement_does_not_use_up_the_drain`, and
//! `a_waiting_job_goes_before_the_next_measurement` under a budget too.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gatr::exit;
use serde_json::Value;

/// Bounds a wait that should end.
const TIMEOUT: Duration = Duration::from_secs(30);
/// How long a negative check watches, once a positive sign (a waiting line
/// in a log) says the thing it watches has had its chance.
const QUIET: Duration = Duration::from_secs(2);
/// `GATR_POLL` for every run, in seconds.
const POLL: &str = "0.05";
const TICK: Duration = Duration::from_millis(20);

const ROLE: &str = "GATR_TEST_ROLE";
const DIR: &str = "GATR_TEST_M";
const NAME: &str = "GATR_TEST_NAME";
const BIN: &str = "GATR_TEST_BIN";
/// The arguments that make this test binary run [`helper`] alone.
const HELPER_ARGS: [&str; 4] = ["helper", "--exact", "--nocapture", "--quiet"];

/// Not a test: the command the other tests wrap, when `GATR_TEST_ROLE` says
/// which. Without it, it returns at once.
///
/// - `gate`: create `M/NAME.started`, wait for `M/NAME.go` (or `M/ALL.go`, or
///   `M` to be removed), exit with the number in `M/NAME.exit` (0 without
///   one).
/// - `count`: write to `M/NAME.count` how many jobs are registered.
/// - `nested`: `gate`, then run `gatr job -- <count NAME>`.
/// - `env`: write `GATR_JOB_ID` and `GATR_PERF_ID` to `M/NAME.env`.
/// - `spawn`: start `gate NAME-child`, and exit without waiting for it.
/// - `locker`: start `gate NAME-child` with `M/NAME.lock` as its standard
///   input, lock that file, then `gate`.
/// - `probe`: write what [`probe_values`] sees to `M/NAME.probe`.
/// - `probes`: the same to `M/NAME.0.probe`, then to `M/NAME.K.probe` each
///   time `M/NAME.K.ask` appears, until it may exit as `gate` does. With
///   `GATR_TEST_HOLD` set, it holds that file open meanwhile (see [`hold`]);
///   with `GATR_TEST_PIN` set (Linux), it first pins itself to that CPU.
/// - `crowd`: write its `GATR_TEST_SLOTS` to `M/crowd/NAME.slots`, and for
///   [`CROWD`] add up the slots of every such file, the most it saw written
///   to `M/NAME.seen` once it has removed its own.
#[test]
fn helper() {
    let Some(role) = env::var_os(ROLE) else {
        return;
    };
    let m = PathBuf::from(env::var_os(DIR).expect("GATR_TEST_M"));
    let name = env::var(NAME).expect("GATR_TEST_NAME");
    let code = match role.to_str() {
        Some("gate") => gate(&m, &name),
        Some("count") => {
            let n = count_locks(Path::new(&env::var_os("GATR_DIR").unwrap()));
            fs::write(m.join(format!("{name}.count")), n.to_string()).unwrap();
            0
        }
        Some("nested") => match gate(&m, &name) {
            0 => {
                let status = Command::new(env::var_os(BIN).unwrap())
                    .args(["job", "--what", "inner", "--"])
                    .arg(env::current_exe().unwrap())
                    .args(HELPER_ARGS)
                    .env(ROLE, "count")
                    .status()
                    .unwrap();
                status.code().unwrap_or(1)
            }
            code => code,
        },
        Some("env") => {
            let get = |k| env::var(k).unwrap_or_default();
            let text = format!("{}\n{}\n", get("GATR_JOB_ID"), get("GATR_PERF_ID"));
            fs::write(m.join(format!("{name}.env")), text).unwrap();
            0
        }
        Some("spawn") => {
            leave_running(gate_child(&name));
            0
        }
        Some("locker") => {
            let file = lock_file(&m.join(format!("{name}.lock")));
            // The child gets a copy of the handle, which this process closes
            // once it has spawned. Windows drops every lock a process holds
            // through a file object when it closes any handle to it, so the
            // lock is taken only after that close.
            let mut child = gate_child(&name)
                .stdin(file.try_clone().unwrap())
                .spawn()
                .unwrap();
            file.lock().unwrap();
            let code = gate(&m, &name);
            child.wait().unwrap();
            code
        }
        Some("probe") => {
            write_probe(&m.join(format!("{name}.probe")));
            0
        }
        Some("probes") => {
            let _held = env::var_os(HOLD).map(|path| hold(Path::new(&path)));
            #[cfg(target_os = "linux")]
            if let Some(cpu) = env::var_os(PIN) {
                pin_self(cpu.to_str().unwrap().parse().unwrap());
            }
            let mut k = 0;
            loop {
                write_probe(&m.join(format!("{name}.{k}.probe")));
                k += 1;
                let ask = m.join(format!("{name}.{k}.ask"));
                while !ask.exists() && !may_exit(&m, &name) {
                    thread::sleep(TICK);
                }
                if !ask.exists() {
                    break 0;
                }
            }
        }
        Some("crowd") => {
            crowd(&m, &name);
            0
        }
        other => panic!("unknown helper role {other:?}"),
    };
    std::process::exit(code);
}

/// A file the `probes` helper holds open.
const HOLD: &str = "GATR_TEST_HOLD";

/// A CPU the `probes` helper pins all its threads to (Linux).
#[cfg(target_os = "linux")]
const PIN: &str = "GATR_TEST_PIN";

/// Hold `path` open as someone outside a job would: opened anew, as `std`
/// opens files (close-on-exec), and on Linux also a copy without that flag,
/// as a shell's `exec 9<FILE` would leave for what it runs.
#[cfg(target_os = "linux")]
fn hold(path: &Path) -> Vec<File> {
    let file = File::open(path).unwrap();
    vec![File::from(rustix::io::dup(&file).unwrap()), file]
}

/// See the Linux version. macOS cannot tell a copy without close-on-exec
/// from a job's inherited one, so none is held there.
#[cfg(not(target_os = "linux"))]
fn hold(path: &Path) -> Vec<File> {
    vec![File::open(path).unwrap()]
}

/// Pin every thread of this process to `cpu`, as a program choosing its
/// own CPUs does.
#[cfg(target_os = "linux")]
fn pin_self(cpu: usize) {
    let mut set = rustix::thread::CpuSet::new();
    set.set(cpu);
    for entry in fs::read_dir("/proc/self/task").unwrap() {
        let tid: i32 = entry
            .unwrap()
            .file_name()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        rustix::thread::sched_setaffinity(rustix::process::Pid::from_raw(tid), &set).unwrap();
    }
}

/// Whether a helper waiting as `name` may exit: `M/NAME.go` or `M/ALL.go`
/// exists, or `M` is gone.
fn may_exit(m: &Path, name: &str) -> bool {
    m.join(format!("{name}.go")).exists() || m.join("ALL.go").exists() || !m.exists()
}

/// Write [`probe_values`] to `path` as `KEY=VALUE` lines, whole.
fn write_probe(path: &Path) {
    let text: String = probe_values()
        .iter()
        .map(|(k, v)| format!("{k}={v}\n"))
        .collect();
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text).unwrap();
    fs::rename(&tmp, path).unwrap();
}

/// What low compute mode changes, as this process sees it: the parallelism
/// variables (`unset` when not set), and its priority and CPUs as its OS can
/// tell them (see [`os_probe`]).
fn probe_values() -> BTreeMap<String, String> {
    let mut values: BTreeMap<String, String> = PARALLELISM
        .iter()
        .chain(["MAKEFLAGS"].iter())
        .map(|var| {
            let value = env::var(var).unwrap_or_else(|_| "unset".to_owned());
            ((*var).to_owned(), value)
        })
        .collect();
    values.extend(os_probe());
    values
}

/// The parallelism variables low compute mode caps.
const PARALLELISM: [&str; 5] = [
    "CARGO_BUILD_JOBS",
    "RUST_TEST_THREADS",
    "RAYON_NUM_THREADS",
    "GOMAXPROCS",
    "CMAKE_BUILD_PARALLEL_LEVEL",
];

/// Linux: `cpus` (`Cpus_allowed_list`), `nice` and `io` (the raw
/// `ioprio_get` value) of this thread.
#[cfg(target_os = "linux")]
fn os_probe() -> Vec<(String, String)> {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let cpus = status
        .lines()
        .find_map(|l| l.strip_prefix("Cpus_allowed_list:"))
        .unwrap()
        .trim()
        .to_owned();
    let nice = rustix::process::getpriority_process(None).unwrap();
    // SAFETY: ioprio_get takes two integers and touches no memory.
    let io = unsafe { libc::syscall(libc::SYS_ioprio_get, 1, 0) };
    assert!(io >= 0, "ioprio_get: {}", std::io::Error::last_os_error());
    vec![
        ("cpus".to_owned(), cpus),
        ("nice".to_owned(), nice.to_string()),
        ("io".to_owned(), io.to_string()),
    ]
}

/// macOS: `nice`, and `darwinbg`: the background band bits of this
/// process's `pbi_flags` (`PROC_FLAG_DARWINBG` 0x8000, set by itself or
/// inherited; `PROC_FLAG_EXT_DARWINBG` 0x10000, set by another process), in
/// hex, 0 outside the band. `getpriority(PRIO_DARWIN_PROCESS, 0)` would read
/// only the first.
#[cfg(target_os = "macos")]
fn os_probe() -> Vec<(String, String)> {
    let nice = rustix::process::getpriority_process(None).unwrap();
    // SAFETY: plain integers and arrays of them; all-zero is valid, and
    // PROC_PIDTBSDINFO writes exactly one proc_bsdinfo into the buffer of
    // that size.
    let info = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let got = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        );
        assert_eq!(
            got,
            size,
            "proc_pidinfo: {}",
            std::io::Error::last_os_error()
        );
        info
    };
    let bg = info.pbi_flags & (0x8000 | 0x10000);
    vec![
        ("nice".to_owned(), nice.to_string()),
        ("darwinbg".to_owned(), format!("{bg:#x}")),
    ]
}

/// Windows: `winprio`, the process's priority class, and `affinity`, its
/// affinity mask in hex.
#[cfg(windows)]
fn os_probe() -> Vec<(String, String)> {
    use windows_sys::Win32::System::Threading::{
        BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetPriorityClass, GetProcessAffinityMask,
        IDLE_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS,
    };
    // SAFETY: a pseudo-handle that needs no closing, and pointers to locals.
    let (class, process) = unsafe {
        let (mut process, mut system) = (0usize, 0usize);
        assert_ne!(
            GetProcessAffinityMask(GetCurrentProcess(), &mut process, &mut system),
            0
        );
        (GetPriorityClass(GetCurrentProcess()), process)
    };
    let class = match class {
        IDLE_PRIORITY_CLASS => "Idle".to_owned(),
        BELOW_NORMAL_PRIORITY_CLASS => "BelowNormal".to_owned(),
        NORMAL_PRIORITY_CLASS => "Normal".to_owned(),
        other => format!("{other:#x}"),
    };
    vec![
        ("winprio".to_owned(), class),
        ("affinity".to_owned(), format!("{process:#x}")),
    ]
}

/// This test binary as `gate NAME-child`, inheriting the rest of the
/// environment.
fn gate_child(name: &str) -> Command {
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.args(HELPER_ARGS)
        .env(ROLE, "gate")
        .env(NAME, format!("{name}-child"));
    cmd
}

/// Start `cmd` and leave it running when this helper exits next.
#[expect(
    clippy::zombie_processes,
    reason = "the helper exits at once, and its child is meant to outlive it"
)]
fn leave_running(mut cmd: Command) {
    cmd.spawn().unwrap();
}

/// Open (creating if missing) a file to lock.
fn lock_file(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .unwrap()
}

/// Whether another holder has `path` locked. A lock this takes to find out is
/// let go explicitly, as Windows frees a closed handle's lock only late.
fn lock_held(path: &Path) -> bool {
    let file = File::open(path).unwrap();
    match file.try_lock() {
        Ok(()) => {
            file.unlock().unwrap();
            false
        }
        Err(std::fs::TryLockError::WouldBlock) => true,
        Err(std::fs::TryLockError::Error(err)) => panic!("cannot try {}: {err}", path.display()),
    }
}

fn gate(m: &Path, name: &str) -> i32 {
    File::create(m.join(format!("{name}.started"))).unwrap();
    // A case that ended removes `M`, possibly before this saw `ALL.go`.
    while !may_exit(m, name) {
        thread::sleep(TICK);
    }
    fs::read_to_string(m.join(format!("{name}.exit")))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0)
}

/// Registered jobs: `jobs/*.lock`, not counting temporary files.
fn count_locks(state: &Path) -> usize {
    fs::read_dir(state.join("jobs")).map_or(0, |dir| {
        dir.filter_map(Result::ok)
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.ends_with(".lock") && !name.starts_with('.')
            })
            .count()
    })
}

#[cfg(unix)]
fn code(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().expect("a code or a signal"))
}

#[cfg(windows)]
fn code(status: ExitStatus) -> i32 {
    status.code().expect("an exit code")
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// One case's world: a temporary home and state directory, its marker
/// directory `M`, and the `gatr` processes it started.
struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    m: PathBuf,
    state: PathBuf,
    children: RefCell<Vec<(String, Child)>>,
    /// Processes this case stopped and has not resumed (Unix).
    #[cfg(unix)]
    stopped: RefCell<Vec<u32>>,
}

impl Env {
    fn new() -> Env {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().to_owned();
        let m = home.join("m");
        fs::create_dir_all(&m).unwrap();
        Env {
            state: home.join("state"),
            m,
            home,
            _tmp: tmp,
            children: RefCell::new(Vec::new()),
            #[cfg(unix)]
            stopped: RefCell::new(Vec::new()),
        }
    }

    /// `gatr`, isolated in this case's directories.
    fn gatr(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gatr"));
        cmd.env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("XDG_CACHE_HOME", self.home.join("cache"))
            .env("LOCALAPPDATA", self.home.join("local"))
            .env("GATR_DIR", &self.state)
            .env("GATR_POLL", POLL)
            .env(DIR, &self.m)
            .env(BIN, env!("CARGO_BIN_EXE_gatr"))
            .env_remove("GATR_JOB_ID")
            .env_remove("GATR_PERF_ID")
            .env_remove(ROLE)
            .env_remove(NAME)
            .stdin(Stdio::null());
        cmd
    }

    /// `gatr ARGS` followed by the helper in `role` as `name`.
    fn gatr_helper(&self, args: &[&str], role: &str, name: &str) -> Command {
        let mut cmd = self.gatr();
        cmd.args(args)
            .arg(env::current_exe().unwrap())
            .args(HELPER_ARGS)
            .env(ROLE, role)
            .env(NAME, name);
        cmd
    }

    fn log_path(&self, name: &str) -> PathBuf {
        self.m.join(format!("{name}.log"))
    }

    fn log(&self, name: &str) -> String {
        fs::read_to_string(self.log_path(name)).unwrap_or_default()
    }

    fn logged(&self, name: &str, text: &str) -> bool {
        self.log(name).contains(text)
    }

    /// Start `cmd` with its output in `M/NAME.log`; returns its handle.
    fn spawn(&self, name: &str, mut cmd: Command) -> usize {
        let log = File::create(self.log_path(name)).unwrap();
        cmd.stdout(log.try_clone().unwrap()).stderr(log);
        let child = cmd.spawn().unwrap();
        let mut children = self.children.borrow_mut();
        children.push((name.to_owned(), child));
        children.len() - 1
    }

    /// `gatr ARGS -- <gate GATE>` in the background, logging as `GATE`.
    fn bg_gate(&self, args: &[&str], gate: &str) -> usize {
        self.spawn(gate, self.gatr_helper(args, "gate", gate))
    }

    /// A background `gatr`'s pid, for the Unix signal cases.
    #[cfg(unix)]
    fn pid(&self, idx: usize) -> u32 {
        self.children.borrow()[idx].1.id()
    }

    /// Wait for a background `gatr` to exit and return its status.
    fn wait(&self, idx: usize) -> i32 {
        let end = Instant::now() + TIMEOUT;
        loop {
            {
                let mut children = self.children.borrow_mut();
                let (name, child) = &mut children[idx];
                if let Some(status) = child.try_wait().unwrap() {
                    return code(status);
                }
                if Instant::now() > end {
                    let _ = child.kill();
                    let _ = child.wait();
                    let name = name.clone();
                    drop(children);
                    panic!(
                        "{name} still running after {TIMEOUT:?}; log:\n{}",
                        self.log(&name)
                    );
                }
            }
            thread::sleep(TICK);
        }
    }

    /// Kill a background `gatr` outright (SIGKILL, or TerminateProcess).
    fn kill(&self, idx: usize) {
        let mut children = self.children.borrow_mut();
        let child = &mut children[idx].1;
        child.kill().unwrap();
        child.wait().unwrap();
    }

    /// Run `cmd` to its end, its output in `M/NAME.log`; returns its status.
    fn run(&self, name: &str, cmd: Command) -> i32 {
        let idx = self.spawn(name, cmd);
        self.wait(idx)
    }

    /// Run `gatr ARGS`, logging as `name`.
    fn run_gatr(&self, name: &str, args: &[&str]) -> i32 {
        let mut cmd = self.gatr();
        cmd.args(args);
        self.run(name, cmd)
    }

    /// `gatr ARGS`' status and stdout, its stderr in `M/NAME.log`.
    fn output(&self, name: &str, args: &[&str]) -> (i32, String) {
        let mut cmd = self.gatr();
        cmd.args(args)
            .stdout(Stdio::piped())
            .stderr(File::create(self.log_path(name)).unwrap());
        let out = cmd.output().unwrap();
        (code(out.status), String::from_utf8(out.stdout).unwrap())
    }

    /// `gatr perf-acquire ARGS`, which must succeed; returns the id.
    fn acquire(&self, args: &[&str]) -> String {
        let mut all = vec!["perf-acquire"];
        all.extend_from_slice(args);
        let (status, out) = self.output("acquire", &all);
        assert_eq!(status, 0, "perf-acquire: {}", self.log("acquire"));
        let id = out.trim().to_owned();
        assert!(!id.is_empty(), "perf-acquire printed no id");
        id
    }

    fn status(&self) -> String {
        let (code, out) = self.output("status", &["status"]);
        assert_eq!(code, 0, "status: {}", self.log("status"));
        out
    }

    fn status_json(&self) -> Value {
        let (code, out) = self.output("status", &["status", "--json"]);
        assert_eq!(code, 0, "status --json: {}", self.log("status"));
        serde_json::from_str(&out).unwrap()
    }

    fn touch(&self, file: &str) {
        File::create(self.m.join(file)).unwrap();
    }

    /// Let gate `name` exit.
    fn release(&self, name: &str) {
        self.touch(&format!("{name}.go"));
    }

    fn started(&self, name: &str) -> bool {
        self.m.join(format!("{name}.started")).exists()
    }

    fn jobs_count(&self) -> usize {
        count_locks(&self.state)
    }

    /// Whether no measurement holds `gate`, asked as a job would.
    fn gate_free(&self) -> bool {
        File::open(self.state.join("gate")).map_or(true, |f| {
            let free = f.try_lock_shared().is_ok();
            if free {
                // Explicitly: Windows frees a closed handle's lock only late,
                // and a measurement must not wait for this look.
                f.unlock().unwrap();
            }
            free
        })
    }

    fn perf_json(&self) -> Option<Value> {
        let text = fs::read_to_string(self.state.join("perf.json")).ok()?;
        Some(serde_json::from_str(&text).unwrap())
    }

    /// Rewrite one field of `perf.json`, under the same mutex gatr takes.
    fn set_perf(&self, field: &str, value: Value) {
        let mutex = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.state.join("perf.lock"))
            .unwrap();
        mutex.lock().unwrap();
        let mut record = self.perf_json().expect("a perf record");
        record[field] = value;
        let tmp = self.state.join(".perf.json.test");
        fs::write(&tmp, serde_json::to_vec(&record).unwrap()).unwrap();
        fs::rename(&tmp, self.state.join("perf.json")).unwrap();
    }

    /// Measurement `id`'s own lock file.
    fn perf_lock(&self, id: &str) -> PathBuf {
        self.state.join("perf").join(format!("{id}.lock"))
    }

    /// Store `secs` as the deadline jobs read from `gate`, as a measurement
    /// does (its modification time), through a handle of this test's own.
    fn set_gate_deadline(&self, secs: u64) {
        lock_file(&self.state.join("gate"))
            .set_modified(UNIX_EPOCH + Duration::from_secs(secs))
            .unwrap();
    }

    /// The path of the job description whose `what` is `what`.
    fn job_json(&self, what: &str) -> PathBuf {
        fs::read_dir(self.state.join("jobs"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.extension().is_some_and(|x| x == "json")
                    && fs::read_to_string(p)
                        .ok()
                        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                        .is_some_and(|v| v["what"] == what)
            })
            .unwrap_or_else(|| panic!("no job doing {what}"))
    }

    fn set_job(&self, what: &str, field: &str, value: Value) {
        let path = self.job_json(what);
        let mut record: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        record[field] = value;
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    }

    fn wait_until(&self, what: &str, cond: impl Fn() -> bool) {
        let end = Instant::now() + TIMEOUT;
        while !cond() {
            assert!(
                Instant::now() < end,
                "timed out after {TIMEOUT:?} waiting until {what}"
            );
            thread::sleep(TICK);
        }
    }

    /// SIGSTOP `pid`, remembering it so that a failing case still resumes
    /// and ends it.
    #[cfg(unix)]
    fn stop(&self, pid: u32) {
        self.stopped.borrow_mut().push(pid);
        signal(pid, rustix::process::Signal::STOP);
    }

    /// SIGCONT `pid`, stopped by [`stop`](Self::stop).
    #[cfg(unix)]
    fn cont(&self, pid: u32) {
        signal(pid, rustix::process::Signal::CONT);
        self.stopped.borrow_mut().retain(|p| *p != pid);
    }

    /// Check that a killed process's locks are free: at once on Unix, where
    /// the kernel frees them as the process dies; on Windows within
    /// [`TIMEOUT`], as it frees them only after a delay that "depends upon
    /// available system resources" (`LockFileEx` documentation).
    fn freed(&self, what: &str, cond: impl Fn() -> bool) {
        if cfg!(windows) {
            self.wait_until(what, cond);
        } else {
            assert!(cond(), "not at once: {what}");
        }
    }

    /// How many job entries `status --json` calls stale.
    fn stale_jobs(&self) -> usize {
        self.status_json()["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|j| j["state"] == "stale")
            .count()
    }

    /// Watch for [`QUIET`] that `cond` stays false.
    fn stays_false(&self, what: &str, cond: impl Fn() -> bool) {
        let end = Instant::now() + QUIET;
        while Instant::now() < end {
            assert!(!cond(), "{what}");
            thread::sleep(TICK);
        }
    }
}

impl Drop for Env {
    /// Stop what a case left running: the `gatr` processes it started, the
    /// helpers they ran (which a killed `gatr` leaves behind), and a
    /// `perf-acquire` holder, which is detached and outlives them all.
    fn drop(&mut self) {
        self.touch("ALL.go");
        // A process a failed case left stopped: resume it, then end it, so
        // nothing it holds outlives the case. Only pids this case stopped.
        #[cfg(unix)]
        for pid in self.stopped.get_mut().drain(..) {
            for sig in [rustix::process::Signal::CONT, rustix::process::Signal::KILL] {
                if let Some(pid) = i32::try_from(pid)
                    .ok()
                    .and_then(rustix::process::Pid::from_raw)
                {
                    let _ = rustix::process::kill_process(pid, sig);
                }
            }
        }
        for (_, child) in self.children.get_mut().iter_mut() {
            if child.try_wait().ok().flatten().is_none() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        // Read leniently: a case that failed may leave a damaged record.
        let record = fs::read_to_string(self.state.join("perf.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        if let Some(record) = record
            && record["kind"] == "perf-acquire"
            && let Some(id) = record["id"].as_str()
        {
            let _ = self.gatr().args(["perf-release", id]).output();
        }
    }
}

#[test]
fn jobs_run_together() {
    let e = Env::new();
    assert_eq!(e.limit(&["2"]), "2");
    let a = e.bg_gate(&["job", "--what", "a", "--"], "a");
    let b = e.bg_gate(&["job", "--what", "b", "--"], "b");
    e.wait_until("both jobs are inside their command", || {
        e.started("a") && e.started("b")
    });
    assert_eq!(e.jobs_count(), 2, "jobs registered while two run");
    e.release("a");
    e.release("b");
    assert_eq!(e.wait(a), 0);
    assert_eq!(e.wait(b), 0);
    assert_eq!(e.jobs_count(), 0, "job files left after both ended");
}

#[test]
fn job_waits_for_perf() {
    let e = Env::new();
    let id = e.acquire(&["--what", "held"]);
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job says it waits for the perf lock", || {
        e.logged("j", "waiting: perf lock held")
    });
    assert!(
        e.logged("j", "jobs go ahead after"),
        "the job does not say when it stops waiting: {}",
        e.log("j")
    );
    e.stays_false("the job started while the perf lock was held", || {
        e.started("j")
    });
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
    e.wait_until("the job starts after the release", || e.started("j"));
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[test]
fn perf_waits_for_job() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement says it waits for the job", || {
        e.logged("p", "waiting for 1 running job")
    });
    e.stays_false("the measurement ran while a job was running", || {
        e.started("p")
    });
    e.release("j");
    assert_eq!(e.wait(j), 0);
    e.wait_until("the measurement runs once the job is done", || {
        e.started("p")
    });
    e.release("p");
    assert_eq!(e.wait(p), 0);
    assert!(
        e.gate_free(),
        "the lock is held after the measurement ended"
    );
    assert!(
        e.perf_json().is_none(),
        "perf.json left after the measurement"
    );
}

#[test]
fn perf_excludes_perf() {
    let e = Env::new();
    let a = e.bg_gate(&["perf", "--"], "a");
    e.wait_until("the first measurement runs", || e.started("a"));
    let b = e.bg_gate(&["perf", "--"], "b");
    e.wait_until("the second measurement says it waits", || {
        e.logged("b", "waiting: perf lock held")
    });
    e.stays_false("two measurements ran at once", || e.started("b"));
    e.release("a");
    assert_eq!(e.wait(a), 0);
    e.wait_until("the second measurement runs after the first", || {
        e.started("b")
    });
    e.release("b");
    assert_eq!(e.wait(b), 0);
}

/// How many job entries `status --json` calls running.
fn running_jobs(e: &Env) -> usize {
    e.status_json()["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|j| j["state"] == "running")
        .count()
}

#[test]
fn killed_wrapper_leaves_the_job_to_its_command() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    e.kill(j);
    assert_eq!(
        running_jobs(&e),
        1,
        "the job of a killed wrapper whose command runs on is not running"
    );
    e.release("pr");
    let p = e.spawn("p", e.gatr_helper(&["perf", "--"], "gate", "pr"));
    e.wait_until("the measurement says it waits for the command", || {
        e.logged("p", "waiting for 1 running job")
    });
    e.stays_false(
        "the measurement ran while a killed wrapper's command ran",
        || e.started("pr"),
    );
    e.release("j");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    assert!(e.started("pr"), "the measurement did not run");
    assert_eq!(
        e.jobs_count(),
        0,
        "the measurement did not remove the ended job's files"
    );

    // Its command ended too: the entry is free, and `clean` removes it.
    let k = e.bg_gate(&["job", "--"], "k");
    e.wait_until("the second job is running", || e.started("k"));
    e.kill(k);
    e.release("k");
    e.wait_until("the killed job's command ends and frees the entry", || {
        e.stale_jobs() == 1
    });
    assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
    assert_eq!(e.jobs_count(), 0, "clean kept the files of a killed job");
    assert!(
        e.logged("clean", "removed the entry of ended job"),
        "{}",
        e.log("clean")
    );
}

/// The spike phase 03 starts from: on Unix a `flock` belongs to the open file
/// description, so a child holding it keeps the lock after the process that
/// took it dies; on Windows a `LockFileEx` lock belongs to the process that
/// took it, and goes with it, whoever else holds a handle (which is why a job
/// there runs in a job object instead).
#[test]
fn a_lock_outlives_its_taker_only_on_unix() {
    let e = Env::new();
    let path = e.m.join("l.lock");
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.args(HELPER_ARGS)
        .env(ROLE, "locker")
        .env(NAME, "l")
        .env(DIR, &e.m)
        .stdin(Stdio::null());
    let l = e.spawn("l", cmd);
    e.wait_until("the locker and its child run", || {
        e.started("l") && e.started("l-child")
    });
    assert!(lock_held(&path), "the locker does not hold its lock");
    e.kill(l);
    if cfg!(unix) {
        assert!(
            lock_held(&path),
            "flock: the lock went with its taker though a child holds its description"
        );
        e.release("l-child");
        e.wait_until("the lock is freed once the child exits", || {
            !lock_held(&path)
        });
    } else {
        e.wait_until(
            "LockFileEx: the lock is freed when its taker dies, though a child holds an inherited handle",
            || !lock_held(&path),
        );
        e.release("l-child");
    }
}

#[test]
fn a_grandchild_keeps_the_job_while_it_holds_the_entry() {
    let e = Env::new();
    let j = e.spawn("j", e.gatr_helper(&["job", "--"], "spawn", "s"));
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
    assert_eq!(
        running_jobs(&e),
        1,
        "the job ended though a process it started still runs"
    );
    e.release("pr");
    let p = e.spawn("p", e.gatr_helper(&["perf", "--"], "gate", "pr"));
    e.wait_until("the measurement says it waits for the grandchild", || {
        e.logged("p", "waiting for 1 running job")
    });
    e.stays_false("the measurement ran while the job's grandchild ran", || {
        e.started("pr")
    });
    e.release("s-child");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    assert!(e.started("pr"), "the measurement did not run");
    assert_eq!(e.jobs_count(), 0, "the ended job's files are left");
}

#[cfg(unix)]
#[test]
fn a_grandchild_that_closed_the_entry_does_not_keep_the_job() {
    let e = Env::new();
    // The shell closes the descriptor `GATR_JOB_FD` names, then leaves the
    // helper running in the background without it.
    let script = format!(
        r#"eval "exec ${{GATR_JOB_FD}}>&-"; "$0" {} &"#,
        HELPER_ARGS.join(" ")
    );
    let mut cmd = e.gatr();
    cmd.args(["job", "--", "sh", "-c", &script])
        .arg(env::current_exe().unwrap())
        .env(ROLE, "gate")
        .env(NAME, "c");
    assert_eq!(e.run("j", cmd), 0, "{}", e.log("j"));
    e.wait_until("the grandchild runs", || e.started("c"));
    assert_eq!(
        e.jobs_count(),
        0,
        "a grandchild without the entry's descriptor kept the job"
    );
    e.release("p");
    let p = e.bg_gate(&["perf", "--"], "p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    assert!(
        !e.logged("p", "waiting for"),
        "the measurement waited for a process that left the job: {}",
        e.log("p")
    );
    e.release("c");
}

#[test]
fn liveness_is_the_lock_not_the_pid() {
    let e = Env::new();
    assert_eq!(e.limit(&["2"]), "2");
    let j = e.bg_gate(&["job", "--what", "j", "--"], "j");
    let k = e.bg_gate(&["job", "--what", "k", "--"], "k");
    e.wait_until("both jobs are running", || e.started("j") && e.started("k"));
    e.kill(k);
    e.release("k");
    e.wait_until("the killed job's command ends and frees the entry", || {
        e.stale_jobs() == 1
    });
    // The live job looks dead in every way but its lock; the dead one looks
    // alive in every way but its lock.
    e.set_job("j", "pid", Value::from(u32::MAX));
    e.set_job("j", "host", Value::from("elsewhere"));
    e.set_job("j", "started", Value::from(1));
    e.set_job("k", "pid", Value::from(std::process::id()));
    let live = e.job_json("j");
    let dead = e.job_json("k");
    let status = e.status();
    assert!(status.contains("jobs: 1 running, 1 stale"), "{status}");
    assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
    assert!(
        live.exists(),
        "clean removed a running job whose pid and host look dead"
    );
    assert!(!dead.exists(), "clean kept an ended job whose pid is alive");
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[test]
fn lapsed_measurement_is_bypassed_and_lost() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement is running", || e.started("p"));
    let id = e.perf_json().unwrap()["id"].as_str().unwrap().to_owned();
    e.set_perf("expires", Value::from(1));
    e.release("j");
    let j = e.bg_gate(&["job", "--"], "j");
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
    assert!(e.logged("j", "bypassing"), "{}", e.log("j"));
    assert_eq!(
        e.run_gatr("extend", &["perf-extend", &id]),
        i32::from(exit::LOST),
        "perf-extend of a lapsed lock: {}",
        e.log("extend")
    );
    assert!(e.logged("extend", "LOST"), "{}", e.log("extend"));
    e.release("p");
    assert_eq!(e.wait(p), i32::from(exit::LOST), "{}", e.log("p"));
    assert!(e.logged("p", "busy machine"), "{}", e.log("p"));
    assert!(e.gate_free());
}

#[test]
fn expiry_counts_from_the_end_of_the_drain() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let p = e.bg_gate(&["perf", "--expires", "0", "--"], "p");
    e.wait_until("the measurement says it waits for the job", || {
        e.logged("p", "waiting for 1 running job")
    });
    let k = e.bg_gate(&["job", "--"], "k");
    e.wait_until("a new job says it waits for the perf lock", || {
        e.logged("k", "waiting: perf lock held")
    });
    assert!(e.logged("k", "it gives up at"), "{}", e.log("k"));
    e.stays_false("a job got in while a measurement drained", || {
        e.started("k")
    });
    let t = now();
    e.release("j");
    assert_eq!(e.wait(j), 0);
    e.wait_until("the measurement runs", || e.started("p"));
    let expires = e.perf_json().unwrap()["expires"].as_u64().unwrap();
    assert!(
        expires >= t,
        "the expiry {expires} was not counted from the end of the drain ({t})"
    );
    e.stays_false("a job got in during the measurement", || e.started("k"));
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    e.wait_until("the waiting job runs after the measurement", || {
        e.started("k")
    });
    e.release("k");
    assert_eq!(e.wait(k), 0);
}

#[test]
fn lost_during_drain() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement says it waits for the job", || {
        e.logged("p", "waiting for 1 running job")
    });
    e.set_perf("id", Value::from("someone-else"));
    e.release("j");
    assert_eq!(e.wait(j), 0);
    assert_eq!(e.wait(p), i32::from(exit::LOST), "{}", e.log("p"));
    assert!(
        !e.started("p"),
        "the measurement ran on a lock it no longer held"
    );
}

#[test]
fn lapsed_drain_measures_nothing() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement says it waits for the job", || {
        e.logged("p", "waiting for 1 running job")
    });
    e.set_perf("drain_until", Value::from(1));
    assert_eq!(e.wait(p), i32::from(exit::LOST), "{}", e.log("p"));
    assert!(!e.started("p"), "a lapsed measurement ran");
    assert!(e.logged("p", "nothing was measured"), "{}", e.log("p"));
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[test]
fn killed_perf_frees_its_lock_at_once() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement is running", || e.started("p"));
    e.kill(p);
    e.release("p");
    e.freed("the killed measurement's lock is free", || e.gate_free());
    e.release("j");
    let j = e.bg_gate(&["job", "--"], "j");
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
    assert!(
        !e.logged("j", "waiting"),
        "the job waited for a killed measurement: {}",
        e.log("j")
    );
    assert!(e.status().contains("perf: free"));
    assert!(
        e.perf_json().is_some(),
        "the killed measurement left no record to clean"
    );
    assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
    assert!(
        e.perf_json().is_none(),
        "clean kept a dead measurement's record"
    );
}

#[test]
fn perf_acquire_killed_mid_drain() {
    let e = Env::new();
    assert_eq!(e.limit(&["2"]), "2");
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let mut cmd = e.gatr();
    cmd.arg("perf-acquire");
    let a = e.spawn("a", cmd);
    e.wait_until("perf-acquire says it waits for the job", || {
        e.logged("a", "waiting for 1 running job")
    });
    e.kill(a);
    e.wait_until("the holder lets go", || e.gate_free());
    e.release("k");
    let k = e.bg_gate(&["job", "--"], "k");
    assert_eq!(e.wait(k), 0, "{}", e.log("k"));
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[test]
fn drain_limit() {
    let e = Env::new();
    assert_eq!(e.limit(&["2"]), "2");
    let j = e.bg_gate(&["job", "--what", "a watcher", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    e.release("pr");
    let p = e.spawn(
        "p",
        e.gatr_helper(&["perf", "--drain", "0", "--"], "gate", "pr"),
    );
    assert_eq!(e.wait(p), i32::from(exit::DRAIN), "{}", e.log("p"));
    assert!(
        !e.started("pr"),
        "a measurement ran though its jobs never drained"
    );
    assert!(e.gate_free(), "a measurement that gave up kept the lock");
    assert!(
        e.logged("p", "giving up") && e.logged("p", ": a watcher"),
        "no list of the jobs still running: {}",
        e.log("p")
    );
    let (status, out) = e.output("a", &["perf-acquire", "--drain", "0"]);
    assert_eq!(status, i32::from(exit::DRAIN), "{}", e.log("a"));
    assert!(
        out.is_empty(),
        "perf-acquire printed an id though it gave up: {out}"
    );
    assert!(e.logged("a", "giving up"), "{}", e.log("a"));
    e.wait_until("perf-acquire that gave up lets go", || e.gate_free());
    assert_eq!(
        e.run_gatr("k", &["job", "--drain", "1", "--", "x"]),
        i32::from(exit::USAGE)
    );
    e.release("k2");
    let k = e.bg_gate(&["job", "--"], "k2");
    assert_eq!(e.wait(k), 0, "{}", e.log("k2"));
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[test]
fn perf_acquire_unprinted_id() {
    let e = Env::new();
    // A stdout whose reader is gone before it starts, so the id can never be
    // printed (a reader dropped after the spawn could still take it).
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut cmd = e.gatr();
    cmd.arg("perf-acquire")
        .stdout(writer)
        .stderr(File::create(e.log_path("a")).unwrap());
    let status = code(cmd.status().unwrap());
    assert_eq!(status, i32::from(exit::USAGE), "{}", e.log("a"));
    assert!(
        e.logged("a", "cannot print the perf lock id"),
        "{}",
        e.log("a")
    );
    assert!(
        e.gate_free(),
        "perf-acquire kept a lock whose id it could not print"
    );
    assert!(
        e.perf_json().is_none(),
        "the abandoned holder did not remove its record"
    );
}

#[test]
fn exit_status_and_release() {
    let e = Env::new();
    fs::write(e.m.join("j.exit"), "3").unwrap();
    e.release("j");
    let j = e.bg_gate(&["job", "--"], "j");
    assert_eq!(e.wait(j), 3);
    assert_eq!(e.jobs_count(), 0, "a failing job left its files");
    fs::write(e.m.join("p.exit"), "4").unwrap();
    e.release("p");
    let p = e.bg_gate(&["perf", "--"], "p");
    assert_eq!(e.wait(p), 4);
    assert!(e.gate_free(), "a failing measurement kept the lock");
    assert!(
        e.perf_json().is_none(),
        "a failing measurement left its record"
    );
}

#[test]
fn missing_command_exits_127() {
    let e = Env::new();
    assert_eq!(
        e.run_gatr("j", &["job", "--", "gatr-test-no-such-command"]),
        127
    );
    assert!(
        e.logged("j", "cannot run gatr-test-no-such-command"),
        "{}",
        e.log("j")
    );
    assert_eq!(e.jobs_count(), 0);
    assert_eq!(
        e.run_gatr("p", &["perf", "--", "gatr-test-no-such-command"]),
        127
    );
    assert!(e.gate_free());
}

#[cfg(unix)]
fn signal(pid: u32, sig: rustix::process::Signal) {
    let pid = rustix::process::Pid::from_raw(pid.try_into().unwrap()).unwrap();
    rustix::process::kill_process(pid, sig).unwrap();
}

#[cfg(unix)]
#[test]
fn sigterm_is_forwarded_and_releases() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    signal(e.pid(j), rustix::process::Signal::TERM);
    assert_eq!(e.wait(j), 143, "{}", e.log("j"));
    assert_eq!(e.jobs_count(), 0, "a terminated job left its files");
}

#[cfg(unix)]
#[test]
fn sigint_to_the_group_releases() {
    use std::os::unix::process::CommandExt;
    let e = Env::new();
    let mut cmd = e.gatr_helper(&["perf", "--"], "gate", "p");
    // Its own group, as a terminal's foreground job has: the interrupt goes
    // to gatr and its command alike.
    cmd.process_group(0);
    let p = e.spawn("p", cmd);
    e.wait_until("the measurement is running", || e.started("p"));
    let group = rustix::process::Pid::from_raw(e.pid(p).try_into().unwrap()).unwrap();
    rustix::process::kill_process_group(group, rustix::process::Signal::INT).unwrap();
    assert_eq!(e.wait(p), 130, "{}", e.log("p"));
    assert!(e.gate_free(), "an interrupted measurement kept the lock");
    assert!(
        e.perf_json().is_none(),
        "an interrupted measurement left its record"
    );
}

#[cfg(unix)]
#[test]
fn stopped_measurer_past_its_deadline_lets_jobs_through() {
    let e = Env::new();
    assert_eq!(e.limit(&["2"]), "2");

    // Stopped while it drains.
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement says it waits for the job", || {
        e.logged("p", "waiting for 1 running job")
    });
    e.stop(e.pid(p));
    e.set_perf("drain_until", Value::from(1));
    e.release("k");
    let k = e.bg_gate(&["job", "--"], "k");
    assert_eq!(e.wait(k), 0, "{}", e.log("k"));
    assert!(e.logged("k", "bypassing"), "{}", e.log("k"));
    e.cont(e.pid(p));
    assert_eq!(e.wait(p), i32::from(exit::LOST), "{}", e.log("p"));
    assert!(!e.started("p"), "a lapsed measurement ran");
    e.release("j");
    assert_eq!(e.wait(j), 0);

    // Stopped while it measures.
    let q = e.bg_gate(&["perf", "--"], "q");
    e.wait_until("the second measurement runs", || e.started("q"));
    e.stop(e.pid(q));
    e.set_perf("expires", Value::from(1));
    e.release("l");
    let l = e.bg_gate(&["job", "--"], "l");
    assert_eq!(e.wait(l), 0, "{}", e.log("l"));
    assert!(e.logged("l", "bypassing"), "{}", e.log("l"));
    e.cont(e.pid(q));
    e.release("q");
    assert_eq!(e.wait(q), i32::from(exit::LOST), "{}", e.log("q"));

    // A stopped holder, lapsed and then released: the release cannot reach
    // it, and jobs still go past it.
    let id = e.acquire(&[]);
    let holder = u32::try_from(e.perf_json().unwrap()["pid"].as_u64().unwrap()).unwrap();
    e.stop(holder);
    e.set_perf("expires", Value::from(1));
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        i32::from(exit::LOST),
        "{}",
        e.log("release")
    );
    e.release("m");
    let m = e.bg_gate(&["job", "--"], "m");
    assert_eq!(e.wait(m), 0, "{}", e.log("m"));
    assert!(e.logged("m", "bypassing"), "{}", e.log("m"));
    e.cont(holder);
    e.wait_until("the resumed holder lets go", || e.gate_free());
}

#[test]
fn two_measurements_never_overlap_even_when_one_lapsed() {
    let e = Env::new();
    let a = e.bg_gate(&["perf", "--"], "a");
    e.wait_until("the first measurement runs", || e.started("a"));
    e.set_perf("expires", Value::from(1));
    let b = e.bg_gate(&["perf", "--"], "b");
    e.wait_until("the second measurement says it waits", || {
        e.logged("b", "waiting: perf lock held")
    });
    e.stays_false("a measurement ran beside a lapsed one", || e.started("b"));
    e.release("a");
    assert_eq!(e.wait(a), i32::from(exit::LOST), "{}", e.log("a"));
    e.wait_until("the second measurement runs after the first exits", || {
        e.started("b")
    });
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
}

#[test]
fn perf_release_waits_for_the_holder() {
    let e = Env::new();
    let id = e.acquire(&[]);
    assert!(
        !e.gate_free(),
        "perf-acquire returned before its holder held the lock"
    );
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
    // No waiting here: the release returned, so the lock is free now.
    assert!(
        e.gate_free(),
        "perf-release returned while its holder still held the lock"
    );
    assert!(
        e.perf_json().is_none(),
        "perf-release returned before the record was removed"
    );
    assert_eq!(
        e.run_gatr("again", &["perf-release", &id]),
        i32::from(exit::LOST),
        "a second release: {}",
        e.log("again")
    );
}

#[test]
fn perf_acquire_passes_options_that_look_like_options() {
    let e = Env::new();
    let id = e.acquire(&["--what=-O3", "--expires=7"]);
    let record = e.perf_json().unwrap();
    assert_eq!(record["what"], "-O3", "the holder lost --what");
    assert_eq!(record["expires_min"], 7, "the holder lost --expires");
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
}

#[test]
fn lapsed_holder_lets_go() {
    let e = Env::new();
    let id = e.acquire(&[]);
    e.set_perf("expires", Value::from(1));
    e.wait_until("the lapsed holder lets go", || e.gate_free());
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        i32::from(exit::LOST),
        "{}",
        e.log("release")
    );
}

#[test]
fn perf_release_of_a_perf_is_refused() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement is running", || e.started("p"));
    let id = e.perf_json().unwrap()["id"].as_str().unwrap().to_owned();
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        i32::from(exit::USAGE),
        "{}",
        e.log("release")
    );
    assert!(!e.gate_free(), "perf-release let go of a `gatr perf` lock");
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
}

#[test]
fn nested_job_in_job() {
    let e = Env::new();
    let o = e.spawn(
        "o",
        e.gatr_helper(&["job", "--what", "outer", "--"], "nested", "o"),
    );
    e.wait_until("the outer job is running", || e.started("o"));
    // A measurement now waits on the outer job, holding the lock: an inner
    // job that waited for it would never run.
    e.release("pr");
    let p = e.spawn("p", e.gatr_helper(&["perf", "--"], "gate", "pr"));
    e.wait_until("the measurement holds the lock", || e.perf_json().is_some());
    e.release("o");
    assert_eq!(e.wait(o), 0, "{}", e.log("o"));
    let count = fs::read_to_string(e.m.join("o.count")).unwrap_or_default();
    assert_eq!(count, "1", "jobs registered inside a nested job");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    assert!(e.started("pr"), "the measurement did not run");
}

#[test]
fn nested_job_in_a_job_whose_wrapper_died() {
    let e = Env::new();
    let o = e.spawn(
        "o",
        e.gatr_helper(&["job", "--what", "outer", "--"], "nested", "o"),
    );
    e.wait_until("the outer job is running", || e.started("o"));
    e.kill(o);
    e.release("o");
    let count = e.m.join("o.count");
    e.wait_until("the nested job has counted", || {
        fs::read_to_string(&count).is_ok_and(|c| !c.is_empty())
    });
    assert_eq!(
        fs::read_to_string(&count).unwrap(),
        "1",
        "a job nested in one whose wrapper died registered"
    );
}

#[test]
fn carrying_a_job_id_is_not_being_in_the_job() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--what", "j", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let json: Value = serde_json::from_str(&fs::read_to_string(e.job_json("j")).unwrap()).unwrap();
    let id = json["id"].as_str().unwrap().to_owned();
    // Its id alone, then with a descriptor that is not its entry's (the
    // standard input, ignored on Windows).
    for fd in [None, Some("0")] {
        let mut cmd = e.gatr_helper(&["job", "--"], "count", "n");
        cmd.env("GATR_JOB_ID", &id);
        if let Some(fd) = fd {
            cmd.env("GATR_JOB_FD", fd);
        }
        assert_eq!(e.run("n", cmd), 0, "{}", e.log("n"));
        let count = fs::read_to_string(e.m.join("n.count")).unwrap();
        assert_eq!(
            count, "2",
            "a process outside job {id} (GATR_JOB_FD={fd:?}) ran as inside it"
        );
    }
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[cfg(unix)]
#[test]
fn a_nested_job_after_closing_the_entry_registers() {
    let e = Env::new();
    // Inside the job, the shell closes the descriptor `GATR_JOB_FD` names,
    // then runs a nested `gatr job`: it has left the job, so it registers.
    let script = format!(
        r#"eval "exec ${{GATR_JOB_FD}}>&-"; exec "$GATR_TEST_BIN" job -- "$0" {}"#,
        HELPER_ARGS.join(" ")
    );
    let mut cmd = e.gatr();
    cmd.args(["job", "--", "sh", "-c", &script])
        .arg(env::current_exe().unwrap())
        .env(ROLE, "count")
        .env(NAME, "n");
    assert_eq!(e.run("j", cmd), 0, "{}", e.log("j"));
    let count = fs::read_to_string(e.m.join("n.count")).unwrap();
    assert_eq!(
        count, "2",
        "a nested job that closed the entry's descriptor ran as inside it"
    );
}

#[cfg(unix)]
#[test]
fn perf_after_closing_the_entry_is_still_refused() {
    let e = Env::new();
    // Closing the descriptor leaves the job for `gatr job`, but a measurement
    // run from it would still wait for the job that runs it.
    let script = r#"eval "exec ${GATR_JOB_FD}>&-"; exec "$GATR_TEST_BIN" perf -- x"#;
    let mut cmd = e.gatr();
    cmd.args(["job", "--", "sh", "-c", script]);
    assert_eq!(e.run("j", cmd), i32::from(exit::USAGE), "{}", e.log("j"));
    assert!(
        e.logged("j", "would wait for that job forever"),
        "{}",
        e.log("j")
    );
}

#[test]
fn nested_job_in_perf() {
    let e = Env::new();
    e.release("i");
    let p = e.spawn("p", e.gatr_helper(&["perf", "--"], "nested", "i"));
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    let count = fs::read_to_string(e.m.join("i.count")).unwrap_or_default();
    assert_eq!(count, "0", "jobs registered by a job inside a measurement");
}

#[test]
fn perf_in_job_is_refused() {
    let e = Env::new();
    let status = e.run_gatr(
        "j",
        &["job", "--", env!("CARGO_BIN_EXE_gatr"), "perf", "--", "x"],
    );
    assert_eq!(status, i32::from(exit::USAGE), "{}", e.log("j"));
    assert!(
        e.logged("j", "would wait for that job forever"),
        "{}",
        e.log("j")
    );
}

#[test]
fn env_ids_are_honoured_only_when_live() {
    let e = Env::new();
    // A held lock outside `jobs/`, where `jobs/../escape.lock` would lead an
    // id that is not checked before it is joined into a path.
    fs::create_dir_all(e.state.join("jobs")).unwrap();
    let escape = File::create(e.state.join("escape.lock")).unwrap();
    escape.lock().unwrap();
    for (var, value) in [
        ("GATR_JOB_ID", "20200101T000000Z-gone-1-00000000"),
        ("GATR_JOB_ID", "../escape"),
        ("GATR_PERF_ID", "nobody"),
    ] {
        let mut cmd = e.gatr_helper(&["job", "--"], "count", "n");
        cmd.env(var, value);
        assert_eq!(e.run("n", cmd), 0, "{var}={value}: {}", e.log("n"));
        let count = fs::read_to_string(e.m.join("n.count")).unwrap();
        assert_eq!(
            count, "1",
            "{var}={value} naming nothing live kept the job from registering"
        );
    }
    drop(escape);
    let cmd = e.gatr_helper(&["job", "--"], "env", "v");
    assert_eq!(e.run("v", cmd), 0, "{}", e.log("v"));
    let seen = fs::read_to_string(e.m.join("v.env")).unwrap();
    let job_id = seen.lines().next().unwrap();
    assert!(
        job_id.contains('-'),
        "the command did not get its job id: {seen:?}"
    );
}

#[test]
fn perf_extend_keeps_owner() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement is running", || e.started("p"));
    let without_expiry = |mut v: Value| {
        v.as_object_mut().unwrap().remove("expires");
        v
    };
    let before = e.perf_json().unwrap();
    let id = before["id"].as_str().unwrap().to_owned();
    let t = now();
    assert_eq!(
        e.run_gatr("extend", &["perf-extend", &id, "--expires", "90"]),
        0,
        "{}",
        e.log("extend")
    );
    let after = e.perf_json().unwrap();
    assert_eq!(
        without_expiry(before),
        without_expiry(after.clone()),
        "perf-extend changed more than the expiry"
    );
    assert!(
        after["expires"].as_u64().unwrap() >= t + 90 * 60,
        "perf-extend did not move the expiry to 90 minutes from now"
    );
    e.release("p");
    assert_eq!(e.wait(p), 0);
}

#[test]
fn perf_extend_write_failure() {
    let e = Env::new();
    let id = e.acquire(&[]);
    let before = fs::read_to_string(e.state.join("perf.json")).unwrap();
    let blocker = e.state.join(".perf.json.tmp");
    fs::create_dir(&blocker).unwrap();
    let status = e.run_gatr("extend", &["perf-extend", &id, "--expires", "90"]);
    fs::remove_dir(&blocker).unwrap();
    assert_eq!(status, i32::from(exit::USAGE), "{}", e.log("extend"));
    let after = fs::read_to_string(e.state.join("perf.json")).unwrap();
    assert_eq!(before, after, "a failed perf-extend changed the record");
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
}

#[test]
fn fresh_state_dir() {
    let e = Env::new();
    let fresh = e.m.join("fresh");
    let with_fresh = |args: &[&str]| {
        let mut cmd = e.gatr();
        cmd.args(args).env("GATR_DIR", &fresh);
        cmd
    };
    assert_eq!(e.run("c", with_fresh(&["clean"])), 0, "{}", e.log("c"));
    assert!(!fresh.exists(), "clean created the state dir");
    let out = with_fresh(&["status"]).output().unwrap();
    assert_eq!(code(out.status), 0);
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("perf: free") && text.contains("jobs: 0 running, 0 stale"),
        "{text}"
    );
    assert!(!fresh.exists(), "status created the state dir");
    assert_eq!(
        e.run("r", with_fresh(&["perf-release", "nobody"])),
        i32::from(exit::LOST),
        "{}",
        e.log("r")
    );
}

#[test]
fn clean_removes_old_tmp() {
    let e = Env::new();
    let jobs = e.state.join("jobs");
    fs::create_dir_all(&jobs).unwrap();
    let old = [e.state.join(".old.json.tmp"), jobs.join(".x.lock.tmp")];
    let new = e.state.join(".new.json.tmp");
    let long_ago = SystemTime::now() - Duration::from_secs(3600);
    for path in &old {
        File::create(path).unwrap().set_modified(long_ago).unwrap();
    }
    File::create(&new).unwrap();
    // Old, but locked: a job stuck between locking its entry and renaming it
    // into place.
    let held_path = jobs.join(".held.lock.tmp");
    let held = File::create(&held_path).unwrap();
    held.set_modified(long_ago).unwrap();
    held.lock().unwrap();
    assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
    assert!(
        held_path.exists(),
        "clean removed a temporary file whose lock is held"
    );
    drop(held);
    for path in &old {
        assert!(
            !path.exists(),
            "clean kept the old temporary file {}",
            path.display()
        );
    }
    assert!(
        new.exists(),
        "clean removed a temporary file a writer may still rename"
    );
}

#[test]
fn an_orphan_of_a_killed_measurement_is_not_inside_the_next() {
    let e = Env::new();
    // The measured command outlives its killed `gatr perf`, still carrying its
    // GATR_PERF_ID, and runs a job once `o.go` appears.
    let p = e.spawn("p", e.gatr_helper(&["perf", "--"], "nested", "o"));
    e.wait_until("the measured command runs", || e.started("o"));
    let id = e.perf_json().unwrap()["id"].as_str().unwrap().to_owned();
    assert!(
        lock_held(&e.perf_lock(&id)),
        "the measurement does not hold its own lock"
    );
    e.kill(p);
    e.freed("the killed measurement's own lock is free", || {
        !lock_held(&e.perf_lock(&id))
    });
    assert_eq!(
        e.run_gatr("extend", &["perf-extend", &id]),
        i32::from(exit::LOST),
        "perf-extend of a killed measurement: {}",
        e.log("extend")
    );
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        i32::from(exit::LOST),
        "perf-release of a killed measurement: {}",
        e.log("release")
    );
    // A new measurement has just taken `gate` and written nothing yet: the
    // record still names the killed one, whose id the orphan carries.
    let gate = lock_file(&e.state.join("gate"));
    gate.lock().unwrap();
    assert_eq!(e.perf_json().unwrap()["id"], id.as_str());
    e.release("o");
    e.wait_until("the orphan's job waits for the new measurement", || {
        e.logged("p", "waiting: perf lock is being taken")
    });
    let count = e.m.join("o.count");
    e.stays_false("the orphan's job ran as inside the new measurement", || {
        count.exists()
    });
    gate.unlock().unwrap();
    drop(gate);
    e.wait_until("the orphan's job has counted", || {
        fs::read_to_string(&count).is_ok_and(|c| !c.is_empty())
    });
    assert_eq!(
        fs::read_to_string(&count).unwrap(),
        "1",
        "the orphan's job did not register"
    );
}

/// A measurement's own lock that cannot even be opened is reported as such,
/// naming the lock file, rather than taken for a dead or a live measurement.
#[cfg(unix)]
#[test]
fn an_untried_measurement_lock_is_named_and_refused() {
    use std::os::unix::fs::PermissionsExt;
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: root opens a file whatever its mode");
        return;
    }
    let e = Env::new();
    let id = e.acquire(&[]);
    let lock = e.perf_lock(&id);
    /// Puts a file's mode back when dropped, also when the case panics, so
    /// `Env::drop` can still release the measurement.
    struct Restore<'a>(&'a Path, fs::Permissions);
    impl Drop for Restore<'_> {
        fn drop(&mut self) {
            if let Err(err) = fs::set_permissions(self.0, self.1.clone()) {
                eprintln!("cannot restore the mode of {}: {err}", self.0.display());
            }
        }
    }
    let mode = fs::metadata(&lock).unwrap().permissions();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o000)).unwrap();
    let restore = Restore(&lock, mode);
    let extend = e.run_gatr("extend", &["perf-extend", &id]);
    let release = e.run_gatr("release", &["perf-release", &id]);
    drop(restore);
    assert_eq!(extend, i32::from(exit::USAGE), "{}", e.log("extend"));
    assert!(e.logged("extend", "cannot try"), "{}", e.log("extend"));
    assert_eq!(release, i32::from(exit::USAGE), "{}", e.log("release"));
    assert!(e.logged("release", "cannot try"), "{}", e.log("release"));
    assert_eq!(
        e.run_gatr("release2", &["perf-release", &id]),
        0,
        "{}",
        e.log("release2")
    );
}

#[test]
fn a_measurement_stopped_before_its_record_holds_jobs_until_its_deadline() {
    let e = Env::new();
    fs::create_dir_all(e.state.join("jobs")).unwrap();
    // A measurement that took `gate` and stored its deadline, then stopped
    // before writing `perf.json`.
    let gate = lock_file(&e.state.join("gate"));
    gate.lock().unwrap();
    gate.set_modified(UNIX_EPOCH + Duration::from_secs(now() + 3600))
        .unwrap();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job says it waits for the perf lock", || {
        e.logged("j", "waiting: perf lock is being taken")
    });
    assert!(e.logged("j", "jobs go ahead after"), "{}", e.log("j"));
    e.stays_false("a job ran before the deadline", || e.started("j"));
    let status = e.status();
    assert!(
        status.contains("perf: being taken (no record yet); jobs go ahead after"),
        "{status}"
    );
    // Its deadline passes.
    gate.set_modified(UNIX_EPOCH + Duration::from_secs(1))
        .unwrap();
    e.release("j");
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
    assert!(e.logged("j", "bypassing"), "{}", e.log("j"));
    assert_eq!(e.status_json()["perf"]["state"], "lapsed");
    gate.unlock().unwrap();
}

#[test]
fn a_damaged_record_reads_as_held_owner_unknown() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement is running", || e.started("p"));
    let perf = e.state.join("perf.json");
    let whole = fs::read(&perf).unwrap();
    fs::write(&perf, &whole[..whole.len() / 2]).unwrap();
    let status = e.status();
    assert!(
        status.contains("perf: held, owner unknown"),
        "a damaged record while the lock is held: {status}"
    );
    assert!(e.logged("status", "cannot read"), "{}", e.log("status"));
    let json = e.status_json();
    assert_eq!(json["perf"]["state"], "owner-unknown");
    assert!(json["perf"]["record"].is_null());
    assert!(json["perf"]["deadline"].as_u64().unwrap() > now());
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job says it waits for the perf lock", || {
        e.logged("j", "owner unknown")
    });
    e.stays_false(
        "a job ran beside a measurement with a damaged record",
        || e.started("j"),
    );
    e.set_gate_deadline(1);
    e.release("j");
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
    assert!(e.logged("j", "bypassing"), "{}", e.log("j"));
    assert!(e.status().contains("[LAPSED"));
    e.release("p");
    assert_eq!(e.wait(p), i32::from(exit::LOST), "{}", e.log("p"));
    assert!(e.status().contains("perf: free"));
    assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
    assert!(!perf.exists(), "clean kept a damaged record nobody holds");
}

#[test]
fn damaged_job_records_never_panic() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--what", "j", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let path = e.job_json("j");
    let whole = fs::read(&path).unwrap();
    let damaged: [&[u8]; 5] = [
        &whole[..whole.len() / 2],
        b"",
        b"\xff\xfe\x00",
        br#"{"id": 1}"#,
        b"[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[",
    ];
    for bytes in damaged {
        fs::write(&path, bytes).unwrap();
        let status = e.status();
        assert!(status.contains("(registering)"), "{status}");
        assert!(e.status_json()["jobs"][0]["record"].is_null());
        assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
        assert!(path.exists(), "clean removed a running job's description");
    }

    // A record that parses, with numbers gatr never writes: the last start
    // time there is, and a CPU no affinity set or mask holds at each end of
    // the job's own, so that its threads' CPUs still look like gatr's doing.
    let record: Value = serde_json::from_slice(&whole).unwrap();
    let mut cpus = vec![Value::from(1024)];
    cpus.extend(record["cpus"].as_array().into_iter().flatten().cloned());
    cpus.push(Value::from(1024));
    fs::write(&path, &whole).unwrap();
    e.set_job("j", "cpus", Value::Array(cpus));
    e.set_job("j", "started", u64::MAX.into());
    let cpus = cpu_count(&probe_values());
    if cfg!(target_os = "linux") && cpus < 2 {
        eprintln!(
            "note: one CPU: gatr re-pins no thread here, so the CPUs out of range \
             cannot fail this test"
        );
    }
    // Where the default budget has a second slot: another job rebalances the
    // running jobs' CPUs before its command starts and again after it ends
    // (not on macOS, which has no CPU affinity).
    if normal_default_budget(cpus) >= 2 {
        e.probe_job("next", true);
    } else {
        eprintln!("note: no second job slot on {cpus} CPU(s): the `gatr job` part is skipped");
    }
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert_eq!(e.mode(&["normal"]), "normal");
    assert_eq!(e.limit(&["4"]), "4");
    assert_eq!(e.limit(&["off"]), "off");

    e.release("j");
    assert_eq!(e.wait(j), 0);
    assert_eq!(e.jobs_count(), 0);
}

#[test]
fn status_sanitises_what_it_prints() {
    let e = Env::new();
    let what = "bench\x1b]52;c;ZXZpbA==\x07\u{9b}31m\u{202e}gnirts\nfake: line";
    let mut cmd = e.gatr_helper(&["job", "--what", what, "--"], "gate", "j");
    cmd.env("GATR_AGENT", "agent\x1b[2J")
        .env("GATR_SESSION", "session\u{2066}\r");
    let j = e.spawn("j", cmd);
    e.wait_until("the job is running", || e.started("j"));
    let status = e.status();
    for c in ['\x1b', '\x07', '\u{9b}', '\u{202e}', '\u{2066}', '\r'] {
        assert!(!status.contains(c), "status printed {c:?}: {status:?}");
    }
    assert!(
        status.contains("agent[2J (") && status.contains("session session ) in"),
        "{status:?}"
    );
    assert!(
        status.contains(": bench]52;c;ZXZpbA==31mgnirts fake: line\n"),
        "{status:?}"
    );
    let json = e.status_json();
    assert_eq!(json["jobs"][0]["record"]["what"], what);
    assert_eq!(json["jobs"][0]["record"]["agent"], "agent\x1b[2J");
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[test]
fn clean_removes_unlocked_measurement_locks() {
    let e = Env::new();
    let perf = e.state.join("perf");
    fs::create_dir_all(&perf).unwrap();
    let dead = perf.join("dead.lock");
    File::create(&dead).unwrap();
    let live_path = perf.join("live.lock");
    let live = lock_file(&live_path);
    live.lock().unwrap();
    assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
    assert!(!dead.exists(), "clean kept a measurement lock nobody holds");
    assert!(
        live_path.exists(),
        "clean removed the lock of a live measurement"
    );
    live.unlock().unwrap();
}

/// `YYYY-MM-DDTHH:MM:SSZ`.
fn is_iso_utc(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

#[test]
fn times_are_utc_iso8601() {
    let e = Env::new();
    let before = now();
    let id = e.acquire(&["--expires", "5"]);
    let after = now();
    let status = e.status();
    let since = status
        .lines()
        .find_map(|l| l.trim().strip_prefix("since "))
        .unwrap_or_else(|| panic!("no since line: {status}"));
    let started = &since[..20.min(since.len())];
    assert!(is_iso_utc(started), "since {since:?} is not UTC ISO 8601");
    let until = since
        .split("until ")
        .nth(1)
        .unwrap_or_else(|| panic!("no until: {since}"));
    assert!(
        is_iso_utc(&until[..20]),
        "until {until:?} is not UTC ISO 8601"
    );
    let json = e.status_json();
    let record = &json["perf"]["record"];
    let started_secs = record["started"].as_u64().unwrap();
    assert!(
        (before..=after).contains(&started_secs),
        "started {started_secs} not in [{before}, {after}]"
    );
    let expires = record["expires"].as_u64().unwrap();
    assert!(expires >= started_secs + 5 * 60 && expires <= after + 5 * 60);
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
}

#[test]
fn status_counts_stale() {
    let e = Env::new();
    assert_eq!(e.limit(&["2"]), "2");
    let j = e.bg_gate(&["job", "--"], "j");
    let k = e.bg_gate(&["job", "--"], "k");
    e.wait_until("both jobs are running", || e.started("j") && e.started("k"));
    e.kill(k);
    e.release("k");
    e.wait_until("the killed job's command ends and frees the entry", || {
        e.stale_jobs() == 1
    });
    let status = e.status();
    assert!(
        status.contains("jobs: 1 running, 1 stale"),
        "status does not count the live and the stale job apart: {status}"
    );
    assert_eq!(e.jobs_count(), 2, "status removed an entry");
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[test]
fn status_reads_well() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--what", "build the thing", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let status = e.status();
    for want in [
        "mode: normal",
        "perf: free",
        "jobs: 1 running",
        ": build the thing",
        "helper --exact",
    ] {
        assert!(
            status.contains(want),
            "status with a job lacks {want:?}: {status}"
        );
    }
    assert!(
        !status.contains("STALE"),
        "status calls a running job stale: {status}"
    );
    let json = e.status_json();
    assert_eq!(json["mode"], "normal");
    assert_eq!(json["perf"]["state"], "free");
    assert_eq!(json["jobs"][0]["state"], "running");
    assert_eq!(json["jobs"][0]["record"]["what"], "build the thing");
    e.release("j");
    assert_eq!(e.wait(j), 0);

    let id = e.acquire(&["--what", "bench the thing"]);
    let status = e.status();
    for want in [
        "perf: held by".to_owned(),
        format!("({id},"),
        ": bench the thing".to_owned(),
        "jobs: 0 running".to_owned(),
    ] {
        assert!(
            status.contains(&want),
            "status with a measurement lacks {want:?}: {status}"
        );
    }
    let json = e.status_json();
    assert_eq!(json["perf"]["state"], "measuring");
    assert_eq!(json["perf"]["record"]["id"], id.as_str());
    assert_eq!(json["jobs"].as_array().unwrap().len(), 0);
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
}

// Low compute mode.

impl Env {
    /// `gatr mode ARGS`, which must succeed; returns what it printed, its
    /// stderr appended to `M/mode.log`.
    fn mode(&self, args: &[&str]) -> String {
        let mut cmd = self.gatr();
        cmd.arg("mode")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        let log = self.log_path("mode");
        let mut all = fs::read_to_string(&log).unwrap_or_default();
        all.push_str(&err);
        fs::write(&log, all).unwrap();
        assert_eq!(code(out.status), 0, "gatr mode {args:?}: {err}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// What a probe wrote to `M/FILE`, waiting for it.
    fn probe(&self, file: &str) -> BTreeMap<String, String> {
        let path = self.m.join(file);
        self.wait_until(&format!("{file} is written"), || path.exists());
        fs::read_to_string(&path)
            .unwrap()
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }

    /// Run the probe as a job named `name`, with every parallelism variable
    /// set (`RUST_TEST_THREADS` below the cap, the rest above it) or, with
    /// `unset`, none of them; returns what it saw.
    fn probe_job(&self, name: &str, unset: bool) -> BTreeMap<String, String> {
        self.probe_job_with(name, &["job", "--"], unset)
    }

    /// [`probe_job`](Self::probe_job), started as `gatr ARGS`.
    fn probe_job_with(&self, name: &str, args: &[&str], unset: bool) -> BTreeMap<String, String> {
        let mut cmd = self.gatr_helper(args, "probe", name);
        for var in PARALLELISM {
            cmd.env_remove(var);
        }
        cmd.env_remove("MAKEFLAGS");
        if !unset {
            for var in PARALLELISM {
                cmd.env(var, if var == "RUST_TEST_THREADS" { "1" } else { "7" });
            }
            cmd.env("MAKEFLAGS", "-k --no-print-directory");
        }
        assert_eq!(self.run(name, cmd), 0, "{}", self.log(name));
        self.probe(&format!("{name}.probe"))
    }
}

/// `value`'s entry in a probe, failing with the whole probe if missing.
fn field<'a>(probe: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    probe
        .get(key)
        .unwrap_or_else(|| panic!("no {key} in the probe: {probe:?}"))
}

#[test]
fn mode_set_and_print() {
    let e = Env::new();
    assert_eq!(e.mode(&[]), "normal");
    assert!(e.status().lines().any(|l| l == "mode: normal"));
    assert_eq!(e.status_json()["mode"], "normal");
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert_eq!(e.mode(&[]), "low-compute");
    assert!(e.status().lines().any(|l| l == "mode: low-compute"));
    assert_eq!(e.status_json()["mode"], "low-compute");
    assert_eq!(e.mode(&["normal"]), "normal");
    assert!(
        !e.state.join("mode").exists(),
        "mode normal left the mode file"
    );
    assert_eq!(e.mode(&[]), "normal");
    assert_eq!(e.mode(&["gaming"]), "low-compute");
    assert_eq!(e.mode(&[]), "low-compute");
}

#[test]
fn mode_unknown_is_refused() {
    let e = Env::new();
    for m in ["normal", "low-compute"] {
        assert_eq!(e.mode(&[m]), m);
        assert_eq!(
            e.run_gatr("turbo", &["mode", "turbo"]),
            i32::from(exit::USAGE)
        );
        assert!(
            e.logged("turbo", "turbo"),
            "no reason given: {}",
            e.log("turbo")
        );
        assert_eq!(
            e.run_gatr("two", &["mode", "normal", "gaming"]),
            i32::from(exit::USAGE)
        );
        assert_eq!(e.mode(&[]), m, "a refused mode changed the mode");
        assert_eq!(e.state.join("mode").exists(), m == "low-compute");
    }
}

#[test]
fn mode_damaged_reads_low_compute() {
    let e = Env::new();
    fs::create_dir_all(&e.state).unwrap();
    for content in ["normal-ish\n", "", "normal"] {
        fs::write(e.state.join("mode"), content).unwrap();
        fs::write(e.log_path("mode"), "").unwrap();
        assert_eq!(e.mode(&[]), "low-compute", "mode file {content:?}");
        assert!(
            e.logged("mode", "unexpected mode file"),
            "no warning for a mode file holding {content:?}: {}",
            e.log("mode")
        );
    }
    e.release("p");
    let p = e.bg_gate(&["perf", "--"], "p");
    assert_eq!(e.wait(p), i32::from(exit::LOW_COMPUTE), "{}", e.log("p"));
    assert!(!e.started("p"), "perf ran with a damaged mode file");
    assert_eq!(e.mode(&["normal"]), "normal");
    assert!(
        !e.state.join("mode").exists(),
        "mode normal left the damaged mode file"
    );
}

#[test]
fn low_compute_job_env() {
    let e = Env::new();
    let cpus = cpu_count(&probe_values());
    let normal_cap = cpus.to_string();
    let normal_above = cpus.min(7).to_string();
    let normal = e.probe_job("normal", false);
    let normal_unset = e.probe_job("normal-unset", true);
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    let low = e.probe_job("low", false);
    let low_unset = e.probe_job("low-unset", true);
    for var in PARALLELISM {
        let above = if var == "RUST_TEST_THREADS" {
            "1"
        } else {
            normal_above.as_str()
        };
        assert_eq!(field(&normal, var), above, "{var} in normal mode");
        assert_eq!(field(&low, var), "1", "{var} in low compute mode");
        assert_eq!(
            field(&normal_unset, var),
            normal_cap,
            "{var} in normal mode"
        );
        assert_eq!(
            field(&low_unset, var),
            "1",
            "unset {var} in low compute mode"
        );
    }
    assert_eq!(field(&normal_unset, "MAKEFLAGS"), format!("-j{cpus}"));
    assert_eq!(field(&low_unset, "MAKEFLAGS"), "-j1");
    assert_eq!(
        field(&normal, "MAKEFLAGS"),
        format!("-k --no-print-directory -j{cpus}")
    );
    assert_eq!(field(&low, "MAKEFLAGS"), "-k --no-print-directory -j1");
    assert!(
        !e.logged("normal", "low compute mode"),
        "a job in normal mode ran as low compute: {}",
        e.log("normal")
    );
    assert!(e.logged("low", "low compute mode: "), "{}", e.log("low"));
}

#[test]
fn low_compute_makeflags_keep_variable_assignments_last() {
    let e = Env::new();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    for (i, (shape, want)) in [
        ("k -- FOO=bar", "k -j1 -- FOO=bar"),
        ("-j 1", "-j 1"),
        ("--jobs=8", "--jobs=8 -j1"),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("m{i}");
        let mut cmd = e.gatr_helper(&["job", "--"], "probe", &name);
        cmd.env("MAKEFLAGS", shape);
        assert_eq!(e.run(&name, cmd), 0, "{}", e.log(&name));
        let probe = e.probe(&format!("{name}.probe"));
        assert_eq!(field(&probe, "MAKEFLAGS"), want, "MAKEFLAGS {shape:?}");
    }
}

/// The CPUs a `Cpus_allowed_list` names, ascending.
#[cfg(target_os = "linux")]
fn cpu_set(list: &str) -> Vec<usize> {
    list.split(',')
        .flat_map(|part| {
            let (lo, hi) = part.split_once('-').unwrap_or((part, part));
            lo.parse::<usize>().unwrap()..=hi.parse::<usize>().unwrap()
        })
        .collect()
}

/// The two highest of `cpus`. Not on macOS, which has no CPU affinity.
#[cfg(not(target_os = "macos"))]
fn highest_two<T: Clone>(cpus: &[T]) -> Vec<T> {
    cpus[cpus.len().saturating_sub(2)..].to_vec()
}

/// The CPUs set in an affinity mask printed as hex.
#[cfg(windows)]
fn mask_cpus(mask: &str) -> Vec<usize> {
    let mask = usize::from_str_radix(mask.trim_start_matches("0x"), 16).unwrap();
    (0..usize::BITS as usize)
        .filter(|c| mask & (1 << c) != 0)
        .collect()
}

/// Say on stderr that a check cannot tell low compute from normal here.
fn cannot_tell(what: &str) {
    eprintln!("note: {what}: this check cannot tell the modes apart on this machine");
}

/// The limits a probe that ran in low compute mode must show, against
/// `own`, the test's own, per OS.
fn assert_low(own: &BTreeMap<String, String>, low: &BTreeMap<String, String>, what: &str) {
    #[cfg(target_os = "linux")]
    {
        let own_cpus = cpu_set(field(own, "cpus"));
        if own_cpus.len() <= 2 {
            cannot_tell("pinning to two CPUs");
        }
        assert_eq!(
            cpu_set(field(low, "cpus")),
            highest_two(&own_cpus),
            "{what}: not pinned to the two highest CPUs"
        );
        assert_eq!(field(low, "nice"), "19", "{what}: niceness");
        // Best-effort class (2) at level 7.
        assert_eq!(
            field(low, "io"),
            ((2 << 13) | 7).to_string(),
            "{what}: I/O priority"
        );
    }
    #[cfg(target_os = "macos")]
    {
        let _ = own;
        assert_eq!(field(low, "nice"), "19", "{what}: niceness");
        assert_ne!(
            field(low, "darwinbg"),
            "0x0",
            "{what}: not in the background band"
        );
    }
    #[cfg(windows)]
    {
        let own_cpus = mask_cpus(field(own, "affinity"));
        if own_cpus.len() <= 2 {
            cannot_tell("pinning to two CPUs");
        }
        assert_eq!(field(low, "winprio"), "Idle", "{what}: priority class");
        assert_eq!(
            mask_cpus(field(low, "affinity")),
            highest_two(&own_cpus),
            "{what}: not pinned to the two highest CPUs"
        );
    }
}

/// The values a probe shows in normal mode, from a job that started in it.
fn assert_unlimited(own: &BTreeMap<String, String>, probe: &BTreeMap<String, String>, what: &str) {
    for key in ["cpus", "nice", "io", "darwinbg", "winprio", "affinity"] {
        assert_eq!(probe.get(key), own.get(key), "{what}: {key}");
    }
}

#[test]
fn low_compute_job_limits() {
    let e = Env::new();
    let own = probe_values();
    if own.get("nice").is_some_and(|n| n == "19") {
        cannot_tell("niceness 19, the suite's own");
    }
    let normal = e.probe_job("normal", false);
    assert_unlimited(&own, &normal, "a job in normal mode");
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    let low = e.probe_job("low", false);
    assert_low(&own, &low, "a job in low compute mode");
    let said = e.log("low");
    if cfg!(target_os = "macos") {
        assert!(said.contains("not pinned to CPUs"), "{said}");
    } else {
        assert!(said.contains(", pinned to CPUs "), "{said}");
        assert!(!said.contains("not pinned"), "{said}");
    }
}

#[test]
fn low_compute_refuses_perf() {
    let e = Env::new();
    assert_eq!(e.mode(&["gaming"]), "low-compute");
    e.release("p");
    let p = e.bg_gate(&["perf", "--"], "p");
    assert_eq!(e.wait(p), i32::from(exit::LOW_COMPUTE), "{}", e.log("p"));
    assert!(!e.started("p"), "perf ran its command in low compute mode");
    assert!(e.gate_free(), "perf kept the lock in low compute mode");
    assert!(e.logged("p", "low compute mode is on"), "{}", e.log("p"));
    let (status, out) = e.output("a", &["perf-acquire"]);
    assert_eq!(status, i32::from(exit::LOW_COMPUTE), "{}", e.log("a"));
    assert!(out.is_empty(), "perf-acquire printed an id: {out}");
    assert!(e.logged("a", "low compute mode is on"), "{}", e.log("a"));
    e.wait_until("the refused holder lets go", || e.gate_free());
    assert!(
        e.perf_json().is_none(),
        "a refused measurement left a record"
    );
    assert_eq!(e.mode(&["normal"]), "normal");
    e.release("q");
    let q = e.bg_gate(&["perf", "--"], "q");
    assert_eq!(e.wait(q), 0, "{}", e.log("q"));
    assert!(e.started("q"), "perf did not run in normal mode");
    let id = e.acquire(&[]);
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
}

#[test]
fn low_compute_ends_drain() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job is running", || e.started("j"));
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement says it waits for the job", || {
        e.logged("p", "waiting for 1 running job")
    });
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert!(
        e.logged("mode", "waiting for the jobs to drain gives up"),
        "mode does not say the draining measurement gives up: {}",
        e.log("mode")
    );
    assert!(
        e.logged("mode", "job "),
        "mode does not name the running job: {}",
        e.log("mode")
    );
    assert_eq!(e.wait(p), i32::from(exit::LOW_COMPUTE), "{}", e.log("p"));
    assert!(e.logged("p", "low compute mode came on"), "{}", e.log("p"));
    assert!(!e.started("p"), "the measurement ran in low compute mode");
    assert!(e.gate_free(), "the measurement that gave up kept the lock");
    assert!(
        e.perf_json().is_none(),
        "the measurement that gave up left its record"
    );
    assert_eq!(e.jobs_count(), 1, "the running job was not left alone");
    e.release("j");
    assert_eq!(e.wait(j), 0);
}

#[test]
fn low_compute_lets_measurement_finish() {
    let e = Env::new();
    let id = e.acquire(&[]);
    let b = e.bg_gate(&["perf", "--"], "b");
    e.wait_until("the second measurement says it waits", || {
        e.logged("b", "waiting: perf lock held")
    });
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert!(
        e.logged("mode", "a measurement already running keeps the perf lock"),
        "{}",
        e.log("mode")
    );
    assert_eq!(e.wait(b), i32::from(exit::LOW_COMPUTE), "{}", e.log("b"));
    assert!(
        !e.started("b"),
        "the waiting measurement ran in low compute mode"
    );
    assert_eq!(
        e.run_gatr("extend", &["perf-extend", &id, "--expires", "5"]),
        0,
        "{}",
        e.log("extend")
    );
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
    assert!(e.gate_free());
}

#[test]
fn a_running_job_follows_the_mode() {
    let e = Env::new();
    let own = probe_values();
    let r = e.spawn(
        "r",
        e.gatr_helper(&["job", "--what", "r", "--"], "probes", "r"),
    );
    let before = e.probe("r.0.probe");
    // A process outside the job, holding the job's entry lock open as
    // someone looking at it would.
    let json: Value = serde_json::from_str(&fs::read_to_string(e.job_json("r")).unwrap()).unwrap();
    let lock = e
        .state
        .join("jobs")
        .join(format!("{}.lock", json["id"].as_str().unwrap()));
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.args(HELPER_ARGS)
        .env(ROLE, "probes")
        .env(NAME, "o")
        .env(DIR, &e.m)
        .env(HOLD, &lock)
        .stdin(Stdio::null());
    let o = e.spawn("o", cmd);
    let outside = e.probe("o.0.probe");
    assert_unlimited(&own, &before, "a job started in normal mode");
    assert_eq!(e.mode(&["normal"]), "normal");
    assert!(
        !e.logged("mode", "job "),
        "a mode that did not change changed jobs: {}",
        e.log("mode")
    );

    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert!(
        !e.logged("mode", "WARNING"),
        "the job's processes were not found: {}",
        e.log("mode")
    );
    e.touch("r.1.ask");
    e.touch("o.1.ask");
    assert_low(
        &own,
        &e.probe("r.1.probe"),
        "a running job once the mode came on",
    );
    assert_eq!(
        e.probe("o.1.probe"),
        outside,
        "the mode changed a process outside the job"
    );

    assert_eq!(e.mode(&["normal"]), "normal");
    e.touch("r.2.ask");
    e.touch("o.2.ask");
    let after = e.probe("r.2.probe");
    #[cfg(target_os = "linux")]
    {
        assert_eq!(after["cpus"], own["cpus"], "not back on every CPU");
        assert_eq!(after["nice"], "19", "niceness was lowered unprivileged?");
        assert!(e.logged("mode", "cannot lower it"), "{}", e.log("mode"));
    }
    #[cfg(target_os = "macos")]
    {
        assert_ne!(
            after["darwinbg"], "0x0",
            "taken out of a band it may have chosen"
        );
        assert_eq!(after["nice"], "19", "niceness was lowered unprivileged?");
        assert!(e.logged("mode", "the background band"), "{}", e.log("mode"));
    }
    #[cfg(windows)]
    {
        assert_eq!(after["winprio"], "Normal", "priority class not restored");
        assert_eq!(after["affinity"], own["affinity"], "not back on every CPU");
    }
    assert!(e.logged("mode", "parallelism caps"), "{}", e.log("mode"));
    assert_eq!(
        e.probe("o.2.probe"),
        outside,
        "the mode changed a process outside the job"
    );
    e.release("r");
    e.release("o");
    assert_eq!(e.wait(r), 0, "{}", e.log("r"));
    assert_eq!(e.wait(o), 0, "{}", e.log("o"));
}

/// A thread that chose its own CPUs keeps them: low compute mode pins only
/// threads still on the CPUs the job started with, and `gatr mode normal`
/// widens only threads still on the CPUs it pinned them to. And a mode that
/// does not change does nothing.
#[cfg(target_os = "linux")]
#[test]
fn a_job_that_chose_its_cpus_keeps_them() {
    let e = Env::new();
    let own = probe_values();
    let own_cpus = cpu_set(field(&own, "cpus"));
    if own_cpus.len() <= 2 {
        cannot_tell("a thread pinned below the two highest CPUs");
    }
    let mine = own_cpus[0].to_string();
    let mut cmd = e.gatr_helper(&["job", "--what", "p", "--"], "probes", "p");
    cmd.env(PIN, own_cpus[0].to_string());
    let p = e.spawn("p", cmd);
    assert_eq!(field(&e.probe("p.0.probe"), "cpus"), mine);
    assert_eq!(e.mode(&["normal"]), "normal");
    e.touch("p.1.ask");
    assert_eq!(
        field(&e.probe("p.1.probe"), "cpus"),
        mine,
        "mode normal in normal mode widened a job's own pinning"
    );
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    e.touch("p.2.ask");
    let low = e.probe("p.2.probe");
    assert_eq!(
        field(&low, "cpus"),
        mine,
        "low compute mode moved a pinned thread"
    );
    assert_eq!(field(&low, "nice"), "19", "the pinned job was not niced");
    assert_eq!(e.mode(&["normal"]), "normal");
    e.touch("p.3.ask");
    assert_eq!(
        field(&e.probe("p.3.probe"), "cpus"),
        mine,
        "mode normal widened a thread that chose its own CPUs"
    );
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
}

/// A switch takes the `perf.lock` mutex, which a measurement ending its drain
/// takes too (so that one seen draining sees the new mode), and which keeps
/// two switches from writing the mode file at once.
#[test]
fn a_mode_switch_waits_for_the_perf_mutex() {
    let e = Env::new();
    fs::create_dir_all(&e.state).unwrap();
    let mutex = lock_file(&e.state.join("perf.lock"));
    mutex.lock().unwrap();
    let mut cmd = e.gatr();
    cmd.args(["mode", "low-compute"]);
    let s = e.spawn("s", cmd);
    e.stays_false("a switch went ahead while the perf mutex was held", || {
        e.state.join("mode").exists()
    });
    mutex.unlock().unwrap();
    assert_eq!(e.wait(s), 0, "{}", e.log("s"));
    assert_eq!(e.mode(&[]), "low-compute");
}

/// What `gatr job` and `gatr mode` meet under the `perf.lock` mutex is
/// logged once they let go of it: here a damaged mode file's warning.
#[test]
fn warnings_met_under_the_perf_mutex_are_logged() {
    let e = Env::new();
    fs::create_dir_all(&e.state).unwrap();
    fs::write(e.state.join("mode"), "normal-ish\n").unwrap();
    e.release("j");
    let j = e.bg_gate(&["job", "--"], "j");
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
    assert!(e.logged("j", "unexpected mode file"), "{}", e.log("j"));
    assert!(e.logged("j", "low compute mode: "), "{}", e.log("j"));
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert!(
        e.logged("mode", "unexpected mode file"),
        "{}",
        e.log("mode")
    );
    // A switch that fails still says what it met: the mode file cannot be
    // removed while a directory stands in its place.
    fs::remove_file(e.state.join("mode")).unwrap();
    fs::create_dir(e.state.join("mode")).unwrap();
    assert_eq!(
        e.run_gatr("failed", &["mode", "normal"]),
        i32::from(exit::USAGE)
    );
    assert!(
        e.logged("failed", "treating it as low-compute"),
        "{}",
        e.log("failed")
    );
    assert!(
        e.logged("failed", "cannot switch to normal"),
        "{}",
        e.log("failed")
    );
}

/// A job reads the mode under the same mutex, so that a switch either comes
/// before it or finds it already limited.
#[test]
fn a_job_reads_the_mode_under_the_perf_mutex() {
    let e = Env::new();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    let mutex = lock_file(&e.state.join("perf.lock"));
    mutex.lock().unwrap();
    e.release("j");
    let j = e.bg_gate(&["job", "--"], "j");
    e.stays_false("a job started while the perf mutex was held", || {
        e.started("j")
    });
    mutex.unlock().unwrap();
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
    assert!(e.started("j"));
    assert!(e.logged("j", "low compute mode: "), "{}", e.log("j"));
}

#[cfg(unix)]
#[test]
fn makeflags_that_are_not_utf8_are_said_to_be_uncapped() {
    use std::os::unix::ffi::OsStrExt;
    let e = Env::new();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    let mut cmd = e.gatr_helper(&["job", "--"], "probe", "n");
    cmd.env("MAKEFLAGS", std::ffi::OsStr::from_bytes(b"-j8 \xff"));
    assert_eq!(e.run("n", cmd), 0, "{}", e.log("n"));
    assert!(
        e.logged("n", "(MAKEFLAGS not capped: it is not UTF-8)"),
        "{}",
        e.log("n")
    );
    assert!(e.logged("n", "parallelism 1"), "{}", e.log("n"));
}

// The fair queue (phase 07).

/// `GATR_POLL` for a waiter that must not win a race by looking first: one
/// that has just looked does not look again for this many seconds, while
/// everything else looks every [`POLL`].
const SLOW_POLL: &str = "5";

impl Env {
    /// [`bg_gate`](Self::bg_gate), looking only every [`SLOW_POLL`] seconds
    /// while it waits.
    fn bg_gate_slow(&self, args: &[&str], gate: &str) -> usize {
        let mut cmd = self.gatr_helper(args, "gate", gate);
        cmd.env("GATR_POLL", SLOW_POLL);
        self.spawn(gate, cmd)
    }
}

/// The starvation repro: a measurement holds the lock, a job waits, and the
/// next measurement is waiting already as the lock is released, or starts
/// right after. The job looks again only [`SLOW_POLL`] seconds after it
/// first said it waits, so whoever looks first after the release is always
/// the second measurement: the job must still register before it drains.
/// Normal mode always has an effective job budget (dynamic by default, or
/// explicitly configured), so jobs and measurements go in arrival order:
/// a waiting job still goes first when the second measurement starts after the
/// release, while a second measurement queued before the job goes before it.
#[test]
fn a_waiting_job_goes_before_the_next_measurement() {
    for (late, budget) in [
        (false, None),
        (true, None),
        (true, Some("2")),
        (false, Some("2")),
    ] {
        let case = format!(
            "{}{}",
            if late {
                "second measurement started after the release"
            } else {
                "second measurement waiting at the release"
            },
            budget.map_or_else(String::new, |b| format!(", under a budget of {b}"))
        );
        let e = Env::new();
        if let Some(budget) = budget {
            assert_eq!(e.limit(&[budget]), budget);
        }
        let p = e.bg_gate(&["perf", "--"], "p");
        e.wait_until("the first measurement runs", || e.started("p"));
        let early = (!late).then(|| {
            let q = e.bg_gate(&["perf", "--"], "q");
            e.wait_until("the second measurement says it waits", || {
                e.logged("q", "waiting: perf lock held")
            });
            q
        });
        let j = e.bg_gate_slow(&["job", "--"], "j");
        e.wait_until("the job says it waits for the perf lock", || {
            e.logged("j", "waiting: perf lock held")
        });
        e.release("p");
        assert_eq!(e.wait(p), 0, "{}", e.log("p"));
        let q = early.unwrap_or_else(|| e.bg_gate(&["perf", "--"], "q"));
        e.wait_until("the job or the second measurement starts", || {
            e.started("j") || e.started("q")
        });
        if !late {
            assert!(
                !e.started("j"),
                "{case}: the job ran before the measurement queued before it: {}",
                e.log("j")
            );
            e.stays_false("the job ran beside the measurement", || e.started("j"));
            e.release("q");
            assert_eq!(e.wait(q), 0, "{case}: {}", e.log("q"));
            e.wait_until("the job runs after the measurement", || e.started("j"));
            e.release("j");
            assert_eq!(e.wait(j), 0, "{case}: {}", e.log("j"));
            continue;
        }
        assert!(
            !e.started("q"),
            "{case}: the second measurement ran before the waiting job registered: {}",
            e.log("q")
        );
        e.wait_until("the second measurement drains the job", || {
            e.logged("q", "waiting for 1 running job")
        });
        e.stays_false("the second measurement ran beside the job", || {
            e.started("q")
        });
        e.release("j");
        assert_eq!(e.wait(j), 0, "{}", e.log("j"));
        e.wait_until("the second measurement runs after the job", || {
            e.started("q")
        });
        e.release("q");
        assert_eq!(e.wait(q), 0, "{case}: {}", e.log("q"));
    }
}

#[test]
fn measurements_go_in_arrival_order() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the first measurement runs", || e.started("p"));
    // Queued first, but looking again only SLOW_POLL after it says it waits:
    // the one queued after it always looks first after the release.
    let a = e.bg_gate_slow(&["perf", "--"], "a");
    e.wait_until("the second measurement says it waits", || {
        e.logged("a", "waiting: perf lock held")
    });
    let b = e.bg_gate(&["perf", "--"], "b");
    e.wait_until("the third measurement says it waits", || {
        e.logged("b", "waiting: ")
    });
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    e.wait_until("the second or the third measurement runs", || {
        e.started("a") || e.started("b")
    });
    assert!(
        e.started("a"),
        "the third measurement ran before the second, queued before it: {}",
        e.log("b")
    );
    assert!(e.logged("b", "queued behind measurement"), "{}", e.log("b"));
    e.stays_false("two measurements ran at once", || e.started("b"));
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("the third measurement runs after the second", || {
        e.started("b")
    });
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
}

/// The ticket lock files under `queue/`, not counting temporary files.
fn ticket_locks(e: &Env) -> Vec<PathBuf> {
    fs::read_dir(e.state.join("queue")).map_or_else(
        |_| Vec::new(),
        |dir| {
            dir.map(|entry| entry.unwrap().path())
                .filter(|p| {
                    let name = p.file_name().unwrap().to_string_lossy().into_owned();
                    name.ends_with(".lock") && !name.starts_with('.')
                })
                .collect()
        },
    )
}

#[test]
fn a_killed_waiters_ticket_holds_nobody_back() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the first measurement runs", || e.started("p"));
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job says it waits", || {
        e.logged("j", "waiting: perf lock held")
    });
    let a = e.bg_gate(&["perf", "--"], "a");
    e.wait_until("the second measurement says it waits", || {
        e.logged("a", "waiting: perf lock held")
    });
    let tickets = ticket_locks(&e);
    assert_eq!(tickets.len(), 2, "the waiters are not queued: {tickets:?}");
    e.kill(j);
    e.kill(a);
    e.freed("the killed waiters' tickets are free", || {
        tickets.iter().all(|t| !lock_held(t))
    });
    assert_eq!(e.status_json()["queue"].as_array().unwrap().len(), 0);
    let b = e.bg_gate(&["perf", "--"], "b");
    e.wait_until("the third measurement says it waits", || {
        e.logged("b", "waiting: perf lock held")
    });
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    e.wait_until("the third measurement runs past the dead tickets", || {
        e.started("b")
    });
    assert!(
        !e.logged("b", "queued"),
        "a dead ticket held the measurement back: {}",
        e.log("b")
    );
    assert!(
        fs::read_dir(e.state.join("queue"))
            .unwrap()
            .next()
            .is_none(),
        "the measurement's look left dead tickets"
    );
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));

    // Left without anyone looking: `clean` removes them, not a live one.
    let queue = e.state.join("queue");
    let dead = [queue.join("dead.job.lock"), queue.join("dead.job.json")];
    for path in &dead {
        File::create(path).unwrap();
    }
    let live_path = queue.join("live.measurement.lock");
    let live = lock_file(&live_path);
    live.lock().unwrap();
    assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
    for path in &dead {
        assert!(!path.exists(), "clean kept {}", path.display());
    }
    assert!(live_path.exists(), "clean removed a live waiter's ticket");
    live.unlock().unwrap();
}

#[test]
fn status_lists_the_queue() {
    let e = Env::new();
    let before = now();
    let id = e.acquire(&["--what", "held"]);
    let j = e.bg_gate(&["job", "--what", "queued build", "--"], "j");
    e.wait_until("the job says it waits", || {
        e.logged("j", "waiting: perf lock held")
    });
    let a = e.bg_gate(&["perf", "--what", "first bench", "--"], "a");
    e.wait_until("the second measurement says it waits", || {
        e.logged("a", "waiting: perf lock held")
    });
    let b = e.bg_gate(&["perf", "--what", "second bench", "--"], "b");
    e.wait_until("the third measurement says it waits", || {
        e.logged("b", "waiting: queued behind")
    });
    let after = now();
    let json = e.status_json();
    let queue = json["queue"].as_array().unwrap();
    let seen: Vec<_> = queue
        .iter()
        .map(|w| {
            (
                w["kind"].as_str().unwrap(),
                w["record"]["what"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("job", "queued build"),
            ("measurement", "first bench"),
            ("measurement", "second bench"),
        ],
        "{json:#}"
    );
    let a_id = queue[1]["id"].as_str().unwrap();
    assert_eq!(queue[0]["waiting_on"], id.as_str());
    assert_eq!(queue[1]["waiting_on"], id.as_str());
    assert_eq!(queue[2]["waiting_on"], a_id);
    for waiter in queue {
        let since = waiter["since"].as_u64().unwrap();
        assert!((before..=after).contains(&since), "since {since}: {json:#}");
        assert_eq!(waiter["id"], waiter["record"]["id"]);
        assert_eq!(waiter["stalled"], false);
    }
    assert_eq!(json["jobs"].as_array().unwrap().len(), 0);
    let status = e.status();
    for want in [
        "jobs: 0 running".to_owned(),
        "queue: 3 waiting".to_owned(),
        "  - job: ".to_owned(),
        ": queued build\n".to_owned(),
        "  - measurement: ".to_owned(),
        format!(", waiting on {id}, pid "),
        format!(", waiting on {a_id}, pid "),
    ] {
        assert!(status.contains(&want), "status lacks {want:?}: {status}");
    }
    let since = status
        .lines()
        .filter(|l| l.contains(", waiting on "))
        .find_map(|l| l.trim().strip_prefix("since "))
        .unwrap_or_else(|| panic!("no since line for a waiter: {status}"));
    assert!(is_iso_utc(&since[..20]), "since {since:?}");

    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
    e.wait_until("the queued job runs", || e.started("j"));
    e.wait_until("the second measurement drains the job", || {
        e.logged("a", "waiting for 1 running job")
    });
    let json = e.status_json();
    assert_eq!(json["jobs"][0]["state"], "running", "{json:#}");
    assert_eq!(json["jobs"][0]["record"]["what"], "queued build");
    let queue = json["queue"].as_array().unwrap();
    assert_eq!(queue.len(), 1, "{json:#}");
    assert_eq!(queue[0]["record"]["what"], "second bench");
    assert_eq!(queue[0]["waiting_on"], a_id);
    let status = e.status();
    assert!(
        status.contains("jobs: 1 running") && status.contains("queue: 1 waiting"),
        "{status}"
    );
    e.release("j");
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
    assert!(e.status().contains("queue: 0 waiting"));
}

#[test]
fn perf_extend_is_refused_while_a_job_waits() {
    let e = Env::new();
    let id = e.acquire(&[]);
    let expires = || e.perf_json().unwrap()["expires"].as_u64().unwrap();
    let before = expires();
    let j = e.bg_gate(&["job", "--what", "queued build", "--"], "j");
    e.wait_until("the job says it waits", || {
        e.logged("j", "waiting: perf lock held")
    });
    assert_eq!(
        e.run_gatr("extend", &["perf-extend", &id, "--expires", "90"]),
        i32::from(exit::QUEUED),
        "{}",
        e.log("extend")
    );
    assert!(
        e.logged("extend", "1 job(s) are queued") && e.logged("extend", ": queued build"),
        "the refusal does not name the waiting job: {}",
        e.log("extend")
    );
    assert_eq!(expires(), before, "a refused extension moved the expiry");

    let t = now();
    assert_eq!(
        e.run_gatr("shorten", &["perf-extend", &id, "--expires", "1"]),
        0,
        "{}",
        e.log("shorten")
    );
    let shortened = expires();
    assert!(
        (t + 60..before).contains(&shortened),
        "shortening to a minute from now moved the expiry to {shortened} (from {before})"
    );

    e.kill(j);
    let tickets = ticket_locks(&e);
    e.freed("the killed job's ticket is free", || {
        tickets.iter().all(|t| !lock_held(t))
    });
    let t = now();
    assert_eq!(
        e.run_gatr("extend2", &["perf-extend", &id, "--expires", "90"]),
        0,
        "{}",
        e.log("extend2")
    );
    assert!(
        expires() >= t + 90 * 60,
        "an extension with nothing queued did not move the expiry"
    );
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
}

/// The queue entry `status --json` lists for the waiter doing `what`.
#[cfg(unix)]
fn queued(e: &Env, what: &str) -> Value {
    e.status_json()["queue"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["record"]["what"] == what)
        .cloned()
        .unwrap_or_else(|| panic!("nobody queued doing {what}"))
}

/// A queued job that stops looking (stopped here) holds the next measurement
/// back only until its ticket is stalled, keeps the ticket meanwhile, and
/// counts again once resumed.
#[cfg(unix)]
#[test]
fn a_stalled_queued_job_holds_nobody_back() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the first measurement runs", || e.started("p"));
    let j = e.bg_gate(&["job", "--what", "stopped build", "--"], "j");
    e.wait_until("the job says it waits", || {
        e.logged("j", "waiting: perf lock held")
    });
    e.stop(e.pid(j));
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    let q = e.bg_gate(&["perf", "--"], "q");
    e.wait_until("the second measurement runs past the stalled job", || {
        e.started("q")
    });
    assert!(
        e.logged("q", "1 queued job(s) go first") && e.logged("q", ": stopped build"),
        "the measurement did not let the job go first while it still looked: {}",
        e.log("q")
    );
    let stalled = queued(&e, "stopped build");
    assert_eq!(stalled["stalled"], true, "{stalled:#}");
    assert!(e.status().contains("[STALLED"));
    assert_eq!(ticket_locks(&e).len(), 1, "a stalled ticket was removed");
    e.cont(e.pid(j));
    e.wait_until("the resumed job counts again", || {
        queued(&e, "stopped build")["stalled"] == false
    });
    e.release("q");
    assert_eq!(e.wait(q), 0, "{}", e.log("q"));
    e.wait_until("the resumed job runs", || e.started("j"));
    e.release("j");
    assert_eq!(e.wait(j), 0, "{}", e.log("j"));
}

/// A queued measurement that stops looking holds the measurements queued
/// after it back only until its ticket is stalled.
#[cfg(unix)]
#[test]
fn a_stalled_measurement_ahead_holds_nobody_back() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the first measurement runs", || e.started("p"));
    let a = e.bg_gate(&["perf", "--what", "stopped bench", "--"], "a");
    e.wait_until("the second measurement says it waits", || {
        e.logged("a", "waiting: perf lock held")
    });
    e.stop(e.pid(a));
    let b = e.bg_gate(&["perf", "--"], "b");
    e.wait_until("the third measurement waits behind the second", || {
        e.logged("b", "queued behind measurement")
    });
    e.wait_until("the stopped measurement's ticket is stalled", || {
        queued(&e, "stopped bench")["stalled"] == true
    });
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    e.wait_until("the third measurement runs past the stalled one", || {
        e.started("b")
    });
    e.cont(e.pid(a));
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
    e.wait_until("the resumed measurement runs", || e.started("a"));
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
}

// The job budget (phase 08).

/// The slots a `crowd` helper says it holds.
const SLOTS: &str = "GATR_TEST_SLOTS";

/// How long a `crowd` helper runs, watching who runs beside it: long against
/// [`POLL`], so that jobs admitted together are seen together.
const CROWD: Duration = Duration::from_millis(500);

/// The `crowd` helper (see [`helper`]).
fn crowd(m: &Path, name: &str) {
    let dir = m.join("crowd");
    fs::create_dir_all(&dir).unwrap();
    let slots: u64 = env::var(SLOTS).unwrap().parse().unwrap();
    let mine = dir.join(format!("{name}.slots"));
    // Renamed into place whole, so a reader never sees it empty.
    let tmp = dir.join(format!("{name}.tmp"));
    fs::write(&tmp, slots.to_string()).unwrap();
    fs::rename(&tmp, &mine).unwrap();
    let end = Instant::now() + CROWD;
    let mut most = 0;
    while Instant::now() < end {
        let held: u64 = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|x| x == "slots"))
            // One removed since the listing has ended: it holds nothing.
            .filter_map(|path| fs::read_to_string(path).ok())
            .map(|text| text.parse::<u64>().unwrap())
            .sum();
        most = most.max(held);
        thread::sleep(TICK);
    }
    fs::remove_file(&mine).unwrap();
    fs::write(m.join(format!("{name}.seen")), most.to_string()).unwrap();
}

impl Env {
    /// `gatr limit jobs ARGS`, which must succeed; returns what it printed,
    /// its stderr appended to `M/limit.log`.
    fn limit(&self, args: &[&str]) -> String {
        let mut cmd = self.gatr();
        cmd.args(["limit", "jobs"])
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let out = cmd.output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        let log = self.log_path("limit");
        let mut all = fs::read_to_string(&log).unwrap_or_default();
        all.push_str(&err);
        fs::write(&log, all).unwrap();
        assert_eq!(code(out.status), 0, "gatr limit jobs {args:?}: {err}");
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// `gatr job --slots SLOTS --what NAME -- <gate NAME>` in the background.
    fn bg_job(&self, name: &str, slots: u32) -> usize {
        let slots = slots.to_string();
        self.bg_gate(&["job", "--slots", &slots, "--what", name, "--"], name)
    }

    /// The queue entries `status --json` lists, as (what, waiting on).
    fn queue_seen(&self) -> Vec<(String, Value)> {
        self.status_json()["queue"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                (
                    w["record"]["what"].as_str().unwrap_or_default().to_owned(),
                    w["waiting_on"].clone(),
                )
            })
            .collect()
    }
}

#[test]
fn over_budget_the_next_job_queues_and_starts_when_slots_free() {
    let e = Env::new();
    assert_eq!(e.limit(&[]), "off");
    assert_eq!(e.limit(&["2"]), "2");
    assert_eq!(e.limit(&[]), "2");
    let a = e.bg_job("a", 1);
    let b = e.bg_job("b", 1);
    e.wait_until("both jobs run", || e.started("a") && e.started("b"));
    let c = e.bg_job("c", 1);
    e.wait_until("the third job says it waits for slots", || {
        e.logged("c", "waiting: 2 of 2 job slot(s) in use; this job needs 1")
    });
    e.stays_false("a job started over the budget", || e.started("c"));
    let json = e.status_json();
    assert_eq!(json["budget"]["slots"], 2, "{json:#}");
    assert_eq!(json["budget"]["in_use"], 2, "{json:#}");
    assert_eq!(json["budget"]["over"], false, "{json:#}");
    assert_eq!(json["jobs"].as_array().unwrap().len(), 2, "{json:#}");
    assert_eq!(e.queue_seen(), [("c".to_owned(), Value::Null)]);
    assert_eq!(json["queue"][0]["record"]["slots"], 1, "{json:#}");
    let status = e.status();
    for want in [
        "jobs: 2 running",
        "budget: 2 of 2 job slot(s) in use\n",
        ", 1 slot(s)\n",
        "queue: 1 waiting",
        "  - job: ",
        "waiting for job slots",
    ] {
        assert!(status.contains(want), "status lacks {want:?}: {status}");
    }
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("the waiting job starts once a slot frees", || {
        e.started("c")
    });
    let json = e.status_json();
    assert_eq!(json["budget"]["in_use"], 2, "{json:#}");
    assert_eq!(json["queue"].as_array().unwrap().len(), 0, "{json:#}");
    assert!(e.logged("c", "job budget: 1 of 2 slot(s), parallelism "));
    e.release("b");
    e.release("c");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
    assert_eq!(e.wait(c), 0, "{}", e.log("c"));
    assert_eq!(e.status_json()["budget"]["in_use"], 0);
}

/// A narrow job that would fit does not overtake a wide one queued before
/// it.
#[test]
fn wide_and_narrow_jobs_keep_arrival_order() {
    let e = Env::new();
    assert_eq!(e.limit(&["2"]), "2");
    let a = e.bg_job("a", 1);
    e.wait_until("the first job runs", || e.started("a"));
    let w = e.bg_job("w", 2);
    e.wait_until("the wide job waits for slots", || {
        e.logged("w", "waiting: 1 of 2 job slot(s) in use; this job needs 2")
    });
    let n = e.bg_job("n", 1);
    e.wait_until("the narrow job waits behind the wide one", || {
        e.logged("n", "waiting: queued behind job ")
    });
    assert!(e.logged("n", ": w\n"), "{}", e.log("n"));
    e.stays_false("the narrow job overtook the wide one", || e.started("n"));
    let w_id = e.status_json()["queue"][0]["id"].clone();
    assert_eq!(
        e.queue_seen(),
        [("w".to_owned(), Value::Null), ("n".to_owned(), w_id)]
    );
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("the wide job starts once the slots free", || e.started("w"));
    e.stays_false("the narrow job ran beside the wide one", || e.started("n"));
    e.release("w");
    assert_eq!(e.wait(w), 0, "{}", e.log("w"));
    e.wait_until("the narrow job starts after the wide one", || {
        e.started("n")
    });
    e.release("n");
    assert_eq!(e.wait(n), 0, "{}", e.log("n"));
}

#[test]
fn a_job_wider_than_the_budget_runs_alone() {
    let e = Env::new();
    assert_eq!(e.limit(&["2"]), "2");
    let a = e.bg_job("a", 1);
    e.wait_until("the first job runs", || e.started("a"));
    let w = e.bg_job("w", 3);
    e.wait_until("the wide job waits", || {
        e.logged("w", "this job needs 3, more than the budget")
    });
    e.stays_false("the wide job ran beside another", || e.started("w"));
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("the wide job runs alone", || e.started("w"));
    let json = e.status_json();
    assert_eq!(json["budget"]["in_use"], 3, "{json:#}");
    assert_eq!(
        json["budget"]["over"], false,
        "a wide job alone is not over"
    );
    let n = e.bg_job("n", 1);
    e.wait_until("the next job waits for the wide one", || {
        e.logged("n", "waiting: 3 of 2 job slot(s) in use")
    });
    e.stays_false("a job ran beside the wide one", || e.started("n"));
    e.release("w");
    assert_eq!(e.wait(w), 0, "{}", e.log("w"));
    e.wait_until("the next job runs", || e.started("n"));
    e.release("n");
    assert_eq!(e.wait(n), 0, "{}", e.log("n"));
}

/// Jobs started at the same instant never hold more than the budget between
/// them, by what each saw running beside it. Started together with nothing
/// queued, they take no ticket: only the `budget.lock` mutex keeps their
/// admissions apart.
#[test]
fn concurrent_admissions_never_exceed_the_budget() {
    const JOBS: u32 = 8;
    const BUDGET: u64 = 3;
    let e = Env::new();
    assert_eq!(e.limit(&[&BUDGET.to_string()]), BUDGET.to_string());
    let mut cmds: Vec<_> = (0..JOBS)
        .map(|i| {
            let name = format!("crowd{i}");
            let slots = (1 + i % 2).to_string();
            let mut cmd = e.gatr_helper(&["job", "--slots", &slots, "--"], "crowd", &name);
            cmd.env(SLOTS, slots);
            (name, cmd)
        })
        .collect();
    // Built first, so that they are spawned back to back.
    let jobs: Vec<_> = cmds
        .drain(..)
        .map(|(name, cmd)| (name.clone(), e.spawn(&name, cmd)))
        .collect();
    let mut most = 0;
    for (name, idx) in jobs {
        assert_eq!(e.wait(idx), 0, "{}", e.log(&name));
        let seen: u64 = fs::read_to_string(e.m.join(format!("{name}.seen")))
            .unwrap()
            .parse()
            .unwrap();
        assert!(
            seen <= BUDGET,
            "{name} saw {seen} slots held at once, over the budget of {BUDGET}"
        );
        most = most.max(seen);
    }
    // Every job sees itself, so the most seen is at least one job's slots;
    // the whole budget is what jobs running together reach.
    assert_eq!(
        most, BUDGET,
        "the jobs never filled the budget together: the check saw nothing"
    );
}

/// The CPUs a job's share is counted from, as this process sees them: those
/// it may run on (Linux, Windows), else the parallelism available (macOS).
fn cpu_count(own: &BTreeMap<String, String>) -> usize {
    #[cfg(target_os = "linux")]
    {
        cpu_set(field(own, "cpus")).len()
    }
    #[cfg(windows)]
    {
        mask_cpus(field(own, "affinity")).len()
    }
    #[cfg(target_os = "macos")]
    {
        let _ = own;
        thread::available_parallelism().unwrap().get()
    }
}

#[test]
fn parallelism_follows_the_budget_share() {
    const BUDGET: u32 = 4;
    let e = Env::new();
    let cpus = cpu_count(&probe_values());
    if cpus < 2 * BUDGET as usize {
        cannot_tell("shares of the CPUs that differ from one slot to two");
    }
    let share = |slots: u32, budget: u32| {
        (cpus * slots.min(budget) as usize / budget as usize)
            .max(1)
            .to_string()
    };
    assert_eq!(e.limit(&[&BUDGET.to_string()]), BUDGET.to_string());
    for (name, slots) in [("one", 1), ("two", 2), ("wide", BUDGET + 5)] {
        let n = slots.to_string();
        let probe = e.probe_job_with(name, &["job", "--slots", &n, "--"], true);
        let want = share(slots, BUDGET);
        for var in PARALLELISM {
            assert_eq!(field(&probe, var), want, "{var} of a {slots}-slot job");
        }
        assert_eq!(field(&probe, "MAKEFLAGS"), format!("-j{want}"));
        let said = format!("job budget: {slots} of {BUDGET} slot(s), parallelism {want}");
        assert!(e.logged(name, &said), "{}", e.log(name));
        // A lower count already set is kept.
        let set = e.probe_job_with(&format!("{name}-set"), &["job", "--slots", &n, "--"], false);
        assert_eq!(field(&set, "RUST_TEST_THREADS"), "1");
    }

    // Low compute mode always caps parallelism at 1 per job, even under a
    // budget (and even for a wide --slots 2 job running alone).
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert_eq!(e.limit(&["1"]), "1");
    let low = e.probe_job_with("low", &["job", "--"], true);
    assert_eq!(field(&low, "CARGO_BUILD_JOBS"), "1", "low compute's cap");
    assert_eq!(field(&low, "MAKEFLAGS"), "-j1");
    let said = format!(
        ", parallelism 1 (low compute mode's cap; the share of 1 of 1 job slot(s) is {cpus})"
    );
    assert!(e.logged("low", &said), "{}", e.log("low"));
    let wide_low = e.probe_job_with("wide-low", &["job", "--slots", "2", "--"], true);
    for var in PARALLELISM {
        assert_eq!(
            field(&wide_low, var),
            "1",
            "{var} for --slots 2 in low compute mode"
        );
    }
    assert_eq!(field(&wide_low, "MAKEFLAGS"), "-j1");
    let narrow = cpus.to_string();
    assert_eq!(e.limit(&[&narrow]), narrow);
    let share_low = e.probe_job_with("share", &["job", "--"], true);
    assert_eq!(
        field(&share_low, "CARGO_BUILD_JOBS"),
        "1",
        "low compute's cap"
    );
    assert_eq!(field(&share_low, "MAKEFLAGS"), "-j1");
    let said = format!(
        ", parallelism 1 (low compute mode's cap; the share of 1 of {cpus} job slot(s) is 1)"
    );
    assert!(e.logged("share", &said), "{}", e.log("share"));
}

fn normal_default_budget(cpus: usize) -> u32 {
    u32::try_from((cpus / 2).max(1)).unwrap_or(u32::MAX)
}

fn dynamic_parallelism(cpus: usize, slots: u32, active_slots: u64) -> usize {
    let max_p = cpus.max(1);
    let min_p = 2usize.min(max_p);
    let denom = u128::from(active_slots.max(u64::from(slots)).max(1));
    let share = (cpus as u128) * u128::from(slots) / denom;
    usize::try_from(share)
        .unwrap_or(usize::MAX)
        .clamp(min_p, max_p)
}

#[test]
fn limit_jobs_off_restores_dynamic_default() {
    let e = Env::new();
    let cpus = cpu_count(&probe_values());
    let default_budget = normal_default_budget(cpus);
    assert_eq!(e.limit(&["1"]), "1");
    assert!(e.state.join("budget").exists());
    let a = e.bg_job("a", 1);
    e.wait_until("the first job runs", || e.started("a"));
    let b = e.bg_job("b", 1);
    e.wait_until("the second job waits", || e.logged("b", "waiting: 1 of 1"));
    assert_eq!(e.limit(&["off"]), "off");
    assert_eq!(e.limit(&[]), "off");
    assert!(!e.state.join("budget").exists(), "off left the budget file");
    if default_budget >= 2 {
        e.wait_until("the waiting job starts beside the first", || e.started("b"));
        let json = e.status_json();
        assert_eq!(json["budget"]["slots"], default_budget, "{json:#}");
        assert_eq!(json["budget"]["in_use"], 2, "{json:#}");
        let status = e.status();
        assert!(
            status.contains(&format!(
                "budget: 2 of {default_budget} job slot(s) in use (dynamic)\n"
            )),
            "{status}"
        );
        if default_budget >= 3 {
            let probe = e.probe_job("free", true);
            let want = dynamic_parallelism(cpus, 1, 3).to_string();
            assert_eq!(field(&probe, "CARGO_BUILD_JOBS"), want);
            assert!(e.logged("free", "dynamic budget:"), "{}", e.log("free"));
            assert!(!e.logged("free", "job budget"), "{}", e.log("free"));
        }
    } else {
        let json = e.status_json();
        assert_eq!(json["budget"]["slots"], default_budget, "{json:#}");
        let status = e.status();
        assert!(
            status.contains(&format!(
                "budget: 1 of {default_budget} job slot(s) in use (dynamic)\n"
            )),
            "{status}"
        );
        assert_eq!(e.limit(&["2"]), "2");
        e.wait_until("the waiting job starts beside the first", || e.started("b"));
    }

    // Set under the running jobs: they keep running, and it says so.
    assert_eq!(e.limit(&["1"]), "1");
    assert!(
        e.logged("limit", "more than the budget: they keep running"),
        "{}",
        e.log("limit")
    );
    let json = e.status_json();
    assert_eq!(json["budget"]["over"], true, "{json:#}");
    assert!(e.status().contains("[OVER: "));
    assert_eq!(running_jobs(&e), 2, "the budget stopped a running job");
    e.release("a");
    e.release("b");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));

    // A damaged budget file reads as a budget of one slot, and says so.
    fs::write(e.state.join("budget"), "junk\n").unwrap();
    let json = e.status_json();
    assert_eq!(json["budget"]["slots"], 1, "{json:#}");
    assert_eq!(json["budget"]["damaged"], true, "{json:#}");
    assert!(e.logged("status", "unexpected budget file"));
    assert!(e.status().contains("[DAMAGED: "));
    assert_eq!(e.limit(&["off"]), "off");
    assert_eq!(e.status_json()["budget"]["damaged"], false);
}

/// A job waiting for slots, queued before a measurement, goes before it: the
/// measurement waits outside `gate` while the job gets its slot, then drains
/// it as usual.
#[test]
fn a_measurement_lets_jobs_queued_before_it_have_their_slots() {
    let e = Env::new();
    assert_eq!(e.limit(&["1"]), "1");
    let a = e.bg_job("a", 1);
    e.wait_until("the first job runs", || e.started("a"));
    let b = e.bg_job("b", 1);
    e.wait_until("the second job waits for slots", || {
        e.logged("b", "waiting: 1 of 1")
    });
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement lets the waiting job go first", || {
        e.logged("p", "1 queued job(s) go first")
    });
    e.stays_false(
        "the measurement took the lock before the job queued before it",
        || e.perf_json().is_some(),
    );
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("the waiting job runs", || e.started("b"));
    e.wait_until("the measurement drains it", || {
        e.logged("p", "waiting for 1 running job")
    });
    e.stays_false("the measurement ran beside the job", || e.started("p"));
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
    e.wait_until("the measurement runs after the job", || e.started("p"));
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
}

/// Under a budget, every job queued during a hold registers before a
/// measurement queued after them stores its deadline, however many holds of
/// the slots that takes; and a job queued after the measurement does not
/// hold it back.
#[test]
fn jobs_queued_during_a_hold_go_before_the_next_measurement_under_a_budget() {
    let e = Env::new();
    assert_eq!(e.limit(&["1"]), "1");
    let id = e.acquire(&["--what", "m1"]);
    let j1 = e.bg_job("j1", 1);
    e.wait_until("the first job waits for the hold", || {
        e.logged("j1", "waiting: perf lock held")
    });
    let j2 = e.bg_job("j2", 1);
    e.wait_until("the second job waits for the hold", || {
        e.logged("j2", "waiting: perf lock held")
    });
    let m2 = e.bg_gate(&["perf", "--what", "m2", "--"], "m2");
    e.wait_until("the second measurement waits for the hold", || {
        e.logged("m2", "waiting: perf lock held")
    });
    let held = Value::from(id.as_str());
    assert_eq!(
        e.queue_seen(),
        [
            ("j1".to_owned(), held.clone()),
            ("j2".to_owned(), held.clone()),
            ("m2".to_owned(), held),
        ],
        "the waiters do not say they wait on the hold"
    );
    assert_eq!(
        e.run_gatr("release", &["perf-release", &id]),
        0,
        "{}",
        e.log("release")
    );
    e.wait_until("the first job runs", || e.started("j1"));
    e.wait_until(
        "the second measurement lets the second job go first",
        || e.logged("m2", "queued job(s) go first"),
    );
    e.stays_false(
        "the second measurement took the lock before the second job registered",
        || e.perf_json().is_some(),
    );
    let json = e.status_json();
    let j2_id = json["queue"][0]["id"].clone();
    assert_eq!(
        e.queue_seen(),
        [("j2".to_owned(), Value::Null), ("m2".to_owned(), j2_id)],
        "the measurement does not say it waits on the job queued before it"
    );
    // Queued after the measurement: it does not hold the measurement back.
    let j3 = e.bg_job("j3", 1);
    e.wait_until("the third job waits", || e.logged("j3", "waiting: "));
    e.release("j1");
    assert_eq!(e.wait(j1), 0, "{}", e.log("j1"));
    e.wait_until("the second job runs", || e.started("j2"));
    e.wait_until("the second measurement drains the second job", || {
        e.logged("m2", "waiting for 1 running job")
    });
    e.release("j2");
    assert_eq!(e.wait(j2), 0, "{}", e.log("j2"));
    e.wait_until("the second measurement runs", || e.started("m2"));
    e.stays_false("the third job ran beside the measurement", || {
        e.started("j3")
    });
    e.release("m2");
    assert_eq!(e.wait(m2), 0, "{}", e.log("m2"));
    e.wait_until("the third job runs after the measurement", || {
        e.started("j3")
    });
    e.release("j3");
    assert_eq!(e.wait(j3), 0, "{}", e.log("j3"));
}

/// A `gatr job` run from inside a job it has left (its `GATR_JOB_FD`
/// closed, as Python's `close_fds` does) registers, but holds no slots and
/// waits for none: under a budget of one, waiting for the slot its own
/// parent holds would wait forever.
#[cfg(unix)]
#[test]
fn a_nested_job_that_left_its_parent_waits_for_no_slots() {
    let e = Env::new();
    assert_eq!(e.limit(&["1"]), "1");
    let script = format!(
        r#"eval "exec ${{GATR_JOB_FD}}>&-"; exec "$GATR_TEST_BIN" job -- "$0" {}"#,
        HELPER_ARGS.join(" ")
    );
    let mut cmd = e.gatr();
    cmd.args(["job", "--", "sh", "-c", &script])
        .arg(env::current_exe().unwrap())
        .env(ROLE, "count")
        .env(NAME, "n");
    assert_eq!(e.run("j", cmd), 0, "{}", e.log("j"));
    assert_eq!(
        fs::read_to_string(e.m.join("n.count")).unwrap(),
        "2",
        "the nested job did not register"
    );
    assert!(e.logged("j", "nested in job "), "{}", e.log("j"));
    assert!(!e.logged("j", "waiting: "), "{}", e.log("j"));
}

/// `--drain` bounds the whole wait for jobs: a measurement behind a job that
/// cannot get its slots gives up when it runs out, naming the job, as a drain
/// that runs out does.
#[test]
fn a_measurement_behind_jobs_that_cannot_start_gives_up_after_its_drain() {
    let e = Env::new();
    assert_eq!(e.limit(&["1"]), "1");
    let a = e.bg_job("a", 1);
    e.wait_until("the first job runs", || e.started("a"));
    let b = e.bg_job("b", 1);
    e.wait_until("the second job waits for slots", || {
        e.logged("b", "waiting: 1 of 1")
    });
    e.release("p");
    let p = e.bg_gate(&["perf", "--drain", "0", "--"], "p");
    assert_eq!(e.wait(p), i32::from(exit::DRAIN), "{}", e.log("p"));
    assert!(!e.started("p"), "the measurement ran");
    assert!(
        e.logged("p", "did not start by") && e.logged("p", ": b\n"),
        "the measurement does not name the job it gave up on: {}",
        e.log("p")
    );
    assert!(e.gate_free(), "the measurement that gave up kept the lock");
    assert!(e.perf_json().is_none(), "it left a record");
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("the queued job runs", || e.started("b"));
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
}

/// The drain clock stops while a measurement waits on another measurement
/// (`gate` held exclusive), and starts afresh at its next wait for jobs; but
/// not while `gate` is only held shared, as jobs registering hold it. Read
/// from the record's `drain_until`, which counts from the clock's start.
#[test]
fn waiting_on_another_measurement_does_not_use_up_the_drain() {
    const HOLD: Duration = Duration::from_secs(3);
    for exclusive in [true, false] {
        let e = Env::new();
        assert_eq!(e.limit(&["1"]), "1");
        let a = e.bg_job("a", 1);
        e.wait_until("the first job runs", || e.started("a"));
        let b = e.bg_job("b", 1);
        e.wait_until("the second job waits for slots", || {
            e.logged("b", "waiting: 1 of 1")
        });
        let m = e.bg_gate(&["perf", "--drain", "1", "--"], "m");
        e.wait_until("the measurement waits for the queued job", || {
            e.logged("m", "1 queued job(s) go first")
        });
        let held_from = now();
        let gate = lock_file(&e.state.join("gate"));
        if exclusive {
            // A holder whose deadline is far off, as a measurement's is.
            e.set_gate_deadline(now() + 3600);
            gate.lock().unwrap();
            e.wait_until("the measurement waits on the holder", || {
                e.logged("m", "waiting: perf lock is being taken")
            });
        } else {
            gate.lock_shared().unwrap();
            e.wait_until("the measurement finds the lock held shared", || {
                e.logged("m", "waiting: jobs hold the perf lock shared")
            });
        }
        thread::sleep(HOLD);
        let held_to = now();
        gate.unlock().unwrap();
        e.release("a");
        assert_eq!(e.wait(a), 0, "{}", e.log("a"));
        e.wait_until("the measurement drains the second job", || {
            e.logged("m", "waiting for 1 running job")
        });
        let drain_until = e.perf_json().unwrap()["drain_until"].as_u64().unwrap();
        if exclusive {
            assert!(
                drain_until >= held_to + 60,
                "the wait on another measurement used up the drain: it ends at \
                 {drain_until}, the hold ended at {held_to}"
            );
        } else {
            assert!(
                drain_until <= held_from + 60,
                "jobs registering restarted the drain: it ends at {drain_until}, \
                 the clock started by {held_from}"
            );
        }
        e.release("b");
        assert_eq!(e.wait(b), 0, "{}", e.log("b"));
        e.wait_until("the measurement runs", || e.started("m"));
        e.release("m");
        assert_eq!(e.wait(m), 0, "{}", e.log("m"));
    }
}

/// Low compute mode enforces a 2-slot job budget even when `gatr limit jobs`
/// is unset: 2 jobs run, a 3rd queues and starts once a slot frees, and
/// `status` (text and JSON) shows the effective budget and queued job.
#[test]
fn low_compute_enforces_two_slot_budget_when_unset() {
    let e = Env::new();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert!(!e.state.join("budget").exists());

    let a = e.bg_job("a", 1);
    let b = e.bg_job("b", 1);
    e.wait_until("first two jobs run", || e.started("a") && e.started("b"));
    let c = e.bg_job("c", 1);
    e.wait_until("third job waits for slots", || {
        e.logged("c", "waiting: 2 of 2 job slot(s) in use; this job needs 1")
    });
    e.stays_false("third job started over low compute cap", || e.started("c"));

    let json = e.status_json();
    assert_eq!(json["mode"], "low-compute", "{json:#}");
    assert_eq!(json["budget"]["slots"], 2, "{json:#}");
    assert_eq!(json["budget"]["in_use"], 2, "{json:#}");
    assert_eq!(json["budget"]["over"], false, "{json:#}");
    assert_eq!(json["budget"]["damaged"], false, "{json:#}");
    let queue = json["queue"].as_array().unwrap();
    assert_eq!(queue.len(), 1, "{json:#}");
    assert_eq!(queue[0]["kind"], "job", "{json:#}");
    assert_eq!(queue[0]["waiting_on"], Value::Null, "{json:#}");

    let status = e.status();
    assert!(
        status.contains("budget: 2 of 2 job slot(s) in use (low compute mode)\n"),
        "{status}"
    );
    assert!(status.contains("waiting for job slots"), "{status}");

    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("third job starts once a slot frees", || e.started("c"));

    e.release("b");
    e.release("c");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
    assert_eq!(e.wait(c), 0, "{}", e.log("c"));
}

/// Low compute mode caps a higher configured job budget at 2 slots, and keeps
/// a lower configured budget (1 slot) as-is.
#[test]
fn low_compute_caps_higher_budget_and_keeps_lower_budget() {
    let e = Env::new();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");

    // Higher configured budget (4) is capped at 2.
    assert_eq!(e.limit(&["4"]), "4");
    let a = e.bg_job("a", 1);
    let b = e.bg_job("b", 1);
    e.wait_until("first two jobs run", || e.started("a") && e.started("b"));
    let c = e.bg_job("c", 1);
    e.wait_until("third job waits under capped budget", || {
        e.logged("c", "waiting: 2 of 2 job slot(s) in use; this job needs 1")
    });
    e.stays_false("third job started under capped budget", || e.started("c"));

    let json = e.status_json();
    assert_eq!(json["budget"]["slots"], 2, "{json:#}");
    assert_eq!(json["budget"]["in_use"], 2, "{json:#}");
    assert_eq!(json["budget"]["over"], false, "{json:#}");
    assert_eq!(json["budget"]["damaged"], false, "{json:#}");
    let status = e.status();
    assert!(
        status.contains("budget: 2 of 2 job slot(s) in use (low compute mode; configured: 4)\n"),
        "{status}"
    );

    e.release("a");
    e.release("b");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
    e.wait_until("third job runs once slots free", || e.started("c"));
    e.release("c");
    assert_eq!(e.wait(c), 0, "{}", e.log("c"));

    // Lower configured budget (1) stays 1.
    assert_eq!(e.limit(&["1"]), "1");
    let d = e.bg_job("d", 1);
    e.wait_until("job d runs", || e.started("d"));
    let f = e.bg_job("f", 1);
    e.wait_until("job f waits for 1-slot budget", || {
        e.logged("f", "waiting: 1 of 1 job slot(s) in use; this job needs 1")
    });
    e.stays_false("job f started under 1-slot budget", || e.started("f"));

    let json = e.status_json();
    assert_eq!(json["budget"]["slots"], 1, "{json:#}");
    assert_eq!(json["budget"]["in_use"], 1, "{json:#}");
    let status = e.status();
    assert!(
        status.contains("budget: 1 of 1 job slot(s) in use\n"),
        "{status}"
    );

    e.release("d");
    assert_eq!(e.wait(d), 0, "{}", e.log("d"));
    e.wait_until("job f runs once d finishes", || e.started("f"));
    e.release("f");
    assert_eq!(e.wait(f), 0, "{}", e.log("f"));
}

/// Low compute mode caps parallelism at 1 per job even for `--slots 2` running
/// alone without a configured budget.
#[test]
fn low_compute_caps_parallelism_at_one_even_for_two_slots() {
    let e = Env::new();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    let probe = e.probe_job_with("wide", &["job", "--slots", "2", "--"], true);
    for var in PARALLELISM {
        assert_eq!(
            field(&probe, var),
            "1",
            "{var} for --slots 2 in low compute mode"
        );
    }
    assert_eq!(field(&probe, "MAKEFLAGS"), "-j1");
    assert!(
        e.logged("wide", "parallelism 1"),
        "expected parallelism 1 in log: {}",
        e.log("wide")
    );
}

/// Normal mode's default dynamic parallelism scales down as more jobs run
/// concurrently (1 job vs 2 jobs vs 4 jobs on machines with enough CPUs).
#[test]
fn normal_dynamic_parallelism_scales_with_concurrent_jobs() {
    let cpus = cpu_count(&probe_values());
    let default_budget = normal_default_budget(cpus);
    if default_budget < 2 {
        return;
    }
    let e = Env::new();

    // 1 job alone gets full CPU width.
    let p1 = e.probe_job("p1", true);
    let want1 = dynamic_parallelism(cpus, 1, 1);
    assert_eq!(field(&p1, "CARGO_BUILD_JOBS"), want1.to_string());
    assert!(
        e.logged(
            "p1",
            &format!(
                "dynamic budget: 1 of {default_budget} slot(s), 1 active, parallelism {want1}"
            )
        ),
        "{}",
        e.log("p1")
    );

    // 2 jobs running concurrently split CPUs in half.
    let a = e.bg_job("a", 1);
    e.wait_until("job a runs", || e.started("a"));
    let p2 = e.probe_job("p2", true);
    let want2 = dynamic_parallelism(cpus, 1, 2);
    assert_eq!(field(&p2, "CARGO_BUILD_JOBS"), want2.to_string());
    assert!(
        e.logged(
            "p2",
            &format!(
                "dynamic budget: 1 of {default_budget} slot(s), 2 active, parallelism {want2}"
            )
        ),
        "{}",
        e.log("p2")
    );
    assert!(want2 < want1, "expected 2 jobs ({want2}) < 1 job ({want1})");

    // 4 jobs running concurrently (when the machine has >= 8 CPUs).
    if default_budget >= 4 {
        let b = e.bg_job("b", 1);
        let c = e.bg_job("c", 1);
        e.wait_until("jobs b and c run", || e.started("b") && e.started("c"));
        let p4 = e.probe_job("p4", true);
        let want4 = dynamic_parallelism(cpus, 1, 4);
        assert_eq!(field(&p4, "CARGO_BUILD_JOBS"), want4.to_string());
        assert!(
            e.logged(
                "p4",
                &format!(
                    "dynamic budget: 1 of {default_budget} slot(s), 4 active, parallelism {want4}"
                )
            ),
            "{}",
            e.log("p4")
        );
        assert!(
            want4 < want2,
            "expected 4 jobs ({want4}) < 2 jobs ({want2})"
        );
        e.release("b");
        e.release("c");
        assert_eq!(e.wait(b), 0, "{}", e.log("b"));
        assert_eq!(e.wait(c), 0, "{}", e.log("c"));
    }

    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
}

/// On Linux, normal mode's default dynamic CPU pinning narrows both jobs into
/// disjoint CPU slices when a 2nd job starts, and widens the remaining job
/// back to all its original CPUs when the 2nd job exits.
#[cfg(target_os = "linux")]
#[test]
fn normal_dynamic_cpu_pinning_narrows_and_widens() {
    let own = probe_values();
    let all_cpus = cpu_set(field(&own, "cpus"));
    let default_budget = normal_default_budget(all_cpus.len());
    if default_budget < 2 {
        return;
    }
    let e = Env::new();
    let a = e.spawn(
        "a",
        e.gatr_helper(&["job", "--what", "a", "--"], "probes", "a"),
    );
    let a0 = e.probe("a.0.probe");
    assert_eq!(
        cpu_set(field(&a0, "cpus")),
        all_cpus,
        "solo job starts on all CPUs"
    );

    // Start 2nd job: it inherits its narrower slice immediately and rebalances job a.
    let b = e.spawn(
        "b",
        e.gatr_helper(&["job", "--what", "b", "--"], "probes", "b"),
    );
    let b0 = e.probe("b.0.probe");
    e.touch("a.1.ask");
    let a1 = e.probe("a.1.probe");
    let a_slice = cpu_set(field(&a1, "cpus"));
    let b_slice = cpu_set(field(&b0, "cpus"));
    let expected_len = all_cpus.len() / 2;
    assert_eq!(a_slice.len(), expected_len, "a narrowed: {a_slice:?}");
    assert_eq!(b_slice.len(), expected_len, "b narrowed: {b_slice:?}");
    assert!(
        a_slice.iter().all(|c| !b_slice.contains(c)),
        "slices must be disjoint: a={a_slice:?}, b={b_slice:?}"
    );

    // Exit 2nd job: remaining job a widens back to all CPUs.
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
    e.touch("a.2.ask");
    let a2 = e.probe("a.2.probe");
    assert_eq!(
        cpu_set(field(&a2, "cpus")),
        all_cpus,
        "a widened back after b exited"
    );

    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
}

/// Normal mode's default dynamic budget caps concurrent jobs at `CPUs / 2`
/// slots without needing an explicit `gatr limit jobs` setting.
#[test]
fn normal_default_budget_caps_concurrent_jobs() {
    let e = Env::new();
    let cpus = cpu_count(&probe_values());
    let default_budget = normal_default_budget(cpus);
    assert!(!e.state.join("budget").exists());

    // Fill the entire default dynamic budget with one wide job.
    let a = e.bg_job("a", default_budget);
    e.wait_until("wide job fills default budget", || e.started("a"));

    let json = e.status_json();
    assert_eq!(json["budget"]["slots"], default_budget, "{json:#}");
    assert_eq!(json["budget"]["in_use"], default_budget, "{json:#}");
    assert_eq!(json["budget"]["over"], false, "{json:#}");
    let status = e.status();
    assert!(
        status.contains(&format!(
            "budget: {default_budget} of {default_budget} job slot(s) in use (dynamic)\n"
        )),
        "{status}"
    );

    // Another job must queue until the slots free.
    let b = e.bg_job("b", 1);
    e.wait_until("second job waits for default budget", || {
        e.logged(
            "b",
            &format!("waiting: {default_budget} of {default_budget} job slot(s) in use"),
        )
    });
    e.stays_false("second job started over default budget", || e.started("b"));

    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("second job starts once slots free", || e.started("b"));
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
}

/// `gatr perf` continues to stall new regular jobs and drain running ones in
/// normal dynamic mode.
#[test]
fn perf_stalls_and_drains_jobs_in_normal_dynamic_mode() {
    let e = Env::new();
    assert!(!e.state.join("budget").exists());

    let a = e.bg_job("a", 1);
    e.wait_until("job a runs", || e.started("a"));

    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("perf drains job a", || {
        e.logged("p", "waiting for 1 running job")
    });
    e.stays_false("perf started while job a runs", || e.started("p"));

    // A new job started while perf is draining stalls behind it.
    let b = e.bg_job("b", 1);
    e.wait_until("job b stalls behind perf", || {
        e.logged("b", "waiting: perf lock held")
    });
    e.stays_false("job b started while perf holds lock", || e.started("b"));

    // Release job a -> perf runs while job b stays stalled.
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    e.wait_until("perf runs after drain", || e.started("p"));
    e.stays_false("job b ran during perf", || e.started("b"));

    // Release perf -> job b runs and finishes.
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));
    e.wait_until("job b runs after perf", || e.started("b"));
    e.release("b");
    assert_eq!(e.wait(b), 0, "{}", e.log("b"));
}
