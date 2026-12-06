# 02 — Lock protocol on kernel locks

Status: **planned**.

## Goal

`job`, `perf`, `perf-acquire`, `perf-extend`, `perf-release`, `status` and
`clean` working on Linux, macOS and Windows, with every lock released by the
kernel when its holder dies, so no liveness is ever guessed from pids, start
times or stale timeouts. The bash suite's ~30 cases are ported as integration
tests and pass on all three OSes.

## Why kernel locks change the design

The bash tool marks holders with files and judges them dead by pid + start time
(`ps -W` on Windows), with a `mkdir` mutex and timeouts to recover from crashes.
Every defect in its backlog section comes from that: the stale-mutex race, pid
reuse, "cannot tell, so alive", and the Windows `ps -W` cost. gatr uses the OS's
own advisory file locks through the standard library (`std::fs::File::lock`,
`lock_shared`, `try_lock`, `try_lock_shared`; `flock` on Unix, `LockFileEx` on
Windows), which the kernel drops when the holding process exits however it
exits. **Liveness is "is the lock held", never "is the pid alive".** Pids are
still recorded, for `status` only.

## State directory (`GATR_DIR`, default `~/.cache/gatr`)

Clean break: nothing reads or writes `~/.cache/agent-locks`.

- `gate` — the turnstile. A measurement holds it exclusive for its whole life; a
  job holds it shared only while it registers.
- `perf.json` — the current measurement's owner record (written atomically: temp
  file + rename), with the deadline after which jobs stop honouring it.
- `jobs/<id>.lock` + `jobs/<id>.json` — one per running job: the lock file is
  held exclusive by the job (phase 03 extends who holds it), the JSON is its
  description for `status`.
- `mode` — low compute mode (phase 04).

Records are JSON (`serde`, `serde_json`): id, agent, session, host, repo, cwd,
what, command (argv, shown shell-quoted), pid, started, and for perf the expiry
and the drain deadline. Times are stored as Unix seconds and shown as UTC ISO
8601 (no time-zone dependency; see backlog).

## Protocol

**Job:** take `gate` shared (waiting, and logging who holds it, while a
measurement has it exclusive) → create and lock `jobs/<id>.lock` exclusive →
write `jobs/<id>.json` → release `gate` → set `GATR_JOB_ID` → run the command →
remove both files and exit with the command's status.

**Measurement:** take `gate` exclusive (waiting behind another measurement, and
for registrations in flight to finish) → write `perf.json` marked draining with
`drain_until` → poll `jobs/` until every `.lock` can be taken (each one taken is
a finished or dead job: remove its files), giving up with exit 4 at
`drain_until` and naming the jobs still running → restamp `perf.json` with
`expires` → run the command with `GATR_PERF_ID` set → release.

Why they cannot overlap: a job registers only while holding `gate` shared, and a
measurement drains only while holding it exclusive, so when the drain starts
every job that got past the gate already holds its entry lock, and no new one
can register. That argument replaces the bash tool's write-then-look ordering
proof, and needs no mutex at all, so the stale-mutex race is gone by
construction.

**Cleanup without a stale timeout:** an entry whose `.lock` can be taken is
dead, except during the instant a job is between creating the file and locking
it. That window only exists while the job holds `gate` shared, so `status` and
`clean` remove dead entries only after taking `gate` exclusive with a
non-blocking try; when they cannot, they show the entry as unconfirmed and
remove nothing. (Alternative to evaluate in the slice: lock the file before it
becomes visible, by creating it under a temporary name and renaming; simpler on
Unix, but renaming an open file on Windows needs `FILE_SHARE_DELETE`, which
`std` does not expose.)

## What expiry still means

The kernel frees the lock of a dead holder, so expiry exists only for a holder
that is alive but stuck: a hung benchmark, a SIGSTOPped measurer, a
`perf-acquire` whose caller forgot to release.

- **Jobs have no expiry, and `job` takes no `--expires`.** A dead job's lock is
  freed by the kernel and a live job is never dropped, however long it runs, so
  there is nothing for an expiry to do.
- **A measurement blocks jobs only until a deadline:** `drain_until` while
  draining, `expires` after, plus `STALE_MARGIN_MIN`. A job that finds `gate`
  held exclusive reads `perf.json`; past that deadline it registers anyway
  (without `gate`) and logs that it is bypassing a lapsed measurement. That
  fixes the bash backlog item "a live holder that stops mid-drain is never
  freed": builds are never blocked forever, even by a stopped holder.
