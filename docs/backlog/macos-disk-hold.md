# Decide whether a busy disk may hold jobs on macOS

2026-12-27

With `gatr limit disk on`, a job waits while both the mean time of a request and
the number in flight are high
([when a disk is busy](../busy-disk.md#when-a-disk-is-busy)). macOS gives the
time but not the number ([why](../platforms.md#the-disk-on-macos)), so by this
rule no disk is ever busy there, and no job waits.

The options:

- **Leave macOS out.** Nothing to build, and no job is held by mistake. But
  `gatr limit disk on` does nothing there, and `gatr perf` never warns that a
  busy disk may spoil the numbers.
- **A rule by the time alone,** for macOS. Both would work there. But the time
  is also high on a disk that keeps up, with large requests say, so jobs would
  wait up to 5 minutes and 30 seconds for nothing. It needs a threshold of its
  own, measured on a Mac.
- **The time alone, for the warning of `gatr perf` only.** A false one costs
  nobody any time, but makes the warning worth less. It needs that threshold
  too.

Recommendation: leave macOS out. The hold has shown no gain on Linux either
([why it is off by default](../design.md#why-the-hold-is-off-by-default)). The
other two options wait for [the check on a real Mac](macos-unchecked.md), as it
is not known yet whether its own SSD counts the time at all.
