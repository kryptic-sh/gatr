//! How `gatr job` finds and starts its command on Windows: `PATH` in order
//! with `PATHEXT`, batch files through cmd.exe, scripts and a bare `bash`
//! under Git Bash, and never WSL's launcher unless asked for with `wsl`. Each
//! case runs the built `gatr` straight from this harness, with no shell in
//! between, as from PowerShell. Windows CI's runners have Git for Windows.

#![cfg(windows)]

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What every script here prints: the system it ran on (`uname -o`: `Msys`
/// in Git Bash, `GNU/Linux` under WSL), then each of its arguments on a line
/// of its own. It also leaves `ran-here` in its working directory.
const BODY: &str = ": > ran-here\nuname -o\nprintf '%s\\n' \"$@\"\n";

/// [`BODY`] as a `#!` script, which runs by the interpreter it names.
fn script() -> String {
    format!("#!/bin/sh\n{BODY}")
}

/// Arguments that a wrong quoting would split, glob, expand, read as an
/// `@file` or lose a backslash of. [`Case::new`] puts files in the working
/// directory for `*` to match and `@x` to read; `HOME` is set for `~`. The
/// drive-letter ones are what msys2's `globify` treats as DOS paths.
const ARGS: [&str; 13] = [
    "a b",
    "c\"d",
    "it's",
    "*",
    r"x\y",
    r"tr\",
    "$HOME",
    "@x",
    "~",
    "{a,b}",
    r"C:\a b\",
    r#"C:\x"*"#,
    r#"C:\q\""#,
];

struct Case {
    tmp: tempfile::TempDir,
    /// The directory the commands are put in.
    bin: PathBuf,
    /// The commands' working directory.
    work: PathBuf,
}

struct Run {
    status: i32,
    stdout: String,
    stderr: String,
}

impl Case {
    fn new() -> Case {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("bin");
        let work = tmp.path().join("work");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("x"), "inserted").unwrap();
        Case { bin, work, tmp }
    }

    /// Put `body` in a file `name` in `dir`.
    fn put(&self, dir: &Path, name: &str, body: &str) {
        fs::write(dir.join(name), body).unwrap();
    }

    /// `gatr job -- ARGS` with `path` as `PATH`, in [`Case::work`].
    fn job(&self, path: &[&Path], args: &[&str]) -> Run {
        self.job_with(path, args, &[])
    }

    /// [`Case::job`] with `envs` set too.
    fn job_with(&self, path: &[&Path], args: &[impl AsRef<OsStr>], envs: &[(&str, &str)]) -> Run {
        self.job_env(path, args, envs, &[])
    }

    /// [`Case::job`] with `removed` unset.
    fn job_without(&self, path: &[&Path], args: &[&str], removed: &[&str]) -> Run {
        self.job_env(path, args, &[], removed)
    }

    /// [`Case::job`] with `envs` set and `removed` unset.
    fn job_env(
        &self,
        path: &[&Path],
        args: &[impl AsRef<OsStr>],
        envs: &[(&str, &str)],
        removed: &[&str],
    ) -> Run {
        let home = self.tmp.path().join("home");
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_gatr"));
        for var in removed {
            cmd.env_remove(var);
        }
        let out = cmd
            .args(["job", "--"])
            .args(args)
            .current_dir(&self.work)
            .env("PATH", env::join_paths(path).unwrap())
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("LOCALAPPDATA", home.join("local"))
            .env("GATR_DIR", self.tmp.path().join("state"))
            // Nothing is known of the disk, whatever it is like here.
            .env("GATR_TEST_DISK", "- - -")
            .env_remove("GATR_JOB_ID")
            .env_remove("GATR_PERF_ID")
            .env_remove("PATHEXT")
            .env_remove("MSYS")
            .envs(envs.iter().copied())
            .stdin(Stdio::null())
            .output()
            .unwrap();
        Run {
            status: out.status.code().unwrap(),
            stdout: String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

fn system32() -> PathBuf {
    PathBuf::from(env::var_os("SystemRoot").unwrap()).join("System32")
}

/// The directories of this process's own `PATH`, where Git for Windows is.
fn path_dirs() -> Vec<PathBuf> {
    env::split_paths(&env::var_os("PATH").unwrap()).collect()
}

/// `first`, then this process's own `PATH`.
fn path_after(first: &[&Path]) -> Vec<PathBuf> {
    first
        .iter()
        .map(|dir| dir.to_path_buf())
        .chain(path_dirs())
        .collect()
}

fn refs(dirs: &[PathBuf]) -> Vec<&Path> {
    dirs.iter().map(PathBuf::as_path).collect()
}

/// What [`BODY`] prints when Git Bash runs it with `args`.
fn under_git_bash(args: &[&str]) -> String {
    let mut want = "Msys\n".to_owned();
    for arg in args {
        want.push_str(arg);
        want.push('\n');
    }
    want
}

#[test]
fn a_batch_file_on_path_runs_with_its_arguments() {
    let case = Case::new();
    case.put(
        &case.bin,
        "hello.cmd",
        "@echo off\r\necho(%*\r\nexit /b 3\r\n",
    );
    let path = path_after(&[&case.bin]);
    let run = case.job(&refs(&path), &["hello", "a b", "c\"d"]);
    assert_eq!(run.status, 3, "{}", run.stderr);
    // cmd.exe hands a batch file its arguments as `std` quoted them.
    assert_eq!(run.stdout, "\"a b\" \"c\"\"d\"\n");

    // A newline would end cmd.exe's command line early: `std` refuses it.
    let run = case.job(&refs(&path), &["hello", "x\ny"]);
    assert_eq!(run.status, 126, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("cannot run hello: batch file arguments are invalid"),
        "{}",
        run.stderr
    );
    assert_eq!(run.stdout, "");
}

#[test]
fn path_comes_before_system32_and_in_order() {
    let case = Case::new();
    case.put(&case.bin, "sort.cmd", "@echo shadowed sort\r\n");
    let run = case.job(&refs(&path_after(&[&case.bin])), &["sort"]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "shadowed sort\n");

    let (a, b) = (case.tmp.path().join("a"), case.tmp.path().join("b"));
    for dir in [&a, &b] {
        fs::create_dir_all(dir).unwrap();
        let name = dir.file_name().unwrap().to_str().unwrap();
        case.put(dir, "which.cmd", &format!("@echo {name}\r\n"));
    }
    assert_eq!(case.job(&[&a, &b], &["which"]).stdout, "a\n");
    assert_eq!(case.job(&[&b, &a], &["which"]).stdout, "b\n");
}

#[test]
fn a_script_on_path_runs_under_git_bash() {
    let case = Case::new();
    case.put(&case.bin, "script.sh", &script());
    case.put(&case.work, "decoy.txt", "");
    let mut args = vec!["script.sh"];
    args.extend(ARGS);
    let run = case.job(&refs(&path_after(&[&case.bin])), &args);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, under_git_bash(&ARGS));
    assert!(case.work.join("ran-here").is_file());
}

#[test]
fn a_relative_script_runs_under_git_bash_in_the_working_directory() {
    for form in ["./bench.sh", r".\bench.sh"] {
        let case = Case::new();
        case.put(&case.work, "bench.sh", &script());
        let mut args = vec![form];
        args.extend(ARGS);
        let run = case.job(&refs(&path_dirs()), &args);
        assert_eq!(run.status, 0, "{form}: {}", run.stderr);
        assert_eq!(run.stdout, under_git_bash(&ARGS), "{form}");
        assert!(case.work.join("ran-here").is_file(), "{form}");
    }
}

#[test]
fn a_sh_file_without_a_shebang_runs_as_a_bash_script() {
    let case = Case::new();
    case.put(&case.work, "plain.sh", BODY);
    let mut args = vec!["./plain.sh"];
    args.extend(ARGS);
    let run = case.job(&refs(&path_dirs()), &args);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, under_git_bash(&ARGS));
}

#[test]
fn a_shebang_names_the_interpreter() {
    let case = Case::new();
    // Run as a shell script, the second line would be a missing command.
    let body = "#!/usr/bin/env cat\nnot a shell command\n";
    case.put(&case.work, "cat-me", body);
    case.put(&case.work, "cat-me.sh", body);
    for form in ["./cat-me", "./cat-me.sh"] {
        let run = case.job(&refs(&path_dirs()), &[form]);
        assert_eq!(run.status, 0, "{form}: {}", run.stderr);
        assert_eq!(run.stdout, body, "{form}");
    }
}

#[test]
fn arguments_survive_msys_noglob() {
    let case = Case::new();
    case.put(&case.work, "bench.sh", &script());
    let mut args = vec!["./bench.sh"];
    args.extend(ARGS);
    let run = case.job_with(&refs(&path_dirs()), &args, &[("MSYS", "noglob")]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, under_git_bash(&ARGS));
}

#[test]
fn an_argument_git_bash_cannot_carry_is_refused() {
    let case = Case::new();
    case.put(&case.work, "bench.sh", &script());
    let lone = OsString::from_wide(&[0x61, 0xD800]);
    let args = [OsString::from("./bench.sh"), lone];
    let run = case.job_with(&refs(&path_dirs()), &args, &[]);
    assert_eq!(run.status, 126, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("is not valid Unicode, which Git Bash cannot be passed"),
        "{}",
        run.stderr
    );
    assert!(!case.work.join("ran-here").exists());
}

#[test]
fn a_dotted_name_gets_pathext_too() {
    let case = Case::new();
    case.put(&case.bin, "py3.12.cmd", "@echo dotted\r\n");
    let run = case.job(&refs(&path_after(&[&case.bin])), &["py3.12"]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "dotted\n");
}

#[test]
fn the_working_directory_is_not_searched() {
    let case = Case::new();
    case.put(&case.work, "which.cmd", "@echo found in the cwd\r\n");
    let run = case.job(&[&case.bin, &system32()], &["which"]);
    assert_eq!(run.status, 127, "{}", run.stdout);
}

#[test]
fn bare_bash_is_git_bash_even_after_system32() {
    let case = Case::new();
    // A WindowsApps bash first on PATH (gatr itself, which would refuse
    // `-c`), then System32 with its WSL launcher, then Git.
    let apps = case.tmp.path().join("WindowsApps");
    fs::create_dir_all(&apps).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_gatr"), apps.join("bash.exe")).unwrap();
    let path = path_after(&[&apps, &system32()]);
    let run = case.job(&refs(&path), &["bash", "-c", "uname -o"]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "Msys\n");
}

#[test]
fn without_system_root_the_windows_directory_is_still_skipped() {
    let case = Case::new();
    // gatr falls back to the system's own Windows directory. Whether a WSL
    // launcher is skipped shows only where System32 has one (`bash.exe` with
    // WSL installed); either way bash must be Git's.
    let path = path_after(&[&system32()]);
    let run = case.job_without(
        &refs(&path),
        &["bash", "-c", "uname -o"],
        &["SystemRoot", "windir"],
    );
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "Msys\n");
}

