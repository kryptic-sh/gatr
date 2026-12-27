# Start estimates and a history log

## Why

With the queue visible, agents still guess when their job will start. And
today's starvation had to be pieced together from timestamps; a disputed wait
should take one command to explain.

## What to build

- **Estimates in `status`:** for each waiter, the latest time it can start by
  the rules (the holder's deadline, plus the measurements ahead of it, plus
  their drain bounds), labelled as an upper bound, not a prediction. `--json`
  gets the same field. Where nothing bounds it (a job whose size is at its
  limit, behind running jobs with no deadline), say "unbounded" rather than
  invent a number.
- **History:** an append-only event log in the state directory: grants,
  releases, queueing, starting, waits ended, bypasses of a lapsed lock, drain
  give-ups, mode switches, each with time, kind, owner and id, one JSON line
  each. `gatr log` prints it (`--since`, `--json`). Appends must be safe from
  concurrent writers on every OS (one write per line under an append-mode
  handle, or under a lock); the log is rotated by size, and `clean` trims it.
  Decide the size bound and record it.

## Tests

- Estimates match the rules for a holder plus queued measurements, and say
  unbounded where nothing bounds them.
- Concurrent writers never interleave lines; rotation keeps the newest events.
- The starvation scenario of the fair queue shows up in `gatr log` as release,
  job start, then measurement grant.

## Docs

README, CHANGELOG.
