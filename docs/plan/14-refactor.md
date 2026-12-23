# 14 — Refactor: modules, long functions, names and idiom

## Status

Planned 2026-12-23 at the owner's request. Nothing is done. No slice starts
until the owner says so. Slice 1 is the exception: the owner approved it, and it
is being done on `fix/record-cpus`. It stays here until it lands, and its commit
removes it and the backlog entry. The plan brings the whole repository in line
with the organisation rules in [AGENTS.md](../../AGENTS.md): "File size",
"Finding a seam", "Splitting is a move", "Naming" and "Rust".

A planned refactor goes before new work in its area, so these slices go before
phases 09 to 13. The parked memory cap is the open question (first decision).

## Survey

Lines measured on 2026-12-23, production and test apart. The crate has 31 Rust
files and 7,788 production lines. A slice that changes a listed file measures
its row again. New directories use `mod.rs`, as `cmd/` and `sys/` do.

| File                       | Prod / test | Verdict                                                                                               |
| -------------------------- | ----------- | ----------------------------------------------------------------------------------------------------- |
| `tests/protocol.rs`        | 0 / 4,295   | past the test limit: `tests/protocol/{main,harness,roles}.rs` and one module per area                 |
| `src/gate.rs`              | 1,341 / 102 | several responsibilities: `gate/{mod,holder,entries,member,wait_log,job_side,measurement}.rs`         |
| `.github/workflows/ci.yml` | 960 / 0     | checks and release in one file: leave (see "Left alone")                                              |
| `src/limit.rs`             | 838 / 163   | start limits, mode follow, CPU rebalance: `limit/{mod,cpus,members,rebalance,linux,macos,windows}.rs` |
| `src/state.rs`             | 489 / 156   | the directory, the records, terminal text: `record.rs`, `text.rs`, `state.rs` keeps the rest          |
| `src/cmd/acquire.rs`       | 454 / 0     | one purpose, a measurement held across commands: leave                                                |
| `src/sys/windows.rs`       | 424 / 49    | job objects beside the rest: `sys/windows/{mod,job_object}.rs`                                        |
| `src/resolve.rs`           | 414 / 344   | program search, finding Git Bash, MSYS2 quoting: `resolve/{mod,git_bash,msys}.rs`                     |
| `src/budget.rs`            | 403 / 419   | the budget and admission into it: `budget/{mod,admit}.rs`                                             |
| `src/cmd/status.rs`        | 389 / 0     | building the report and drawing it as text: `cmd/status/{mod,text}.rs`                                |
| `src/identity.rs`          | 234 / 136   | small, all of it serves naming who asks: leave                                                        |
| `src/mode.rs`              | 177 / 108   | the mode file, and parallelism caps used in both modes: `parallelism.rs`                              |

The rest has one responsibility and nothing to split. Every file under `src/`,
`tests/cli.rs`, `tests/windows_spawn.rs`, the shell scripts, both workflows and
the Homebrew template were read in full. `tests/protocol.rs` was not: its module
doc, harness, helper roles and some cases were read, and the other cases only by
name and size.

### What goes where

- `gate/mod.rs`: the protocol's module doc, `poll`, `sleep`, `gate_held`,
  `measurement_live` and their quiet forms, and `lock_held_elsewhere`, which
  `look` and `member_of_job` share. The probe test stays here, so its path does
  not change.
- `gate/holder.rs`: `read_perf`, `retry_read`, `Holder`, `holder`, and the
  read-retry tests.
- `gate/entries.rs`: `Job`, `Unregistered`, the job object helpers,
  `outlives_lock`, `JobState`, `JobView`, `scan_jobs`, `look`.
- `gate/member.rs`: `inside_job`, `named_job_running`, `member_of_job`,
  `inside_perf`, `env_job_id`.
- `gate/wait_log.rs`: `WaitLog`, `SaidOnce`.
- `gate/job_side.rs`: `enter_job`.
- `gate/measurement.rs`: `Measurement`, `DrainClock`, `Restamp`, `Refusal`,
  `low_compute`, `lost`, `GAVE_WAY`, `REGISTERING`, and the drain clock's test.
- `limit/cpus.rs`: `highest`, `partition_cpus`, `is_gatr_affinity`, `mask_cpus`,
  `cpus_mask`, `cpu_list`.
- `limit/members.rs` (Unix): `job_members`, `change_members`, `Outcome`,
  `Tally`, `report`, `refused`.
