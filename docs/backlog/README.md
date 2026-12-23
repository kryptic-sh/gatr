# Backlog

Open work only, one line per item: its title, linked to its file in this
directory, and its issue number if it has one. The commit that closes an item
deletes its file and its line.

## Waiting on the owner

- [Keep a desktop session responsive beside jobs](desktop-session-room.md)
- [The lock does not reach every process on a machine](lock-reach.md)
- [Settle where the publish secrets live](publish-secrets-home.md)
- [Answer the refactor plan's questions](refactor-plan-decisions.md)
- [Three BiDi marks reach the terminal](sanitize-bidi-marks.md)

## Next

- [Finish the parked memory cap](memory-cap-parked.md)
- [Release the damaged-record CPU fix](release-record-cpus-fix.md)

## Locking, queueing and jobs

- [Confirm the harness markers gatr reads](agent-harness-markers.md)
- [A process stopped inside a mutex blocks every job](budget-mutex-stall.md)
- [Two ways a nested job goes wrong](nested-jobs.md)
- [The queue's promise is stated too broadly](queue-promise-too-broad.md)
- [A measurement without a ticket resets an older one's drain clock](ticketless-measurement-drain-clock.md)

## CPU limits and low compute mode

- [`gatr` moves a thread that chose a run of CPUs](chosen-cpu-runs-moved.md)
- [`gatr mode normal` leaves macOS jobs in the background band](macos-background-band.md)
- [`--slots` does not widen a job's CPU slice](slots-cpu-slices.md)

## Windows

- [Two gaps in how Windows commands are run](windows-command-resolution.md)
- [A job object is not seen from another Windows session](windows-job-objects-across-sessions.md)
- [`gatr` counts one processor group on Windows](windows-processor-groups.md)
- [The queue misses a short suspend on Windows](windows-queue-suspend.md)

## Checks not made yet

- [Benchmark gatr on Windows and macOS](benchmarks-other-oses.md)
- [Check what no test or real run has exercised](unchecked-behaviour.md)
- [Check on a Windows machine what CI's tests do not](windows-unchecked.md)

## CI, packaging and tests

- [CI's verdicts can miss a skipped or failed job](ci-verdict-gaps.md)
- [A help test misses `limit`, and `ci.yml` fails prettier](help-test-and-ci-format.md)
- [The `.deb` declares the wrong glibc, and README an ARM `.apk`](linux-packages.md)
