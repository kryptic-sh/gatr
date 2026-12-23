# A measurement without a ticket resets an older one's drain clock

2026-12-12

A measurement whose queue ticket could not be written does not see an older one
as ahead of it, so it takes `gate` exclusive on each poll, and each such look
reads to the older one as waiting on another measurement, which resets the older
one's `--drain` clock. It only follows a logged failure to write `queue/`.

By design, a chain of measurements behind a job that cannot start waits about
one `--drain` each; this is the case where the older one's bound can keep
moving.
