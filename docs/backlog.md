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

- **Phase 02 on macOS and Windows is verified by CI only.** Unverified there
  until CI runs: renaming and removing a locked entry file on Windows (std opens
  files with `FILE_SHARE_DELETE`, which this relies on), clearing inheritance of
  `perf-acquire`'s standard handles so a caller reading its output to the end
  does not wait for the holder (`sys::windows::detach_command`), the console
  control handler (`SignalGuard`), which no test exercises: no test sends a
  console Ctrl+C; and readers of `perf.json` while it is replaced by rename:
  `gate::read_perf` retries a failed read a few times in case Windows refuses to
  open a file in that instant, which is not observed, only not ruled out.
  Whether a harness that runs commands in a Windows job object with
  `KILL_ON_JOB_CLOSE` kills the detached `perf-acquire` holder when its command
  ends is untested.
- **`GATR_PERF_ID` can name a dead measurement in one window.** A measurement
  killed outright leaves `perf.json` behind. If a new measurement takes `gate`
  and a process carrying the dead one's `GATR_PERF_ID` (one of its orphaned
  commands) runs `gatr job` before the new one has written its record, that job
  counts itself inside the measurement and runs unregistered beside it. The
  window is the few system calls between taking `gate` and writing the record.
  Closing it needs state that ties the record to the current `gate` holder (a
  per-measurement lock file the holder keeps locked, say), which `clean` would
  then have to sweep too.
- **A measurement stopped between taking `gate` and writing `perf.json` holds
  jobs back with no deadline**: there is no record to read one from, so jobs
  wait until it continues or dies. The window is a few system calls; the same
  holds for a `perf.json` damaged while its measurement runs. Not fixed in phase
  02: it needs a deadline readable without the record (the gate file's own
  content, say); left for a decision on whether the window is worth it.

- **No leak-guard CI check yet.** The integration tests point `HOME`,
  `USERPROFILE`, `XDG_CACHE_HOME`, `LOCALAPPDATA` and `GATR_DIR` at a temporary
  directory, but nothing checks that a test never writes to the real user's
  state. Once phase 02 writes state, add a CI job like hudr's `leak-guard` (run
  the suite with a sentinel home, then fail if anything appeared outside it or
  under the real `~/.cache/gatr`).

- How Claude Code, Codex and opencode kill a timed-out command (SIGTERM to the
  group? SIGKILL?) is untested; phase 03's inherited lock makes the answer
  matter less.

## Considered and declined

- **`status` and `clean` taking `gate` exclusive before removing a dead entry**
  (the phase 02 plan's first design, guarding the instant between a job creating
  its lock file and locking it). Declined for the plan's own alternative: the
  job creates and locks the file under a temporary name and renames it into
  place, so every visible entry is locked from the moment it appears and anyone
  who can take its lock may remove it. Renaming an open file on Windows needs
  `FILE_SHARE_DELETE`, which `std` already passes by default. This also lets
  jobs that go past a lapsed measurement register safely without `gate`.
