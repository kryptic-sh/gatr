//! Windows: which program `job` and `perf` start for a command. `std`'s
//! `Command` looks in gatr's own directory, `System32` and the Windows
//! directory before `PATH`, tries only `.exe`, and cannot start a script, so
//! on Windows gatr finds the program itself, the way a shell does, and runs a
//! script, or a bare `bash`, under Git Bash.
//!
//! The pure parts build on every platform, so that their tests run on Linux
//! too; [`command`] puts them together on Windows.

use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};

#[cfg(windows)]
use std::ffi::OsString;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use std::process::Command;

/// The extensions cmd.exe tries when `PATHEXT` is unset.
const DEFAULT_PATHEXT: &str = ".COM;.EXE;.BAT;.CMD";

/// The `std` [`Command`] that runs `argv` on Windows, or why there is none:
/// [`io::ErrorKind::NotFound`] when there is no such program (or no Git Bash
/// for a bare `bash`), [`io::ErrorKind::InvalidInput`] for an argument Git
/// Bash cannot be passed, another error when it is a script and no Git Bash
/// was found to run it.
///
/// - A bare name is looked up in the directories of `PATH`, in order (see
///   [`candidates`]). A path is taken as it is, else with a `PATHEXT`
///   extension (see [`at`]).
/// - A bare `bash` or `bash.exe` is Git Bash (see [`git_bash`]), never WSL's
///   launcher: `wsl` runs WSL.
/// - A script runs under Git Bash (see [`script`]): a file starting with `#!`
///   by the interpreter it names, through bash's `exec`, and a `.sh` file
///   without one as a bash script. Everything else, `.bat` and `.cmd` files
///   included, goes to `std` by its full path, which runs batch files through
///   cmd.exe with its own quoting.
#[cfg(windows)]
pub fn command(argv: &[OsString]) -> io::Result<Command> {
    let path = env::var_os("PATH");
    let git_bash = || -> io::Result<Option<PathBuf>> {
        let system_root = match env::var_os("SystemRoot").or_else(|| env::var_os("windir")) {
            Some(root) => PathBuf::from(root),
            None => crate::sys::windows_directory()?,
        };
        Ok(git_bash(path.as_deref(), Some(&system_root)))
    };
    let name = argv[0].as_os_str();
    if is_bash(name) {
        let bash = git_bash()?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "no Git Bash was found (`wsl` runs WSL's bash)",
            )
        })?;
        return bash_command(&bash, &[], &argv[1..]);
    }
    let exts = extensions(env::var_os("PATHEXT").as_deref());
    let found = if is_bare(name) {
        search(name, path.as_deref(), &exts, present)
    } else {
        at(Path::new(name), &exts)
    };
    let program =
        found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "program not found"))?;
    let Some(kind) = script(&program, || head(&program))? else {
        let mut cmd = Command::new(program);
        cmd.args(&argv[1..]);
        return Ok(cmd);
    };
    let bash = git_bash()?
        .ok_or_else(|| io::Error::other("it is a script, and no Git Bash was found to run it"))?;
    let path = unicode(program.as_os_str())?.replace('\\', "/");
    let before = match kind {
        // Run by its own interpreter, which bash's `exec` reads from `#!`.
        Script::Shebang => vec!["-c", r#"exec "$0" "$@""#, path.as_str()],
        Script::Shell => vec![path.as_str()],
    };
    bash_command(&bash, &before, &argv[1..])
}

/// Git Bash running with `before`, then `args`, each quoted for its runtime
/// (see [`msys_arg`]) rather than by `std`.
#[cfg(windows)]
fn bash_command(bash: &Path, before: &[&str], args: &[OsString]) -> io::Result<Command> {
    let glob = msys_globs(env::var_os("MSYS").as_deref());
    let mut cmd = Command::new(bash);
    for arg in before {
        cmd.raw_arg(msys_arg(arg, glob));
    }
    for arg in args {
        cmd.raw_arg(msys_arg(unicode(arg)?, glob));
    }
    Ok(cmd)
}

