# The disk line of `gatr status` does not name its directory

2026-12-28

`gatr status` shows the disk of the directory it runs in (`disk_view`,
`disk_line`), but neither the text nor `--json` says so. A session on another PC
took the figures of a tmpfs (`load not measured, 7.4 GiB free`) for a bug, as
`--json` had shown those of the main disk. Most likely the two calls ran in
different directories, which is not confirmed: on one Linux PC with v0.4.0 both
forms agreed in a directory on the disk and in `/tmp`, and `TMPDIR` changed
neither.

Possible fix: name the directory in the line, or the filesystem it is on, and
add it to `disk` in `--json`. A path can be long and must go through the same
escaping as the others that `status` prints.
