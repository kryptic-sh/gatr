#!/usr/bin/env python3
"""Compare the load of a disk that gatr shows on macOS with two other figures.

    GATR_DIR=DIR python3 scripts/macos-disk-load.py GATR

While it writes to a file without a name in the working directory, for some
seconds, it asks `GATR status` for the mean time of a request again and again,
and compares that with

- the counters that `ioreg` shows for the driver above the directory's volume,
  which tells whether gatr reads the right ones and converts them right, and
- the time that the writes took by the clock of this program, which tells
  whether the counters are in nanoseconds at all.

It exits with 1 if they do not agree, and with 0 if they do or if there is
nothing to compare, as the driver does not count: then it says NOT CHECKED, and
gatr has to say that the load is not measured. GATR_DIR has to be a state
directory of its own, so that the real one is left alone.
"""

import fcntl
import json
import mmap
import os
import plistlib
import subprocess
import sys
import tempfile
import threading
import time

# How far apart two of the figures may be. They are means over different
# requests, so they never agree exactly. Mach's ticks, taken for nanoseconds, are
# off by 125/3 = 41.7 on Apple Silicon, and any other unit by 1000 or more.
MAX_FACTOR = 20

GATR_LOOKS = 20

# Whole pages, so that the writes go past the cache, and few enough in all.
WRITE_BYTES = 64 * 1024
FILE_BYTES = 64 * 1024 * 1024
PAUSE_SECS = 0.001
# The load ends by itself after this, should the rest hang.
LONGEST_LOAD_SECS = 40

DRIVER = "IOBlockStorageDriver"

CLOCK = "the clock of the writes"


def output(*args):
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, timeout=30).stdout


class Load(threading.Thread):
    """Writes one block after the other, each past the cache and timed."""

    def __init__(self, file):
        super().__init__(daemon=True)
        self.file = file
        self.stop = threading.Event()
        self.took_secs = []
        self.error = None

    def run(self):
        try:
            fcntl.fcntl(self.file, fcntl.F_NOCACHE, 1)
            block = mmap.mmap(-1, WRITE_BYTES)
            block.write(os.urandom(WRITE_BYTES))
            end = time.monotonic() + LONGEST_LOAD_SECS
            offset = 0
            while not self.stop.wait(PAUSE_SECS) and time.monotonic() < end:
                start = time.monotonic()
                os.pwrite(self.file.fileno(), block, offset)
                self.took_secs.append(time.monotonic() - start)
                offset = (offset + WRITE_BYTES) % FILE_BYTES
        except OSError as error:
            self.error = error


def names(entry):
    """The BSD names of a registry entry and all below it."""
    if "BSD Name" in entry:
        yield entry["BSD Name"]
    for child in entry.get("IORegistryEntryChildren", []):
        yield from names(child)


def driver_counters(device):
    """What the only driver above `device` has counted, as reads, writes and the
    nanoseconds of each; or None and why not."""
    listed = output("ioreg", "-a", "-l", "-r", "-w0", "-c", DRIVER)
    drivers = plistlib.loads(listed) if listed.strip() else []
    above = [driver for driver in drivers if device in names(driver)]
    if len(above) != 1:
        return None, f"{len(above)} of {len(drivers)} drivers are above {device}"
    counted = above[0].get("Statistics", {})
    print(f"ioreg: {above[0].get('IORegistryEntryName')}: {counted}")
    keys = ["Operations (Read)", "Operations (Write)", "Total Time (Read)", "Total Time (Write)"]
    if any(key not in counted for key in keys):
        return None, "its driver has no such counters"
    reads, writes, read_ns, write_ns = (counted[key] for key in keys)
    if reads + writes == 0:
        return None, "its driver has counted no request"
    if (reads and not read_ns) or (writes and not write_ns):
        return None, "its driver counts requests, but not their time"
    return (reads + writes, read_ns + write_ns), None


def gatr_latencies_ms(gatr):
    """The mean time of a request that each look of gatr shows, if it shows one."""
    for _ in range(GATR_LOOKS):
        yield json.loads(output(gatr, "status", "--json"))["disk"]["latency_ms"]


