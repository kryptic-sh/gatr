# `gatr` counts one processor group on Windows

2026-12-23

On a machine with more than 64 logical processors `limit::own_cpus` records the
mask `GetProcessAffinityMask` returns for `gatr` itself, which covers one
processor group (Microsoft's page: on Windows 11 and Server 2022 the calling
thread's primary group; before them the one group the process's threads are in,
and `gatr` sets no group affinity). So the default limits and the parallelism
count that group alone, and every job is kept inside it, as each is pinned as it
starts. Where Windows gives an empty mask instead, the job is not pinned.

Using every group takes the group-aware calls. Read in the code and the page,
not run on such a machine.
