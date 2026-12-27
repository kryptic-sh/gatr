# Finish the parked memory cap

2026-12-13

The [memory cap](../plan/memory-cap.md) is parked on `wip/memory-cap` (commit
`00ecdc1`, one commit on top of `b53f0af`). It adds `gatr limit memory SIZE|off`
(`src/memory.rs`): a systemd user slice with `MemoryMax` and `MemorySwapMax=0`
on Linux, a job object around the jobs' own on Windows, a stated no-op on macOS.
It adds its design decisions to `docs/plan/08-job-budget.md`, and two CI steps
that run the memory tests again (Linux under the user manager with linger on,
Windows outside nextest), each requiring `GATR_TEST_REQUIRE_MEMORY_CAP=1` and
exactly 2 passed tests.

State: its last review never finished. The Windows code and both CI steps have
never run, and it is unknown whether GitHub's Ubuntu runner delegates the memory
controller to the user manager.

On Windows the branch's cap stands: one group and one cap per session.
Microsoft's `CreateJobObjectW` page says that all processes of a job must run in
the same session, so a `Global\` group could be opened from another session but
its jobs could not join it. The reason the branch gives is wrong ("`Global\`
names need a privilege users do not have": that
[privilege check](windows-job-objects-across-sessions.md) does not cover job
objects).

Left:

- Rebase onto `main`, where job sizes have replaced the job budget the branch
  was built on (`gatr limit jobs` and `--slots` are gone). Most of the files
  that it changes conflict
  (`git merge-tree --write-tree --name-only main wip/memory-cap` lists them),
  and two of them are gone from `main`: `src/cmd/status.rs` is now
  `src/cmd/status/mod.rs` and `text.rs`, and what the branch adds to
  `docs/plan/08-job-budget.md` goes to [memory-cap.md](../plan/memory-cap.md).
  The branch adds its CI steps to the old `test` matrix: put each after
  `rust-checks` in its OS's job, gated on `setup-ok` as the steps there are. Its
  `CHANGELOG.md` entry merges without a conflict, but into the released 0.1.2:
  move it to `[Unreleased]`.
- Correct that reason in the module doc of `src/memory.rs` and in the "Decided"
  bullet the branch adds to that plan.
- A fresh review of the whole branch, the full gate, then a dispatched CI run.
- Fast-forward `main`, close that plan, and add the cap to the global agent
  rules ("Performance measurements" in the dotfiles repository's
  `.config/agents/AGENTS.md`).

Whether it lands before or after the refactor is one of the
[refactor plan's questions](refactor-plan-decisions.md).
