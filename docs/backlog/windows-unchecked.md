# Check on a Windows machine what CI's tests do not

2026-12-07

CI's tests do not settle these on Windows:

- How quickly `status` lists a new job. `gatr job` registers its entry
  (`gate::enter_job`) before it spawns the command, so it should be at once; the
  global agent rules say it is unmeasured.
- The console control handler (`sys::windows::SignalGuard`): no test sends a
  Ctrl+C.
- Whether a harness that runs commands in a job object with `KILL_ON_JOB_CLOSE`
  kills the detached `perf-acquire` holder when its command ends.
- Whether a job object's `ActiveProcesses` can still count a process whose wait
  has returned, for longer than the moment an ending job looks again
  (`gate::look_until_ended`), which would leave ended entries behind.
- Whether two processes that remove an ended job's entry at once (the job itself
  and a measurement that drains) can log a `cannot remove`: the second may be
  refused while the file is being deleted.
- That a job object's name goes with its last handle while processes still run
  in it ([platforms](../platforms.md#windows)): no test starts a process that
  does not inherit the handle.
- That the lowest CPUs are whole cores ([platforms](../platforms.md#windows)),
  so that the desktop keeps one.
- A job on a machine where CPUs are set aside: CI's runners have too few, so
  there medium and large jobs always have every CPU.
- Whether the job object's priority class works without administrator rights, as
  it goes to Below normal or Idle and back up to Normal: CI's runners are
  elevated.
- Whether affinity and the Idle priority class are enough in low compute mode
  while gaming. If not, a CPU rate cap on the job object
  (`JobObjectCpuRateControlInformation`) is next.
- Whether the load of a disk is right, as below.

## The load of a disk

2026-12-27

`gatr status` shows it, but it holds no job back, even with
`gatr limit disk on`, until this has passed on a real machine. Nothing here has
been run yet. The code is in `src/sys/windows/disk.rs`, and what it assumes is
in [platforms](../platforms.md#the-disk-on-windows). CI's Windows job prints the
`disk` line of its runner. Runners are elevated, so a load measured there says
nothing about a standard user.

Use PowerShell, **not** as administrator, in a checkout on the disk to check,
built with `cargo build`. In **each** window that runs `gatr`, go to that
checkout and first set a state directory of its own:
`$env:GATR_DIR = "$env:TEMP\gatr-disk-check"`. Run the checkout's
`target\debug\gatr.exe`, as an installed `gatr` may be older.

1. **Which disk:** `Get-Partition -DriveLetter C | Get-Disk | Select Number`,
   with the letter of the checkout's drive, and
   `Get-PhysicalDisk | Select DeviceId, MediaType` give its number and whether
   it is an SSD. `cargo test --lib the_disk_under_this_crate -- --nocapture`
   prints a volume, the same number, `spinning Some(false)` for an SSD, and
   counters. A `None`, or `not checked`, means that Windows did not tell that
   much.
2. **Idle:** after `target\debug\gatr.exe limit disk on`,
   `target\debug\gatr.exe status` shows `no requests`, or a small time with
   about 0 in flight, and `only shown`. Do not check the unit here: the counters
   are whole milliseconds, so with few requests the time can be off by up to
   about 1 ms.
3. **Under load:** in a second window, as administrator, keep the disk busy,
   with the letter of the checkout's drive:
   `1..20 | % { winsat disk -seq -write -drive c }`, stopped with Ctrl+C at the
   end. One run may end early, hence the loop. Meanwhile run this in the first
   window, with the disk's number for `0*`:

   ```powershell
   Get-Counter -SampleInterval 1 -MaxSamples 20 -Counter `
     '\PhysicalDisk(0*)\Avg. Disk sec/Transfer', `
     '\PhysicalDisk(0*)\Current Disk Queue Length'
   ```

   and in a third one
   `1..20 | % { target\debug\gatr.exe status | Select-String '^disk:'; sleep 1 }`.
   Compare the means of the twenty, since single looks vary: `ms a request` with
   1000 times the first counter, and `in flight` with the second. Task Manager's
   "Average response time" for the disk (Performance) should be near the first
   too. A factor of 10 or 1000 between the times is a wrong unit. On a localized
   Windows the counters have other names.

4. **Its thresholds:** note both figures when the machine feels slow and when it
   does not, beside [the thresholds](../busy-disk.md#when-a-disk-is-busy).
5. **Other drives,** where there are any, with the full path of the checkout's
   `gatr.exe`: on `subst X: C:\some\dir`, in a folder that a volume is mounted
   in, and on a Dev Drive, a load as on the disk that holds it (for a Dev Drive
   in a file, its own). On a network drive, a RAM disk and a spanned volume,
   `load not measured` and no error.

Say what was seen, on which Windows, in
[platforms](../platforms.md#the-disk-on-windows). If the figures agree, delete
`COUNTERS_MAY_HOLD` in `src/disk.rs`, what asks for it, and what the docs say of
"only shown".
