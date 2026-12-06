# 05 — Benchmarks and hardening

Status: **planned**.

## Benchmarks

Target: every call in milliseconds. Baselines to beat (from the dotfiles
backlog, Windows dev machine, 2026-12-04): `agent-lock job -- true` 0.43–0.46 s,
`agent-lock status` 67–71 ms.

- `scripts/bench.sh` runs `hyperfine` (an external tool, not a crate dependency)
  over `gatr job -- true`, `gatr status` with 0 and 50 registered jobs, and a
  `perf -- true` with no jobs, on each OS, interleaving `gatr` and `agent-lock`
  where both exist. Runs under `agent-lock perf` (the old tool) until gatr can
  lock itself.
- Results go into `README.md` with machine, OS, load and date, taken under the
  perf lock per the global rules.

## Hardening

- All `unsafe` lives in `src/sys/` behind safe functions, each with a
  `// SAFETY:` comment and a test. Prefer `rustix` (safe) on Unix; `windows-sys`
  and the one `libc::syscall` (ioprio) are the only raw FFI.
- Miri cannot run FFI, so it covers the pure modules (records, parsing,
  identity); the `sys` modules run under AddressSanitizer on Linux in CI
  (`-Zsanitizer=address`, nightly job) and under the normal test matrix on macOS
  and Windows.
- `cargo deny`, `cargo audit`, `cargo machete` in CI (from phase 01) and in
  `cron.yml`.
- Fuzz-free but adversarial record parsing: a damaged or truncated `perf.json` /
  entry JSON never panics; a damaged `perf.json` reads as "held, owner unknown"
  until the gate itself is free (the gate, not the file, is the truth).
- Hostile inputs: `--what` and directory names with newlines and control
  characters are stored as JSON strings and printed sanitised by `status`
  (C0/C1/BiDi stripped, as hudr does).
- `GATR_DIR` on a network filesystem (NFS, SMB): advisory locks there are not
  reliable; detect where cheap (Linux `statfs` magic) and warn.

## Close phase 02's two windows

Both come from the instant between a measurement taking `gate` and writing
`perf.json`:

- A process carrying a dead measurement's `GATR_PERF_ID` (an orphan of a
  SIGKILLed `gatr perf`) can run `gatr job` unregistered beside the new
  measurement if it looks in that instant, because the stale `perf.json` still
  names the dead id.
- A measurement stopped in that instant holds jobs back with no deadline, as
  there is no record to read one from (the same for a `perf.json` damaged while
  its measurement runs).

Fix both by tying the record to the gate holder: the holder keeps a
per-measurement lock file (`perf/<id>.lock`) locked, `inside_perf` requires that
lock to be held, and the deadline is readable without the record (written into
the gate file itself before anything else). `clean` sweeps unlocked
`perf/*.lock` files. Each fix gets a test that goes red without it.

## Leak guard

A CI job like hudr's `leak-guard`: run the whole suite with a sentinel home and
fail if anything appeared outside the test directories or under the real
`~/.cache/gatr`.

## Done when

Benchmarks recorded, ASan job green, no `unsafe` outside `src/sys/`.
