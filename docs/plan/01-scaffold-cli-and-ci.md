# 01 — Crate scaffold, CLI surface, and CI checks

Status: **planned**.

## Goal

A single binary crate laid out like `kryptic-sh/hudr`, with the full command
surface parsed (every subcommand present, each returning a clear "not
implemented in this build" error and exit 2 until its phase lands), and CI
running the gate on Linux, macOS and Windows from the first push.

## Scope

- `Cargo.toml` (edition 2024, MIT, `repository`, `homepage`
  `https://www.kryptic.sh/projects/gatr/`, `authors`, `keywords`,
  `categories = ["command-line-utilities"]`, release profile `lto = "thin"`,
  `codegen-units = 1`, `strip = "symbols"`), `LICENSE` (MIT), `README.md`,
  `CHANGELOG.md` (Keep a Changelog, empty `## [Unreleased]`), `clippy.toml`,
  `deny.toml`, `.github/CODEOWNERS`, `.github/dependabot.yml`, copied from hudr
  and adjusted.
- Dependencies (approval pending, see backlog): `clap` (`derive`),
  `clap_complete`, `clap_complete_nushell`, `clap_mangen`; dev `tempfile`.
- `src/main.rs` + `src/cli.rs`: the surface below, `--completions SHELL` and
  `--man` like hudr (feeds packaging in phase 06).
- `.github/workflows/ci.yml` and `cron.yml` from hudr, cut to what exists so far
  (changes selector, rustfmt, clippy, machete, deny, audit, test matrix on
  ubuntu/macos/windows). Release jobs arrive in phase 06.
- `docs/plan/` and `docs/backlog.md` (this design).

## Command surface

Same command names and exit statuses as `agent-lock`, so the migration is a
rename, but no compatibility with the bash tool is kept beyond that: where its
limitations shaped an option, the option goes.

```
gatr job  [--what TEXT] [--] COMMAND...
gatr perf [--what TEXT] [--expires MIN] [--drain MIN] [--] COMMAND...
gatr perf-acquire [--what TEXT] [--expires MIN] [--drain MIN]   (prints the id)
gatr perf-extend ID [--expires MIN]
gatr perf-release ID
gatr status
gatr clean
gatr mode [normal | low-compute | gaming]
```

Parsing rules kept from the bash tool: options stop at `--` or at the first
non-option word (so `gatr job cargo test --release` passes `--release` to
cargo), `--expires` and `--drain` take whole minutes, unknown options are a
usage error (exit 2). A native exe receives its argv from the OS, so the
PowerShell mangling `agent-lock.ps1` documents (eaten `--`, re-spelled numbers)
no longer applies; phase 01 adds a Windows CI test that calls `gatr` from `pwsh`
with a leading `--` and a `007`-style argument to prove it.

## Exit statuses (unchanged)

| Status        | Meaning                                                                  |
| ------------- | ------------------------------------------------------------------------ |
| command's own | `job`, `perf`: the wrapped command's status (128+N for a signal on Unix) |
| 2             | usage error, or a gatr failure                                           |
| 3 (`LOST`)    | the measurement's lock lapsed before it released (see phase 02)          |
| 4 (`DRAIN`)   | `perf`/`perf-acquire` gave up waiting for jobs; nothing measured         |
| 5 (`LOW`)     | `perf`/`perf-acquire` refused or gave up: low compute mode is on         |

Each is a named constant in `src/exit.rs`, never a bare literal.

## Environment (renamed from `AGENT_LOCK_*`)

`GATR_DIR` (state dir), `GATR_POLL` (seconds between polls, for tests),
`GATR_AGENT`, `GATR_SESSION` (override the recorded agent and session),
`GATR_JOB_ID`, `GATR_PERF_ID` (nesting markers set for the wrapped command).

## Done when

`gatr --help`, `--completions` and `--man` work on all three OSes, CI is green
on the first push, and every subcommand parses its options with unit tests for
the parsing rules above.