- `limit/rebalance.rs`: `rebalance_normal`, `widen_normal`.
- `limit/{linux,macos,windows}.rs`: each OS's `limit_job_start`, `own_cpus`,
  `follow_job`, `change_process` and pinning.
- `limit/mod.rs`: `job_start`, `cpu_count`, `Running`, `running_jobs`,
  `follow_mode`, `in_normal_dynamic` and `said`. `rebalance_normal` and Linux's
  `rebalance_job` both use `in_normal_dynamic`, so in `rebalance.rs` it would
  make a cycle. `said` serves the Linux and macOS start limits.
- `parallelism.rs`: `PARALLELISM_VARS`, `capped_env`, `count_within`,
  `cap_makeflags`, then `cap_parallelism` from `limit`.
- `record.rs`: `Owner`, `PerfKind`, `PerfRecord`, `STALE_MARGIN_MIN`,
  `PERF_EXPIRES_MIN`, `DRAIN_MIN`. `state.rs` re-exports them.
- `text.rs`: `sanitize`, `is_disallowed_control`, `shell_quote`.
- `resolve/git_bash.rs`: `comparable`, `is_wsl_launcher`, `bash_beside_git`,
  `git_bash`. `resolve/msys.rs`: `msys_globs`, `msys_arg`, `bash_command`,
  `unicode`.
- `budget/admit.rs`: `Waiting`, `Admitted`, `Admission`, `Budgeted`, `Deferred`,
  `admit`, `jobs_first`.
- `sys/windows/job_object.rs`: `JobObject`, `JobLimits`, `follow_mode`, the
  limit helpers, `job_object_running`, `in_job_object`, `owned`, `wide`.
- `tests/protocol/`: `main.rs` keeps the module doc, the shared constants and
  `helper`. `roles.rs` takes what the helper roles call. `harness.rs` takes
  `Env` and every helper that more than one area uses, visible to the parent:
  `limit`, `mode`, `probe_job`, `probe_job_with`, `running_jobs`, `field`,
  `cpu_set`, `cpu_count`, `is_iso_utc` and the rest. A private method in one
  area's `impl Env` is not visible to the other areas, so only a helper with one
  area's callers goes with its area. The cases go to `jobs.rs`,
  `measurement.rs`, `nesting.rs`, `status.rs`, `low_compute.rs`, `queue.rs` and
  `budget.rs`. The largest, `budget.rs`, is about 850 lines.

`helper` must stay at the root of the test target. `HELPER_ARGS` runs it with
`--exact helper`. Under any other path the re-run test binary matches no test,
runs nothing and exits 0, and a case that expects something not to happen still
passes. One target with modules also keeps the name `protocol` and one link.

## Long functions

Counted from `fn` to its closing brace. Cut these:

| Function                                                               | Lines | Cut at                                                                   |
| ---------------------------------------------------------------------- | ----- | ------------------------------------------------------------------------ |
| `Measurement::acquire`                                                 | 157   | waiting for its turn at `gate`; storing the deadline, id lock and record |
| `status::human`                                                        | 132   | the perf lock, the budget, the jobs, the queue                           |
| `enter_job`                                                            | 104   | registering past a lapsed measurement                                    |
| `perf_extend`                                                          | 92    | the look under the mutex; reporting what it found                        |
| `status::status`                                                       | 89    | the perf view; the budget view                                           |
| `Measurement::drain`                                                   | 80    | the restamp under the mutex                                              |
| `mode::mode`                                                           | 74    | the `switch` closure becomes a function                                  |
| `clean`                                                                | 74    | removing a dead measurement's record                                     |
| `start_in_mode`                                                        | 70    | the `apply` closure becomes a function                                   |
| `job`                                                                  | 70    | working out the job's `Share`                                            |
| `hold`                                                                 | 70    | watching stdin; holding until released or lapsed                         |
| test `admit_in_low_compute_enforces_cap_and_returns_configured_budget` | 124   | one helper that admits a job                                             |
| test `helper`                                                          | 82    | the `nested`, `locker` and `probes` arms become functions in `roles.rs`  |

`Measurement::acquire` must still drop its ticket after the loop and before the
deadline is stored. Every cut keeps the printed text byte for byte.

Leave `admit` (one decision under one mutex), `perf_acquire` and
`resolve::command` (each reads as one step), `sys::macos::held` (one listing and
one loop), and the long `protocol` cases (each is one scenario whose steps share
state).

## Names

