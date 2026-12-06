# gatr backlog

Open decisions, deferred work, declined alternatives and coverage notes. When an
item ships, delete it here rather than marking it done (`CHANGELOG.md` and
`git log` hold shipped history).

---

## Decisions taken without the user (2026-12-07), to confirm

The user set the goal "finish the planning and implementation" and asked not to
be stopped for questions, so these were decided in-session. Each can be
reversed.

- **Dependency set:** `clap` (`derive`), `clap_complete`, `clap_mangen` (as
  hudr), `serde` (`derive`) + `serde_json` (records), `rustix` on Unix (safe
  syscalls: affinity, priority, uname, fcntl), `windows-sys` on Windows (Job
  Objects, process creation, computer name), `libc` on Linux only for
  `ioprio_set`, which `rustix` does not wrap; dev `tempfile`. No file-lock
  crate: `std::fs::File::lock*` (stable since Rust 1.89) covers it. No time
  crate: `status` shows UTC ISO 8601 times computed with Howard Hinnant's
  `civil_from_days`, tested against known dates. Declined: `fs2`/`fs4` (std has
  it), `nix` (`rustix` is safer and smaller), `jiff`/`chrono` (local-time
  display not worth a dependency; revisit if users want local times).
- **Jobs have no expiry.** `job --expires` is accepted and shown but never frees
  anything, because the kernel frees a dead job's lock and a live job is never
  dropped (bash already never dropped a live one). Alternative: drop the option
  entirely (breaks callers that pass it).
- **A measurement past its deadline + `STALE_MARGIN_MIN` is bypassed by jobs**
  rather than taken back (a kernel lock cannot be taken from a live holder). It
  exits `LOST` (3) when it notices. A second measurement still waits for the
  lapsed one to exit.
- **State dir `~/.cache/gatr`**, env `GATR_*` (see phase 01).

## Open questions

- Harness markers for agent and session detection beyond Claude Code
  (`CLAUDECODE`, `CLAUDE_CODE_SESSION_ID`): Codex, opencode, Gemini/agy. Not
  researched; until then they record `$USER` and `-`.

## Deferred

- **Re-pin running jobs when low compute mode turns on** (bash cannot): walk
  live entries, apply affinity/priority to each entry's process group (Linux,
  macOS) or job object (Windows).
- **CPU rate cap on Windows** (`JobObjectCpuRateControlInformation`) if affinity
  plus idle priority is not enough while gaming.
- **One lock per home, not per machine** (carried from bash): WSL, containers
  with their own home, and other users still have separate locks. A container
  that bind-mounts the same home now shares the lock correctly (kernel locks do
  not depend on pid namespaces), which bash could not do.
- **Network home directories:** advisory locks over NFS/SMB are unreliable;
  phase 05 only warns.

## Coverage notes

- How Claude Code, Codex and opencode kill a timed-out command (SIGTERM to the
  group? SIGKILL?) is untested, as it was for bash; phase 03's inherited lock
  makes the answer matter less.
