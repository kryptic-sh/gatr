//! Low compute mode: the mode file, its cap on each lane, and the parallelism
//! a job's command is held to while it is on. What it does to processes is in
//! `limit.rs`.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io;

use serde::Serialize;

use crate::log::log;
use crate::state::{Paths, remove_if_exists, write_atomic};

/// Logical CPUs every job shares while low compute mode is on.
#[cfg(any(not(target_os = "macos"), test))]
pub const LOW_COMPUTE_CPUS: usize = 2;

/// Jobs of each lane that run at once while low compute mode is on, whatever
/// limit is set: the least a limit can be.
pub const LOW_COMPUTE_LANE_LIMIT: u32 = 1;

/// Parallelism each job's command is capped at while low compute mode is on.
pub const LOW_COMPUTE_PARALLELISM: usize = 1;

/// What the mode file holds while low compute mode is on.
const LOW_COMPUTE_TEXT: &str = "low-compute";

/// The parallelism variables of the common build tools, capped while low
/// compute mode is on, and to a job's share of the CPUs otherwise.
pub const PARALLELISM_VARS: [&str; 5] = [
    "CARGO_BUILD_JOBS",
    "RUST_TEST_THREADS",
    "RAYON_NUM_THREADS",
    "GOMAXPROCS",
    "CMAKE_BUILD_PARALLEL_LEVEL",
];

/// The compute mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Normal,
    LowCompute,
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Mode::Normal => f.write_str("normal"),
            Mode::LowCompute => f.write_str(LOW_COMPUTE_TEXT),
        }
    }
}

/// The current mode. No mode file is normal mode, and so is one that is gone
/// by the time it is read (it was turned off). A file holding anything else
/// than `low-compute`, or one that cannot be read, is low compute mode, with a
/// warning: a damaged file must not hand the machine back to the agents.
pub fn read_mode(paths: &Paths) -> Mode {
    let (mode, warning) = read_mode_quietly(paths);
    if let Some(warning) = warning {
        log!("{warning}");
    }
    mode
}

/// [`read_mode`], returning its warning rather than writing it: for a caller
/// holding a lock, which writes nothing (stderr may be a full pipe nobody
/// reads) until it has let go.
pub fn read_mode_quietly(paths: &Paths) -> (Mode, Option<String>) {
    match fs::read(&paths.mode) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => (Mode::Normal, None),
        Err(err) => (
            Mode::LowCompute,
            Some(format!(
                "cannot read {} ({err}): treating it as low-compute",
                paths.mode.display()
            )),
        ),
        Ok(bytes) => (
            Mode::LowCompute,
            (!holds_low_compute(&bytes)).then(|| {
                format!(
                    "unexpected mode file {}: treating it as low-compute",
                    paths.mode.display()
                )
            }),
        ),
    }
}

/// Whether a mode file's content is exactly `low-compute` on one line.
fn holds_low_compute(bytes: &[u8]) -> bool {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    line == LOW_COMPUTE_TEXT.as_bytes()
}

/// Switch to `mode`: write the mode file whole, or remove it.
pub fn write_mode(paths: &Paths, mode: Mode) -> io::Result<()> {
    match mode {
        Mode::Normal => remove_if_exists(&paths.mode),
        Mode::LowCompute => {
            paths.ensure()?;
            write_atomic(&paths.mode, format!("{LOW_COMPUTE_TEXT}\n").as_bytes())
        }
    }
}

