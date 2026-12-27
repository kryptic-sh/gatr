# Give the faults we cannot fix a file of their own

2026-12-27

The organisation rules now ask for `docs/known-issues.md`: faults in a linker,
an operating system, a CI runner or a dependency that we meet but cannot fix,
each with its symptom, how to avoid it and what ends it. This repository has no
such file yet, and at least two candidates:

- `rust-lld` crashing when a job's CPUs change under it, told in
  `docs/design.md` and `docs/low-compute-mode.md`. No sibling repository has an
  entry for it (searched on 2026-12-27), so the full one goes here.
- GitHub cancelling the macOS job because no runner took it ("The job was not
  acquired by Runner of type hosted"). It happened twice in run 51983095124 and
  once in 51957212777. It is no test failure: rerun the job. infr, which is
  public, holds
  [the entry](https://github.com/kryptic-sh/infr/blob/main/docs/known-issues.md#a-github-macos-job-never-gets-a-runner),
  so gatr needs only the short form that links to it, as in hudr's
  `docs/known-issues.md`.

Search the topic docs for others, then link the file from `docs/README.md` and
from this repository's part of `AGENTS.md`.
