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

## A busy disk

[Waiting for a busy disk](busy-disk.md) has the rule. What led to it: on
2026-12-26 five debug builds linked at once under v0.3.0, inside its limits. The
SSD was 100% busy at about 30 MB/s, every job crawled, and more were let in. The
disk also stayed busy after its jobs, with 7.4 GB waiting to be written at 35
MB/s.

- **The load decides, not the pressure or the utilisation.** One blocked task on
  an idle machine can dominate `/proc/pressure/io` (a stray `find /` kept it
  near 60%), and it swung from 11% to 85% while the throughput of a saturated
  disk stayed flat (2026-12-27). Low pressure does show that hardly any task
  waits for the disk. Utilisation counts any request in flight, so it stands at
  100% on a parallel disk with room to spare.
- **Never on a guess.** What cannot be measured keeps no job waiting. A look
  that fails, as a counter wrapped or the disk vanished, counts for nothing, and
  without any look in the last 10 seconds the job starts.
- **A job goes by its own looks,** made while it waits. Declined: a daemon, or
  readings that the jobs share in a file, as every job would have to trust how
  old they are. `gatr status` has no looks of a waiting job, so that writes on
  its ticket until when it waits at most.
- **The disk is read last, and holding no lock.** A look takes a tenth of a
  second, and a lock held for that long would keep every other job from
  starting. So `admit` answers that the disk has to be looked at, and decides
  everything anew when the job asks again. The job has its ticket by then, so
  none that comes later takes its place meanwhile. One behind it asks again
  after 50 ms rather than a whole poll, or jobs that arrive together would start
  a second apart. One further back waits 50 ms for each job ahead of it, so that
  a long queue does not keep the lock busy. If nothing moves for a whole poll,
  they go back to that.
- **Time behind a held job counts as a hold,** so that a queue stands once. If
  each job had 5 minutes of its own, 20 short jobs behind a load from outside
  `gatr` would take about 100 minutes.
- **Starts stay apart after that,** or all those jobs would start at once on the
  disk that is still busy. That wait has a bound of its own, 30 seconds: a
  steady stream of starts on another disk could hold a job for good.
- **The five minutes run on** while a job waits for something else. Stopping
  them would need a clock that each reason to wait starts and stops. The price
  is that a job which then waits long for a place is no longer held by a busy
  disk, only kept apart from the last start.
- **A measurement can wait for a job that it goes before.** Jobs go among
  themselves in another order than before a measurement: it lets job A go first,
  and job B, which came later but whose session was not served lately, goes
  before A in the queue. Were B held, the measurement would wait for it. So any
  job that wants the same limit as one let go first, or a card too, is not held.
  Which jobs really stand in the way is not worked out, as a mistake there costs
  a measurement its turn.
- **No I/O priority or bandwidth limit instead.** An NVMe disk usually has the
  scheduler `none`, which ignores priorities, and `io.max` needs a controller
  that systemd does not hand to users everywhere.
- **A [measurement](busy-disk.md#measurements) says the load and does not wait
  for it.** The disk may stay busy for minutes, or for good by a load from
  outside `gatr`, and every job would wait as long. The pressure does not count
  here: it counts the tasks that wait, and the writes left behind by ended jobs
  can go on without any. It can be low on a loaded disk: about 5% while three
  readings at the start showed 7.7 to 11.6 ms a request and 4.6 to 8.4 in flight
  (2026-12-27; jobs of others may have run then). The look at the start lies
  inside the time that the expiry counts: that is minutes, with
  [half an hour more](locking.md#a-measurement-that-takes-too-long) before
  anybody goes past, and the look is to be the last thing before the command.
  The one at the end comes before the lock is let go, or the next jobs would be
  in it; what it saw is said after that, as a write to a stderr that nobody
  reads can block. `perf-release` has none: it is a process of its own, perhaps
  in another directory, and learns whether the lock is still held only in the
  step that gives it back.
- **[Low space](busy-disk.md#low-space) holds nobody:** it may never come back
  by itself. A job looks after its wait, not before, as others can fill the disk
  meanwhile. That is outside `gate` and `budget.lock`, but the job is registered
  by then, so on a mount that does not answer it keeps its place.

### Why the hold is off by default

Because it has shown no gain. Measured on 2026-12-27, on a Linux machine with 32
logical CPUs and an NVMe SSD (Samsung 980 1 TB, ext4): five cold builds of a
workspace of 526 crates, started 5 seconds apart as medium jobs, in four rounds.
Each build writes 4.1 GB, and takes 41 s alone. Meanwhile a probe wrote 4 KiB
with `fsync` and then slept for half a second, over and over.

The whole run was one measurement under the machine's perf lock, and nothing
inside a measurement is ever held. So the builds ran under a `gatr` with a state
directory of its own (`GATR_DIR`), with `GATR_PERF_ID` and `GATR_JOB_ID` unset:
for that one they were ordinary jobs.

| Round | Hold | All built after | Mean per job | Probe: median | 95th percentile | Longest |
| ----- | ---- | --------------- | ------------ | ------------- | --------------- | ------- |
| 1     | off  | 273 s           | 194 s        | 348 ms        | 2.1 s           | 4.3 s   |
| 2     | on   | 268 s           | 191 s        | 619 ms        | 2.7 s           | 3.8 s   |
| 3     | on   | 255 s           | 179 s        | 297 ms        | 2.6 s           | 4.5 s   |
| 4     | off  | 259 s           | 179 s        | 550 ms        | 3.0 s           | 5.0 s   |

- **It held no job** in either round with it on, so what differs between the
  rounds is not its doing. The disk was loaded: at one instant it had 202
  requests in flight at 485 ms each.
- **That it was on in rounds 2 and 3 is inferred.** The script set it with
  `gatr limit disk` before each round, but it was read back only in the last
  one, where it was off as set. The logs of the other rounds are gone.
- **The likely cause** is inferred, not observed: Linux writes dirty pages back
  up to 30 s late (`vm.dirty_expire_centisecs` is 3000), so all five had started
  before the disk was busy.
- **Not tested:** jobs that arrive over a longer time, the case in which the
  hold could still help. So it stays, to be turned on.
- **It could also do harm:** a fixed latency may not tell a saturated disk from
  one that is busy but fine, and on a slow disk builds could then run nearly one
  at a time.
- What the probe felt is [open](backlog/desktop-during-builds.md).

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
- The publish secrets stay with the organisation, so that each is rotated in one
  place for every repository (the owner, 2026-12-26). The jobs that use them
  stay behind the `v*` policy of the `release` environment.
- Verify an AUR update by `git ls-remote` or a clone of
  `https://aur.archlinux.org/gatr-bin.git`, not by the web page or the RPC,
  which lag behind the git repository (seen on the first push and on 0.1.1).
- `cron.yml` does not run `cargo machete` (declined): an unused dependency
  arrives only in a commit, where `ci.yml` runs it. `cargo deny` and
  `cargo audit` are in `cron.yml` because a new advisory can land on an
  unchanged tree.
