# gatr backlog

Open decisions, deferred work, declined alternatives and coverage notes. When an
item ships, delete it here rather than marking it done (`CHANGELOG.md` and
`git log` hold shipped history).

---

## Write a refactor plan: file sizes, seams and names (asked by the owner, 2026-12-23)

`AGENTS.md` now carries the org-wide rules on file size, seams, splitting and
naming. Write the plan that brings this repo in line with them, as
`docs/plan/NN-file-splits.md`, listed in `docs/plan/00-index.md`. No split
starts before the plan is reviewed.

Past the limits (over 1,500 production or 3,000 test lines), measured at
`f00358d` with inline `#[cfg(test)]` modules counted as tests:

| File                | Production | Tests |
| ------------------- | ---------- | ----- |
| `tests/protocol.rs` | 0          | 4,295 |

Between 1,000 and 1,500 production lines, to check for a second responsibility:
`src/gate.rs` (1,341).

The plan needs:

- **Seams.** Read each file whole and list its responsibilities; name each new
  module for what it owns. The line counts say where to look, not where to cut.
- **Long functions** that need cutting at their steps, whatever their file's
  size (not measured yet).
- **Names** that break the naming rules, listed from a read of the config keys,
  environment variables, CLI flags, constants, tests and modules (not checked
  yet). Existing names that break the rules are renamed too, each in a commit of
  its own.
- **Order:** one slice per file, set against the other open plans and branches
  that touch the same files. `wip/memory-cap` (under "In progress") changes
  `tests/protocol.rs`, not `src/gate.rs`.

For `tests/protocol.rs`, a first seam is already proposed under "Deferred"
("`tests/protocol.rs` has grown past 2000 lines"); start from it.

## In progress (parked 2026-12-13)

- **Memory cap, the second half of phase 08, is parked on `wip/memory-cap`**
  (commit `00ecdc1`, one commit on top of `main` at `b53f0af`). It adds
  `gatr limit memory SIZE|off` (`src/memory.rs`): a systemd user slice with
  `MemoryMax` and `MemorySwapMax=0` on Linux, a parent job object on Windows, a
  stated no-op on macOS. It also adds two CI steps: Linux re-runs the memory
  tests under the user manager with linger enabled, and Windows runs them
  outside nextest. Both require `GATR_TEST_REQUIRE_MEMORY_CAP=1` and check for
  exactly 2 passed tests. Review rounds 1 and 2 found 5 blockers and then 1; all
  are fixed on the branch. Review round 3 had not reported when the session
  wrapped up. Left: a fresh review of the whole branch, then the full gate. Then
  dispatch CI on the branch: the Windows code and both new CI steps have never
  run, and it is unknown whether GitHub's ubuntu runner delegates the memory
  controller to the user manager. Then fast-forward `main` and close phase 08.
  The branch adds its steps to `ci.yml`'s old `test` matrix, which `main` has
  replaced with the `linux`, `windows` and `macos` jobs, so rebase it onto
  `main` first and put each step after `rust-checks` in its OS's job, gated on
  `setup-ok` as the steps there are.
- **The memory cap's handoff.** When it ships, add it to the global agent rules
  ("Performance measurements" in the dotfiles repo's
  `.config/agents/AGENTS.md`), which cover the fair queue and the job budget as
  of v0.2.0. The owner approved v0.2.0 on 2026-12-23 without phases 08–13, so
  the phases left ship in later releases as they are done.
- **The queue's promise is stated too broadly.** README's Measurements bullet,
  rule 1 in `src/gate.rs`'s module doc and the v0.1.2 changelog say that every
  job queued during a hold starts before the next measurement takes the lock.
  `Measurement::acquire` always calls `jobs_first` with `budgeted` set, so a
  measurement lets only the jobs queued before its own ticket go first: one
  already waiting when a job queues goes ahead of that job. Reword the README
  and the module doc, and drop the `budgeted` parameter if no caller passes
  `false`. Read in the code, not run.
- **`--slots` does not widen a job's CPU slice.** Under the default budget
  `dynamic_parallelism` gives a job of K slots K shares of build parallelism,
  but `rebalance_normal` splits the CPUs evenly per job, so on Linux and Windows
  a wide job beside others runs more build processes than its CPUs. Weigh
  `partition_cpus` by slots, or document it. Read in the code, not measured.
