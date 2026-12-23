# `gatr mode normal` leaves macOS jobs in the background band

2026-12-07

`limit::follow_job` changes nothing on macOS when low compute mode goes off: a
process may have put itself in the background band, and nothing records which
processes `gatr` put there, so running jobs stay on efficiency cores with
throttled I/O until they end.

Recording it (per process, with its start time) would let `normal` lift the band
from those `gatr` put there.
