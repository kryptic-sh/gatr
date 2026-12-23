# 09 — A GPU lock

## Why

"No GPU work in low compute mode" is an honour rule: nothing enforces it. In
normal mode two GPU jobs (model runs, shader builds, GPU tests) can collide too,
running the card out of VRAM or timing each other.

## What to build

- `gatr job --gpu` marks a job as GPU work. GPU jobs take an exclusive GPU lock
  (`gpu` in the state directory, a kernel lock as the rest), so one runs at a
  time; others wait in phase 07's queue, in arrival order, and `status` shows
  the GPU holder and waiters.
- **Low compute mode refuses GPU jobs** with `exit::LOW_COMPUTE`, and a GPU job
  still waiting gives up when the mode comes on, as a measurement does. A
  running GPU job is not killed; `status` names it while the mode is on.
- A measurement drains GPU jobs like any other job (it already does: they are
  jobs).
- Decide during the phase whether one lock per machine is enough, or one per
  device (`--gpu 0`); start with one per machine and record the decision.
- The refusal is what has to limit GPU work: CPU affinity, priority and
  parallelism caps leave compute shaders, CUDA and Vulkan benches free to
  compete with a game.
- A GPU scheduling priority during a game stays out of scope. Windows
  `D3DKMTSetProcessSchedulingPriorityClass` and Linux's DRM scheduler priorities
  need research first: when the phase closes, record it in the backlog, or as
  declined.

## Tests

- Two `--gpu` jobs never run at once; the second starts when the first ends.
- Low compute mode refuses a GPU job and makes a waiting one give up.
- `status` and `--json` show the GPU holder and queue.

## Docs

README, CHANGELOG, and the global agent rules (GPU work runs under
`gatr job --gpu`; low compute mode refuses it).
