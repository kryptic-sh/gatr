# Plans

One line per phase in build order, linking to its phase file, with its status.
Open work is in the [backlog](../backlog/README.md). The owner approved v0.2.0
without phases 08 to 13 (2026-12-23): the phases left ship in later releases as
they are done.

- 01 — Crate scaffold, CLI surface, and CI checks — done
- 02 — Lock protocol on kernel locks — done
- 03 — Job tracking: the real command, not the wrapper — done
- 04 — Low compute mode per OS — done
- 05 — Benchmarks and hardening — done
- 06 — Packaging, release, and dotfiles handoff — done
- 07 — Fair queue between jobs and measurements — done
- [08 — A memory cap for all jobs together](08-job-budget.md) — in progress
- [09 — A GPU lock](09-gpu-lock.md) — in progress, a slice of 15
- [10 — Jobs that do not block the caller](10-detached-jobs.md) — planned
- [11 — Start estimates and a history log](11-status-eta-and-history.md) —
  planned
- 12 — Priorities, with ageing — part of 15
- [13 — Show jobs blocked on a build directory lock](13-cargo-lock-visibility.md)
  — planned
- [14 — Refactor: modules, long functions, names and idiom](14-refactor.md) —
  planned, goes after 15 and before 10–13
- [15 — Job sizes and queue priority](15-job-sizes.md) — in progress, goes first
