# 12 — Priorities, with ageing

## Why

Some work is more urgent than background sweeps: the session whose result the
user is waiting on. Arrival order cannot express that.

## What to build

- `gatr job --priority high|normal|low` and the same on `perf` / `perf-acquire`.
  Within the queue, higher priority goes first among waiters of the same kind;
  the rules between jobs and measurements (the module doc of `src/gate.rs`) are
  unchanged.
- **Ageing, so priorities cannot starve anything:** a waiter's effective
  priority rises one level for every fixed interval it has waited (a named
  constant), so a low-priority waiter eventually ranks as high. Prove the bound
  in a test: a low waiter starts within a computable number of holds.
- `status` shows each waiter's priority and effective priority.

Arrival order is simpler to reason about, so this phase goes after 07–11 and
only lands if the ageing bound is shown to hold.

## Tests

- High goes before normal before low among queued jobs and among measurements.
- Ageing: a low waiter overtakes a stream of later high waiters within the
  bound.

## Docs

README, CHANGELOG, global agent rules (when to use high).