- **README offers an Alpine package for ARM that does not exist.** The archives
  paragraph under Install lists `.apk` beside `aarch64`, but the `alpine` job
  builds x86_64 only (v0.2.0 has the one `gatr-0.2.0-r0.apk`). Say so there, or
  build the ARM one.
- **The `.deb` declares the wrong glibc** (read from the published v0.2.0
  packages, 2026-12-23). `[package.metadata.deb]` sets no `depends`, so
  cargo-deb takes the list from the build host: the amd64 package asks for
  `libc6 (>= 2.34)`, which apt refuses on Debian 10 and 11 and Ubuntu 20.04, and
  the arm64 one declares nothing. The binaries need 2.28. Set
  `depends = "libc6 (>= 2.28)"` in `Cargo.toml`, as tmxr 0.21.0 does, with a
  `Fixed` changelog entry, and read `Depends` in both packages from the CI
  artifacts.

## Settled decisions (2026-12-07)

- **No compatibility with the bash `agent-lock` beyond command names and exit
  statuses.** The user: gatr exists to drop the bash and pwsh versions'
  limitations and should be better in every way; anything kept only for
  compatibility is dropped. The dotfiles session does the full migration once
  gatr is released.
- **Dependency set (approved):** `clap` (`derive`), `clap_complete`,
  `clap_complete_nushell`, `clap_mangen` (as hudr), `serde` (`derive`) +
  `serde_json` (records), `rustix` on Unix (affinity, priority, uname, fcntl),
  `windows-sys` on Windows (Job Objects, process creation, computer name),
  `libc` on Unix (it was planned Linux-only for `ioprio_set`, but phase 02's
  `sigaction` and `errno` handling and phase 04's macOS `libproc` and
  `PRIO_DARWIN_PROCESS` calls need it on every Unix); dev `tempfile`. No
  file-lock crate: `std::fs::File::lock*` (stable since Rust 1.89). No time
  crate: `status` shows UTC ISO 8601 computed with Howard Hinnant's
  `civil_from_days`, tested against known dates. Declined: `fs2`/`fs4` (std has
  it), `nix` (`rustix` is safer and smaller), `jiff`/`chrono` (local-time
  display not worth a dependency).
- **Jobs have no expiry, and `job` takes no `--expires`:** the kernel frees a
  dead job's lock and a live job is never dropped.
- **A measurement past its deadline + `STALE_MARGIN_MIN` is bypassed by jobs**
  rather than taken back (a kernel lock cannot be taken from a live holder) or
  killed. It exits `LOST` (3) when it notices. A second measurement still waits
  for the lapsed one to exit.
- **State dir `~/.cache/gatr`**, env `GATR_*` (listed in `README.md`).

## Open questions

- Harness markers for agent and session detection beyond Claude Code
  (`CLAUDECODE`, `CLAUDE_CODE_SESSION_ID`, both confirmed). Phase 02 also reads
  `GEMINI_CLI` (agent `gemini`), `OPENCODE` (agent `opencode`) and
  `GEMINI_SESSION_ID`, marked best-effort in `identity.rs`: none was confirmed
  against the harness's source. No Codex marker is known. To confirm, read each
  harness's source for the variables it exports to child commands; until then a
  wrong guess only mislabels `status` output.

## Deferred

