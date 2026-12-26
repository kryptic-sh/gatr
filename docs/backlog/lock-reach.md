# The lock does not reach every process on a machine

2026-12-07

**One lock per home, not per machine,** as with `agent-lock`: WSL, containers
with a home of their own and other users each have separate locks, so a
measurement in one does not hold back jobs in another. A container that
bind-mounts the same home does share the lock, as kernel locks do not depend on
pid namespaces.

**A state directory on a network filesystem is warned about, not refused,**
though its locks are [not dependable](../locking.md#network-filesystems). A FUSE
mount that locks locally works on one machine, and refusing would stop every
agent on a machine whose home is mounted. Unixes other than Linux and macOS do
not check (`sys::network_fs`).

Nobody has accepted either as a limit.

Options, one choice for each:

- One lock per home: keep it, or default to a state directory every user of the
  machine can write, which lets any of them hold up the others and still does
  not reach into a VM.
- Network state directory: keep warning, or refuse to run there.

Recommendation: keep both and record them in [Design](../design.md): heavy work
in WSL or a container can be started under the host's `gatr`, and `GATR_DIR`
points a networked home at a local directory. A recommendation, not an answer.
