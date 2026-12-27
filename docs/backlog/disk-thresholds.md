# Measure when a disk is busy

2026-12-27

`gatr` calls a disk busy when both the mean time of a request and the mean
number in flight are over a threshold: `SOLID_STATE_THRESHOLD` and
`SPINNING_THRESHOLD` in `src/disk.rs`, which says "First guesses, not measured".
They decide what a measurement and `gatr status` call busy and, with
`gatr limit disk on`, which jobs wait. Too low, they hold builds back on a disk
that keeps up; too high, they never fire. `LOW_PRESSURE_PERCENT`, under which no
disk is busy for a job, has no measurement behind it either.

What it would take, on Linux first, once on an SSD and once on a spinning disk
(for which no machine is known yet):

- Raise the load in steps: one cold build, then two and so on, until one more no
  longer raises the throughput of the disk. Repeat each step, and do the same
  with plain writes and with plain reads, as builds mix both.
- Throughout each step, sample what `gatr status --json` says of the disk
  (`latency_ms`, `requests_in_flight`). One call is one pair of looks,
  `LOOKS_APART` from each other, and noisy, while a job is held by the mean of
  its looks over `WINDOW`: so compare means over `WINDOW`, not single calls.
  Record beside them `some avg10` in `/proc/pressure/io`, the throughput from
  `/proc/diskstats`, and how long the builds take.
- The thresholds belong between the last step in which one more build still
  helped and the first in which it did not. If the figures of the two overlap, a
  fixed latency cannot tell them apart: record that in
  [Design](../design.md#a-busy-disk).
- Run it as one measurement, with the builds under a state directory of their
  own, as
  [the measurement of the hold](../design.md#why-the-hold-is-off-by-default)
  did.

That section has one reading of a loaded NVMe SSD, and
[the one on a busy disk](../design.md#a-busy-disk) has three more: too few to
set a threshold. Whether the hold helps at all is
[a separate check](unchecked-behaviour.md). Windows goes by the same thresholds,
with no pressure to overrule them: what to look at there is in
[its own item](windows-unchecked.md#the-load-of-a-disk).
