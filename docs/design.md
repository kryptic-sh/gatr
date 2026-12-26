# Design

Why the locks, the dependencies and CI are the way they are, what no test
reaches, and what was declined. The lock protocol itself is the module doc of
`src/gate.rs`, the lanes' and their limits' that of `src/budget.rs`, the queue's
that of `src/queue.rs`, the order of the waiters' that of `src/rank.rs`, and who
waits for a graphics card that of `src/turns.rs`.

## Replacing agent-lock

`gatr` replaced the dotfiles' bash `agent-lock` script and its `agent-lock.ps1`
wrapper. Only their command names and exit statuses were kept: the owner decided
on 2026-12-07 that `gatr` exists to drop the limitations of the bash and
PowerShell versions and should be better in every way, so anything kept only for
compatibility is dropped. The 0.1.0 entry in [CHANGELOG.md](../CHANGELOG.md)
lists what a migration has to account for.

## Dependencies

Approved by the owner on 2026-12-07 (`e0ed6c9`): `clap` (`derive`),
`clap_complete`, `clap_complete_nushell` and `clap_mangen`; `serde` (`derive`)
and `serde_json` for the records; `rustix` on Unix; `windows-sys` on Windows;
`libc` on Unix; `tempfile` for tests.

- `libc` is on every Unix, though it was planned for Linux's `ioprio_set` alone:
  the `sigaction` and `errno` handling, and macOS's `libproc` and
  `PRIO_DARWIN_PROCESS` calls, need it too.
- No file-lock crate: `std::fs::File::lock` and its siblings are stable since
  Rust 1.89.
- Declined: `fs2` and `fs4` (std has it), `nix` (`rustix` is safer and smaller),
  `jiff` and `chrono` (local-time display is not worth a dependency; times are
  UTC, computed by `time::civil_from_days`).

## Locking

- A job has no expiry, and `gatr job` takes no `--expires`: the kernel frees a
  dead job's lock, and a live job is never dropped.
- A measurement past its deadline is bypassed by jobs. Its lock is not taken
  back (a kernel lock cannot be taken from a live holder) and it is not killed.
  It exits `LOST` (3) when it notices, and a second measurement still waits for
  it to exit.
- A measurement lets the queued jobs that rank before it start first, however
  many, and whether or not they can start yet. Letting a measurement wait only
  for the first queued job, and only while that job could start, broke the
  queue's guarantee: with a limit of 1 and back-to-back measurements, jobs
  queued during one hold went out one per hold. Letting every job queued before
  it go first, as 0.2.0 did, made it wait for the whole backlog of a session,
  low priorities included.
- `--drain` does not count the wait in the queue. Counted, a measurement behind
  a backlog longer than its drain gave up every time and lost its place, though
  that wait stops no job.
- A nested job has no rank, as it takes no turn. It goes before every queued
  measurement, whatever their priority and whichever came first: its parent
  runs, and the measurement would wait for the parent, which can be waiting for
  it.
- No job waits for a measurement that is still queued. Declined: holding other
  jobs back while the measurement waits for one in a full lane. The other lane
  would stand idle for as long as that takes, while the jobs that start
  meanwhile mostly overlap the run of the one it waits for.
- A switch of mode holds `mode.lock` from before it writes the mode until the
  running jobs follow it, and takes `perf.lock` inside it only to write. Holding
  `perf.lock` throughout would keep every job from starting meanwhile. A job
  that read the old mode has limited itself before the switch could write, so
  the switch finds it; one that comes later reads the new mode. A switch stopped
  while the jobs follow it therefore keeps only other switches waiting, which
  give up after `SWITCH_WAIT`; one stopped in the instant of the write still
  [blocks every job](backlog/budget-mutex-stall.md). One killed after the write,
  before every job follows, leaves jobs behind, which setting the mode again
  repairs.
- `clean` and a drain remove a dead entry without taking `gate`. Declined:
  having whoever removes one take `gate` exclusive first, to guard the instant
  between a job creating its lock file and locking it. Instead the job creates
  and locks the file under a temporary name and renames it into place
  (`state::create_locked`), so every visible entry is locked from the moment it
  appears, and whoever can take its lock may remove it. This also lets jobs that
  go past a lapsed measurement register safely without `gate`. Renaming an open
  file on Windows needs `FILE_SHARE_DELETE`, which std passes by default.

## Sizes and turns

- **Two limits, not one budget.** Up to 0.2.0 every job took slots from one
  budget, so a queue of test suites held up a linter. Medium and large jobs now
  have a limit and a queue each.
- **The memory a job is taken to need** (`MEDIUM_JOB_BYTES`, `LARGE_JOB_BYTES`)
  is a first guess, [not measured](backlog/unchecked-behaviour.md).
- **A formatter over a whole repository is small,** as it compiles nothing (the
  owner, 2026-12-26).
- **Waiting raises a priority once an hour** (`PRIORITY_AGE`). Simulated with 20
  minutes, urgent jobs waited behind aged backlogs.
- **An urgent job can wait for aged jobs of other sessions.** Accepted: ranked
  before them, a stream of urgent jobs would hold them back for good.
- **Measurements take no turns between sessions,** as they are few.
- **A new waiter never waits behind one of gatr 0.2.0 of its kind,** not even
  behind one that came earlier. An old one goes by arrival alone, so the two
  could wait for each other; leaving out only the later ones would still allow a
  circle through a third.

