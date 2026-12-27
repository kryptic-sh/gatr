# Check the load of a disk on a real Mac

2026-12-27

`gatr status` and `gatr perf` show the mean time of a request on macOS, from the
counters of the disk's driver (`src/sys/macos/disk.rs`; what it assumes is in
[platforms](../platforms.md#the-disk-on-macos)). It was written without a Mac.
CI's macOS job compares it with `ioreg` and the clock, but its Macs are virtual
machines, and where their disk does not count it says `NOT CHECKED`.

On a Mac with Apple Silicon, in a checkout on its own SSD, built with
`cargo build`:

1. `cargo test --lib the_disk_under_this_crate -- --nocapture` prints a driver's
   id and what it counted. A `None`, or `not checked`, means that macOS did not
   tell that much.
2. `GATR_DIR=/tmp/gatr-disk-check python3 scripts/macos-disk-load.py target/debug/gatr`
   writes to the disk for some seconds, up to 64 MB a second, and ends in
   `CHECKED`. `NOT CHECKED` means that this SSD's driver does not count, and
   then `gatr status` has to say `load not measured`.
3. Elsewhere, where there is such a disk, `cd` to it and run `gatr status` there
   by its full path, while something writes to it:
   - an external disk: a time of a request, its own and not that of the internal
     one, or `load not measured` if its driver does not count;
   - a disk image: the same, by the driver of the image;
   - a Fusion Drive: `load not measured`, as there are two disks;
   - a network filesystem: `load not measured`, and no error;
   - `/`, which is mounted from a snapshot of the system volume: a time of a
     request, as in the home directory, since both are on the same disk.

Say what was seen, on which Mac and macOS, in
[platforms](../platforms.md#the-disk-on-macos).

Whether the load may then hold a job is
[a decision of its own](macos-disk-hold.md).
