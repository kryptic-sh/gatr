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
- **State dir `~/.cache/gatr`**, env `GATR_*` (see phase 01).

## Open questions

- Harness markers for agent and session detection beyond Claude Code
  (`CLAUDECODE`, `CLAUDE_CODE_SESSION_ID`): Codex, opencode, Gemini/agy. To be
  researched in phase 02 (read each harness's source or docs for the variables
  it exports to child commands); until found they record `$USER` and `-`.

## Deferred

- **CPU rate cap on Windows** (`JobObjectCpuRateControlInformation`) if affinity
  plus idle priority is not enough while gaming.
- **One lock per home, not per machine** (carried from bash): WSL, containers
  with their own home, and other users still have separate locks. A container
  that bind-mounts the same home now shares the lock correctly (kernel locks do
  not depend on pid namespaces), which bash could not do.
- **Network home directories:** advisory locks over NFS/SMB are unreliable;
  phase 05 only warns.

## Coverage notes

- **No leak-guard CI check yet.** The integration tests point `HOME`,
  `USERPROFILE`, `XDG_CACHE_HOME`, `LOCALAPPDATA` and `GATR_DIR` at a temporary
  directory, but nothing checks that a test never writes to the real user's
  state. Once phase 02 writes state, add a CI job like hudr's `leak-guard` (run
  the suite with a sentinel home, then fail if anything appeared outside it or
  under the real `~/.cache/gatr`).

- How Claude Code, Codex and opencode kill a timed-out command (SIGTERM to the
  group? SIGKILL?) is untested; phase 03's inherited lock makes the answer
  matter less.