/// The first two bytes of `program`, or all of it when it is shorter; `None`
/// when it is not a regular file (a device, say), which is no script.
#[cfg(windows)]
fn head(program: &Path) -> io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let file = fs::File::open(program)?;
    if !file.metadata()?.is_file() {
        return Ok(None);
    }
    let mut head = Vec::new();
    file.take(2).read_to_end(&mut head)?;
    Ok(Some(head))
}

/// `arg` as UTF-8, which is all an MSYS2 program's command line can carry: an
/// unpaired surrogate is refused rather than passed on changed.
fn unicode(arg: &OsStr) -> io::Result<&str> {
    arg.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{} is not valid Unicode, which Git Bash cannot be passed",
                arg.to_string_lossy()
            ),
        )
    })
}

/// The extensions `PATHEXT` lists, in order, or [`DEFAULT_PATHEXT`]'s when
/// it lists none.
fn extensions(pathext: Option<&OsStr>) -> Vec<String> {
    let split = |list: &str| -> Vec<String> {
        list.split(';')
            .map(str::trim)
            .filter(|ext| !ext.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let listed = split(&pathext.unwrap_or_default().to_string_lossy());
    if listed.is_empty() {
        split(DEFAULT_PATHEXT)
    } else {
        listed
    }
}

/// Whether there is anything but a directory, or a link to one, at `path`. A
/// link that cannot be followed is present: the app execution aliases in
/// `WindowsApps` (`winget.exe`) are such links, and still run.
fn present(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| !meta.is_dir())
        && !fs::metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// Whether `program` is a bare file name, looked up on `PATH`, rather than a
/// path.
fn is_bare(program: &OsStr) -> bool {
    let mut parts = Path::new(program).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    )
}

/// Whether `program` names bash, which gatr takes to mean Git Bash.
fn is_bash(program: &OsStr) -> bool {
    program.eq_ignore_ascii_case("bash") || program.eq_ignore_ascii_case("bash.exe")
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .is_some_and(|own| own.eq_ignore_ascii_case(ext))
}

/// `path` with `ext` appended to its file name.
fn with_extension(path: &Path, ext: &str) -> PathBuf {
    let mut path = path.as_os_str().to_owned();
    path.push(ext);
    PathBuf::from(path)
}

/// `path` with each of `exts` appended in turn, or nothing when its own
/// extension is one of them already.
fn extended(path: &Path, exts: &[String]) -> Vec<PathBuf> {
    let listed = path.extension().is_some_and(|own| {
        exts.iter()
            .any(|ext| own.eq_ignore_ascii_case(ext.trim_start_matches('.')))
    });
    if listed {
        return Vec::new();
    }
    exts.iter().map(|ext| with_extension(path, ext)).collect()
}

/// The files `name` may be in `dir`, in the order to try them: as it is when
/// it has an extension, then with each of `exts` appended (see [`extended`]).
/// A name without one is never tried bare, so that `npm.cmd` comes before
/// the `npm` shell script beside it.
fn candidates(dir: &Path, name: &OsStr, exts: &[String]) -> Vec<PathBuf> {
    let path = dir.join(name);
    let as_typed = Path::new(name).extension().is_some().then(|| path.clone());
    as_typed.into_iter().chain(extended(&path, exts)).collect()
}

/// The first of `name`'s [`candidates`] in the directories of `path` (a
/// `PATH` value), in order, that `accept` takes.
fn search(
    name: &OsStr,
    path: Option<&OsStr>,
    exts: &[String],
    accept: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    env::split_paths(path?)
        .filter(|dir| !dir.as_os_str().is_empty())
        .flat_map(|dir| candidates(&dir, name, exts))
        .find(|candidate| accept(candidate))
}

/// The file at `path`, a path given with its directory: `path` itself, else
/// the first of it with each of `exts` appended (see [`extended`]) that is
/// there.
fn at(path: &Path, exts: &[String]) -> Option<PathBuf> {
    std::iter::once(path.to_owned())
        .chain(extended(path, exts))
        .find(|candidate| present(candidate))
}

/// How Git Bash runs a script.
#[derive(Debug, PartialEq)]
enum Script {
    /// A file starting with `#!`: by the interpreter it names.
    Shebang,
    /// A `.sh` file without `#!`: as a bash script.
    Shell,
}

/// How Git Bash runs the program at `program`, or `None` when it is no
/// script: a program Windows starts itself or runs through cmd.exe, or
/// anything that is neither a `.sh` file nor starts with `#!`. `head` reads
/// its first bytes, `None` for anything but a regular file, and only when
/// they are needed.
fn script(
    program: &Path,
    head: impl FnOnce() -> io::Result<Option<Vec<u8>>>,
) -> io::Result<Option<Script>> {
    let native = ["exe", "com", "bat", "cmd"]
        .iter()
        .any(|ext| has_extension(program, ext));
    if native {
        return Ok(None);
    }
    let Some(head) = head()? else {
        return Ok(None);
    };
    // Every PE file starts with the DOS header's `MZ`.
    Ok(if head.starts_with(b"#!") {
        Some(Script::Shebang)
    } else if has_extension(program, "sh") && !head.starts_with(b"MZ") {
        Some(Script::Shell)
    } else {
        None
    })
}

/// `path`'s components for comparing it with another Windows path: made
/// absolute (a relative `PATH` entry is relative to the working directory),
/// lowercased, with `.` and `..` resolved, and a verbatim or device prefix
/// (`\\?\C:`, `\\.\C:`) read as the plain one (`C:`). The root is left out.
fn comparable(path: &Path) -> Vec<String> {
    // Only a path with no absolute form (an empty one) is compared as given.
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut parts = Vec::new();
    let mut fixed = 0;
    for part in path.components() {
        match part {
            Component::Prefix(prefix) => {
                let own = match prefix.kind() {
                    Prefix::Disk(drive) | Prefix::VerbatimDisk(drive) => {
                        format!("{}:", char::from(drive))
                    }
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => format!(
                        r"\\{}\{}",
                        server.to_string_lossy(),
                        share.to_string_lossy()
                    ),
                    Prefix::DeviceNS(device) => device.to_string_lossy().into_owned(),
                    Prefix::Verbatim(name) => name.to_string_lossy().into_owned(),
                };
                parts.push(own.to_lowercase());
                fixed = parts.len();
            }
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                if parts.len() > fixed {
                    parts.pop();
                }
            }
            Component::Normal(name) => parts.push(name.to_string_lossy().to_lowercase()),
        }
    }
    parts
}

