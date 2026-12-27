# Backlog

Open work only, one line per item: its title, linked to its file in this
directory, and its issue number if it has one. The commit that closes an item
deletes its file and its line.

## Waiting on the owner

- [The lock does not reach every process on a machine](lock-reach.md)
- [Decide whether a busy disk may hold jobs on macOS](macos-disk-hold.md)
- [Answer the refactor plan's questions](refactor-plan-decisions.md)
- [Three BiDi marks reach the terminal](sanitize-bidi-marks.md)

## Next

- [One import per line](one-import-per-line.md)
- [The README does not say that some agents need GATR_SESSION](session-variable-in-readme.md)
- [Finish the parked memory cap](memory-cap-parked.md)

## Locking, queueing and jobs

- [Confirm the harness markers gatr reads](agent-harness-markers.md)
- [A job whose stderr nobody reads can hold its place](blocked-stderr-in-a-job.md)
- [A process stopped inside a mutex blocks every job](budget-mutex-stall.md)
- [The disk line of `gatr status` does not name its directory](disk-line-directory.md)
- [A waiting measurement can cost a new job a second](measurement-look-delays-a-job.md)
- [Two ways a nested job goes wrong](nested-jobs.md)
- [Requests from the sessions](session-requests.md)

## CPU limits and low compute mode

- [Small writes take seconds while several builds run](desktop-during-builds.md)
- [Lower the GPU priority of jobs during a game](gpu-priority.md)
- [`gatr mode normal` leaves macOS jobs in the background band](macos-background-band.md)

## Windows

- [Two gaps in how Windows commands are run](windows-command-resolution.md)
- [A job object is not seen from another Windows session](windows-job-objects-across-sessions.md)
- [`gatr` counts one processor group on Windows](windows-processor-groups.md)
- [The queue misses a short suspend on Windows](windows-queue-suspend.md)

## Checks not made yet

- [Benchmark gatr again, and on Windows and macOS](benchmarks-other-oses.md)
- [Measure when a disk is busy](disk-thresholds.md)
- [Check what no test or real run has exercised](unchecked-behaviour.md)
- [Check the load of a disk on a real Mac](macos-unchecked.md)
- [Check on a Windows machine what CI's tests do not](windows-unchecked.md)

## CI, packaging and tests

- [Update the shared actions to v0.11.1](actions-update.md)
- [CI's verdicts can miss a skipped or failed job](ci-verdict-gaps.md)
- [Update actions/download-artifact to v8](download-artifact-major.md) (#2)
- [A help test misses `limit`, and `ci.yml` fails prettier](help-test-and-ci-format.md)
- [Give the faults we cannot fix a file of their own](known-issues-file.md)
- [The `.deb` declares the wrong glibc](linux-packages.md)