def mean(figures):
    return sum(figures) / len(figures)


def times_as_long(name, ms, driver_ms):
    print(f"mean time of a request, by {name}: {ms:.4f} ms, {ms / driver_ms:.2f} times that")
    return ms / driver_ms


def in_range(times):
    return 1 / MAX_FACTOR < times < MAX_FACTOR


def verdict(gatr_ms, before, after, why_not, writes_ms):
    """Whether what gatr showed is right, and what to say of it."""
    shown = [ms for ms in gatr_ms if ms is not None]
    if before is None or after is None:
        if shown:
            return False, f"gatr shows a load, though {why_not}"
        return True, f"NOT CHECKED, and gatr does not measure it either: {why_not}"
    requests, spent_ns = (now - then for now, then in zip(after, before))
    if requests <= 0 or spent_ns <= 0:
        return False, f"under load the driver counted {requests} requests of {spent_ns} ns"
    if len(shown) < len(gatr_ms) / 2:
        return False, f"gatr showed a time in only {len(shown)} of {len(gatr_ms)} looks"
    driver_ms = spent_ns / requests / 1e6
    print(f"mean time of a request, by ioreg: {driver_ms:.4f} ms, of {requests}")
    gatr_times = times_as_long("gatr", mean(shown), driver_ms)
    clock_times = times_as_long(CLOCK, mean(writes_ms), driver_ms)
    if not in_range(gatr_times):
        return False, f"gatr is not within a factor of {MAX_FACTOR} of ioreg: is its unit wrong?"
    if clock_times <= 1 / MAX_FACTOR:
        return False, (
            f"{CLOCK} alone shows less than a {MAX_FACTOR}th of the driver's time: the writes may "
            "have been cached, or the counters are not in nanoseconds"
        )
    if not in_range(clock_times):
        return False, (
            f"{CLOCK} alone shows more than {MAX_FACTOR} times the driver's time: the counters "
            "may not be in nanoseconds, or the writes waited elsewhere than at the disk"
        )
    return True, f"CHECKED: all are within a factor of {MAX_FACTOR}"


def main():
    if len(sys.argv) != 2 or not os.environ.get("GATR_DIR"):
        sys.exit(__doc__)
    gatr = os.path.abspath(sys.argv[1])
    device = output("df", "-P", ".").decode().splitlines()[1].split()[0]
    print(f"device: {device}")
    with tempfile.TemporaryFile(dir=".") as file:
        load = Load(file)
        load.start()
        # Whatever fails here, the file may be closed only once nobody writes to it.
        try:
            time.sleep(0.5)
            name = device.removeprefix("/dev/")
            before, why_not = driver_counters(name)
            writes_before = len(load.took_secs)
            gatr_ms = list(gatr_latencies_ms(gatr))
            status = output(gatr, "status").decode()
            writes_after = len(load.took_secs)
            after, why_not_after = driver_counters(name)
            running = load.is_alive()
        finally:
            load.stop.set()
            load.join()
    print("\n".join(line for line in status.splitlines() if line.startswith("disk: ")))
    print(f"gatr's looks, in ms: {gatr_ms}")
    writes_ms = [secs * 1000 for secs in load.took_secs[writes_before:writes_after]]
    if load.error:
        sys.exit(f"the load failed: {load.error}")
    if not running:
        sys.exit(
            f"the load ran out of time: it ends after {LONGEST_LOAD_SECS} s, before the looks did"
        )
    if not writes_ms:
        sys.exit("no write finished during gatr's looks")
    fine, says = verdict(gatr_ms, before, after, why_not or why_not_after, writes_ms)
    if os.environ.get("GITHUB_ACTIONS"):
        kind = "error" if not fine else "warning" if "NOT CHECKED" in says else "notice"
        print(f"::{kind} title=The load of a disk on macOS::{says}")
    else:
        print(says)
    sys.exit(not fine)


if __name__ == "__main__":
    main()
