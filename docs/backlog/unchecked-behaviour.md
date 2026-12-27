# Check what no test or real run has exercised

2026-12-07

- The fair queue across a real suspend or clock step, on any OS: only
  `queue::Watcher` unit tests with injected clocks cover it, and on Windows and
  macOS it rests on CI and the platforms' clock documentation.
- The memory a medium or a large job really needs: `MEDIUM_JOB_BYTES` and
  `LARGE_JOB_BYTES` (`src/memory_limit.rs`), which lower the default limits, are
  a first guess.
- Old and new `gatr` versions running side by side during an upgrade. A `gatr`
  older than 0.1.2 ignores `queue/`, so its `perf` can still jump queued jobs.
- Network filesystem detection against a real NFS, SMB or FUSE mount: the tests
  use local directories, and `sys::linux::network_kind` magic numbers.
- The disk in `gatr status` on a real btrfs, its subvolumes included: the tests
  give `sys::linux::disk::mount_source` the text of a `mountinfo`.
- Whether `gatr limit disk on` helps where jobs arrive over a longer time, while
  the disk is already busy. The one measurement started its builds a few seconds
  apart, and
  [the hold held none of them](../design.md#why-the-hold-is-off-by-default).
- How Claude Code, Codex and opencode kill a timed-out command (SIGTERM to the
  group? SIGKILL?). A job's inherited lock makes the answer matter less.
- The oldest Linux kernel with `lock:` lines in `/proc/<pid>/fdinfo`, which job
  membership needs ([platforms](../platforms.md#linux)).
