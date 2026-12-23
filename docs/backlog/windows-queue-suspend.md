# The queue misses a short suspend on Windows

2026-12-12

`queue::Watcher::look` restarts a reader's run of looks when the wall clock and
`Instant` disagree. On Windows std's `Instant` is `QueryPerformanceCounter`,
which keeps counting through standby and hibernate, so there only a suspend
longer than the reader's own allowance is caught. A live waiter can then be
judged stalled after a shorter suspend, but only with non-default `GATR_POLL`
values (the waiter polling more than about twice as slowly as the reader).

`QueryUnbiasedInterruptTime` excludes sleep and would close it: new platform
code.