## Graphics cards

- **One card can be taken by name,** as suites that run side by side on two
  cards would take twice as long under a single lock. Without a name a job takes
  every card, which is safe where nobody has agreed on names.
- **No lock file of its own.** A lock taken apart from the lane's place would
  let a job hold one while it waits for the other. The card is in the job's
  entry, so one step under `budget.lock` gives both or neither, and the entry's
  own lock frees the card, however the job ends.
- **Who holds a card back while it waits** is every waiting GPU job but one that
  is behind another in its lane. "Behind another" leaves out those whose card is
  taken, as the next place of the lane goes past them: were the job after them
  to hold nothing while the lane is full, jobs that go after it could take the
  place and the card in turns for good
  (`two_streams_cannot_keep_a_job_from_its_place_and_its_card`). The price is a
  card that stands idle while the next job of a full lane waits for its place.
- **A GPU job inside a job without the card is refused.** Run anyway, it would
  share a card; waiting, two such jobs could wait for each other's outer job.
  Only the job it is directly part of is asked, not the parents of that one: a
  job that has left its parent can outlive it, and the card with it. For the
  same reason a nested GPU job records its card too.
- **A session's jobs are counted by size and card,** not by size alone: its
  other jobs of the size go past the one that waits for a card, and each would
  cost it its turn, for good if they keep coming
  (`a_session_does_not_lose_its_turn_for_a_card_by_its_other_jobs`). In return a
  session gets a turn for each card it names, and for its jobs without one.
- **A card's name is short plain ASCII, kept in lower case.** With any text
  allowed, names that look alike would not keep each other out: a trailing
  space, a control character, a composed accent. `a,b` is refused too, rather
  than read as a third card.
- **A lapsed measurement keeps no GPU job out,** as it keeps out no other job,
  and `--gpu` inside it still counts as covered. So GPU work of both can run at
  once; the measurement is `LOST` anyway.
- **Low compute mode is looked at again once the entry is in place,** and the
  switch looks at the entries after it wrote the mode, so no GPU job starts
  unnoticed. Declined: writing the mode under `budget.lock`, as one stopped
  admission would then keep the user from switching.

## CPUs and priority

- **A running job's CPUs do not change,** except by `gatr mode`. gatr 0.2.0 gave
  each job a slice of its own and resized it as others started and ended, so
  that they never shared a CPU. That crashed builds: rust-lld reads its affinity
  several times in one link, sizes its per-thread memory by one answer and its
  threads by a later one, and writes out of bounds when the set grew in between
  (reproduced on 2026-12-26: 12 of 12 links crashed, none with a fixed set).
  Medium and large jobs now have the same CPUs, and the kernel divides them by
  their niceness or priority class.
- **gatr never needs `root` or Administrator rights.** Agents run without
  anybody to answer a `sudo` or UAC prompt, and builds as `root` leave files
  that belong to `root`. The price is that a job's niceness cannot be lowered
  again on Unix.
- **Switching the mode still moves running jobs,** and growing the set as low
  compute mode goes off keeps that risk, once per switch: a job left on 2 CPUs
  would crawl to its end.
- **One division of the CPUs** (`src/share.rs`) gives the default limits, the
  parallelism and the CPU numbers, so that they cannot disagree. A job records
  the numbers it got (`Owner::job_cpus`), and `gatr mode` uses those rather than
  working them out again.
- **The desktop keeps the lowest CPUs, by whole cores.** A CPU whose SMT sibling
  runs a build is only half free. The highest are taken by the small jobs and
  low compute mode, and Intel's hybrid processors number their fast cores first.
  With one CPU to keep, its sibling still runs jobs.

## Not tested

- A limit the system refuses (`limit::limit_start` says so and goes on): no test
  makes the system refuse one.
- That the desktop keeps whole cores, in CI:
  `the_desktop_keeps_both_cpus_of_a_core` checks nothing on fewer than 32 CPUs,
  where the desktop has only one, and CI's runners have fewer.

No test can stop a process or switch the mode in these instants:

- a measurement stopped between taking `gate` and storing its deadline (the
  tests store a deadline themselves);
- low compute mode coming on just as a measurement's drain ends, where it gives
  up at the restamp (`Measurement::drain`).
  `a_mode_switch_waits_for_the_perf_mutex` shows only that the switch takes the
  mutex.

## CI and release

- The `msrv` and `asan` jobs set up their own toolchain, as they need one other
  than stable. `build` kept its own `setup-rust-toolchain` steps too when the
  check jobs moved to `kryptic-sh/actions/rust-checks`.
- The CI run of a release's bump commit skips the AUR, Homebrew and Scoop dry
  runs, as there is no release for them to read yet, so their first run against
  a new version is the real one.
- Verify an AUR update by `git ls-remote` or a clone of
  `https://aur.archlinux.org/gatr-bin.git`, not by the web page or the RPC,
  which lag behind the git repository (seen on the first push and on 0.1.1).
- `cron.yml` does not run `cargo machete` (declined): an unused dependency
  arrives only in a commit, where `ci.yml` runs it. `cargo deny` and
  `cargo audit` are in `cron.yml` because a new advisory can land on an
  unchanged tree.