- **A nested job that left its parent runs without job slots** (phase 08). When
  `GATR_JOB_ID` names a running job this process is no longer part of (Unix,
  inherited descriptors closed, e.g. Python's `subprocess` with `close_fds`),
  `gatr job` registers it with no slots so it cannot deadlock waiting for its
  own parent's slot. A harness that starts many such children, or a daemon that
  keeps the variable, therefore runs past the budget for as long as the named
  job runs. A stricter check would admit it only when the named job's recorded
  pid is an ancestor of this process.
- **A process stopped inside the budget mutex blocks every job.** Every
  admission takes `budget.lock` with a blocking lock, budget set or not, so a
  `gatr job` stopped (SIGSTOP, a suspend of its terminal) in that short window
  holds every other `gatr job` on the machine until it resumes or dies.
  `perf.lock` has the same shape. A `try_lock` loop with a stall report would at
  least name it.
- **A measurement whose queue ticket could not be written can keep resetting an
  older measurement's drain clock** (phase 08). Without its ticket it does not
  see the older one as ahead, takes `gate` exclusive on each poll, and each such
  look reads to the older one as waiting on another measurement, which resets
  its `--drain` clock. It only follows a logged failure to write `queue/`. By
  design, a chain of measurements behind a job that cannot start waits about one
  `--drain` each.

- **Windows suspend detection in the queue uses `Instant`, which counts sleep.**
  `queue::Watcher::look` restarts a reader's run of looks when the wall clock
  and `Instant` disagree; on Windows std's `Instant` is QueryPerformanceCounter,
  which keeps counting through standby and hibernate, so there only a suspend
  longer than the reader's own allowance is caught. A live waiter can then be
  judged stalled after a shorter suspend, but only with non-default `GATR_POLL`
  values (the waiter polling more than about twice as slowly as the reader).
  `QueryUnbiasedInterruptTime` excludes sleep and would close it; new platform
  code, deferred from phase 07.

- **GPU use is limited by nothing in low compute mode.** CPU affinity, priority
  and parallelism caps leave GPU work (compute shaders, CUDA, Vulkan benches)
  free to compete with a game. Neither bash nor gatr's plan addresses it; a
  per-OS GPU priority (Windows `D3DKMTSetProcessSchedulingPriorityClass`, Linux
  DRM scheduler priorities) needs research.
- **`tests/protocol.rs` has grown past 2000 lines.** The helper roles, `Env` and
  the probe could move to a shared `tests/common` module, with the low compute
  cases in their own test file; deferred to keep phase 04's diff a change rather
  than a move.
- **CPU rate cap on Windows** (`JobObjectCpuRateControlInformation`) if affinity
  plus idle priority is not enough while gaming.
- **One lock per home, not per machine** (carried from bash): WSL, containers
  with their own home, and other users still have separate locks. A container
  that bind-mounts the same home now shares the lock correctly (kernel locks do
  not depend on pid namespaces), which bash could not do.
- **Network home directories:** advisory locks over NFS/SMB are unreliable, and
  gatr only warns (`cmd::warn_if_network`, on every call) rather than refusing:
  a FUSE mount that locks locally works on one machine, and refusing would stop
  every agent on a machine whose home is mounted. No other Unix than Linux and
  macOS checks (`sys::network_fs` returns `None` there).
- **Windows and macOS benchmarks** (left over from phase 05). The README has
  Linux numbers only. The plan's baselines (`agent-lock job -- true` 0.43–0.46
  s, `status` 67–71 ms) are from the Windows dev machine, so the comparison that
  matters most is still to be taken there, under `agent-lock perf`, from Git
  Bash. `scripts/bench.sh` reads the CPU model from `/proc/cpuinfo` and the load
  from `/proc/loadavg` (falling back to `uptime`): macOS has neither file, so it
  needs `sysctl -n machdep.cpu.brand_string` there; Git Bash has both, but its
  `set -m` process groups (which `stop_jobs` kills) are untested. Two likely
  Windows blockers, both unverified: `hyperfine -N` runs a command without a
  shell, so the bash `agent-lock` script would need `bash "$agent_lock" …` there
  (or the run would drop `-N` on Windows); and `$here` and `$gatr` are MSYS
  paths inside the quoted command string handed to the native `hyperfine`, which
  MSYS does not convert, so they would need `cygpath -w` (and the binary is
  `gatr.exe` there).

- **Left as they were when the release moved onto `kryptic-sh/actions`** (v0.2.0
  was the first through it, run 51243985307, every channel checked). The `msrv`,
  `asan` and `build` jobs keep their own `setup-rust-toolchain` steps: the first
  two need a toolchain other than the repo's own (the manifest's `rust-version`,
  nightly with a sanitizer), and `build` was left alone when the check jobs
  moved to `rust-checks`. `changes` still picks two job groups (`rust`, `deps`)
  in `scripts/ci-changes.sh`, so there is no per-job list for `ci-result` to be
  checked against, as tmxr's `ci-scope.py` has; a job added with the wrong group
  name would read as skipped. Left as it is until the groups need splitting.
- **The release environment and its secrets.** The `release` environment should
  accept only `v*` tags (a deployment tag policy, no reviewers); the job list
  that uses it (`publish-crates`, `aur-bin`, `brew-tap`, `scoop-bucket`) is
  gated on a tag ref. Until the owner moves the secrets there, the jobs read the
  repository's or organisation's. The owner runs, for each of
  `CARGO_REGISTRY_TOKEN`, `AUR_SSH_KEY`, `BREW_SSH_KEY` and `SCOOP_SSH_KEY`:
  `gh secret set <NAME> --env release -R kryptic-sh/gatr`, then deletes the
  repository-level copies.
