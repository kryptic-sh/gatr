# Check on a Windows machine what CI's tests do not

2026-12-07

CI's tests do not settle these on Windows:

- How quickly `status` lists a new job. `gatr job` registers its entry
  (`gate::enter_job`) before it spawns the command, so it should be at once; the
  global agent rules say it is unmeasured.
- The console control handler (`sys::windows::SignalGuard`): no test sends a
  Ctrl+C.
- Whether a harness that runs commands in a job object with `KILL_ON_JOB_CLOSE`
  kills the detached `perf-acquire` holder when its command ends.
- Whether a job object's `ActiveProcesses` can still count a process whose wait
  has returned, for longer than the moment an ending job looks again
  (`gate::look_until_ended`), which would leave ended entries behind.
- Whether two processes that remove an ended job's entry at once (the job itself
  and a measurement that drains) can log a `cannot remove`: the second may be
  refused while the file is being deleted.
- That a job object's name goes with its last handle while processes still run
  in it ([platforms](../platforms.md#windows)): no test starts a process that
  does not inherit the handle.
- That the lowest CPUs are whole cores ([platforms](../platforms.md#windows)),
  so that the desktop keeps one.
- A job on a machine where CPUs are set aside: CI's runners have too few, so
  there medium and large jobs always have every CPU.
- Whether the job object's priority class works without administrator rights, as
  it goes to Below normal or Idle and back up to Normal: CI's runners are
  elevated.
- Whether affinity and the Idle priority class are enough in low compute mode
  while gaming. If not, a CPU rate cap on the job object
  (`JobObjectCpuRateControlInformation`) is next.
- The load of a disk in some cases, as below.

## The load of a disk

2026-12-27

`gatr status` shows it, but it holds no job back, even with
`gatr limit disk on`. It was right on one PC with an NVMe SSD
([the figures](../platforms.md#the-disk-on-windows)). Open:

- **A standard user:** that PC's was not elevated, but may have been an
  administrator. CI's Windows job checks it with `scripts/disk-load.ps1`, which
  has not run on Windows yet. Its first run also tells whether a runner's disk
  is steady enough for `$Tolerance` in the script.
- **Then let it hold a job:** take Windows out of `ONLY_SHOWN_ON` in
  `src/disk.rs`, and out of what the docs say of "only shown". macOS stays shown
  only.
- **A spinning disk:** whether it is taken for one. `Get-PhysicalDisk` says HDD,
  and `cargo test --lib the_disk_under_this_crate -- --nocapture` should print
  `spinning Some(true)`. An SSD was told right.
- **The load on another PC,** above all with a spinning disk. In a checkout on
  the disk to check, after `cargo build`, in a PowerShell that is not elevated:
  `powershell -ExecutionPolicy Bypass -File scripts\disk-load.ps1`. It writes 20
  GiB at most and compares by itself. It needs an English Windows, as the
  counters have other names on others.
- **Its thresholds:** the figures of `gatr status` when a PC feels slow and when
  it does not, beside [the thresholds](../busy-disk.md#when-a-disk-is-busy).
- **Other drives,** with `gatr status` run there by its full path: in a folder
  that a volume is mounted in, and on a Dev Drive, a load as on the disk that
  holds it (for a Dev Drive in a file, its own). On a network drive, a RAM disk
  and a spanned volume, `load not measured` and no error.
