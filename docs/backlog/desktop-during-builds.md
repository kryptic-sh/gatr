# Small writes take seconds while several builds run

2026-12-27

While five builds ran, a write of 4 KiB with `fsync` took 0.3 to 0.6 s in the
median and 2 to 3 s at the 95th percentile, 5 s at worst
([the measurement](../design.md#why-the-hold-is-off-by-default)). A desktop
feels that: a browser or an editor that syncs a file waits as long. The hold on
a busy disk, `gatr limit disk on`, changed nothing, as it held no job.

[Design](../design.md#a-busy-disk) declined an I/O priority or a bandwidth limit
as a substitute for the hold. This reopens them for another aim, a usable
desktop, now that the hold has shown no gain.

Ideas, none of them tried:

- **A lower I/O priority.** The kernel's documentation names BFQ and
  `mq-deadline` as the schedulers that honour one, so not `none`, usual on NVMe,
  and ioprio_set(2) says that it does not apply to writes made later from dirty
  memory, which builds mostly make. A process may lower its own without `root`.
  Some of it is there already: low compute mode sets the lowest best-effort
  priority (`IOPRIO_BE_LOWEST` in `src/sys/linux.rs`), and by the same page an
  unset one follows the niceness, so that of medium and large jobs should
  already be lower. What either does for a desktop is not measured.
- **An I/O weight** (`io.weight` of a cgroup). It may work without a scheduler,
  through blk-iocost, once `root` has turned that on, and it may count for
  writes from dirty memory too: both unverified. It needs a controller that
  systemd does not hand to users everywhere.
- **Smaller write-back limits** (`vm.dirty_bytes`, `vm.dirty_background_bytes`),
  so that less is written at once. That needs root and is for the whole machine,
  so `gatr` could only advise it.
- **Fewer places** for medium and large jobs while the disk is busy, instead of
  a hold that ends by time.
- **Holding by the dirty memory** (`Dirty` and `Writeback` in `/proc/meminfo`)
  rather than by the load of the disk, as it may rise before the disk is busy.

To do: repeat the measurement with one idea at a time, with the probe's times as
the figure to improve and the builds' as the price, then build it or record it
in [Design](../design.md#a-busy-disk) as declined.