/// The variables to set in a job's environment to hold it to a parallelism of
/// `n`, read through `get`: each parallelism variable capped at `n` (a lower
/// count already set is kept, as `RUST_TEST_THREADS=1` serializes tests that
/// need it), and `MAKEFLAGS` with a `-j` cap, left out when it is not UTF-8.
pub fn capped_env(
    get: impl Fn(&str) -> Option<OsString>,
    n: usize,
) -> Vec<(&'static str, OsString)> {
    let mut vars: Vec<(&'static str, OsString)> = PARALLELISM_VARS
        .iter()
        .filter(|var| !count_within(get(var).as_deref(), n))
        .map(|var| (*var, OsString::from(n.to_string())))
        .collect();
    let makeflags = get("MAKEFLAGS").unwrap_or_default();
    if let Some(flags) = makeflags.to_str() {
        vars.push(("MAKEFLAGS", OsString::from(cap_makeflags(flags, n))));
    }
    vars
}

/// Whether `value` is a count from 1 to `n`: ASCII digits only.
fn count_within(value: Option<&OsStr>, n: usize) -> bool {
    value
        .and_then(OsStr::to_str)
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .is_some_and(|s| s.parse::<usize>().is_ok_and(|v| (1..=n).contains(&v)))
}

/// `flags` with `-jN` added after make's flag words and before any
/// ` -- VAR=value` part (appended after it, `-jN` would become part of a
/// variable's value), unless they already hold a count from 1 to `n`: `-jN`,
/// `-j N`, `--jobs=N` or `--jobs N`. A bare `-j` (unlimited) is capped.
pub fn cap_makeflags(flags: &str, n: usize) -> String {
    let padded = format!(" {flags} ");
    let (head, tail) = match padded.split_once(" -- ") {
        Some((head, rest)) => match rest.trim_end_matches(' ') {
            "" => (head, " --".to_owned()),
            rest => (head, format!(" -- {rest}")),
        },
        None => (padded.as_str(), String::new()),
    };
    let mut words: Vec<&str> = head.split_whitespace().collect();
    let mut jobs: Option<&str> = None;
    let mut split = false;
    for &w in &words {
        if split {
            split = false;
            if !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()) {
                jobs = Some(w);
                continue;
            }
        }
        if w == "-j" || w == "--jobs" {
            jobs = Some("");
            split = true;
        } else if let Some(count) = w.strip_prefix("--jobs=") {
            jobs = Some(count);
        } else if let Some(count) = w.strip_prefix("-j") {
            jobs = Some(count);
        }
    }
    let cap = format!("-j{n}");
    if !count_within(jobs.map(OsStr::new), n) {
        words.push(&cap);
    }
    format!("{}{tail}", words.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn makeflags_get_a_cap_in_the_right_place() {
        // The bash suite's case_low_compute_makeflags shapes, which it also
        // ran through make.
        for (shape, want) in [
            ("", "-j2"),
            ("k", "k -j2"),
            ("-j1", "-j1"),
            ("-j8", "-j8 -j2"),
            ("-j", "-j -j2"),
            ("-j 1", "-j 1"),
            ("--jobs 1", "--jobs 1"),
            ("--jobs=1", "--jobs=1"),
            ("-j 8", "-j 8 -j2"),
            ("k -- FOO=bar", "k -j2 -- FOO=bar"),
            (" -- FOO=bar", "-j2 -- FOO=bar"),
            ("k -j1 -- FOO=bar", "k -j1 -- FOO=bar"),
            ("-k --no-print-directory", "-k --no-print-directory -j2"),
            ("-j0", "-j0 -j2"),
            ("--", "-j2 --"),
            ("k --", "k -j2 --"),
        ] {
            assert_eq!(cap_makeflags(shape, 2), want, "MAKEFLAGS {shape:?}");
        }
    }

    #[test]
    fn a_lower_count_is_kept_and_anything_else_capped() {
        let set: HashMap<&str, &str> = [
            ("CARGO_BUILD_JOBS", "7"),
            ("RUST_TEST_THREADS", "1"),
            ("RAYON_NUM_THREADS", "0"),
            ("GOMAXPROCS", "two"),
            ("CMAKE_BUILD_PARALLEL_LEVEL", "2"),
        ]
        .into();
        let vars = capped_env(|k| set.get(k).map(OsString::from), 2);
        let got: HashMap<_, _> = vars.into_iter().collect();
        assert_eq!(got.get("CARGO_BUILD_JOBS"), Some(&OsString::from("2")));
        assert_eq!(got.get("RUST_TEST_THREADS"), None);
        assert_eq!(got.get("RAYON_NUM_THREADS"), Some(&OsString::from("2")));
        assert_eq!(got.get("GOMAXPROCS"), Some(&OsString::from("2")));
        assert_eq!(got.get("CMAKE_BUILD_PARALLEL_LEVEL"), None);
        assert_eq!(got.get("MAKEFLAGS"), Some(&OsString::from("-j2")));

        let unset: HashMap<_, _> = capped_env(|_| None, 2).into_iter().collect();
        for var in PARALLELISM_VARS {
            assert_eq!(unset.get(var), Some(&OsString::from("2")), "{var}");
        }

        let low: HashMap<_, _> =
            capped_env(|k| set.get(k).map(OsString::from), LOW_COMPUTE_PARALLELISM)
                .into_iter()
                .collect();
        assert_eq!(low.get("CARGO_BUILD_JOBS"), Some(&OsString::from("1")));
        assert_eq!(low.get("RUST_TEST_THREADS"), None);
        assert_eq!(low.get("RAYON_NUM_THREADS"), Some(&OsString::from("1")));
        assert_eq!(low.get("GOMAXPROCS"), Some(&OsString::from("1")));
        assert_eq!(
            low.get("CMAKE_BUILD_PARALLEL_LEVEL"),
            Some(&OsString::from("1"))
        );
        assert_eq!(low.get("MAKEFLAGS"), Some(&OsString::from("-j1")));
    }

    #[test]
    fn mode_file_reads_and_writes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        assert_eq!(read_mode(&paths), Mode::Normal, "no file is normal");
        write_mode(&paths, Mode::LowCompute).unwrap();
        assert_eq!(fs::read(&paths.mode).unwrap(), b"low-compute\n");
        assert_eq!(read_mode(&paths), Mode::LowCompute);
        write_mode(&paths, Mode::Normal).unwrap();
        assert!(!paths.mode.exists());
        assert_eq!(read_mode(&paths), Mode::Normal);
        write_mode(&paths, Mode::Normal).unwrap();
    }

    #[test]
    fn only_low_compute_on_one_line_reads_cleanly() {
        for ok in [&b"low-compute\n"[..], b"low-compute", b"low-compute\r\n"] {
            assert!(holds_low_compute(ok), "{ok:?}");
        }
        for damaged in [&b""[..], b"normal", b"normal-ish\n", b"low-compute\n\n"] {
            assert!(!holds_low_compute(damaged), "{damaged:?}");
        }
    }

    #[test]
    fn a_damaged_mode_file_reads_as_low_compute() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().to_owned());
        for content in ["normal", "", "normal-ish\n"] {
            fs::write(&paths.mode, content).unwrap();
            assert_eq!(read_mode(&paths), Mode::LowCompute, "{content:?}");
        }
        // A directory in its place cannot be read, and is not normal either.
        fs::remove_file(&paths.mode).unwrap();
        fs::create_dir(&paths.mode).unwrap();
        assert_eq!(read_mode(&paths), Mode::LowCompute);
    }
}
