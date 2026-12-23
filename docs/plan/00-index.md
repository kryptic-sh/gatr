# Plans

`gatr` (`kryptic-sh/gatr`, crate and binary `gatr`, said "gator": it gates heavy
work) is a machine-wide lock that keeps heavy agent work (builds, test suites,
fuzzers, GPU work) out of performance runs, shared by every agent harness
running under one user's home, plus a low compute ("gaming") mode that caps
agent work while the user needs the machine. It replaces the dotfiles' bash
`agent-lock` and `agent-lock.ps1`, keeping only their command names and exit
statuses so the migration is a rename. Nothing else is kept for compatibility:
the aim is a tool better than the bash one in every way, without its
limitations.

One line per phase in build order, linking to its phase file, with its status.
Open decisions, declined alternatives and coverage notes live in the
[backlog](../backlog.md).

- 01 — Crate scaffold, CLI surface, and CI checks — done
- 02 — Lock protocol on kernel locks — done
- 03 — Job tracking: the real command, not the wrapper — done
- 04 — Low compute mode per OS — done
- 05 — Benchmarks and hardening — done
- 06 — Packaging, release, and dotfiles handoff — done
- 07 — Fair queue between jobs and measurements — done
- [08 — A machine budget for jobs, and a memory cap](08-job-budget.md) — in
  progress (job budget released in v0.1.2; memory cap parked on
  `wip/memory-cap`)
- [09 — A GPU lock](09-gpu-lock.md) — planned
- [10 — Jobs that do not block the caller](10-detached-jobs.md) — planned
- [11 — Start estimates and a history log](11-status-eta-and-history.md) —
  planned
- [12 — Priorities, with ageing](12-priorities.md) — planned
- [13 — Show jobs blocked on a build directory lock](13-cargo-lock-visibility.md)
  — planned
- [14 — Refactor: modules, long functions, names and idiom](14-refactor.md) —
  planned, goes before 09–13
