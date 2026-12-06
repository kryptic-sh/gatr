# gatr

One machine-wide readers/writer lock between heavy agent work and performance
measurements.

[![license: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

`gatr` (said "gator": it gates heavy work) lets any number of heavy jobs
(builds, test suites, fuzzers, GPU work) share the machine, while a performance
measurement takes the lock exclusively: new jobs wait, running ones drain, the
measurement runs alone. Every agent harness running under one user's home
(Claude Code, Codex, opencode, ...) shares the same lock. A low compute
("gaming") mode caps agent work while the user needs the machine. Part of the
[kryptic.sh](https://kryptic.sh) suite.

This build parses the full command surface below; the subcommands themselves
report that they are not implemented yet and exit 2.

## Usage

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

Options stop at `--` or at the first word that is not an option, so
`gatr job cargo test --release` passes `--release` to `cargo`. `--expires` and
`--drain` take whole minutes. `gaming` is another name for `low-compute`.

`gatr --completions SHELL` (bash, zsh, fish, powershell, elvish, nushell) and
`gatr --man` write shell completions and the man page to stdout.

## Exit statuses

| Status        | Meaning                                                                  |
| ------------- | ------------------------------------------------------------------------ |
| command's own | `job`, `perf`: the wrapped command's status (128+N for a signal on Unix) |
| 2             | usage error, or a gatr failure                                           |
| 3             | the measurement's lock lapsed before it was released                     |
| 4             | `perf`/`perf-acquire` gave up waiting for jobs; nothing measured         |
| 5             | `perf`/`perf-acquire` refused or gave up: low compute mode is on         |

## Installation

Install channels (crates.io, Homebrew, Scoop, AUR and pre-built archives) arrive
with the first release. Until then, build from source:

```sh
cargo install --git https://github.com/kryptic-sh/gatr
```

## License

MIT — see [LICENSE](LICENSE).