- **The bump commit's `rehearse-release` run skips the `aur-bin`, `brew-tap` and
  `scoop-bucket` dry runs** (2026-12-14): they read the `.sha256` files of the
  release of the current version, which does not exist until the tag, so the
  step that finds no release skips them with a notice. The first run of those
  channels against a new version is the real one. Between cuts they do run: main
  run 49184571093 dry-ran all three against the current release, and
  `brew style` accepted `pkg/homebrew/gatr.rb.in`, `test do` included. The
  Homebrew formula stays a template because the generated one has no room for
  gatr's `test do` assertions on `job` and `status`.
- **A dispatched run on a tag ref still publishes unwatched.** The publish jobs
  gate on `startsWith(github.ref, 'refs/tags/v')`, not on the event, so a
  `workflow_dispatch` on a tag ref publishes (a dispatch from a branch publishes
  nothing). `github-release` refuses to overwrite assets, so a dispatch on an
  already released tag fails there before anything else publishes.
  `tag-release-status` still requires `github.event_name == 'push'`, so nothing
  checks that dispatched run's release jobs. Fix: gate the publish jobs on the
  event too, or let `tag-release-status` run for `workflow_dispatch` as well.
- **`ci.yml` does not pass `prettier --check`** (inherited; hudr's fails the
  same way): three long `run:` lines in `build` (the zigbuild and native builds
  and the "Smoke artifact" step), and the `if:` of `package` and of
  `tag-release-status`. Formatting only; run
  `prettier --write .github/workflows/ci.yml` in a change of its own. The
  migration's own lines are clean.
- **msys tools other than bash still get std's quoting on Windows** (raised in
  the review of `src/resolve.rs`, v0.1.1). Since v0.1.1 a bare name follows PATH
  order, so `sort`, `grep`, `find` and `tar` can resolve to Git's `usr\bin` msys
  programs, which re-parse their command line (a `'` quotes, `*.c` and `@file`
  expand). Only bash gets `resolve::msys_arg` quoting. Fix: use the same quoting
  for any program whose directory holds `msys-2.0.dll` (or `cygwin1.dll`), with
  Windows tests like the bash ones. Unverified in CI; std's quoting already
  reached these programs in v0.1.0 when they came first on PATH.
- **Extensionless scripts are not found by bare name on Windows.** In
  `resolve::candidates` a bare name without an extension is tried only with each
  `PATHEXT` extension, never as typed, so `foo` (a `#!` file in a PATH
  directory) exits 127 where Git Bash would run it. Trying it as typed would let
  npm's sh shim `npm` win over `npm.cmd`; a fix would try it last, after every
  `PATHEXT` candidate in every PATH directory, and only for a file starting with
  `#!`.

- **A skipped check can pass `ci-result`.** The check jobs are gated on
  `== 'true'` of the `changes` outputs and `ci-result` has `allow-skipped: '*'`,
  so a pull request that misspells both keys in `scripts/ci-changes.sh` would
  skip every check with a green verdict. A push or tag takes its values from the
  `changes` job instead, not the script; a tag's verdict would fail on the
  skips. Possible fix: `ci-result` fails when an output is neither `true` nor
  `false`, as dsplr's `ci` job does.

## Coverage notes

- **The fair queue (phase 07) was not exercised across a real suspend or clock
  step on any OS**, only through `queue::Watcher` unit tests with injected
  clocks; its Windows and macOS behaviour rests on CI and on the platforms'
  clock documentation. Old and new `gatr` versions running side by side during
  an upgrade were not tested either: an old `gatr perf` ignores `queue/`, so it
  can still jump queued jobs until every caller runs the new version.

- **How quickly `status` lists a new job on Windows is not measured.** The bash
  `agent-lock` took several seconds there before a new job showed. `gatr job`
  registers its entry (`gate::enter_job`) before it spawns the command, so it
  should be listed at once, but that is unverified on Windows. The dotfiles
  agent rules are waiting on the answer.
