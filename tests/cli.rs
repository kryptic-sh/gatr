//! Runs the built `gatr` binary to check what its parsing returns to a caller:
//! exit statuses, help, version, completions and the man pages.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Output};

use clap::CommandFactory;
use gatr::cli::Cli;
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
        "priority",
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
        &["job", "--size", "huge", "true"],
        &["limit", "medium", "0"],
        &["--man", "status"],
        &["--man-dir", "unused", "status"],
        &["--man-dir", "unused", "--man"],
        &["--man-dir", "unused", "--completions", "bash"],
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
fn what_0_2_0_took_is_refused_with_its_replacement() {
    let home = tempfile::tempdir().unwrap();
    for (args, replacement) in [
        (&["job", "--slots", "2", "true"][..], "--size"),
        (&["limit", "jobs", "4"], "gatr limit medium"),
    ] {
        let out = gatr(home.path(), args);
        assert_eq!(out.status.code(), Some(i32::from(exit::USAGE)), "{args:?}");
        let said = stderr(&out);
        assert!(said.contains(replacement), "{args:?}: {said}");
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

/// The pages `--man-dir` owes: one for `cmd` and one for each visible
/// subcommand under it, each named after the path to its command.
fn man_page_names(cmd: &clap::Command, name: &str, names: &mut BTreeSet<String>) {
    names.insert(format!("{name}.1"));
    for sub in cmd.get_subcommands().filter(|sub| !sub.is_hide_set()) {
        man_page_names(sub, &format!("{name}-{}", sub.get_name()), names);
    }
}

#[test]
fn man_dir_writes_a_page_for_every_command_and_nothing_else() {
    let home = tempfile::tempdir().unwrap();
    let pages = tempfile::tempdir().unwrap();
    let out = gatr(home.path(), &["--man-dir", pages.path().to_str().unwrap()]);
    assert!(out.status.success(), "stderr: {}", stderr(&out));
    assert_eq!(stderr(&out), "");
    assert!(out.stdout.is_empty(), "--man-dir wrote to stdout");

    let mut expected = BTreeSet::new();
    man_page_names(&Cli::command(), "gatr", &mut expected);
    assert!(expected.contains("gatr-limit-medium.1"), "got {expected:?}");
    let written: BTreeSet<String> = std::fs::read_dir(pages.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(written, expected);

    for name in &written {
        let page = std::fs::read_to_string(pages.path().join(name)).unwrap();
        let title = name.strip_suffix(".1").unwrap();
        assert!(page.contains(&format!(".TH {title} 1")), "{name}: {page:?}");
    }
}

#[test]
fn man_flag_prints_the_root_page_man_dir_writes() {
    let home = tempfile::tempdir().unwrap();
    let pages = tempfile::tempdir().unwrap();
    let man = gatr(home.path(), &["--man"]);
    let man_dir = gatr(home.path(), &["--man-dir", pages.path().to_str().unwrap()]);
    assert!(man.status.success(), "stderr: {}", stderr(&man));
    assert!(man_dir.status.success(), "stderr: {}", stderr(&man_dir));
    let written = std::fs::read_to_string(pages.path().join("gatr.1")).unwrap();
    assert_eq!(String::from_utf8(man.stdout).unwrap(), written);
}

#[test]
fn man_dir_fails_when_the_directory_is_missing() {
    let home = tempfile::tempdir().unwrap();
    let missing = home.path().join("missing");
    let out = gatr(home.path(), &["--man-dir", missing.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(i32::from(exit::USAGE)));
    assert!(
        stderr(&out).contains("failed to write man pages to"),
        "stderr: {}",
        stderr(&out)
    );
    assert!(!missing.exists());
}
