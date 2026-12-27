# Jobs that do not block the caller

## Why

A job waiting behind a long measurement outlasts any agent's tool-call timeout.
Agents work around it by backgrounding the call and polling, each in its own
way.

## What to build

- `gatr job --no-wait`: if the job would have to wait (a measurement holds the
  lock, the limit of its size is reached, the GPU is taken), exit at once with a
  new status of its own (`exit::BUSY`) naming what it would wait on, without
  queueing.
- `gatr job --detach`: queue and run the job in a detached gatr process, print
  the job's id at once, and send the command's output to a log file in the state
  directory (`logs/<id>.log`). The job keeps its queue ticket and entry exactly
  as an attached one.
- `gatr wait <id> [--timeout SECS]`: wait for a detached job to end and exit
  with its command's status; with `--timeout`, exit with `exit::BUSY` if it has
  not ended. `gatr log <id>` (or the path in `status --json`) gives its output.
- The exit status of a detached job is recorded so `wait` works after the job
  ended; `clean` removes old logs and results (decide the retention and record
  it).
- Reuse `perf-acquire`'s holder pattern (a detached gatr speaking over stdio)
  rather than a second mechanism.

## Tests

- `--no-wait` exits `exit::BUSY` while a measurement holds and runs when free.
- `--detach` prints an id, the job runs and is listed, `wait` returns its exit
  status, the log has its output; `wait --timeout` on a running job exits BUSY.
- Unix and Windows (CI).

## Docs

README, CHANGELOG, global agent rules (how an agent with a tool timeout runs a
long job).