- **Phase 05's deadline in `gate` is the file's modification time**
  (`state::set_gate_deadline`, `state::gate_deadline`), not its content: on
  Windows `LockFileEx` locks are mandatory for reads and writes, and `std` locks
  the whole file, so no process but the holder could read a deadline written
  into a locked `gate`. Verified on Linux only. That Windows lets `perf-extend`
  and the tests set the times of a file another process holds locked exclusive
  (`SetFileInformationByHandle`), and lets jobs read them (`fs::metadata`), is
  verified by CI only. A deadline past 9999-12-31 is stored as that
  (`LATEST_DEADLINE`); a filesystem that cannot store a time that late clamps
  it, which still holds jobs back for centuries.
- **A measurement stopped between taking `gate` and storing its deadline** holds
  jobs back until the deadline its predecessor stored (or, on a new `gate`, the
  file's creation time, already past): a killed measurement's deadline is not
  reset, as nothing runs when it dies. Not tested: no test can stop a process in
  that instant; the tests store a deadline themselves.
- **Network filesystem detection is tested only on local directories** (each
  OS's `sys::network_fs` test, and `sys::linux::network_kind` on magic numbers).
  No test mounts NFS, SMB or FUSE. macOS (`MNT_LOCAL`) and Windows
  (`GetVolumePathNameW`, `GetDriveTypeW`) are verified by CI only.
- **Unsafe audit (phase 05):** no `unsafe` in `src/` outside `src/sys/`
  (`lib.rs` denies it, `main.rs` forbids it); `tests/protocol.rs` has its own,
  in the OS probes. Tested directly by unit tests: `sys::unix`
  `inheritable_dup`, `fd_is_file`, `exit_code`; `sys::linux` `allowed_cpus`,
  `pin`, `lowest_io_priority`, `thread_start_time`, `processes`, `network_fs`;
  `sys::macos` `start_time`, `in_background`, `processes`, `network_fs`;
  `sys::windows` `exit_code`, `job_object_running`, `in_job_object`,
  `follow_mode` (missing job object only), `process_affinity`, `SignalGuard`,
  `network_fs`. Through the protocol suite only: `SignalGuard` on Unix (the
  signal cases), `detach_self` and `detach_command` (every `perf-acquire` case),
  `lowest_niceness`, `sys::macos::background` and `JobObject` with its limits
  (the low compute cases). `sys::linux::threads` has no assertion of its own:
  listing `/proc/<pid>/task` while other threads exit can skip entries, so a
  unit test asserting a thread is listed was flaky under the parallel test
  runner; `limit` copes by looking again.
- **Miri covers the unit tests of every module but `sys`**: the `miri` CI job
  runs `--lib -- --skip sys::`, so a new or renamed module's tests are covered
  without a change there. Isolation is off because the record tests use
  temporary files.
  `gate::tests::probes_of_a_measurement_lock_never_take_each_other_for_its_holder`
  is ignored under Miri (thousands of file locks from 8 threads, too slow
  there); it runs in every other job. The integration tests never run under
  Miri: they start processes.
- **The leak guard's macOS and Windows verdicts come from CI alone;** locally it
  ran on Linux only.
- **Sanitising is hudr's set** (C0, DEL, C1, U+202A–U+202E, U+2066–U+2069). The
  other BiDi marks (U+200E, U+200F, U+061C) are kept: they change the direction
  of neutral characters near them but cannot reverse a run of text.
  `Owner::describe` and `Owner::command_line` sanitise, so the log messages that
  name a job or a measurement (waiting, bypassing, drain lists, `clean`) are
  sanitised too, besides `status`.

- **Phase 04 on macOS and Windows is verified by CI only.** Linux runs every low
  compute test locally. Not run locally: `sys::macos` (the `libproc` process
  listing and its hand-transcribed `proc_fileinfo` / `vnode_fdinfo` layout,
  checked only by the size the kernel reports writing),
  `sys::macos::background`, and the Windows job object limits
  (`limit_low_compute`, `lift_low_compute`, `follow_mode`). Lifting a Windows
  job object's limits first forces Normal priority on `gatr`'s own affinity mask
  through the same limits, on the assumption (not stated in the documentation)
  that removing a limit leaves each process where the limit put it.
- **`PRIO_DARWIN_BG` on macOS (phase 04 spike, from the XNU source):**
  `setpriority(PRIO_DARWIN_PROCESS)` (`do_background_proc` in
  `bsd/kern/kern_resource.c`) sets the internal darwinbg policy when a process
  targets itself and the external one when it targets another pid; `getpriority`
  reads only the caller's own internal one (`get_background_proc` reads
  `current_task()` whatever the target). `task_policy_create` copies both to a
  child, so `gatr` setting it on itself before spawning reaches the command.
  `proc_pidinfo(PROC_PIDTBSDINFO)` reports both in `pbi_flags`
  (`PROC_FLAG_DARWINBG`, `PROC_FLAG_EXT_DARWINBG`), which is what the test probe
  and `sys::macos::in_background` read. Asserted on CI's macOS runner only.
- **Linux job membership needs `lock:` lines in `/proc/<pid>/fdinfo`**, which
  list the locks taken through that descriptor's open file description, with
  their `MAJOR:MINOR:INODE`. The `ino:` line (Linux 5.14+) is not needed. The
  oldest kernel with `lock:` lines was not checked; a kernel without them finds
  no members, and `gatr mode` then logs a WARNING for each running job.
- **Low compute checks that cannot tell the modes apart on a small machine:**
  with 2 or fewer allowed CPUs, pinning to the 2 highest changes nothing, and a
  suite already at niceness 19 sees no change in niceness; the tests then print
  a note rather than skip, as the assertions still hold.
- **A process forked from a job's process while `gatr mode` limits that job** is
  looked for again (`limit::MAX_LOOKS` looks while a look still changes
  something); one forked from a process not yet limited after the last look
  keeps normal limits until it ends. Not observed, only reasoned.
- **What `gatr mode` can still change outside a job** (stated in `README.md`):
  - On macOS, a process holding a job's entry lock file through a descriptor
    without close-on-exec (`exec 9<jobs/<id>.lock`), and its descendants: macOS
    gives no way to tell which open file description holds the `flock`. Linux
    tells them apart through `/proc/<pid>/fdinfo` `lock:` lines, which list only
    the locks taken through that description.
  - On any Unix, a process or thread whose id is given up and reused between the
    start-time check and the change (`sched_setaffinity`, `setpriority` and
    `ioprio_set` take ids, not handles: a pidfd names a process, but none of
    them takes one). The check after the change reports it; nothing undoes it.
  - On macOS, the recorded `gatr job` pid counts if its process started no later
    than the record's `started` second, so a pid reused within that same second
    passes.
- **Not tested:** that a measurement whose drain ends just as the mode turns on
  gives up at the restamp (`Measurement::drain`, under the `perf.lock` mutex
  `gatr mode` switches under); no test can time a switch into that instant.
  `a_mode_switch_waits_for_the_perf_mutex` shows the switch takes the mutex.
- **`gatr mode normal` on Linux puts back only threads still on the 2 CPUs low
  compute mode pins to**, onto the CPUs the job's `gatr` could use as it started
  (`Owner::cpus`). A thread that moved itself onto exactly those 2 CPUs in the
  meantime is moved back too; a job recorded without `cpus` keeps its CPUs.
- **macOS leaves the background band on `gatr mode normal`:** a process may have
  put itself there, and nothing records which processes `gatr` put there.
  Recording it (per process, with its start time) would let `normal` lift it.

- **Phase 02 on macOS and Windows is verified by CI only** (the protocol suite
  passed there at `687ca17`). Not exercised by any test: renaming and removing a
  locked entry file on Windows (std opens files with `FILE_SHARE_DELETE`, which
  this relies on), clearing inheritance of `perf-acquire`'s standard handles so
  a caller reading its output to the end does not wait for the holder
  (`sys::windows::detach_command`), the console control handler (`SignalGuard`),
  which no test exercises: no test sends a console Ctrl+C; and readers of
  `perf.json` while it is replaced by rename: `gate::read_perf` retries a failed
  read a few times in case Windows refuses to open a file in that instant, which
  is not observed, only not ruled out. Whether a harness that runs commands in a
  Windows job object with `KILL_ON_JOB_CLOSE` kills the detached `perf-acquire`
  holder when its command ends is untested.
- How Claude Code, Codex and opencode kill a timed-out command (SIGTERM to the
  group? SIGKILL?) is untested; phase 03's inherited lock makes the answer
  matter less.

- **Phase 03 on Windows and macOS is verified by CI only** (the protocol suite
  passed on all three OSes on the final phase 03 tree). Not run locally:
  `sys::windows::JobObject`, `job_object_running`, `in_job_object`, and every
  protocol test on Windows.
- **Spike result (Windows lock inheritance):** a `LockFileEx` lock is freed when
  the process that took it dies, though a child still holds an inherited handle
  to the file (`a_lock_outlives_its_taker_only_on_unix`, green on Windows at
  `5dfd045`). That is why a Windows job runs in a job object. The spike's first
  run failed before the kill: the locker had handed its child the file as
  standard input, `std` closed the locker's own copy of that handle after
  spawning, and the locker no longer held its lock. Taking the lock after that
  close made it pass at `5dfd045`, which is consistent with Windows releasing a
  process's locks through a file object when it closes any handle to that
  object; observed in CI only, not stated on the `LockFileEx` page. No code in
  `src` closes a second handle to a locked file.
- **Phase 03 rests on an unverified Windows assumption:** a job object's name
  goes away once the last handle to it is closed, even while processes run in
  the job. That is why gatr's job object handle is inheritable and the entry is
  alive only while a process holding it runs. A process the job starts without
  inheriting handles (`bInheritHandles` false, or a handle list) stays in the
  job but stops keeping the entry alive once every process holding the handle
  has exited. No test starts such a process.
- **On Windows the `gatr job` wrapper is a member of its own job object:** it
  joins before spawning the command (no moment in which the command could start
  a process outside the job, which assigning the command after `spawn` would
  leave, as `std` exposes no suspended spawn). So when the job object's name
  outlives the handle the wrapper closes as it finishes (a process of the job
  still holds one, or `status` or a drain has it open at that instant), the
  wrapper counts itself as a live member and leaves its own entry for the next
  drain or `clean`. Phase 04's limits on that job object will apply to the idle
  wrapper too. Not observed either: whether `ActiveProcesses` can still count a
  process whose wait has returned, which would leave entries the same way.
- **Job objects are named in `Local\`, which is per Windows session.** A
  measurement or `status` in another session (an RDP login, an SSH session, the
  console) cannot open a job's job object, so once the job's `gatr` has died it
  takes the job for ended while its command still runs. `Global\` would need
  `SeCreateGlobalPrivilege`; kept as `Local\`.
- **A job that runs without its inherited copy has no members.** When `dup`
  fails (Unix) or the job object cannot be made (Windows), `gatr` logs it and
  runs the command anyway; a `gatr job` nested in it then registers its own job
  instead of running directly, and can wait on a draining measurement that waits
  on the outer job until `--drain` gives up.
- **A process that keeps a job's inherited descriptor (Unix) or handle (Windows)
  and outlives the job keeps the entry alive,** so a measurement waits for it
  until `--drain` gives up. On Unix a script can close `GATR_JOB_FD`
  (`eval "exec ${GATR_JOB_FD}>&-"`) before starting a daemon; on Windows there
  is no such remedy, as nothing can leave a job object. Exporting the handle's
  value (`GATR_JOB_HANDLE`) was considered and not done: no Windows shell can
  close an inherited handle by its value, so scripts could do nothing with it,
  and a program that closed it would still run in the job object.

## Behaviour that surprised us

- **The AUR web page and RPC lag behind its git repository.** After `gatr-bin`'s
  first push the page and cgit showed it while the RPC `info` endpoint returned
  nothing; after the 0.1.1 push the git repository held `gatr-bin 0.1.1-1` while
  the page, the RPC and cgit's `plain` view still showed 0.1.0-1. Verify an AUR
  update by `git ls-remote` or a clone of
  `https://aur.archlinux.org/gatr-bin.git`, not the page or the RPC.

## Considered and declined

- **`cargo machete` in `cron.yml`** (phase 05's plan listed it beside `deny` and
  `audit`). Declined: an unused dependency can only arrive in a commit, and
  `ci.yml` already runs `cargo machete` on every commit. `deny` and `audit` stay
  in `cron.yml` because a new advisory can land on a tree that has not changed.

- **`status` and `clean` taking `gate` exclusive before removing a dead entry**
  (the phase 02 plan's first design, guarding the instant between a job creating
  its lock file and locking it). Declined for the plan's own alternative: the
  job creates and locks the file under a temporary name and renames it into
  place, so every visible entry is locked from the moment it appears and anyone
  who can take its lock may remove it. Renaming an open file on Windows needs
  `FILE_SHARE_DELETE`, which `std` already passes by default. This also lets
  jobs that go past a lapsed measurement register safely without `gate`.
