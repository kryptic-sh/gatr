# Installation

## Packages

**Homebrew** (macOS on Apple Silicon only):

```sh
brew install kryptic-sh/tap/gatr
```

**Scoop** (Windows, x86_64 and ARM):

```powershell
scoop bucket add kryptic-sh https://github.com/kryptic-sh/scoop-bucket
scoop install kryptic-sh/gatr
```

**Arch Linux** (AUR), with the helper you use:

```sh
paru -S gatr-bin
yay -S gatr-bin
```

**Cargo**, from source, with Rust 1.89 or later:

```sh
cargo install gatr
```

**Everything else** is on the
[releases page](https://github.com/kryptic-sh/gatr/releases):

| System               | Files                                             |
| -------------------- | ------------------------------------------------- |
| Debian, Ubuntu       | `.deb` for amd64 and arm64                        |
| Fedora and other RPM | `.rpm` for x86_64 and aarch64                     |
| Alpine               | `.apk` for x86_64                                 |
| Any Linux            | `.tar.gz` for x86_64 and aarch64, `gnu` or `musl` |
| macOS 11 and later   | `.tar.gz` for Apple Silicon                       |
| Windows              | `.zip` for x86_64 and aarch64                     |

The `gnu` archives need glibc 2.28 or later; the `musl` ones need no glibc.
Debian 11, Ubuntu 20.04 and older
[refuse the amd64 `.deb`](backlog/linux-packages.md): use a plain archive there.
On an Intel Mac, install with Cargo.

## Shell completions and man pages

The Homebrew, AUR, `.deb`, `.rpm` and `.apk` packages install both. After Scoop,
Cargo or a plain archive, make them with `gatr` itself:

```sh
gatr --completions fish > ~/.config/fish/completions/gatr.fish
gatr --man-dir ~/.local/share/man/man1
```

`--completions` takes `bash`, `zsh`, `fish`, `powershell`, `elvish` or
`nushell`. In PowerShell, add this line to your `$PROFILE`:

```powershell
gatr --completions powershell | Out-String | Invoke-Expression
```

`--man-dir` writes a page for `gatr` and one for each subcommand into a
directory that exists already; `gatr --man` prints the first one. Every release
also has all of them in `gatr-<version>-completions-man.tar.gz`.

## Upgrading

Upgrade every copy of `gatr` on a machine at the same time, and let the running
jobs finish first: two versions side by side may not agree on who goes next. The
[changelog](../CHANGELOG.md) says what each version needs, at the top of its
section or under "Breaking". Before 1.0, any release may change or remove an
option without keeping the old one.
