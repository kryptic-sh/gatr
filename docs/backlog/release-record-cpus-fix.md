# Release the damaged-record CPU fix

2026-12-23

The fix for CPU numbers out of range in a damaged job record (`fc82e96`) is on
`main` and under `[Unreleased]` in `CHANGELOG.md`, but not in v0.2.0. It needs a
patch release. A dispatched CI run passed on that commit; its push run on `main`
was cancelled.
