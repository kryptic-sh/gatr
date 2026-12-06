# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- The `gatr` command surface: `job [--what TEXT] [--] COMMAND...`,
  `perf [--what TEXT] [--expires MIN] [--drain MIN] [--] COMMAND...`,
  `perf-acquire`, `perf-extend ID [--expires MIN]`, `perf-release ID`, `status`,
  `clean` and `mode [normal | low-compute | gaming]`. Options stop at `--` or at
  the first non-option word, `--expires` and `--drain` take whole minutes, and
  an unknown option is a usage error (exit 2). Unlike `agent-lock`, `job` takes
  no `--expires`. Every subcommand reports that it is not implemented in this
  build and exits 2.
- `gatr --completions SHELL` (bash, zsh, fish, powershell, elvish, nushell) and
  `gatr --man` write shell completions and the roff man page to stdout.
