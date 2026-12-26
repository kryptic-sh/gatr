# Two ways a nested job goes wrong

2026-12-07

**A nested job that left its parent runs past the limits.** When `GATR_JOB_ID`
names a running job this process is no longer part of (Unix, inherited
descriptors closed, as Python's `subprocess` does with `close_fds`), `gatr job`
registers it outside the lanes (`Owner::nested_in`), so that it cannot deadlock
waiting for its own parent's place. A harness that starts many such children, or
a daemon that keeps the variable, therefore runs past the limits for as long as
the named job runs. A stricter check would admit it that way only when the named
job's recorded pid is an ancestor of this process.

**A job without its inherited lock can stall its nested jobs.** When `dup` fails
(Unix), or the job object cannot be made (Windows), `gatr` logs it and runs the
command anyway, and the job has no members. A `gatr job` nested in it then
registers a job of its own instead of running directly, and can wait on a
draining measurement that waits on the outer job, until `--drain` gives up.
