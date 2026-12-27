# gatr

[![CI](https://github.com/kryptic-sh/gatr/actions/workflows/ci.yml/badge.svg)](https://github.com/kryptic-sh/gatr/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/gatr.svg)](https://crates.io/crates/gatr)
[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

AI coding agents (Claude Code, Codex, opencode, Cursor and others) that build
and test at the same time slow each other down, can run the computer out of
memory, and spoil each other's benchmarks. `gatr` lets them share it: you put it
in front of heavy commands, and it decides how many of them run at once. It also
gives benchmarks the machine to themselves, and hands the machine back to you
with one command.

[Quick start](#quick-start) · [Highlights](#highlights) ·
[Job sizes](#job-sizes) · [Rules for your agents](#rules-for-your-agents) ·
[Platforms](#platforms) · [Docs](#documentation)

The name is pronounced "gator": it gates heavy work. It is part of the
[kryptic.sh](https://kryptic.sh) suite.

## Quick start

Install it:

```sh
brew install kryptic-sh/tap/gatr   # macOS, Apple Silicon
paru -S gatr-bin                   # Arch Linux (AUR)
cargo install gatr                 # from source
```

```powershell
scoop bucket add kryptic-sh https://github.com/kryptic-sh/scoop-bucket
scoop install kryptic-sh/gatr      # Windows
```

There are also `.deb`, `.rpm`, `.apk` and plain archives: see
[Installation](https://github.com/kryptic-sh/gatr/blob/main/docs/installation.md).

Then write `gatr job` in front of a heavy command, and say what the command
costs:

```sh
gatr job --size small  --what "prettier"   -- npx prettier --check .
gatr job --size medium --what "clippy"     -- cargo clippy
gatr job --size large  --what "cargo test" -- cargo test
```

The command runs as usual and `gatr` exits with its status. When too much runs
already, it waits for its turn first and says what it waits for and how many
waiting jobs go before it.

```sh
# Needed soon: goes before waiting jobs of a lower priority
gatr job --size large --priority high --what "security fix" -- cargo test

# Uses the graphics card: no two such jobs run at once
gatr job --size medium --gpu --what "model tests" -- ./gpu-tests.sh

# A benchmark: waits until no job runs, then runs alone
gatr perf --what "bench A vs B" -- ./bench.sh

# Would a job start now, what runs, and who waits for what
gatr status

# You want the machine for yourself, and later give it back
gatr mode gaming
gatr mode normal
```

There is no server and nothing to configure. Everything started by one user on
one machine shares the same lock, whichever agent or terminal it comes from.
WSL, virtual machines and containers with a home of their own have
[a lock of their own](https://github.com/kryptic-sh/gatr/blob/main/docs/locking.md#where-the-lock-does-not-reach).

## Highlights

- **Agents share the machine.** Each job is small, medium or large. Medium and
  large jobs each have a limit and a queue of their own, so a queue of test
  suites holds up no linter
  ([sizes](https://github.com/kryptic-sh/gatr/blob/main/docs/sizes-and-priority.md)).
- **The queue is fair.** Urgent work goes first, and otherwise the sessions take
  turns, so one agent's ten jobs do not hold up another's first one
  ([order](https://github.com/kryptic-sh/gatr/blob/main/docs/sizes-and-priority.md#whose-turn-it-is)).
- **The disk is watched.** `gatr status` shows how busy it is (on macOS only how
  long a request takes), and a job says when little space is left. On Linux and
  Windows, `gatr limit disk on` also makes medium and large jobs wait for a
  while when the disk is busy, which is off by default
  ([busy disk](https://github.com/kryptic-sh/gatr/blob/main/docs/busy-disk.md)).
- **The desktop stays usable.** On Linux and Windows with 9 CPUs or more, jobs
  leave some of them free
  ([CPUs](https://github.com/kryptic-sh/gatr/blob/main/docs/sizes-and-priority.md#cpus-and-priority)).
- **Benchmarks run alone.** `gatr perf` lets the running jobs finish and holds
  new ones back until it is done
  ([commands](https://github.com/kryptic-sh/gatr/blob/main/docs/commands.md#gatr-perf)).
- **One graphics card, one job.** `--gpu` keeps GPU jobs apart, whatever their
  size
  ([GPU lock](https://github.com/kryptic-sh/gatr/blob/main/docs/gpu-lock.md)).
- **Low compute mode.** `gatr mode gaming` holds agent work, also what already
  runs, down to a trickle, without stopping it
  ([low compute mode](https://github.com/kryptic-sh/gatr/blob/main/docs/low-compute-mode.md)).
- **Nothing gets stuck behind a crash.** The locks are the operating system's
  own, which frees them when a process ends, however it ends
  ([locking](https://github.com/kryptic-sh/gatr/blob/main/docs/locking.md)).

## Job sizes

| `--size` | Use it for                                | How many at once        |
| -------- | ----------------------------------------- | ----------------------- |
| `small`  | a formatter, a docs change                | any number              |
| `medium` | a linter, a build or tests of one package | a limit of their own: 7 |
| `large`  | a full test suite, a workspace build      | a limit of their own: 3 |

The limits shown are the defaults on 32 CPUs with 64 GB of memory; they follow
from your machine. Without `--size` a job is medium. Go by what the command
costs, not by its name: the test suite of a small project can be medium. Change
a limit with `gatr limit`:

```sh
gatr limit large 2     # at most 2 large jobs at once
gatr limit large off   # back to the default
```

## Rules for your agents

Agents only share the machine if they all use `gatr`. Paste this into the
instructions they read (`AGENTS.md`, `CLAUDE.md`, `.cursorrules` or the like),
best into the global ones:

```markdown
## Heavy commands (`gatr`)

- Run heavy commands (builds, test suites, linters over a workspace, fuzzers,
  large downloads) as
  `gatr job --size <size> --what "<short description>" -- <command>`. The size
  is what it costs: `small` for a formatter or a docs change, `medium` for a
  linter or one package's build, `large` for a full test suite or a workspace
  build. For anything else, such as a fuzzer or a download, go by the cost, and
  take `medium` when unsure.
- Run light commands (reading and editing files, `git`, a formatter over the few
  files you changed) without `gatr`.
- Give each step (lint, build, test) a `gatr job` of its own, one after the
  other, so that other agents get their turn in between.
- Add `--gpu` to every `gatr job` whose command uses the GPU (`gatr perf` runs
  alone and does not take it). Name the card (`--gpu=<card>`) only if the
  command uses that one card and every session on this machine calls it the
  same.
- Add `--priority high` only to work that is really urgent, such as a security
  fix.
- Run benchmarks and profiles as
  `gatr perf --what "<short description>" -- <command>`. Build first, under
  `gatr job`. If it takes several commands, put them in one script, or take the
  lock with `gatr perf-acquire`, which prints an id, set `GATR_PERF_ID=<id>` for
  each command, and end with `gatr perf-release <id>`.
- A job can wait a long time for its turn: give the call a long timeout or run
  it in the background. `gatr status` shows what it waits for.
- Check `gatr mode` before heavy work. If it says `low-compute`, the user needs
  the machine: do light work only, and never switch the mode yourself.
```

## Platforms

`gatr` runs on Linux, macOS and Windows, and never needs `root` or Administrator
rights. The limits on how many jobs run, the queue and the caps on build tools'
parallelism work the same everywhere. The rest depends on what the system
offers:

|                                                               | Linux | macOS | Windows |
| ------------------------------------------------------------- | ----- | ----- | ------- |
| Keeps jobs to some of the CPUs                                | yes   | no    | yes     |
| Runs jobs at a lower priority                                 | yes   | yes   | yes     |
| Holds jobs back while the disk is busy, if turned on          | yes   | no    | yes     |
| Gives running jobs their priority back after low compute mode | no    | no    | yes     |

- macOS has no way to keep a program to some of the CPUs.
- On Linux and macOS, jobs that ran in low compute mode keep its low priority
  until they end
  ([why](https://github.com/kryptic-sh/gatr/blob/main/docs/low-compute-mode.md#turning-it-off)).
- On Windows, scripts run under Git Bash
  ([commands on Windows](https://github.com/kryptic-sh/gatr/blob/main/docs/windows-commands.md)).
- The state directory (`~/.cache/gatr`) has to be on a local disk. With a home
  directory on a network filesystem, set `GATR_DIR`
  ([why](https://github.com/kryptic-sh/gatr/blob/main/docs/locking.md#network-filesystems)).

## Speed

Putting `gatr` in front of a command costs about a millisecond:

| Command                        | Time   |
| ------------------------------ | ------ |
| `gatr job -- true`             | 0.7 ms |
| `gatr perf -- true`            | 0.6 ms |
| `gatr status`, 50 jobs running | 0.5 ms |

Measured with `gatr` 0.1.0 on 2026-12-07, on Linux with a Ryzen 9 9950X3D; not
measured since. `gatr status` now also watches the disk, which takes a tenth of
a second, and `gatr perf` does so for about 0.6 seconds. The
[benchmarks](https://github.com/kryptic-sh/gatr/blob/main/docs/benchmarks.md)
have the details.

## Documentation

- [Installation](https://github.com/kryptic-sh/gatr/blob/main/docs/installation.md):
  packages, shell completions, man pages, upgrading
- [Commands](https://github.com/kryptic-sh/gatr/blob/main/docs/commands.md):
  every command, the environment variables and the exit statuses
- [Sizes and priority](https://github.com/kryptic-sh/gatr/blob/main/docs/sizes-and-priority.md):
  limits, CPUs, and whose turn it is
- [Waiting for a busy disk](https://github.com/kryptic-sh/gatr/blob/main/docs/busy-disk.md)
- [GPU lock](https://github.com/kryptic-sh/gatr/blob/main/docs/gpu-lock.md)
- [Low compute mode](https://github.com/kryptic-sh/gatr/blob/main/docs/low-compute-mode.md)
- [Locking](https://github.com/kryptic-sh/gatr/blob/main/docs/locking.md): how
  long a job or a measurement counts, jobs inside jobs, network filesystems
- [Commands on Windows](https://github.com/kryptic-sh/gatr/blob/main/docs/windows-commands.md)
- [Benchmarks](https://github.com/kryptic-sh/gatr/blob/main/docs/benchmarks.md)
- [All docs](https://github.com/kryptic-sh/gatr/blob/main/docs/README.md), with
  those for contributors, and the
  [changelog](https://github.com/kryptic-sh/gatr/blob/main/CHANGELOG.md)

## License

MIT, see [LICENSE](LICENSE).
