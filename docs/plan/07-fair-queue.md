# 07 — Fair queue between jobs and measurements

## Why

On 2026-12-12 the infr session ran a benchmark sweep: one `gatr perf` per model
run, each holding the lock for 1–2.5 hours, the next started as soon as the last
exited. The grft session's `gatr job` commands waited behind it. At 10:51:38Z
the q8 run released the lock and the sweep's next `gatr perf` (q30) took it in
the same second, until 13:21Z; none of the waiting jobs started in the gap.

Today a waiter is a polling loop over `try_lock` on `gate` (`enter_job` and
`Measurement::acquire` in `src/gate.rs`, both every `POLL_SECS`), so whoever
polls first after a release wins, and a new `gatr perf` started right after a
release usually does. Back-to-back measurements starve waiting jobs without
bound. Waiting jobs are also invisible: they have no entry until they register,
so `gatr status` says `jobs: 0 running` while several wait, and a client that
checks for running jobs before measuring (infr's first workaround) sees none.
infr's sweep now sleeps two minutes after each release as a stopgap.

## What to build

**Waiters take a ticket.** A `gatr job` that finds `gate` held by a measurement,
and every measurement before it first tries `gate`, writes a ticket in a new
`queue/` directory of the state directory: `queue/<id>.lock`, locked exclusive
before it becomes visible (as `jobs/<id>.lock` is, `state::create_locked`), plus
`queue/<id>.json` with its owner, its kind (job or measurement), what it runs,
when it started waiting and its arrival order. A ticket counts only while its
lock is held, so one left by a killed waiter counts for nothing, as with job
entries; the next look at the queue removes it, as `scan_jobs` removes ended
jobs, and `gatr clean` removes what is left. A job removes its ticket once it
has registered; a measurement removes its ticket once it holds `gate`, or when
it gives up.

**The rules:**

1. **Waiting jobs go before any waiting measurement.** A measurement that has
   taken `gate` exclusive looks at the queue before storing its deadline. If a
   live job ticket is there, it lets go of `gate` and waits again. Jobs never
   wait for a queued measurement, only for the one holding `gate`. Once a hold
   ends, every job that was waiting registers before the next measurement can
   start. A queued job therefore waits at most for the hold in place when it
   queued: that measurement's drain, if it is still draining, then its expiry.
2. **Measurements go in arrival order among themselves.** A measurement takes
   `gate` only when no live measurement ticket older than its own is in the
   queue. Arrival order is the ticket's order key: its time plus the id, so ties
   break the same way for every reader.
3. **Measurements are not starved either.** Jobs register without waiting while
   `gate` is free. A job ticket exists only while a measurement holds `gate`, or
   for the instant between one finding `gate` held and the job registering. So a
   measurement waits only for the jobs that queued behind the last hold, which
   clear within a poll or two of its release. After that comes the usual drain,
   still bounded by `--drain` (exit 4).
4. **A lapsed measurement** (past `STALE_MARGIN_MIN`) still lets jobs go past it
   as today; their tickets go once they register.
5. **`perf-extend` refuses to lengthen a hold while jobs are queued** (the
   owner's decision, 2026-12-12). An extension that would move the expiry later
   while any live job ticket is waiting is refused with a status of its own (a
   new `exit::QUEUED`, documented with the others), naming the waiting jobs; the
   hold keeps the expiry it has. Shortening, and extending with nothing queued,
   work as today. The initial `--expires` stays unbounded.

**Visibility.** `gatr status` lists the queue in arrival order: each waiter's
kind, owner and what it runs, what it is waiting on (the holder's id, or the
older measurement ahead of it), and since when. `--json` adds a `queue` array
with the same fields. Waiting jobs are not counted as running.

**Mode-independent.** The queue is plain files plus kernel locks in the existing
state directory, the same on Linux, macOS and Windows, in normal and low compute
mode. There is no daemon and no messaging between sessions.

## Tests

- **The starvation repro, written first and shown to fail on the current tree.**
  A measurement holds `gate`, a job waits, the measurement releases, and a
  second measurement is already waiting (and also when it starts right after the
  release). The job must register before the second measurement stores its
  deadline. On the current tree the second measurement wins.
- A measurement queued behind another goes after it even when it polls first.
- A killed waiter's ticket holds nobody back and is removed by the next look and
  by `clean`.
- `status` and `status --json` list waiting jobs and measurements with their
  waiting-on and since. A job is listed while it waits and moves to running once
  it registers.
- `perf-extend` is refused with `exit::QUEUED` while a job waits. Shortening is
  still accepted, and so is extending once the queue is empty.
- Windows and macOS through CI, as for the rest of the protocol tests.

## Docs and handoff

- README's protocol section, CHANGELOG `[Unreleased]` (`Added`/`Changed`), the
  module doc at the top of `src/gate.rs` and the state directory layout in
  `src/state.rs`.
- Global agent rules, "Performance measurements" in the dotfiles repo
  (`.config/agents/AGENTS.md`): measurements no longer jump queued jobs;
  `status` shows the queue; `perf-extend` can be refused with the new status
  while jobs wait; a sweep needs no pause between runs. Through the dotfiles
  repo and `krypt update`, never the deployed copies.
- Released together with phases 08–13 (the owner's call, 2026-12-12), as the
  next minor version: a new exit status and a new state directory layout. Then
  update gatr on this machine with `paru`, tell infr it can drop the two-minute
  pause from its sweep, and tell grft it has shipped.
