# A job whose stderr nobody reads can hold its place

2026-12-27

`gatr job` writes its `medium job: …` line once the job is registered, and
catches SIGINT and SIGTERM by then. If its stderr is a full pipe that nobody
reads, such as a pager left on its first page, the write blocks: the job keeps
its place in its lane and its graphics card, a measurement waits for it until
`--drain` runs out, and those signals do not end it. The low space line has the
same place, but signals still end `gatr` there.

Found by reading `src/cmd/job.rs` while the same fault was fixed in `gatr perf`;
not reproduced for a job. To do: reproduce it as
`a_signal_ends_a_measurement_whose_first_line_nobody_reads_and_frees_the_lock`
in `tests/protocol/disk.rs` does, and catch the signals only after the line.
