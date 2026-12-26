# Lower the GPU priority of jobs during a game

2026-12-26

Low compute mode refuses new GPU jobs, but one that runs already goes on at full
speed and competes with a game for the card. Left out of the GPU lock, as it
needs research first:

- **Windows:** whether `D3DKMTSetProcessSchedulingPriorityClass` works on a
  job's processes without Administrator rights.
- **Linux:** whether the priorities of the DRM scheduler can be set from outside
  the process that uses the card.

Then build it, or record it in [Design](../design.md#graphics-cards) as
declined.
