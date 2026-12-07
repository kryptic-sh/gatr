#!/usr/bin/env bash
# Times gatr's calls with hyperfine, against the bash agent-lock where it is
# installed: `job -- true`, `status` with 0 and with 50 registered jobs, and
# `perf -- true` with no jobs. Each scenario runs twice, the tools in turn
# swapped (gatr first, then agent-lock first), so drift lands on both.
#
# Build first (`cargo build --release`), then run it under the perf lock:
#   agent-lock perf --what "gatr benchmarks" --expires 30 -- ./scripts/bench.sh
#
# Both tools get a state directory of their own under a new directory in
# ~/.cache, so the machine's real lock is never touched; the markdown tables
# (one per scenario and round) go there too. Its path is printed at the end:
# delete it once the tables are read. GATR_BIN picks the gatr binary
# (target/release/gatr by default).
set -euo pipefail

here=$(cd "$(dirname "$0")/.." && pwd)
gatr=${GATR_BIN:-$here/target/release/gatr}
[ -x "$gatr" ] || {
    echo "bench: no gatr binary at $gatr; run cargo build --release first" >&2
    exit 2
}
command -v hyperfine >/dev/null || {
    echo "bench: hyperfine is not installed" >&2
    exit 2
}
agent_lock=$(command -v agent-lock || true)
jobs_count=50

mkdir -p "$HOME/.cache"
work=$(mktemp -d "$HOME/.cache/gatr-bench-XXXXXX")
out=$work/tables
mkdir "$out"

# Run inside a measurement: neither tool may take these calls for nested ones,
# and neither may see the real lock.
unset GATR_JOB_ID GATR_JOB_FD GATR_PERF_ID AGENT_LOCK_PERF_ID
export GATR_DIR=$work/gatr AGENT_LOCK_DIR=$work/agent-lock

# The background jobs this script started, by pid. Job control is on while
# they start, so each runs in a process group of its own, whose id is its pid:
# stopping a job signals that group, the job and everything it started.
started=()
stop_jobs() {
    local pid
    for pid in "${started[@]}"; do
        kill -- "-$pid" 2>/dev/null || true
    done
    for pid in "${started[@]}"; do
        wait "$pid" 2>/dev/null || true
    done
    started=()
}
trap stop_jobs EXIT

# Start $jobs_count `TOOL job -- sleep` in the background and wait until every
# one is registered.
start_jobs() {
    local tool=$1 i
    set -m
    for ((i = 0; i < jobs_count; i++)); do
        "$tool" job --what "bench sleeper $i" -- sleep 3600 </dev/null >/dev/null 2>&1 &
        started+=("$!")
    done
    set +m
    for ((i = 0; i < 600; i++)); do
        if "$tool" status 2>/dev/null | grep -q "^jobs: $jobs_count running"; then
            return 0
        fi
        sleep 0.1
    done
    echo "bench: $tool did not register $jobs_count jobs" >&2
    exit 2
}

# `word` quoted for hyperfine, which splits a command into words as a POSIX
# shell would (it runs it without one, `-N`): in single quotes, each single
# quote written as '\''.
quote() {
    printf "'%s'" "${1//\'/\'\\\'\'}"
}

# hyperfine over one scenario: ARGS for both tools, in both orders. Each
# command is named `TOOL ARGS`, so the tables carry no paths. ARGS are plain
# words; the tools' paths are quoted.
scenario() {
    local name=$1
    shift
    local gatr_run=(-n "gatr $*" "$(quote "$gatr") $*")
    local al_run=(-n "agent-lock $*" "$(quote "$agent_lock") $*")
    local round
    for round in 1 2; do
        local cmds=("${gatr_run[@]}")
        if [ -n "$agent_lock" ]; then
            if [ "$round" = 1 ]; then
                cmds=("${gatr_run[@]}" "${al_run[@]}")
            else
                cmds=("${al_run[@]}" "${gatr_run[@]}")
            fi
        elif [ "$round" = 2 ]; then
            break
        fi
        echo "== $name, round $round"
        hyperfine -N --warmup 3 --min-runs 20 \
            --export-markdown "$out/$name-$round.md" "${cmds[@]}"
    done
}

echo "machine: $(sed -n 's/^model name[[:space:]]*: //p' /proc/cpuinfo 2>/dev/null | head -n 1)"
echo "os: $(uname -srm)"
echo "load: $(cut -d' ' -f1-3 /proc/loadavg 2>/dev/null || uptime)"
echo "date: $(date -u +%Y-%m-%dT%H:%M:%SZ)"
"$gatr" --version
[ -n "$agent_lock" ] || echo "agent-lock not found: gatr alone"

scenario job-true job -- true
scenario status-0 status
scenario perf-true perf -- true
start_jobs "$gatr"
[ -z "$agent_lock" ] || start_jobs "$agent_lock"
scenario status-50 status
stop_jobs

echo "load after: $(cut -d' ' -f1-3 /proc/loadavg 2>/dev/null || uptime)"
echo "tables: $out (delete $work once read)"
