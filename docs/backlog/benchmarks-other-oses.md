# Benchmark gatr again, and on Windows and macOS

2026-12-07

[Benchmarks](../benchmarks.md) has Linux figures of 0.1.0 only; nothing was
measured since the queue, the sizes and the turns were added. From v0.4.0 on,
`gatr status` and `gatr perf` also look at the disk (macOS only after v0.4.0),
which takes far longer than the figures of 0.1.0, so their rows need measuring
again. The "Speed" table in the README gives the same old figures and changes
with them.

The comparison that matters most is on Windows, where the bash `agent-lock` was
slow: on the Windows dev machine `job -- true` took 0.43 to 0.46 s and `status`
67 to 71 ms. `agent-lock` has left the dotfiles (`0614b48`), so a comparison
needs the script from before that commit.

What `scripts/bench.sh` needs first:

- `start_jobs` waits for 50 running `gatr job`s, but without `--size small` they
  are medium and their limit keeps most of them waiting, so it gives up. The
  flag must not reach `agent-lock`. Read, not run.
- macOS has neither `/proc/cpuinfo` nor `/proc/loadavg`: the CPU model needs
  `sysctl -n machdep.cpu.brand_string` (the load already falls back to
  `uptime`).
- On Git Bash its `set -m` process groups, which `stop_jobs` kills, are
  untested.
- Two likely Windows blockers, both unverified: `hyperfine -N` runs a command
  without a shell, so the bash script needs `bash "$agent_lock"`; and `$here`
  and `$gatr` are MSYS paths inside the command string handed to the native
  `hyperfine`, so they need `cygpath -w` (the binary is `gatr.exe`).