/// Whether `bash` is a WSL launcher rather than a Git Bash: one under the
/// Windows directory `system_root` (`System32\bash.exe`), or in a
/// `WindowsApps` directory.
fn is_wsl_launcher(bash: &Path, system_root: Option<&Path>) -> bool {
    let bash = comparable(bash);
    let under = |root: &Path| {
        let root = comparable(root);
        !root.is_empty() && bash.starts_with(&root)
    };
    system_root.is_some_and(under) || bash.iter().any(|part| part == "windowsapps")
}

/// Where Git for Windows keeps bash, from where its `git.exe` is:
/// `<root>\cmd`, `<root>\bin` or `<root>\mingw64\bin`.
fn bash_beside_git(git: &Path) -> Vec<PathBuf> {
    let named = |dir: &Path, name: &str| {
        dir.file_name()
            .is_some_and(|own| own.eq_ignore_ascii_case(name))
    };
    let Some(dir) = git.parent() else {
        return Vec::new();
    };
    let root = match dir.parent() {
        Some(parent) if named(dir, "bin") && named(parent, "mingw64") => parent.parent(),
        parent if named(dir, "bin") || named(dir, "cmd") => parent,
        _ => None,
    };
    root.map(|root| {
        vec![
            root.join("bin").join("bash.exe"),
            root.join("usr").join("bin").join("bash.exe"),
        ]
    })
    .unwrap_or_default()
}

