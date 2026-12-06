# 04 — Low compute mode per OS

Status: **planned**. The spec is the bash tool's `agent-lock mode` (being
finished in the dotfiles session; any change it sends is folded in here before
the phase starts).

## Behaviour

- `gatr mode` prints `normal` or `low-compute`; `gatr mode low-compute` (alias
  `gaming`) turns it on, `gatr mode normal` off. State is the file `mode` in
  `GATR_DIR`; a file holding anything but `low-compute` reads as on (a damaged
  file must not hand the machine back to the agents), with a warning.
- Every job that starts while it is on runs at the lowest priority with its
  parallelism capped at `LOW_COMPUTE_CPUS` (a named constant, 2): exports
  `CARGO_BUILD_JOBS`, `RUST_TEST_THREADS`, `RAYON_NUM_THREADS`, `GOMAXPROCS`,
  `CMAKE_BUILD_PARALLEL_LEVEL` (a lower value already set is kept) and appends
  `-j2` to `MAKEFLAGS`.
- `perf` and `perf-acquire` are refused with exit 5; one still waiting for the
  gate or the drain gives up with exit 5 when the mode turns on. A measurement
  already running goes on; `perf-extend`/`perf-release` still serve it.
- `status` prints `mode:` first.

## Per OS (native, no `nice`/`ionice`/`taskset` subprocesses)

gatr applies the limits to **itself** just before spawning the command, so the
command inherits them and no `pre_exec` hook is needed.

- **Linux:** `sched_setaffinity` to the 2 highest-numbered CPUs in the current
  allowed set (the same 2 for every job, so all jobs together share them),
  `setpriority` nice 19, `ioprio_set` best-effort class level 7 (not idle, which
  can starve a build; `rustix` has no wrapper, so this one is a raw
  `libc::syscall` in `src/sys/linux.rs`). A refusal (container, seccomp) is
  logged and the job still runs.
- **macOS:** no CPU affinity API. `setpriority` nice 19 plus
  `setpriority(PRIO_DARWIN_PROCESS, 0, PRIO_DARWIN_BG)` (background QoS: E-cores
  on Apple Silicon, throttled I/O). Whether `PRIO_DARWIN_BG` is inherited by
  children is unverified; if not, the fallback is `posix_spawnattr` QoS via
  `posix_spawn` instead of `std::process::Command`. Spike first.
- **Windows:** the phase 03 Job Object gets `JOB_OBJECT_LIMIT_AFFINITY` (the 2
  highest CPUs in the process's affinity mask, single processor group) and
  `JOB_OBJECT_LIMIT_PRIORITY_CLASS` = `IDLE_PRIORITY_CLASS`; a CPU rate cap
  (`JobObjectCpuRateControlInformation`) is considered and left to the backlog
  unless affinity alone proves insufficient.

The log line says what was applied and what was not, per OS, as bash does ("not
pinned to CPUs (macOS has no affinity API)").

## Tests

A probe command reports its affinity, niceness and I/O priority (Linux:
`/proc/self/status` `Cpus_allowed_list`, `getpriority`, `ioprio_get`; macOS:
`getpriority`, `PRIO_DARWIN_BG` state; Windows: job object limits and priority
class) and parallelism variables; the test asserts each under low compute and
under normal. The bash suite's mode cases are ported too (damaged file, refusal
exit 5, waiting measurement gives up).

## Done when

Mode cases green on all three OSes, with the macOS and Windows spikes' results
recorded.

## Running jobs follow the mode (bash could not)

Turning the mode on re-applies the limits to every job already running: on Linux
each process in the job's tree (found from the recorded pid through
`/proc/<pid>/task/*/children`, every thread by tid) gets the affinity, nice 19
and the I/O priority; on macOS each process in the tree gets nice 19 and
`PRIO_DARWIN_BG`; on Windows the job object's limits are changed in place.
Turning it off widens affinity back and, on Windows, restores the priority
class. On Unix an unprivileged process cannot lower its niceness again, so jobs
already running stay at nice 19 until they end; `gatr mode normal` says so. The
parallelism variables of a running process cannot change; that is said too.
