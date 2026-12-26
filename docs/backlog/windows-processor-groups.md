# `gatr` counts one processor group on Windows

2026-12-23

On a machine with more than 64 logical processors `limit::own_cpus` records the
mask `GetProcessAffinityMask` returns for `gatr` itself, which covers one
processor group (Microsoft's page: on Windows 11 and Server 2022 the calling
thread's primary group; before them the one group the process's threads are in,
and `gatr` sets no group affinity). So the default limits and the parallelism
count that group alone, and pinning keeps a job inside it.

Using every group takes the group-aware calls. Read in the code and the page,
not run on such a machine.
