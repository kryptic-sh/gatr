# One import per line

2026-12-26

The owner wants every Rust repository of the organisation to have one import per
line, so that diffs are smaller. gatr was left out until v0.3.0 was released.

- In one push, two commits. First, a tracked alias in `.cargo/config.toml`,
  `fmtv = "fmt --all -- --config imports_layout=Vertical"`, with CI's format
  steps, the scripts and the commands in `AGENTS.md` changed to `cargo fmtv` and
  `cargo fmtv --check`. Then the reformat alone, with its hash in
  `.git-blame-ignore-revs`.
- The option is unstable (rust-lang/rustfmt#3361): stable takes it on the
  command line and ignores it in `rustfmt.toml`, so a plain `cargo fmt` undoes
  it.
- CI passes `fmt-alias: fmtv` to `rust-checks`, which has it from v0.11.0 of
  kryptic-sh/actions (`b4fe760810d1fc982e8ca6da192e37d725064587`).
- The organisation's rules in `AGENTS.md` are updated with it, from
  kryptic-sh/template `1d0aff6`.
- `.cargo` and `.git-blame-ignore-revs` go in the crate's `exclude` list.
- It touches most files: do it while no other branch is open.