/// Git for Windows' bash: the first `bash.exe` in the directories of `path`
/// that is not a WSL launcher (see [`is_wsl_launcher`]), else the one beside
/// the first `git.exe` there (see [`bash_beside_git`]).
fn git_bash(path: Option<&OsStr>, system_root: Option<&Path>) -> Option<PathBuf> {
    let usable = |bash: &Path| present(bash) && !is_wsl_launcher(bash, system_root);
    search(OsStr::new("bash.exe"), path, &[], usable).or_else(|| {
        let git = search(OsStr::new("git.exe"), path, &[], present)?;
        bash_beside_git(&git).into_iter().find(|bash| usable(bash))
    })
}

/// Whether the MSYS2 runtime globs the command line of a program a Windows
/// program starts, as `MSYS` (a list of options, the last one counting) sets
/// it: `glob`, `glob:...` and `glob=...` turn it on, unless the value is
/// empty; `noglob` and `-glob` turn it off; it is on when none is given
/// (msys2-runtime's `parse_options` and `glob_init`, `environ.cc`).
fn msys_globs(msys: Option<&OsStr>) -> bool {
    let mut glob = true;
    for option in msys
        .unwrap_or_default()
        .to_string_lossy()
        .split_whitespace()
    {
        let (on, option) = match option.get(..2) {
            Some(no) if no.eq_ignore_ascii_case("no") => (false, &option[2..]),
            _ => match option.strip_prefix('-') {
                Some(option) => (false, option),
                None => (true, option),
            },
        };
        let (name, value) = match option.find(['=', ':']) {
            Some(at) => (&option[..at], Some(&option[at + 1..])),
            None => (option, None),
        };
        if name.eq_ignore_ascii_case("glob") {
            glob = on && value.is_none_or(|value| !value.is_empty());
        }
    }
    glob
}

