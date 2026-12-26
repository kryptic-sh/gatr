# Three requests from the sessions

2026-12-26

Raised by the agent sessions that use `gatr` while job sizes were planned, and
left for later. None is designed.

- **A group whose jobs run one at a time,** for steps that share a build
  directory: they only wait for each other's lock while each holds a place.
- **Pausing a session's own queue,** so that its waiting jobs let others go
  first.
- **`gatr stop ID`** for one's own job: stopping the script around a `gatr job`
  can leave the job running.
