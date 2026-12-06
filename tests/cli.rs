//! Runs the built `gatr` binary to check what its parsing returns to a caller:
//! exit statuses, help, version, completions and the man page.

use std::path::Path;
use std::process::{Command, Output};

use gatr::exit;

/// Run `gatr` with `args`, with `HOME`, `USERPROFILE`, `XDG_CACHE_HOME`,
/// `LOCALAPPDATA` and `GATR_DIR` pointed into `home`.
fn gatr(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_gatr"))
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("LOCALAPPDATA", home.join("local"))
        .env("GATR_DIR", home.join("gatr"))
        .output()
        .unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn version_flag_prints_package_version() {
    let home = tempfile::tempdir().unwrap();
    let out = gatr(home.path(), &["--version"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(stdout.trim(), format!("gatr {}", env!("CARGO_PKG_VERSION")));
}

#[test]
fn help_lists_every_subcommand() {
    let home = tempfile::tempdir().unwrap();
    let out = gatr(home.path(), &["--help"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    let stdout = String::from_utf8(out.stdout).unwrap();
    for sub in [
        "job",
        "perf",
        "perf-acquire",
        "perf-extend",
        "perf-release",
        "status",
        "clean",
        "mode",
    ] {
        assert!(
            stdout.lines().any(|l| l.trim_start().starts_with(sub)),
            "--help does not list {sub}:\n{stdout}"
        );
    }
}

#[test]
fn no_arguments_is_a_usage_error() {
    let home = tempfile::tempdir().unwrap();
    let out = gatr(home.path(), &[]);
    assert_eq!(out.status.code(), Some(i32::from(exit::USAGE)));
    assert!(stderr(&out).contains("Usage:"), "stderr: {}", stderr(&out));
}

#[test]
fn usage_errors_exit_with_usage_status() {
    let home = tempfile::tempdir().unwrap();
    for args in [
        &["--bogus"][..],
        &["job", "--bogus", "true"],
        &["job", "--expires", "5", "true"],
        &["job"],
        &["perf", "--expires", "1.5", "true"],
        &["perf-acquire", "--drain", "-1"],
        &["perf-extend"],
        &["mode", "turbo"],
        &["--man", "status"],
    ] {
        let out = gatr(home.path(), args);
        assert_eq!(
            out.status.code(),
            Some(i32::from(exit::USAGE)),
            "{args:?}: stderr: {}",
            stderr(&out)
        );
        assert!(out.stdout.is_empty(), "{args:?} wrote to stdout");
    }
}

#[test]
fn unimplemented_subcommands_say_so_and_exit_with_usage_status() {
    let home = tempfile::tempdir().unwrap();
    for (sub, args) in [
        ("job", &["job", "cargo", "test", "--release"][..]),
        ("perf", &["perf", "--drain", "5", "--", "true"]),
        ("perf-acquire", &["perf-acquire", "--what", "bench"]),
        ("perf-extend", &["perf-extend", "id", "--expires", "10"]),
        ("perf-release", &["perf-release", "id"]),
        ("status", &["status"]),
        ("clean", &["clean"]),
        ("mode", &["mode", "gaming"]),
    ] {
        let out = gatr(home.path(), args);
        assert_eq!(
            out.status.code(),
            Some(i32::from(exit::USAGE)),
            "{args:?}: stderr: {}",
            stderr(&out)
        );
        assert_eq!(
            stderr(&out).trim(),
            format!("gatr: {sub} is not implemented in this build")
        );
    }
}

#[test]
fn completions_and_man_page_are_written_to_stdout() {
    let home = tempfile::tempdir().unwrap();
    for shell in ["bash", "zsh", "fish", "powershell", "elvish", "nushell"] {
        let out = gatr(home.path(), &["--completions", shell]);
        assert!(out.status.success(), "{shell}: stderr: {}", stderr(&out));
        assert!(!out.stdout.is_empty(), "{shell}: empty completions");
    }
    let out = gatr(home.path(), &["--man"]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert!(
        String::from_utf8(out.stdout)
            .unwrap()
            .contains(".TH gatr 1")
    );
}