/// `arg` quoted for the command line of an MSYS2 program (Git Bash), which
/// splits, and unless `glob` is off globs, its own command line when a Windows
/// program starts it (msys2-runtime's `build_argv`, `quoted` and `globify`,
/// `dcrt0.cc`). An argument with no separator, quote or glob character, and
/// not starting with `~` or `@` (an `@file` of arguments), is taken as it is,
/// backslashes included. Anything else goes in double quotes: with globbing
/// on, nothing inside them is globbed and a backslash there takes the next
/// `"` or `\` literally; with it off, the runtime strips quotes and nothing
/// else, so a backslash is literal and a `"` goes inside single quotes.
fn msys_arg(arg: &str, glob: bool) -> String {
    let plain = !arg.is_empty()
        && !arg.starts_with(['~', '@'])
        && !arg.contains([
            ' ', '\t', '\n', '\r', '"', '\'', '?', '*', '[', '(', ')', '{', '}',
        ]);
    if plain {
        return arg.to_owned();
    }
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    for c in arg.chars() {
        match c {
            '"' | '\\' if glob => {
                quoted.push('\\');
                quoted.push(c);
            }
            '"' => quoted.push_str(r#""'"'""#),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    fn path_of(dirs: &[&Path]) -> OsString {
        env::join_paths(dirs).unwrap()
    }

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"").unwrap();
    }

    #[test]
    fn pathext_is_split_in_order_with_cmds_default() {
        assert_eq!(
            extensions(Some(OsStr::new(".PY; .EXE;;.cmd"))),
            [".PY", ".EXE", ".cmd"]
        );
        let default = [".COM", ".EXE", ".BAT", ".CMD"];
        assert_eq!(extensions(None), default);
        assert_eq!(extensions(Some(OsStr::new(""))), default);
        assert_eq!(extensions(Some(OsStr::new(" ; "))), default);
    }

    #[test]
    fn anything_but_a_directory_is_present() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("file");
        touch(&file);
        assert!(present(&file));
        assert!(!present(tmp.path()));
        assert!(!present(&tmp.path().join("missing")));
        // A link is present even when it leads nowhere, as an app execution
        // alias is.
        #[cfg(unix)]
        {
            let link = tmp.path().join("link");
            std::os::unix::fs::symlink(tmp.path().join("missing"), &link).unwrap();
            assert!(present(&link));
            // A link to a directory is not.
            let to_dir = tmp.path().join("to-dir");
            std::os::unix::fs::symlink(tmp.path(), &to_dir).unwrap();
            assert!(!present(&to_dir));
        }
    }

    #[test]
    fn a_bare_name_has_no_directory() {
        assert!(is_bare(OsStr::new("npm")));
        assert!(is_bare(OsStr::new("script.sh")));
        assert!(!is_bare(OsStr::new("./bench.sh")));
        assert!(!is_bare(OsStr::new("x/y")));
        assert!(!is_bare(OsStr::new("")));
    }

    #[test]
    fn only_bash_is_bash() {
        for name in ["bash", "BASH", "bash.exe", "Bash.EXE"] {
            assert!(is_bash(OsStr::new(name)), "{name}");
        }
        for name in ["wsl", "wsl.exe", "bash.cmd", "bashful", "./bash"] {
            assert!(!is_bash(OsStr::new(name)), "{name}");
        }
    }

    #[test]
    fn candidates_add_each_extension_unless_the_name_has_one() {
        let exts = extensions(None);
        let dir = Path::new("d");
        assert_eq!(
            candidates(dir, OsStr::new("npm"), &exts),
            [
                dir.join("npm.COM"),
                dir.join("npm.EXE"),
                dir.join("npm.BAT"),
                dir.join("npm.CMD")
            ]
        );
        let all = |name: &str| -> Vec<PathBuf> {
            std::iter::once(dir.join(name))
                .chain(exts.iter().map(|ext| dir.join(format!("{name}{ext}"))))
                .collect()
        };
        // A name with an extension PATHEXT does not list is tried as typed,
        // then with each one: `python3.12` is `python3.12.exe`.
        assert_eq!(candidates(dir, OsStr::new("x.sh"), &exts), all("x.sh"));
        assert_eq!(
            candidates(dir, OsStr::new("python3.12"), &exts),
            all("python3.12")
        );
        // One PATHEXT lists, in any case, is tried as typed only.
        assert_eq!(
            candidates(dir, OsStr::new("npm.cmd"), &exts),
            [dir.join("npm.cmd")]
        );
    }

    #[test]
    fn search_takes_the_first_hit_in_path_order() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, empty) = (
            tmp.path().join("a"),
            tmp.path().join("b"),
            tmp.path().join("e"),
        );
        fs::create_dir_all(&empty).unwrap();
        touch(&a.join("tool.CMD"));
        touch(&b.join("tool.EXE"));
        touch(&b.join("tool.CMD"));
        let exts = extensions(None);
        let path = path_of(&[&empty, &a, &b]);
        let tool = OsStr::new("tool");
        // `a` comes first on PATH, though `.EXE` comes before `.CMD`.
        assert_eq!(
            search(tool, Some(&path), &exts, present),
            Some(a.join("tool.CMD"))
        );
        let path = path_of(&[&b, &a]);
        assert_eq!(
            search(tool, Some(&path), &exts, present),
            Some(b.join("tool.EXE"))
        );
        assert_eq!(
            search(OsStr::new("none"), Some(&path), &exts, present),
            None
        );
        assert_eq!(search(tool, None, &exts, present), None);
    }

    #[test]
    fn a_path_is_taken_as_given_or_with_an_extension() {
        let tmp = tempfile::tempdir().unwrap();
        let exts = extensions(None);
        let script = tmp.path().join("bench.sh");
        touch(&script);
        touch(&tmp.path().join("tool.BAT"));
        assert_eq!(at(&script, &exts), Some(script.clone()));
        assert_eq!(
            at(&tmp.path().join("tool"), &exts),
            Some(tmp.path().join("tool.BAT"))
        );
        assert_eq!(at(&tmp.path().join("bench"), &exts), None);
        assert_eq!(at(&tmp.path().join("none.sh"), &exts), None);
        touch(&tmp.path().join("pip3.12.EXE"));
        assert_eq!(
            at(&tmp.path().join("pip3.12"), &exts),
            Some(tmp.path().join("pip3.12.EXE"))
        );
        // A directory is not a program.
        fs::create_dir(tmp.path().join("dir.sh")).unwrap();
        assert_eq!(at(&tmp.path().join("dir.sh"), &exts), None);
    }

    #[test]
    fn scripts_are_sh_files_and_shebangs_but_never_programs() {
        let kind = |program: &str, head: &[u8]| {
            script(Path::new(program), || Ok(Some(head.to_vec()))).unwrap()
        };
        assert_eq!(kind("x.sh", b""), Some(Script::Shell));
        assert_eq!(kind("x.SH", b"ec"), Some(Script::Shell));
        assert_eq!(kind("x", b"#!"), Some(Script::Shebang));
        assert_eq!(kind("x.sh", b"#!"), Some(Script::Shebang));
        assert_eq!(kind("x", b"ec"), None);
        assert_eq!(kind("x.sh", b"MZ"), None);
        // Not a regular file: no script, whatever its name.
        assert_eq!(script(Path::new("con.sh"), || Ok(None)).unwrap(), None);
        // A program's head is never read: it may be an alias nothing opens.
        let unread =
            |program: &str| script(Path::new(program), || Err(io::Error::other("read"))).unwrap();
        for program in ["x.exe", "x.Cmd", "x.bat", "x.COM"] {
            assert_eq!(unread(program), None, "{program}");
        }
        assert!(script(Path::new("x.sh"), || Err(io::Error::other("read"))).is_err());
    }

    #[test]
    fn wsl_launchers_are_told_apart() {
        let root = Path::new("C:/Windows");
        let wsl = |bash: &str| is_wsl_launcher(Path::new(bash), Some(root));
        assert!(wsl("C:/Windows/System32/bash.exe"));
        assert!(wsl("c:/WINDOWS/system32/bash.exe"));
        assert!(wsl(
            "C:/Users/me/AppData/Local/Microsoft/WindowsApps/bash.exe"
        ));
        assert!(!wsl("C:/Program Files/Git/usr/bin/bash.exe"));
        assert!(!wsl("C:/WindowsOld/bash.exe"));
        assert!(wsl(
            "C:/Program Files/Git/../../Windows/./System32/bash.exe"
        ));
        assert!(!wsl("C:/Windows/../Git/bash.exe"));
        // A relative PATH entry is relative to the working directory.
        let cwd = env::current_dir().unwrap();
        assert!(is_wsl_launcher(
            Path::new("Windows/System32/bash.exe"),
            Some(&cwd.join("Windows"))
        ));
        assert!(is_wsl_launcher(
            &cwd.join("Windows/System32/bash.exe"),
            Some(Path::new("./Windows"))
        ));
        assert!(!is_wsl_launcher(
            Path::new("Git/bash.exe"),
            Some(&cwd.join("Windows"))
        ));
        assert!(!is_wsl_launcher(
            Path::new("C:/Windows/System32/bash.exe"),
            None
        ));
        assert!(!is_wsl_launcher(
            Path::new("C:/x/bash.exe"),
            Some(Path::new(""))
        ));
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_paths_compare_as_plain_ones() {
        let root = Path::new(r"C:\Windows");
        assert!(is_wsl_launcher(
            Path::new(r"\\?\C:\Windows\System32\bash.exe"),
            Some(root)
        ));
        assert!(is_wsl_launcher(
            Path::new(r"C:\Windows\System32\bash.exe"),
            Some(Path::new(r"\\?\c:\WINDOWS"))
        ));
        assert!(!is_wsl_launcher(
            Path::new(r"\\?\D:\Windows\System32\bash.exe"),
            Some(root)
        ));
        assert!(is_wsl_launcher(
            Path::new(r"\\.\C:\Windows\System32\bash.exe"),
            Some(root)
        ));
        assert!(is_wsl_launcher(
            Path::new(r"C:\Windows\System32\bash.exe"),
            Some(Path::new(r"\\.\c:\windows"))
        ));
        assert!(!is_wsl_launcher(
            Path::new(r"\\.\D:\Windows\System32\bash.exe"),
            Some(root)
        ));
    }

    #[test]
    fn non_unicode_is_refused() {
        assert_eq!(unicode(OsStr::new("a b")).unwrap(), "a b");
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            let lone = OsString::from_wide(&[0x61, 0xD800]);
            let err = unicode(&lone).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let err = unicode(OsStr::from_bytes(b"a\xff")).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn bash_is_looked_for_where_git_for_windows_keeps_it() {
        let both = |root: &str| {
            let root = Path::new(root);
            vec![
                root.join("bin").join("bash.exe"),
                root.join("usr").join("bin").join("bash.exe"),
            ]
        };
        assert_eq!(bash_beside_git(Path::new("G/cmd/git.exe")), both("G"));
        assert_eq!(bash_beside_git(Path::new("G/bin/git.exe")), both("G"));
        assert_eq!(
            bash_beside_git(Path::new("G/mingw64/bin/git.exe")),
            both("G")
        );
        assert_eq!(
            bash_beside_git(Path::new("G/other/git.exe")),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn git_bash_skips_wsl_and_falls_back_to_git() {
        let tmp = tempfile::tempdir().unwrap();
        let windows = tmp.path().join("Windows");
        let system32 = windows.join("System32");
        let apps = tmp.path().join("WindowsApps");
        let git = tmp.path().join("Git");
        touch(&system32.join("bash.exe"));
        touch(&apps.join("bash.exe"));
        touch(&git.join("cmd").join("git.exe"));
        touch(&git.join("usr").join("bin").join("bash.exe"));
        let path = path_of(&[&system32, &apps, &git.join("cmd")]);
        assert_eq!(
            git_bash(Some(&path), Some(&windows)),
            Some(git.join("usr").join("bin").join("bash.exe"))
        );
        // A Git Bash on PATH comes first.
        touch(&git.join("bin").join("bash.exe"));
        let path = path_of(&[&system32, &git.join("bin"), &git.join("cmd")]);
        assert_eq!(
            git_bash(Some(&path), Some(&windows)),
            Some(git.join("bin").join("bash.exe"))
        );
        let path = path_of(&[&system32, &apps]);
        assert_eq!(git_bash(Some(&path), Some(&windows)), None);
    }

    #[test]
    fn msys_glob_follows_the_last_glob_option() {
        let globs = |msys: &str| msys_globs(Some(OsStr::new(msys)));
        assert!(msys_globs(None));
        assert!(globs(""));
        assert!(globs("winsymlinks:nativestrict"));
        assert!(!globs("noglob"));
        assert!(!globs("winsymlinks:native NoGlob"));
        assert!(!globs("-glob"));
        assert!(!globs("glob:"));
        assert!(globs("noglob glob"));
        assert!(globs("glob:ignorecase"));
        assert!(!globs("glob noglob"));
    }

    #[test]
    fn msys_args_are_quoted_for_either_parser() {
        assert_eq!(msys_arg("plain", true), "plain");
        assert_eq!(msys_arg(r"C:\x\y.sh", true), r"C:\x\y.sh");
        assert_eq!(msys_arg("~x", true), r#""~x""#);
        assert_eq!(msys_arg("@file", true), r#""@file""#);
        assert_eq!(msys_arg("a\nb", true), "\"a\nb\"");
        assert_eq!(msys_arg("a b", true), r#""a b""#);
        assert_eq!(msys_arg(r#"c"d"#, true), r#""c\"d""#);
        assert_eq!(msys_arg(r"tr\", true), r"tr\");
        assert_eq!(msys_arg(r"a\ b\", true), r#""a\\ b\\""#);
        assert_eq!(msys_arg("*'", true), r#""*'""#);
        assert_eq!(msys_arg("", true), r#""""#);
        assert_eq!(msys_arg(r"x\y*", false), r#""x\y*""#);
        assert_eq!(msys_arg(r#"c"d"#, false), r#""c"'"'"d""#);
    }
}
