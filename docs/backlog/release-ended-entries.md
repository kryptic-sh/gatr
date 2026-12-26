# Release the fix for the entries that stay behind

2026-12-26

In v0.3.0, as in v0.2.0, a job that ends while another `gatr` looks at it can
leave its entry in the state directory. It holds nobody up, but the `stale`
count of `gatr status` grows: it was 80 on a busy machine after one day of
0.2.0.

The fix is on `main`, unreleased: "remove the entry of every job that ends". It
has unit tests and stress runs on Linux; on macOS and Windows only CI has run
it. The owner decides when v0.3.1 goes out. Until then `gatr clean` removes the
entries.
