# gatr backlog

Open decisions, deferred work, declined alternatives and coverage notes. When an
item ships, delete it here rather than marking it done (`CHANGELOG.md` and
`git log` hold shipped history).

---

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
  `libc` on Linux only for `ioprio_set`, which `rustix` does not wrap; dev
  `tempfile`. No file-lock crate: `std::fs::File::lock*` (stable since Rust
  1.89). No time crate: `status` shows UTC ISO 8601 computed with Howard
  Hinnant's `civil_from_days`, tested against known dates. Declined: `fs2`/`fs4`
  (std has it), `nix` (`rustix` is safer and smaller), `jiff`/`chrono`
  (local-time display not worth a dependency).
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

- **GPU use is limited by nothing in low compute mode.** CPU affinity, priority
  and parallelism caps leave GPU work (compute shaders, CUDA, Vulkan benches)
  free to compete with a game. Neither bash nor gatr's plan addresses it; a
  per-OS GPU priority (Windows `D3DKMTSetProcessSchedulingPriorityClass`, Linux
  DRM scheduler priorities) needs research.
- **CPU rate cap on Windows** (`JobObjectCpuRateControlInformation`) if affinity
  plus idle priority is not enough while gaming.
- **One lock per home, not per machine** (carried from bash): WSL, containers
  with their own home, and other users still have separate locks. A container
  that bind-mounts the same home now shares the lock correctly (kernel locks do
  not depend on pid namespaces), which bash could not do.
- **Network home directories:** advisory locks over NFS/SMB are unreliable;
  phase 05 only warns.

## Coverage notes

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

## Considered and declined

- **`status` and `clean` taking `gate` exclusive before removing a dead entry**
  (the phase 02 plan's first design, guarding the instant between a job creating
  its lock file and locking it). Declined for the plan's own alternative: the
  job creates and locks the file under a temporary name and renames it into
  place, so every visible entry is locked from the moment it appears and anyone
  who can take its lock may remove it. Renaming an open file on Windows needs
  `FILE_SHARE_DELETE`, which `std` already passes by default. This also lets
  jobs that go past a lapsed measurement register safely without `gate`.