No rename here changes a state file's name, a record or `--json` field, an exit
status, a flag, the `__hold` protocol, or `GATR_JOB_ID`, `GATR_JOB_FD` and
`GATR_PERF_ID`. So an old and a new `gatr` on one machine still exclude each
other and read each other's records. The one rename a running version or a
script can notice is `GATR_POLL`.

| Old                           | New                               | Kind            | Users see it |
| ----------------------------- | --------------------------------- | --------------- | ------------ |
| `GATR_POLL`                   | `GATR_POLL_SECS`                  | env var         | yes          |
| `GATR_TEST_M`                 | `GATR_TEST_MARKERS`               | env var (tests) | no           |
| `limit` (module)              | `throttle`                        | module          | no           |
| `POLL_SECS`                   | `DEFAULT_POLL_SECS`               | constant        | no           |
| `PERF_EXPIRES_MIN`            | `DEFAULT_EXPIRES_MIN`             | constant        | no           |
| `DRAIN_MIN`                   | `DEFAULT_DRAIN_MIN`               | constant        | in docs      |
| `STALL_MIN`                   | `MIN_STALL_ALLOWANCE`             | constant        | in README    |
| `LOW_COMPUTE_JOBS`            | `LOW_COMPUTE_SLOTS`               | constant        | no           |
| `DAMAGED_BUDGET`              | `DAMAGED_BUDGET_SLOTS`            | constant        | no           |
| `LATEST_DEADLINE`             | `LATEST_DEADLINE_SECS`            | constant        | no           |
| `READ_RETRY`                  | `READ_RETRY_DELAY`                | constant        | no           |
| `MINUTE`, `DAY`               | `SECS_PER_MINUTE`, `SECS_PER_DAY` | constant        | no           |
| `POLL`, `SLOW_POLL` (tests)   | `POLL_SECS`, `SLOW_POLL_SECS`     | constant        | no           |
| `gate::low_compute`           | `refuse_in_low_compute`           | function        | no           |
| `gate::lost`, `acquire::lost` | `report_lost`                     | function        | no           |
| `limit::said`                 | `outcome_text`                    | function        | no           |
| `limit::refused`              | `note_refusal`                    | function        | no           |
| `budget::held`                | `slots_of_each`                   | function        | no           |
| `acquire::live`               | `check_live`                      | function        | no           |
| `sys::follow_mode`            | `set_job_limits`                  | function        | no           |
| `limit::Running`              | `RunningJob`                      | type            | no           |

`STALL_MIN` is renamed because `_MIN` means minutes in every other constant.

`GATR_POLL` is a bare number with no unit. A user changes the variable's name in
scripts and shell config. The website documents it
(`kryptic-sh.github.io/content/gatr.html`), so that page changes too. A new
binary that ignores a leftover `GATR_POLL` in silence polls at the default,
which is a trap. It should say once that the name changed, only when
`GATR_POLL_SECS` is unset (see the decisions). Mixed versions are safe: each
process reads only its own poll, and each ticket records its own `stall_ms`, so
no reader needs another's value. An old binary ignores `GATR_POLL_SECS`, so a
machine with both versions needs both set, and then gets no warning.

A test name is a sentence that states the property. The ones that are not get
renamed, mostly the mode, nesting and drain cases of `protocol` and the unit
tests of `cli`, `identity` and `time`. For example,
`mode_damaged_reads_low_compute` becomes `a_damaged_mode_reads_as_low_compute`,
`drain_limit` becomes `a_drain_past_its_limit_gives_up`, and
`nested_job_in_perf` becomes `a_job_inside_a_measurement_runs_directly`. A slice
reads each case before naming it. The case table in `protocol`'s module doc
changes with the names.

## Rust idiom

There is no `unwrap`, `expect` or `panic!` in production code. What breaks the
org's Rust rules:

- **Lints not adopted.** `Cargo.toml` has no `[lints.clippy]`. Sites found
  without running clippy, which has the last word:
  - `format_push_string`: 17, all in `cmd::status`
    (`git grep -c 'push_str(&format!' -- src`);
  - `or_fun_call`: 3 candidates, in `identity::base_name` and both `exit_code`
    (`git grep -nE 'unwrap_or\([^)]*\(' -- src`);
  - `use_self`: about 40, the type's own name inside its `impl` blocks, mostly
    in `queue` and `gate`;
  - `redundant_pub_crate`: `pub(crate) use log` in `log.rs`, the only one. A
    macro cannot be re-exported as `pub`, so it may need an `expect`.
- **`allow` where `expect` fits.** `lib.rs` allows `unsafe_code` on `mod sys`.
  Every OS build has `unsafe` there, so it becomes `expect` with a reason.
