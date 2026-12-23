# Two gaps in how Windows commands are run

2026-12-07

Both are in `src/resolve.rs`, raised in its review for v0.1.1.

**MSYS tools other than bash get std's quoting.** A bare name follows `PATH`
order, so `sort`, `grep`, `find` and `tar` can resolve to Git's `usr\bin` MSYS
programs, which re-parse their command line (a `'` quotes; `*.c` and `@file`
expand). Only bash gets `resolve::msys_arg` quoting. Fix: quote the same way for
any program whose directory holds `msys-2.0.dll` (or `cygwin1.dll`), with
Windows tests like the bash ones. Not run in CI; std's quoting already reached
these programs in v0.1.0 when they came first on `PATH`.

**An extensionless script is not found by bare name.** `resolve::candidates`
tries such a name only with each `PATHEXT` extension, never as typed, so `foo`,
a `#!` file in a `PATH` directory, exits 127 where Git Bash would run it. Trying
it as typed first would let npm's sh shim `npm` win over `npm.cmd`, so try it
last, after every `PATHEXT` candidate in every directory, and only for a file
starting with `#!`.
