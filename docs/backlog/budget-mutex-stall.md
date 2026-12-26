# A process stopped inside a mutex blocks every job

2026-12-12

Every admission takes `budget.lock` with a blocking lock, whatever the job's
size, so a `gatr job` stopped (SIGSTOP, a suspend of its terminal) in that short
window holds up every other `gatr job` on the machine until it resumes or dies.
A measurement takes it too, on every look at the queue, as does `gatr priority`.
`perf.lock` has the same shape (`state::with_mutex`). A `try_lock` loop with a
stall report would at least name the holder. The tests that stop a waiter which
takes `budget.lock` on every look do so with `Env::stop_outside_mutex`
(`tests/protocol.rs`).
