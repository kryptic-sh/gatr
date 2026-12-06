# Plans

`gatr` (`kryptic-sh/gatr`, crate and binary `gatr`, said "gator": it gates heavy
work) is one machine-wide readers/writer lock between heavy agent work (builds,
test suites, fuzzers, GPU work) and performance measurements, shared by every
agent harness running under one user's home, plus a low compute ("gaming") mode
that caps agent work while the user needs the machine. It replaces the dotfiles'
bash `agent-lock` and `agent-lock.ps1`, keeping only their command names and
exit statuses so the migration is a rename. Nothing else is kept for
compatibility: the aim is a tool better than the bash one in every way, without
its limitations.

One line per phase in build order, linking to its phase file, with its status.
Open decisions, declined alternatives and coverage notes live in the
[backlog](../backlog.md).

- 01 — [Crate scaffold, CLI surface, and CI checks](01-scaffold-cli-and-ci.md) —
  planned
- 02 — [Lock protocol on kernel locks](02-lock-protocol.md) — planned
- 03 — [Job tracking: the real command, not the wrapper](03-job-tracking.md) —
  planned
- 04 — [Low compute mode per OS](04-low-compute-mode.md) — planned
- 05 — [Benchmarks and hardening](05-benchmarks-and-hardening.md) — planned
- 06 — [Packaging, release, and dotfiles handoff](06-packaging-and-release.md) —
  planned
