# A job object is not seen from another Windows session

2026-12-07

Job objects are named `Local\gatr-job-<id>`, which is per Windows session. From
another session (an RDP login, an SSH session, the console):

- once the job's `gatr` has died, a measurement or `status` takes the job for
  ended while its command still runs;
- while it lives, `gatr mode low-compute` does not limit the job (`follow_job`
  logs that the job object cannot be found), and rebalancing skips it silently.

`Local\` was kept because `Global\` would need `SeCreateGlobalPrivilege`.
Microsoft's "Kernel object namespaces" page limits that privilege check to
creating file-mapping and symbolic link objects, and lists job objects among
those that take `Global\`, so the reason does not hold. A job's processes all
run in one session, so a `Global\` name fits a per-job object. Not tried on
Windows.

Fix: confirm an unprivileged process can create a `Global\` job object, then use
it. `outlives_lock` and `member_of_job` build the name from the job's id
(`job_object_name`), while `follow_job`, `rebalance_job` and `widen_job` use the
recorded `Owner::job_object`, so the first two must still find the `Local\`
objects of an older version's jobs. The object has its creator's default
security descriptor, so a job started elevated may refuse an unelevated `gatr`.
