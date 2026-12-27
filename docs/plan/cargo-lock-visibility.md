# Show jobs blocked on a build directory lock

## Why

Agents building the same repo block on cargo's own build-directory lock
("Blocking waiting for file lock on build directory"). To gatr such a job is
running, and it counts against the limit of its size and delays a measurement's
drain while doing nothing.

## What to build

Research first, then build what holds up:

- **Linux:** `/proc/locks` lists blocked lock requests (`->` lines) with the
  waiting pid; a job whose processes are all blocked on a lock can be shown in
  `status` as "blocked on a file lock" with the file's path where it can be
  resolved (inode plus device to a path under the job's working directory).
- **macOS and Windows:** find whether an equivalent exists; where none does,
  `status` shows nothing for it and the docs say so.
- Whether a blocked job should give up its place in the limit of its size while
  blocked is a decision for this phase: probably not (it will need it the moment
  it unblocks); record it.

## Tests

- Two processes in two jobs contend for one `flock`; `status` shows the second
  as blocked (Linux CI), and nothing changes on platforms without support.

## Docs

README, CHANGELOG.
