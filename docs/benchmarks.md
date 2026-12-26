# Benchmarks

How long a call of `gatr` takes, measured with
[hyperfine](https://github.com/sharkdp/hyperfine) by `scripts/bench.sh`, against
`agent-lock`, the bash script it replaced. Each tool had a state directory of
its own. Every scenario ran twice, with the order of the two tools swapped; both
rounds are shown as hyperfine printed them.

- Machine: AMD Ryzen 9 9950X3D 16-Core Processor
- OS: Arch Linux, kernel 7.3.7-arch1-1 (x86_64)
- Date: 2026-12-07T01:30:17Z
- Load average (1, 5, 15 min): 12.65 9.70 5.24 at the start, 6.64 8.53 5.05 at
  the end. The perf lock had just waited for two builds to finish, which the
  load average still counted as the run began.
- Taken under the machine's perf lock (`agent-lock perf`), so no other agent's
  heavy job ran meanwhile; the lock does not hold back desktop applications or
  the OS.
- Release build of `gatr` 0.1.0.

No later version has been measured, and neither have
[Windows and macOS](backlog/benchmarks-other-oses.md). Since then `gatr status`
also watches the disk for a tenth of a second on Linux and Windows
(`LOOKS_APART` in `src/disk.rs`), and `gatr perf` does so several times
(`src/cmd/disk_load.rs`), which the times below do not have.

## `job -- true`

| Command                  | Mean Wall Time [µs] |  Change | Factor        |
| :----------------------- | ------------------: | ------: | :------------ |
| `gatr job -- true`       |        709.1 ± 82.8 |         |               |
| `agent-lock job -- true` |      3288.3 ± 214.5 | +363.7% | (4.6x slower) |

| Command                  | Mean Wall Time [ms] | Change | Factor        |
| :----------------------- | ------------------: | -----: | :------------ |
| `agent-lock job -- true` |           3.3 ± 0.2 |        |               |
| `gatr job -- true`       |           0.6 ± 0.1 | -82.2% | (5.6x faster) |

## `status`, no jobs

| Command             | Mean Wall Time [µs] |  Change | Factor        |
| :------------------ | ------------------: | ------: | :------------ |
| `gatr status`       |        285.4 ± 41.6 |         |               |
| `agent-lock status` |      1583.3 ± 155.2 | +454.8% | (5.5x slower) |

| Command             | Mean Wall Time [ms] | Change | Factor        |
| :------------------ | ------------------: | -----: | :------------ |
| `agent-lock status` |           1.6 ± 0.2 |        |               |
| `gatr status`       |           0.3 ± 0.0 | -82.0% | (5.5x faster) |

## `perf -- true`, no jobs

| Command                   | Mean Wall Time [µs] |  Change | Factor         |
| :------------------------ | ------------------: | ------: | :------------- |
| `gatr perf -- true`       |       636.8 ± 214.7 |         |                |
| `agent-lock perf -- true` |      7002.1 ± 362.3 | +999.6% | (11.0x slower) |

| Command                   | Mean Wall Time [ms] | Change | Factor         |
| :------------------------ | ------------------: | -----: | :------------- |
| `agent-lock perf -- true` |           7.2 ± 1.5 |        |                |
| `gatr perf -- true`       |           0.6 ± 0.1 | -91.3% | (11.5x faster) |

## `status`, 50 running jobs

| Command             | Mean Wall Time [µs] |   Change | Factor         |
| :------------------ | ------------------: | -------: | :------------- |
| `gatr status`       |        500.0 ± 70.8 |          |                |
| `agent-lock status` |     12728.6 ± 457.9 | +2445.9% | (25.5x slower) |

| Command             | Mean Wall Time [ms] | Change | Factor         |
| :------------------ | ------------------: | -----: | :------------- |
| `agent-lock status` |          12.7 ± 0.4 |        |                |
| `gatr status`       |           0.5 ± 0.1 | -96.1% | (25.5x faster) |
