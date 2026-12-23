# The `.deb` declares the wrong glibc, and README an ARM `.apk`

2026-12-23

**The `.deb`.** Read from the published v0.2.0 packages:
`[package.metadata.deb]` sets no `depends`, so cargo-deb takes the list from the
build host. The amd64 package asks for `libc6 (>= 2.34)`, which apt refuses on
Debian 10 and 11 and Ubuntu 20.04, and the arm64 one declares nothing. The
binaries need 2.28. Set `depends = "libc6 (>= 2.28)"` in `Cargo.toml`, as tmxr
0.21.0 does, with a `Fixed` changelog entry, and read `Depends` in both packages
from the CI artifacts.

**The `.apk`.** README's archives paragraph under Install lists `.apk` beside
`aarch64`, but the `alpine` job builds x86_64 only: v0.2.0 has the one
`gatr-0.2.0-r0.apk`. Say so there, or build the ARM one.
