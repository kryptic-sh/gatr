# Hold jobs back while the disk is busy

2026-12-23

The owner asked on 2026-12-23 that a desktop session stay responsive beside
jobs. The CPU half is done: no job runs on the desktop's CPUs, and medium and
large jobs run at a lower priority ([design](../design.md#cpus-and-priority)).
Whether to hold new jobs while the disk is busy is open.

Measured that day while the desktop lagged and several sessions were building,
one sample: disk pressure (`io some avg60` in `/proc/pressure/io`) 54%, CPU
1.5%, 10.5 GB in swap, and an NVMe disk whose scheduler is `none`, where I/O
priority does nothing. Free CPUs alone would not have helped then.

What it costs:

- The signal is weak: on 2026-12-26 `io full` stayed near 60% with the disk 100%
  busy while one stray `find /` was blocked on it in every sample, so the figure
  cannot say whether another job fits.
- A new reason to wait at admission (`budget::admit`, `budget::Waiting`), shown
  by `status`. A measurement lets the jobs that rank before it go first, so a
  held job also holds the measurement behind it, which `--drain` does not bound.
- Pressure from outside `gatr` could hold jobs for as long as it lasts, so the
  hold needs a time limit.
- Linux has pressure stall information. No equivalent is known for macOS or
  Windows; not researched.

Options: build it on a better signal than `io full`; or change nothing, with low
compute mode as the switch for when the desktop matters. With the parked memory
cap, `memory.high` on the jobs' slice could come instead. `io.max` would need
the `io` controller, which systemd did not delegate to the user on the Arch
machine checked (`cpu memory pids` only, 2026-12-24).
