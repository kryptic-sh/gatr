# A help test misses `limit`, and `ci.yml` fails prettier

2026-12-07

**`help_lists_every_subcommand`** (`tests/cli.rs`) has no `limit` in its list,
and `starts_with("perf")` also matches the `perf-acquire` line, so neither going
missing from `--help` would fail it. Compare whole command names against clap's
own list. Read, not run.

**`prettier --check .github/workflows/ci.yml`** (3.8.3) rewraps the concurrency
group, three `run:` lines in `build`, and the `if:` of `package`,
`rehearse-release` and `tag-release-status`. Formatting only: run
`prettier --write` on it in a change of its own.