- **Types that should carry a rule.**
  - `enter_job` returns a tuple. It returns `Admitted`, which it already takes
    apart.
  - `admit`'s `ticket: Option<Ticket>` and `queued: bool` encode three states.
    One enum holds them.
  - `jobs_first`'s `budgeted` is `true` at its only caller. Drop it, and fix the
    wording in the backlog entry "The queue's promise is stated too broadly" in
    the same commit.
  - In `cmd::status`, `BudgetView`'s `slots` is always `Some`. Make it `u32`,
    and drop the dead `None` arms and `queue_entries`' `budgeted`. `--json` does
    not change.
  - `follow_mode`, `follow_job`, `change_process` and `change_thread` take
    `low: bool`. They take `Mode`.
  - `Command::Job` and `Command::Perf` hold a `Vec<OsString>` that `run::run`
    and `resolve::command` index at 0. Only clap keeps it non-empty, and
    `gatr::run` is public: `cmd::run` returns `USAGE` for an empty one. The
    field's type stays. A program and its arguments as two clap fields would
    make `gatr job cargo --help` show gatr's help.
  - `cmd::Status` and `gate::Refusal` are two names for an exit status. One
    alias, re-exported as `gatr::Status` as now.
  - `log.rs` picks its sink by three `u8` constants. An enum names them.
- **Hand-written trait look-alikes.** `WaiterKind::name` and `from_name` become
  `Display` and `FromStr`. `describe` on `Owner`, `Holder`, `JobView` and
  `TicketView` becomes `Display`. `NoHome` implements `Display` but not `Error`.
- **Borrowing.** `identity::repo_from` and `find_git_dir` take
  `Option<OsString>` and keep neither. They take `Option<&OsStr>`.
- **One piece of knowledge written twice.**
  - `gate_held_quietly` and `measurement_live_quietly` probe a shared lock with
    the same code.
  - `mode::holds_low_compute` and `budget::parse_budget` both strip a state
    file's one line.
  - `change_process` and `rebalance_process` share the thread walk and its
    reused-id warning. `follow_job` and `pin_job_slice` both resolve the entry
    lock's path and inode.
  - The tests of `state`, `queue` and `budget` each spell out an `Owner`. One
    `#[cfg(test)]` constructor replaces them.

## Slices, in build order

The record bug is fixed first. Then moves, cuts, renames and idiom. Each move
slice has one source file. No move needs a refactor before it.

A move is proven as AGENTS.md says: compare old and new lines by script, showing
it first catches a planted change, and list test names before and after
(`git grep -h -A3 '#\[test\]' -- '*.rs'` covers the cases Linux does not
compile). A cut is proven by putting the pieces back and comparing with the old
function, with its tests green. A move or cut must not change output, exit
statuses, state files or `--json`.

