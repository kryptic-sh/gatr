# A waiting measurement can cost a new job a second

2026-12-27

A measurement that waits for jobs ahead of it takes `gate` exclusive for an
instant at every look (`Measurement::acquire` in `src/gate.rs`). A job that
arrives just then cannot get it shared, so `wait_for_admission` says "perf lock
is being taken (jobs go ahead after …)" and tries again after one poll, a second
by default. Nobody is taking the lock, and the time that it names is left over
from an earlier measurement. If that time has passed, the job can say instead
that it goes past a measurement that lapsed.

Seen in CI run 52026506031 on Windows; `gate` was held for less than 0.3 ms a
look on Linux. With that instant widened on purpose a few jobs lost two polls,
none more.

To do: a measurement that sees a job going first should not try `gate` exclusive
at that look. Leaving that step out made four tests fail, since the measurement
then no longer says "waiting: perf lock held" while another one holds the lock:
it needs a shared check of `gate` first, and rule 1 in the module doc of
`src/gate.rs` changes with it.
