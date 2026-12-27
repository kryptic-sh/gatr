# Update actions/download-artifact to v8 (#2)

2026-12-26

Dependabot's pull request updates the action from 4.3.0 to 8.0.2, over several
major versions. `ci.yml` uses it twice, and the pull request's own run tests
neither:

- `smoke-cross` downloads one artifact by `name`, on every run that is not a
  pull request. A dispatched run of the branch tests that.
- `github-release` downloads by `pattern` with `merge-multiple`, and runs only
  on a `v*` tag. `rehearse-release` does not use the action, so the first real
  test of this one is a release.

Read the release notes of each major version against both uses, the second with
more care, then land it after a green dispatched run. Trying the second before a
release takes a step that downloads the same way outside a tag, which `ci.yml`
does not have.