#[test]
fn wsl_is_found_on_path_not_rewritten() {
    let case = Case::new();
    // Stands in for System32's wsl.exe, so that WSL itself never starts.
    case.put(&case.bin, "wsl.cmd", "@echo wsl %*\r\n");
    let path = path_after(&[&case.bin, &system32()]);
    let run = case.job(&refs(&path), &["wsl", "-d", "Ubuntu", "--", "./x.sh"]);
    assert_eq!(run.status, 0, "{}", run.stderr);
    assert_eq!(run.stdout, "wsl -d Ubuntu -- ./x.sh\n");
}

#[test]
fn without_git_bash_a_script_or_bash_cannot_run() {
    let case = Case::new();
    case.put(&case.bin, "script.sh", &script());
    let path = [system32(), case.bin.clone()];
    let run = case.job(&refs(&path), &["script.sh"]);
    assert_eq!(run.status, 126, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("cannot run script.sh: it is a script, and no Git Bash was found to run it"),
        "{}",
        run.stderr
    );
    assert!(!case.work.join("ran-here").exists());

    let run = case.job(&refs(&path), &["bash", "-c", "true"]);
    assert_eq!(run.status, 127, "{}", run.stderr);
    assert!(
        run.stderr
            .contains("cannot run bash: no Git Bash was found (`wsl` runs WSL's bash)"),
        "{}",
        run.stderr
    );
}

#[test]
fn a_missing_command_exits_127() {
    let case = Case::new();
    let path = path_after(&[&case.bin]);
    let missing = case.bin.join("gatr-test-missing");
    for name in [
        "gatr-test-missing",
        "gatr-test-missing.sh",
        r".\gatr-test-missing.sh",
        missing.to_str().unwrap(),
    ] {
        let run = case.job(&refs(&path), &[name]);
        assert_eq!(run.status, 127, "{name}: {}", run.stderr);
        assert!(
            run.stderr
                .contains(&format!("cannot run {name}: program not found")),
            "{name}: {}",
            run.stderr
        );
    }
}
