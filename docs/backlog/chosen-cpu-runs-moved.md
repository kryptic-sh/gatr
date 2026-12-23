# `gatr` moves a thread that chose a run of CPUs

2026-12-23

On Linux `gatr` tells its own pinning from a thread's choice by the CPUs alone:
`limit::is_gatr_affinity` accepts all of the job's CPUs and any contiguous run
of two or more of them. So a thread that chose such a run itself is moved by
`gatr mode low-compute`, and by the rebalancing that runs at every job start and
exit and after `gatr mode normal` (`limit::rebalance_normal`), since v0.1.2.
`a_job_that_chose_its_cpus_keeps_them` pins one CPU only. Read in the code, not
run.

The README now says what the code does; the module doc of `src/limit.rs` and the
v0.1.2 changelog entry say a chosen affinity is left alone. Fix: record what
`gatr` set and move only that, or say the rule in the module doc and accept it.
