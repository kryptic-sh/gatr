#!/usr/bin/env bash
# Smoke-tests a built gatr binary: usage, completions and man pages, then a job
# and a measurement round trip. Usage: scripts/smoke.sh PATH/TO/gatr[.exe]
# The round trip runs in a state directory of its own, never ~/.cache/gatr.
set -euo pipefail

if [ "$#" -ne 1 ]; then
  echo "usage: $0 PATH/TO/gatr" >&2
  exit 2
fi
case "$(basename "$1")" in
  gatr | gatr.exe) ;;
  *)
    echo "$0: the binary must be named gatr or gatr.exe: $1" >&2
    exit 2
    ;;
esac
# A missing binary would let PATH fall through to an installed gatr.
if [ ! -f "$1" ] && [ ! -f "$1.exe" ]; then
  echo "$0: no such binary: $1" >&2
  exit 2
fi
# gatr runs `gatr status` as a job's command, which it finds on PATH.
dir="$(cd "$(dirname "$1")" && pwd)"
PATH="$dir:$PATH"
case "$(command -v gatr)" in
  "$dir"/*) ;;
  *)
    echo "$0: gatr resolves to $(command -v gatr), not to $dir" >&2
    exit 2
    ;;
esac

GATR_DIR=$(mktemp -d)
if command -v cygpath > /dev/null; then GATR_DIR=$(cygpath -m "$GATR_DIR"); fi
export GATR_DIR

gatr --version
gatr --help > /dev/null
for s in bash zsh fish powershell elvish nushell; do
  gatr --completions "$s" > /dev/null
done
gatr --man > /dev/null
man_dir=$(mktemp -d)
gatr --man-dir "$man_dir"
test -s "$man_dir/gatr.1"
test -s "$man_dir/gatr-limit-medium.1"
# A job is registered while its command runs and gone once it exits; a
# measurement holds the lock while its command runs.
gatr job --what smoke -- gatr status | grep -Fx 'jobs: 1 running, 0 stale'
gatr perf --what smoke -- gatr status | grep -F 'perf: held by '
gatr status | grep -Fx 'perf: free'
gatr status | grep -Fx 'jobs: 0 running, 0 stale'
echo "smoke: $1 passed"
