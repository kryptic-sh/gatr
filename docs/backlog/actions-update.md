# Update the shared actions to v0.11.1

2026-12-28

`ci.yml` and `cron.yml` pin kryptic-sh/actions at v0.9.0, and `pr-closed.yml` at
v0.10.0. Take v0.11.1 (`f47631c2e0f019f28d65c517100402fb1df71e82`) before the
next release: its `crates-publish` waits out crates.io's rate limit (429) for up
to 90 minutes in total, where v0.9.0 gives up after a few attempts, so a release
survives another repository's publishing at the same time.

- `publish-crates` has a `timeout-minutes` of 120, which leaves about 30 minutes
  for the build and the publish itself.
- The one breaking change since v0.9.0 is in `docs-lists`, which gatr does not
  use.
- v0.11.1 documents `if: ${{ !cancelled() }}` for a `ci-verdict` job.
  `ci-result` has it; `tag-release-status` still says `always()`, so decide
  whether a cancelled release should report.

The rehearsal in a dispatched run tests `crates-publish` as a dry run only. The
wait itself is first tried by a release that meets a 429.