- **A lapsed measurement is told:** when it releases, `perf-extend`s or finishes
  draining past its deadline, it exits 3 (`LOST`), the same signal bash gave
  when its lock was taken. A second measurement still waits on `gate` until the
  lapsed holder actually exits: two measurements are never told they are alone.

## perf-acquire

The process that prints the id exits, so it cannot hold the lock. It spawns a
**holder**: `gatr` re-executed detached (own session/process group on Unix,
`DETACHED_PROCESS` + `CREATE_NEW_PROCESS_GROUP` on Windows) that takes `gate`,
drains, writes `perf.json`, and signals readiness to the parent (a pipe), which
then prints the id. The holder keeps `gate` until `perf-release`, its own expiry
plus margin (then it exits, so the kernel frees the lock and nothing has to be
taken back), or death. `perf-extend` and `perf-release` rewrite `perf.json`
(`extend_to`, `released`) and the holder polls it; release then waits for the
holder to exit, so `gatr perf-release ID && next-step` never races the lock.
Killing the holder frees the lock at once, so the bash tool's "an id nobody
received holds the lock with no pid" case cannot exist: if the parent fails to
print the id it kills the holder.

## Nesting

`GATR_JOB_ID` / `GATR_PERF_ID` are honoured only if they name a live entry (its
lock is held) or the current owner: a job inside a job or inside the measurement
runs its command directly (`exec` on Unix; spawn-and-wait with the same status
on Windows); `perf`/`perf-acquire` inside a job is refused (exit 2): it would
wait for itself.

## Identity fields

agent: `GATR_AGENT`, else detected harness (`CLAUDECODE` → `claude`, and the
markers Codex, opencode and Gemini/agy set, to be confirmed against each
harness), else `$USER`/`$USERNAME`. session: `GATR_SESSION`, else
`CLAUDE_CODE_SESSION_ID` (and the others' equivalents), else `-`. repo: origin
URL's `owner/name` read from `.git/config` (worktrees and `gitdir:` files
followed, as the bash tool does, without spawning git), else the top-level
directory name, else the cwd's name. host: `rustix::system::uname` /
`%COMPUTERNAME%` (no FFI needed for a display-only field).

## Modules

`src/state.rs` (paths, records, atomic writes), `src/gate.rs` (the protocol),
`src/identity.rs` (agent, session, repo, host),
`src/cmd/{job,perf,status, clean}.rs`, `src/sys/{unix,windows}.rs` (detach,
signals; the only place with `unsafe`).

## Signals

`job` and `perf` leave the command in their own process group (a terminal's
Ctrl+C reaches both), ignore SIGINT/SIGQUIT while it runs and forward
SIGTERM/SIGHUP to it, then clean up and exit with its status. Windows: the
console delivers Ctrl+C/Ctrl+Break to both; gatr ignores them while waiting.

## Tests

Port `.github/scripts/test-agent-lock.sh` (dotfiles) case by case to
`tests/protocol.rs`, running the built binary against a temporary `GATR_DIR`
with a short `GATR_POLL`. Cases that change meaning are rewritten, not dropped,
and the mapping is kept in the test file's header:

- `stale_mutex`, `pid_reuse_reads_dead`, `unknown_liveness_is_alive`,
  `host_is_display_only` — no mutex and no pid liveness any more; replaced by "a
  SIGKILLed job/measurement frees its lock at once" and "a lock held by a live
  process is never removed by status or clean".
- `lost_lock_is_reported`, `drain_outlasts_expiry`, `lost_during_drain` —
  rewritten around the bypass deadline above.
- New: a SIGSTOPped measurer past its deadline lets jobs through; two
  measurements never overlap even when one lapsed.

Also on Windows CI: `gatr job` called from `pwsh` with a leading `--` and an
argument like `007` passes both to the command unchanged (the PowerShell
mangling `agent-lock.ps1` suffered does not reach a native exe).

Each new check is shown to fail first (break the guard, see it go red, restore).

## Done when

The ported suite is green on ubuntu, macos and windows in CI. `gatr status`
prints `mode:`, `perf:` and `jobs:` sections for people, and
`gatr status --json` prints the same as one JSON object for agents and scripts.
