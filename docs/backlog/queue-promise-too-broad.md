# The queue's promise is stated too broadly

2026-12-23

README (the Measurements bullet under "Job budget", and "Waiters take turns"),
rule 1 in `src/gate.rs`'s module doc and the v0.1.2 changelog entry say that
every job waiting through a hold starts before the next measurement takes the
lock. `Measurement::acquire` always calls `jobs_first` with `budgeted` set, so a
measurement lets only the jobs queued before its own ticket go first: one
already waiting when a job queues goes ahead of that job. Read in the code, not
run.

Reword the README and the module doc. Dropping the `budgeted` parameter is part
of the admission-types slice of the [refactor plan](../plan/refactor.md).
