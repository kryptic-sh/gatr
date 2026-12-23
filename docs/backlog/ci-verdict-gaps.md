# CI's verdicts can miss a skipped or failed job

2026-12-14

**A skipped check can pass `ci-result`.** The check jobs run when a `changes`
output is `'true'`, and `ci-result` has `allow-skipped: '*'`, so a misspelt
`rust` key in `scripts/ci-changes.sh`, once merged, makes a later pull request
that touches only `src/` skip every check with a green verdict (`deps` is
`false` for it). A job gated on a misspelt group name reads as skipped too:
there is no per-job list to check the needs against. Possible fix: `ci-result`
fails when an output is neither `true` nor `false`, as dsplr's `ci` job does.

**A dispatched run on a tag ref publishes unwatched.** The publish jobs gate on
`startsWith(github.ref, 'refs/tags/v')`, not on the event, so a
`workflow_dispatch` on a tag ref publishes, while `tag-release-status` requires
a push, so nothing checks that run's release jobs. `github-release` refuses to
overwrite assets, so on an already released tag the run fails there before
anything else publishes. Fix: gate the publish jobs on the event too, or let
`tag-release-status` run for `workflow_dispatch`.
