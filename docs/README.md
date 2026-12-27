# Documentation

- [Backlog](backlog/README.md): open work.
- [Plans](plan/README.md): what is being built, in order.

For users:

- [Installation](installation.md): packages, completions, man pages, upgrading.
- [Commands](commands.md): every command, the environment variables and the exit
  statuses.
- [Sizes and priority](sizes-and-priority.md): the limits, the CPUs and the
  parallelism of a job, and whose turn it is.
- [Waiting for a busy disk](busy-disk.md): off by default; which jobs wait for
  the disk once it is on, when and how long, and when `gatr` warns of low space.
- [GPU lock](gpu-lock.md): `gatr job --gpu`.
- [Low compute mode](low-compute-mode.md): what it limits, and what running jobs
  keep.
- [Locking](locking.md): how long a job or measurement counts, one inside
  another, and where the lock does not reach.
- [Commands on Windows](windows-commands.md): how a command is found and run
  there.
- [Benchmarks](benchmarks.md): what a call of `gatr` costs.

For contributors:

- [Design](design.md): why the locks, the dependencies and CI are the way they
  are, known limits, what no test reaches, and what was declined.
- [Platforms](platforms.md): what the Linux, macOS and Windows code rests on.
