# `--slots` does not widen a job's CPU slice

2026-12-23

Under the default budget `budget::dynamic_parallelism` gives a job of K slots K
shares of build parallelism, but `limit::rebalance_normal` splits the CPUs
evenly per job, so on Linux and Windows a wide job beside others runs more build
processes than it has CPUs. Read in the code, not measured.

Weigh `limit::partition_cpus` by slots, or document it in the README (the global
agent rules already say the split is even).