1. **Check a record's CPU numbers** (in the backlog). In `limit::running_jobs`,
   a `cpus` list with any number out of range (`CpuSet::MAX_CPU` on Linux, the
   mask's width on Windows) counts as not recorded. On macOS both steps of
   `(started + 1) * 1_000_000` in `limit::follow_job` saturate.
   `damaged_job_records_never_panic` writes only records that do not parse: add
   parsable ones for a running job, then run another `job`, `mode` and
   `limit jobs`, and see it fail before the fix. A `Fixed` entry.
2. **Keep `AGENTS.md` out of the crate.** Add `/AGENTS.md` to `exclude` in
   `Cargo.toml` and name it in the AGENTS.md project section. Proven by
   `cargo package --list`.
3. **`tests/protocol.rs` to a directory, harness first.** `main.rs`,
   `harness.rs`, `roles.rs`; the cases stay in `main.rs`. `helper` stays at the
   root.
4. **The `protocol` cases by area,** out of `tests/protocol/main.rs`. The same
   `#[test]` functions before and after.
5. **`gate.rs` to `gate/`.** "See the module doc" in `enter_job` and
   `Measurement::acquire` now names `gate`.
6. **`mode.rs`: parallelism caps to `parallelism.rs`.** Before slice 7, which
   moves `cap_parallelism` there too.
7. **`limit.rs` to `limit/`.** Needs CI on Windows and macOS.
8. **`state.rs`: `record.rs` and `text.rs`.** Re-exported from `state`.
9. **`budget.rs` to `budget/`.**
10. **`resolve.rs` to `resolve/`.** Windows CI runs `windows_spawn`.
11. **`cmd/status.rs` to `cmd/status/`.**
12. **`sys/windows.rs` to `sys/windows/`.** Only Windows CI compiles it.
13. **Cut `Measurement::acquire`, `drain` and `enter_job`.** The queue, budget
    and drain cases stay green, and the lock order in `gate`'s module doc holds.
14. **Cut `status` and `human`.** `status_reads_well`, `status_lists_the_queue`
    and `scripts/smoke.sh` check the text.
15. **Cut `perf_extend` and `hold`** in `cmd/acquire.rs`. Nothing is logged
    under a mutex that was not before, here and in the next three.
16. **Cut `job` and `start_in_mode`** in `cmd/job.rs`.
17. **Cut `mode`** in `cmd/mode.rs`.
18. **Cut `clean`** in `cmd/clean.rs`.
19. **Cut the tests:** `helper` and the admission test.
20. **Rename `limit` to `throttle`.** `cmd::limit` is the job budget, a
    different thing. Update the backlog's symbol paths.
21. **Rename the constants, functions and types,** one commit per rename.
    `STALL_MIN` is also in README.
22. **Rename the tests and `GATR_TEST_M`.**
23. **Rename `GATR_POLL`.** README's variable table, the `ignoring GATR_POLL`
    message, the harness, a `Breaking` entry with both names. The website page
    changes with the release that ships the rename, not when this slice lands.
24. **Lints.** `[lints.clippy]` with the shared set, what it finds, and the
    `expect` in `lib.rs`.
25. **Admission types:** the `Admitted` return, the queue place, `budgeted`.
26. **The other types:** `Mode` for `low`, one `Status`, the sink enum, the
    status `slots`, and the empty-command check.
27. **Standard traits, borrowing and the shared helpers.** Each `Display` prints
    what `describe` printed.

## What breaks silently here

- `--exact helper` (above).
- The Miri job runs `--lib -- --skip sys::`, a substring match. No new module
  path may contain `sys::` unless it is per-OS code, or its tests stop running
  under Miri.
- A Linux run does not compile the Windows and macOS arms of `gate/entries.rs`,
  `gate/member.rs`, `limit/`, `resolve/`, `sys/` or the tests. A missing `use`
  or a lost `cfg` shows only in CI.
- A forgotten `mod x;` drops that file's tests and the run stays green. Compare
  the name lists.
- Intra-doc links such as ``[`Job::register`]`` break across new modules, and CI
  builds no docs that would say so. Check them by eye.
- Module docs name files: `gate.rs`, `budget.rs`, `queue.rs`, `mode.rs` and
  `limit.rs` are cited from `state`, `gate`, `budget`, `queue` and `mode`.
- The AGENTS.md project section names `src/gate.rs`, `queue.rs`, `budget.rs`,
  `mode.rs`, `limit.rs`, `tests/protocol.rs` and, in its list of what Linux does
  not compile, `src/sys/windows.rs`. README names `src/queue.rs`, `STALL_LOOKS`
  and `STALL_MIN`.
- The backlog cites symbols by module path (`resolve::msys_arg`,
  `limit::MAX_LOOKS`, `sys::windows::JobObject`).
- The shared agent rules in the dotfiles repository cite `DRAIN_MIN` and
  `STALE_MARGIN_MIN` in `src/state.rs`, `src/budget.rs`, and `LOW_COMPUTE_CPUS`
  and `LOW_COMPUTE_JOBS` in `src/mode.rs`. Slices 8, 9 and 21 need a change
  there.
- The website page for gatr, in the organisation's site repository, documents
  `GATR_POLL`. It changes with the release that ships slice 23's rename.
- `scripts/smoke.sh`, the Homebrew template's `test do` and the protocol cases
  match output text.
- `scripts/ci-changes.sh` skips `docs/`, so this plan's own commit runs no Rust
  job.

No file uses `include_str!`, `#[path]`, `module_path!`, `file!` or a log target.

## Checks

Per slice, the commands in the AGENTS.md project section: the formatter check,
clippy, build, tests, doc tests and `scripts/smoke.sh`, then `cargo package` for
slice 2. Before a slice lands, the whole set passes on the final tree.

Only CI proves the Windows and macOS code, `windows_spawn`, the MSRV build,
AddressSanitizer and Miri. CI runs on pull requests, pushes to `main` and manual
runs, so a slice that touches per-OS code (1, 3 to 5, 7, 10, 12, 15 to 21 and 24
to 26 at least) goes through a pull request or a dispatched run before it
reaches `main`.

## Order against other plans and branches

- **`wip/memory-cap`** (parked, 22 commits behind `main` when this was written)
  changes `tests/protocol.rs`, `cli`, `cmd/{clean,job,limit,status}.rs`,
  `state`, `sys/windows.rs`, a test line each in `budget` and `queue`, a line of
  `identity::owner`, `lib.rs` and `ci.yml`, and adds `src/memory.rs`. It does
  not touch `gate.rs` or `limit.rs`.
  - Waiting for the split is not cheaper. A trial merge into `main`
    (`git merge-tree --write-tree main origin/wip/memory-cap`) already conflicts
    in `ci.yml`, `README.md`, `cmd/job.rs` and `tests/protocol.rs`. After the
    split, Git will not follow code into new files, and the branch has 33 hunks
    in the Rust files this plan moves or cuts, to port by hand.
  - Recommended: rebase it and run its CI now. If green, land it before slices
    3, 4, 8, 11, 12, 14, 16 and 18. If not, split first. Slices 1, 2, 5 to 7, 9
    and 10 go either way.
  - Its `memory.rs` is 977 production lines with a second responsibility, its
    Linux `mod group`. It should land as `memory/{mod,systemd}.rs`.
  - Its `MIN_CAP` breaks the naming rule: `MIN_MEMORY_CAP_BYTES`.
  - Its cases go to `tests/protocol/memory.rs`, its `hog` role and constants to
    `main.rs` and `roles.rs`. Its CI steps filter `--test protocol memory` and
    require exactly 2 passed, so that module holds only the cases they mean.
- **Phases 09 to 13** follow these slices. 09 and 10 edit `cli`, `cmd/job`,
  `cmd/status` and the job side of `gate`; 11 edits `state`, `status` and every
  event in `gate`; 12 edits `queue`, `gate` and `cli`; 13 edits `status` and
  `sys/linux`.
- **Backlog fixes** in `resolve` (MSYS2 quoting, extensionless scripts) and
  `limit` (`--slots` and CPU slices) wait for their file's move, or land before
  it starts.
- The open Dependabot pull request changes only an action pin in `ci.yml`.

## Left alone

- **`ci.yml`.** The release jobs need the check jobs' results. Splitting it
  takes reusable workflows, which renames checks and changes how secrets reach
  jobs. That is not a move. The memory cap's steps take it just past 1,000
  lines.
- **`queue.rs`** (583 lines). Stall judging is part of what makes a ticket
  count.
- **`cli.rs`.** Completions and man pages come from the one clap definition.
- **`sys/unix.rs`, `sys/linux.rs`, `sys/macos.rs`.** One OS each.
- **State file names, record fields and `--json` fields,** including
  `PerfRecord`'s `draining`, `expires` and `released`, `slots: 0` for a nested
  job, `session: "-"`, and `Owner`'s `String` paths. Other running versions and
  scripts read them.
- **Atomics in the Unix signal handlers.** A handler can use nothing richer.
- **The job and queue scans.** `scan_jobs_quietly` and `scan_queue_quietly` look
  alike, but the job scan probes its lock exclusive and checks job objects, and
  the queue scan probes shared. A shared helper would tie two parts of the lock
  protocol together to save little.
- **`cmd/acquire.rs` and `identity.rs`.** See the survey.
- **`run`, `time`, `exit`, `tests/cli.rs`, `tests/windows_spawn.rs` and the
  scripts.** Small, with one job each.

## Decisions for the owner

1. **Memory cap before or after the split?** The organisation rule puts a
   planned refactor first, so landing the cap first is an exception to it.
   - Rebase it now, run its CI, and land it first if green (recommended). The
     branch needs a hand rebase either way, and it is far smaller before the
     split than after.
   - Split first: `tests/protocol.rs` does not grow further and the rule holds,
     but the branch is ported by hand into the new files. Take this if its CI is
     not green: its Windows code and CI steps have never run.
2. **What happens to an old `GATR_POLL`?**
   - Warn that it is now `GATR_POLL_SECS`, only when that is unset, and ignore
     it (recommended). This is a message, not an alias.
   - Ignore it in silence: simpler, but a user never learns why polling changed.
   - Keep the name: no break, and one variable stays outside the rule.
3. **Should `--expires` and `--drain` name their unit?** Keep them
   (recommended): `--help` shows `MIN`, the value is typed by a person, and
   every script passes them. Renaming would break an old script loudly, with a
   usage error.
4. **Split `ci.yml`?** Leave it (recommended), for the reason above.
