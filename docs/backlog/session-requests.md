# Requests from the sessions

2026-12-26

Raised by the agent sessions that use `gatr`, and left for later. None is
designed.

- **A group whose jobs run one at a time,** for steps that share a build
  directory: they only wait for each other's lock while each holds a place.
- **Pausing a session's own queue,** so that its waiting jobs let others go
  first.
- **`gatr stop ID`** for one's own job: stopping the script around a `gatr job`
  can leave the job running.
- **Draining the machine for an upgrade of `gatr`,** as a drain mode or a
  `gatr pause`. Raised on 2026-12-27, after an upgrade to v0.3.0:
  `gatr perf --drain 60` stood in for it, gave up on a GPU job that ran for over
  an hour, and the queued jobs started at once. It would hold new jobs back
  until the upgrade is done, however long the running ones take.
