# Plans

One line per plan in build order, linking to its file, with its status. A plan's
file name is its id. Open work is in the [backlog](../backlog/README.md).

- Crate scaffold, CLI surface, and CI checks — done
- Lock protocol on kernel locks — done
- Job tracking: the real command, not the wrapper — done
- Low compute mode per OS — done
- Benchmarks and hardening — done
- Packaging, release, and dotfiles handoff — done
- Fair queue between jobs and measurements — done
- [Job sizes and queue priority](job-sizes.md) — in progress, v0.3.0
- [A GPU lock](gpu-lock.md) — in progress, a slice of job sizes, v0.3.0
- [A memory cap for all jobs together](memory-cap.md) — parked
- [Refactor: modules, long functions, names and idiom](refactor.md) — planned,
  waits for the owner's go
- [Jobs that do not block the caller](detached-jobs.md) — planned
- [Start estimates and a history log](status-eta-and-history.md) — planned
- [Show jobs blocked on a build directory lock](cargo-lock-visibility.md) —
  planned
