#!/usr/bin/env bash
# Reads a pull request's changed paths, one per line, on stdin and prints the
# CI job groups they need, as GitHub step outputs:
#   rust=true  formatting, lints, unused dependencies and tests
#   deps=true  the dependency audits (cargo-deny, cargo-audit)
# A path no rule names selects the rust group so a new file type runs checks
# rather than slipping through untested.
set -euo pipefail

rust=false
deps=false
while IFS= read -r path || [ -n "$path" ]; do
  [ -n "$path" ] || continue
  case "$path" in
    docs/* | CHANGELOG.md | README.md | LICENSE) ;;
    .github/* | scripts/ci-changes.sh | \
      Cargo.lock | Cargo.toml | deny.toml | clippy.toml | \
      rust-toolchain | rust-toolchain.toml)
      rust=true
      deps=true
      ;;
    *) rust=true ;;
  esac
done

echo "rust=$rust"
echo "deps=$deps"
