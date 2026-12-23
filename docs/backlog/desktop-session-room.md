# Keep a desktop session responsive beside jobs

2026-12-23

The owner asked on 2026-12-23 that `gatr` leave at least one core free on a
machine with a desktop session, so that Chrome, Discord and other desktop apps
do not lag. How is open.

Measured that day while the desktop lagged and several sessions were building,
one sample: disk pressure (`io some avg60` in `/proc/pressure/io`) 54%, CPU
1.5%, 10.5 GB in swap, and an NVMe disk whose scheduler is `none`, where I/O
priority does nothing. A free core alone would not have helped then.

The proposal, put to the owner and not answered:

- **CPU stage:** on a machine with a desktop session, with an override, leave
  one physical core free, count parallelism without it and lower jobs' CPU
  priority.
- **Disk stage:** hold new jobs while disk pressure is high.

Later, with the parked memory cap: `memory.high` on the jobs' slice. `io.max`
would need the `io` controller, which systemd did not delegate to the user on
the Arch machine checked (`cpu memory pids` only, 2026-12-24), so an
unprivileged `gatr` could not set it there.

What the CPU stage costs:

- `gatr` has nothing that detects a desktop session; how to on each OS is open.
- More than job start: `limit::rebalance_normal` re-pins running jobs at every
  start and exit, and `widen_normal` and `gatr mode normal` put them back on
  `Owner::cpus`, so all of them must leave the core out. Under
  `gatr limit jobs N` there are no CPU slices, so that needs new pinning, and a
  lone job is not pinned at all.
- Linux numbers SMT siblings apart (0 and 16 on a 16-core, 32-thread machine),
  so freeing a physical core means leaving both its numbers out of a job's
  recorded CPUs. `partition_cpus` and `is_gatr_affinity` work on runs of that
  list, so a list with gaps is fine; the trouble is an `Owner::cpus` that still
  holds every CPU. Low compute mode takes the 2 highest CPUs, so which core
  stays free matters.
- Linux niceness does not weigh across cgroups that have the cpu controller, so
  where the desktop puts apps in scopes of their own, lower priority may do
  little. An unprivileged Unix process cannot raise it again; Windows can
  restore a priority class through the job object.
- macOS has no CPU affinity: parallelism and priority only.

What the disk stage costs:

- A new reason to wait at admission (`budget::admit`, `budget::Waiting`), shown
  by `status`. A measurement lets the jobs queued before it go first, so a held
  job also holds the measurement behind it, until `--drain` gives up.
- Pressure from outside `gatr` could hold jobs for as long as it lasts, so the
  hold needs a time limit.
- Linux has pressure stall information. No equivalent is known for macOS or
  Windows; not researched.

Options:

- Both stages, the disk one first or together with the CPU one.
- The CPU stage first: what was asked for, but it would not have cured the
  measured lag.
- The disk stage only: aimed at what was measured, but leaves no core free.
- Change nothing: low compute mode is the switch for when the desktop matters.

Recommendation: both, the disk stage first or together, as in the one sample
taken the disk was under pressure and the CPU figure was low. A recommendation,
not an answer.
