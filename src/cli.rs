//! Command-line argument definitions, shell completion generation, and man page
//! rendering for `gatr`.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use clap::error::{ContextKind, ContextValue};
use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{Shell, generate};

use crate::gpu::CardName;
use crate::hold::DiskLimit;
use crate::rank::Priority;
use crate::size::Size;

/// `gatr`'s command line. Its `--help` summary is the package `description` in
/// `Cargo.toml` (`about` with no value), not this comment.
#[derive(Debug, Parser)]
#[command(name = "gatr", version, about, long_about = None)]
pub struct Cli {
    /// Subcommand to run.
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Emit shell completions to stdout and exit.
    #[arg(long, value_enum, value_name = "SHELL", exclusive = true)]
    pub completions: Option<ShellArg>,

    /// Emit the roff man page to stdout and exit.
    #[arg(long, exclusive = true)]
    pub man: bool,

    /// Write the man pages of gatr and its subcommands into DIR and exit.
    #[arg(long, value_name = "DIR", exclusive = true)]
    pub man_dir: Option<PathBuf>,
}

/// Top-level subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run COMMAND as heavy work: it shares the machine with other jobs and
    /// waits while a measurement holds the lock.
    Job {
        /// A short description of the work, shown by `status`.
        #[arg(long, value_name = "TEXT")]
        what: Option<String>,

        /// What the job costs the machine; medium without it. Medium and
        /// large jobs each have a limit and a queue of their own (`gatr
        /// limit`).
        #[arg(long, value_enum, value_name = "SIZE")]
        size: Option<Size>,

        /// How soon the job is needed; normal without it. Among the jobs
        /// waiting for the same limit, the higher ones start first.
        #[arg(long, value_enum, value_name = "LEVEL")]
        priority: Option<Priority>,

        /// The job uses the GPU: it takes every graphics card, or with
        /// `=NAME` that one, and runs beside no other job that takes the same.
        /// The name is one the jobs of this machine agree on, in upper or lower
        /// case: ASCII letters, digits, `.`, `_`, `-` and `:`.
        #[arg(long, value_name = "NAME", num_args = 0..=1, require_equals = true)]
        gpu: Option<Option<CardName>>,

        /// The command to run, with its arguments. Options stop at `--` or at
        /// the first word that is not an option.
        #[arg(
            required = true,
            trailing_var_arg = true,
            value_name = "COMMAND",
            value_parser = clap::value_parser!(OsString)
        )]
        command: Vec<OsString>,
    },
    /// Run COMMAND as a measurement: take the lock, wait for running jobs to
    /// drain, run it, and release the lock.
    Perf {
        #[command(flatten)]
        opts: MeasureOpts,

        /// The command to run, with its arguments. Options stop at `--` or at
        /// the first word that is not an option.
        #[arg(
            required = true,
            trailing_var_arg = true,
            value_name = "COMMAND",
            value_parser = clap::value_parser!(OsString)
        )]
        command: Vec<OsString>,
    },
    /// Take the lock for a measurement spanning several commands and print its
    /// id.
    PerfAcquire {
        #[command(flatten)]
        opts: MeasureOpts,
    },
    /// Move the expiry of a measurement's lock (`perf` or `perf-acquire`).
    PerfExtend {
        /// The measurement's id: the one `perf-acquire` printed, or
        /// `GATR_PERF_ID` inside `gatr perf`.
        id: String,

        /// Minutes from now until the lock expires.
        #[arg(long, value_name = "MIN", value_parser = parse_minutes)]
        expires: Option<u32>,
    },
    /// Release a lock taken with `perf-acquire`.
    PerfRelease {
        /// The id `perf-acquire` printed.
        id: String,
    },
    /// Change the priority of a job or measurement that still waits.
    Priority {
        /// Its id, as `status` shows it.
        id: String,

        /// The priority to give it.
        #[arg(value_enum, value_name = "LEVEL")]
        level: Priority,
    },
    /// Show whether a new job would start now, the compute mode, who holds the
    /// measurement lock, which jobs are running and who waits.
    Status {
        /// Print one JSON object instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Remove entries left by processes that died.
    Clean,
    /// Show the compute mode, or switch it.
    Mode {
        /// The mode to switch to; omit it to show the current one.
        #[arg(value_enum)]
        mode: Option<ModeArg>,
    },
    /// Show or set how many medium or large jobs may run at once, and whether
    /// they wait while the disk is busy.
    Limit {
        #[command(subcommand)]
        limit: LimitCommand,
    },
    /// Internal: the detached process that holds a `perf-acquire` lock.
    #[command(name = HOLD_SUBCOMMAND, hide = true)]
    Hold {
        #[command(flatten)]
        opts: MeasureOpts,
    },
}

/// The hidden subcommand `perf-acquire` re-runs `gatr` with to hold its lock.
pub const HOLD_SUBCOMMAND: &str = "__hold";

/// Options shared by the measurements, `perf` and `perf-acquire`.
#[derive(Debug, Clone, Args)]
pub struct MeasureOpts {
    /// A short description of the measurement, shown by `status`.
    #[arg(long, value_name = "TEXT")]
    pub what: Option<String>,

    /// Minutes until the lock expires, counted from the end of the drain.
    #[arg(long, value_name = "MIN", value_parser = parse_minutes)]
    pub expires: Option<u32>,

    /// Minutes to wait for the running jobs before giving up, counted from
    /// when no queued job goes before the measurement any more.
    #[arg(long, value_name = "MIN", value_parser = parse_minutes)]
    pub drain: Option<u32>,

    /// How soon the measurement is needed; normal without it. It lets the
    /// queued jobs of a higher priority go first, and those of its own that
    /// came before it.
    #[arg(long, value_enum, value_name = "LEVEL")]
    pub priority: Option<Priority>,
}

/// The limits `gatr limit` shows and sets.
#[derive(Debug, Subcommand)]
pub enum LimitCommand {
    /// Show or set how many medium jobs may run at once.
    Medium(LimitOpts),
    /// Show or set how many large jobs may run at once.
    Large(LimitOpts),
    /// Show or set whether a medium or large job waits, for a limited time,
    /// while its disk is busy and another one runs. Off unless turned on.
    Disk {
        /// Omit it to show what is set.
        #[arg(value_enum)]
        limit: Option<DiskLimit>,
    },
}

/// What `gatr limit medium` and `gatr limit large` take.
#[derive(Debug, Clone, Args)]
pub struct LimitOpts {
    /// A number of jobs, or `off` for the default, which follows from the
    /// CPUs and the memory of the machine; omit it to show the limit set.
    #[arg(value_name = "N|off", value_parser = parse_limit)]
    pub limit: Option<LimitArg>,
}

/// The limit `gatr limit` sets on a lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitArg {
    /// No limit of its own: the default one.
    Off,
    /// This many jobs.
    Jobs(u32),
}

/// Parse a limit: `off`, or ASCII digits only, at least 1.
fn parse_limit(s: &str) -> Result<LimitArg, String> {
    if s == "off" {
        return Ok(LimitArg::Off);
    }
    crate::budget::parse_count(s)
        .map(LimitArg::Jobs)
        .ok_or_else(|| "takes a whole number of jobs, at least 1, or `off`".to_owned())
}

/// Compute modes `gatr mode` switches between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModeArg {
    /// Agent work runs unrestricted.
    Normal,
    /// Agent work is capped while the user needs the machine.
    #[value(alias = "gaming")]
    LowCompute,
}

/// Supported completion target shells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ShellArg {
    Bash,
    Zsh,
    Fish,
    Powershell,
    Elvish,
    Nushell,
}

/// Parse a whole number of minutes: ASCII digits only, so a sign, a fraction
/// or a unit suffix is a usage error rather than something silently reread.
fn parse_minutes(s: &str) -> Result<u32, String> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("takes whole minutes".to_owned());
    }
    s.parse()
        .map_err(|err| format!("takes whole minutes: {err}"))
}

impl Cli {
    /// Parse `args`, the program's name first. An option or subcommand that
    /// was removed is refused with what replaced it.
    pub fn from_args(
        args: impl IntoIterator<Item = impl Into<OsString> + Clone>,
    ) -> Result<Self, clap::Error> {
        let cli = Self::try_parse_from(args).map_err(name_the_replacement)?;
        cli.validate()?;
        Ok(cli)
    }

    /// Reject combinations clap's `exclusive = true` does not catch on its own
    /// (`--completions`, `--man` or `--man-dir` combined with a subcommand).
    fn validate(&self) -> Result<(), clap::Error> {
        if self.command.is_some() {
            for (given, flag) in [
                (self.completions.is_some(), "--completions <SHELL>"),
                (self.man, "--man"),
                (self.man_dir.is_some(), "--man-dir <DIR>"),
            ] {
                if given {
                    return Err(Self::command().error(
                        clap::error::ErrorKind::ArgumentConflict,
                        format!("the argument '{flag}' cannot be used with a subcommand"),
                    ));
                }
            }
        }
        Ok(())
    }
}

/// `err`, with a tip naming what replaced the option or subcommand it refuses,
/// if that was one of gatr 0.2.0's: `job --slots` or `limit jobs`.
fn name_the_replacement(mut err: clap::Error) -> clap::Error {
    let refused = |kind| match err.get(kind) {
        Some(ContextValue::String(refused)) => Some(refused.as_str()),
        _ => None,
    };
    // clap tells which subcommand refused it only in the usage line it shows:
    // `Usage: gatr job [OPTIONS] ...`.
    let usage = match err.get(ContextKind::Usage) {
        Some(ContextValue::StyledStr(usage)) => usage.to_string(),
        _ => return err,
    };
    let tip = match usage.split_whitespace().nth(2) {
        Some("job") if refused(ContextKind::InvalidArg) == Some("--slots") => {
            "`--slots` is gone: say what the job costs with `--size small|medium|large`"
        }
        Some("limit") if refused(ContextKind::InvalidSubcommand) == Some("jobs") => {
            "`limit jobs` is gone: use `gatr limit medium N|off` and `gatr limit large N|off`"
        }
        _ => return err,
    };
    err.insert(
        ContextKind::Suggested,
        ContextValue::StyledStrs(vec![tip.into()]),
    );
    err
}

/// Write shell completion definitions for `shell` to `out`.
///
/// `clap_complete` panics when its writer fails, so the definitions are
/// generated into memory first and only the copy to `out` can fail, as an
/// error the caller reports.
pub fn write_completions(shell: ShellArg, out: &mut impl Write) -> io::Result<()> {
    let full = Cli::command();
    // Only the root's hidden subcommands are filtered out, none further down.
    let mut cmd = clap::Command::new("gatr")
        .version(env!("CARGO_PKG_VERSION"))
        .args(full.get_arguments().cloned())
        .subcommands(
            full.get_subcommands()
                .filter(|sub| !sub.is_hide_set())
                .cloned(),
        );
    if let Some(about) = full.get_about() {
        cmd = cmd.about(about.clone());
    }
    let mut buf = Vec::new();
    match shell {
        ShellArg::Bash => generate(Shell::Bash, &mut cmd, "gatr", &mut buf),
        ShellArg::Zsh => generate(Shell::Zsh, &mut cmd, "gatr", &mut buf),
        ShellArg::Fish => generate(Shell::Fish, &mut cmd, "gatr", &mut buf),
        ShellArg::Powershell => generate(Shell::PowerShell, &mut cmd, "gatr", &mut buf),
        ShellArg::Elvish => generate(Shell::Elvish, &mut cmd, "gatr", &mut buf),
        ShellArg::Nushell => generate(clap_complete_nushell::Nushell, &mut cmd, "gatr", &mut buf),
    }
    out.write_all(&buf)?;
    out.flush()
}

/// Write the roff man page `gatr.1`, as [`write_man_dir`] writes it, to `out`.
pub fn write_man(out: &mut impl Write) -> io::Result<()> {
    // No `help` subcommand, as in `generate_to`: it has no page to point at.
    clap_mangen::Man::new(Cli::command().disable_help_subcommand(true)).render(out)?;
    out.flush()
}

/// Write the man page of `gatr` and of each of its visible subcommands, nested
/// ones included, into `dir`, which must exist: `gatr.1`, `gatr-job.1`,
/// `gatr-limit-medium.1` and so on.
pub fn write_man_dir(dir: &Path) -> io::Result<()> {
    clap_mangen::generate_to(Cli::command(), dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    fn parse(args: &[&str]) -> Result<Command, clap::Error> {
        let cli = Cli::from_args(std::iter::once("gatr").chain(args.iter().copied()))?;
        Ok(cli.command.expect("a subcommand was given"))
    }

    fn os(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn clap_command_debug_assertions_pass() {
        Cli::command().debug_assert();
    }

    #[test]
    fn options_stop_at_the_first_non_option_word() {
        let Command::Job { what, command, .. } = parse(&[
            "job",
            "--what",
            "build",
            "cargo",
            "test",
            "--release",
            "--what",
            "x",
        ])
        .unwrap() else {
            panic!("expected job");
        };
        assert_eq!(what.as_deref(), Some("build"));
        assert_eq!(command, os(&["cargo", "test", "--release", "--what", "x"]));
    }

    #[test]
    fn everything_after_the_command_word_passes_through() {
        let words = ["cargo", "--help", "--", "-V"];
        let Command::Job { command, .. } = parse(&["job", "cargo", "--help", "--", "-V"]).unwrap()
        else {
            panic!("expected job");
        };
        assert_eq!(command, os(&words));

        let Command::Perf { command, .. } =
            parse(&["perf", "cargo", "--help", "--", "-V"]).unwrap()
        else {
            panic!("expected perf");
        };
        assert_eq!(command, os(&words));
    }

    #[test]
    fn options_stop_at_double_dash() {
        let Command::Job { what, command, .. } =
            parse(&["job", "--what", "w", "--", "--what", "-x", "007"]).unwrap()
        else {
            panic!("expected job");
        };
        assert_eq!(what.as_deref(), Some("w"));
        assert_eq!(command, os(&["--what", "-x", "007"]));

        let Command::Perf { command, .. } = parse(&["perf", "--", "--", "a"]).unwrap() else {
            panic!("expected perf");
        };
        assert_eq!(command, os(&["--", "a"]));
    }

    #[test]
    fn job_and_perf_require_a_command() {
        for args in [&["job"][..], &["job", "--"], &["perf", "--what", "x"]] {
            let err = parse(args).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::MissingRequiredArgument, "{args:?}");
        }
    }

    #[test]
    fn minutes_are_whole_numbers() {
        let Command::Perf { opts, .. } =
            parse(&["perf", "--expires", "007", "--drain", "0", "true"]).unwrap()
        else {
            panic!("expected perf");
        };
        assert_eq!(opts.expires, Some(7));
        assert_eq!(opts.drain, Some(0));

        for bad in ["", "1.5", "+5", "-1", "5m", " 5", "4294967296"] {
            assert!(
                parse(&["perf", "--expires", bad, "true"]).is_err(),
                "--expires {bad:?} should be rejected"
            );
            assert!(
                parse(&["perf-extend", "id", "--expires", bad]).is_err(),
                "perf-extend --expires {bad:?} should be rejected"
            );
            assert!(
                parse(&["perf-acquire", "--drain", bad]).is_err(),
                "--drain {bad:?} should be rejected"
            );
        }
        assert_eq!(parse_minutes("4294967295"), Ok(u32::MAX));
    }

    #[test]
    fn unknown_options_are_usage_errors() {
        for args in [
            &["job", "--bogus", "true"][..],
            &["job", "--expires", "5", "true"],
            &["job", "--drain", "5", "true"],
            &["perf-extend", "id", "--drain", "5"],
            &["perf-acquire", "--bogus"],
            &["status", "--bogus"],
            &["--bogus"],
        ] {
            let err = parse(args).unwrap_err();
            assert_eq!(err.kind(), ErrorKind::UnknownArgument, "{args:?}");
            assert_eq!(err.exit_code(), i32::from(crate::exit::USAGE), "{args:?}");
        }
    }

    #[test]
    fn extra_positionals_are_usage_errors() {
        for args in [
            &["perf-acquire", "true"][..],
            &["perf-extend", "id", "extra"],
            &["perf-release", "id", "extra"],
            &["status", "extra"],
            &["clean", "extra"],
            &["mode", "normal", "extra"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
        assert!(parse(&["perf-extend"]).is_err());
        assert!(parse(&["perf-release"]).is_err());
    }

    #[test]
    fn perf_extend_and_release_take_an_id() {
        let Command::PerfExtend { id, expires } =
            parse(&["perf-extend", "abc", "--expires", "30"]).unwrap()
        else {
            panic!("expected perf-extend");
        };
        assert_eq!((id.as_str(), expires), ("abc", Some(30)));

        let Command::PerfRelease { id } = parse(&["perf-release", "abc"]).unwrap() else {
            panic!("expected perf-release");
        };
        assert_eq!(id, "abc");
    }

    #[test]
    fn status_takes_json() {
        assert!(matches!(
            parse(&["status"]).unwrap(),
            Command::Status { json: false }
        ));
        assert!(matches!(
            parse(&["status", "--json"]).unwrap(),
            Command::Status { json: true }
        ));
    }

    #[test]
    fn the_holder_subcommand_is_hidden() {
        let cmd = Cli::command();
        let hold = cmd
            .find_subcommand(HOLD_SUBCOMMAND)
            .expect("the holder subcommand exists");
        assert!(hold.is_hide_set());
        let Command::Hold { opts } = parse(&[HOLD_SUBCOMMAND, "--drain", "3"]).unwrap() else {
            panic!("expected the holder");
        };
        assert_eq!(opts.drain, Some(3));
    }

    #[test]
    fn mode_values_and_gaming_alias() {
        let mode_of = |args: &[&str]| match parse(args).unwrap() {
            Command::Mode { mode } => mode,
            other => panic!("expected mode, got {other:?}"),
        };
        assert_eq!(mode_of(&["mode"]), None);
        assert_eq!(mode_of(&["mode", "normal"]), Some(ModeArg::Normal));
        assert_eq!(mode_of(&["mode", "low-compute"]), Some(ModeArg::LowCompute));
        assert_eq!(mode_of(&["mode", "gaming"]), Some(ModeArg::LowCompute));
        assert_eq!(
            parse(&["mode", "turbo"]).unwrap_err().kind(),
            ErrorKind::InvalidValue
        );
    }

    #[test]
    fn a_job_takes_one_of_three_sizes_or_none() {
        let size_of = |args: &[&str]| match parse(args).unwrap() {
            Command::Job { size, .. } => size,
            other => panic!("expected job, got {other:?}"),
        };
        assert_eq!(size_of(&["job", "true"]), None);
        for (word, size) in [
            ("small", Size::Small),
            ("medium", Size::Medium),
            ("large", Size::Large),
        ] {
            assert_eq!(size_of(&["job", "--size", word, "true"]), Some(size));
        }
        assert_eq!(
            parse(&["job", "--size", "huge", "true"])
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidValue
        );
    }

    #[test]
    fn a_priority_is_one_of_three_levels() {
        let given = |args: &[&str]| match parse(args).unwrap() {
            Command::Job { priority, .. } => priority,
            Command::Perf { opts, .. } | Command::PerfAcquire { opts } | Command::Hold { opts } => {
                opts.priority
            }
            Command::Priority { level, .. } => Some(level),
            other => panic!("{other:?} takes no priority"),
        };
        for (name, level) in [
            ("low", Priority::Low),
            ("normal", Priority::Normal),
            ("high", Priority::High),
        ] {
            let level = Some(level);
            for args in [
                &["job", "--priority", name, "true"][..],
                &["perf", "--priority", name, "true"],
                &["perf-acquire", "--priority", name],
                &[HOLD_SUBCOMMAND, "--priority", name],
                &["priority", "id", name],
            ] {
                assert_eq!(given(args), level, "{args:?}");
            }
        }
        assert_eq!(given(&["job", "true"]), None);
        assert_eq!(given(&["perf", "true"]), None);
        for args in [
            &["job", "--priority", "urgent", "true"][..],
            &["perf", "--priority", "High", "true"],
            &["priority", "id", ""],
        ] {
            let kind = parse(args).unwrap_err().kind();
            assert_eq!(kind, ErrorKind::InvalidValue, "{args:?}");
        }
        assert!(parse(&["priority", "id"]).is_err());
    }

    #[test]
    fn a_card_is_named_only_after_an_equals_sign() {
        let given = |args: &[&str]| match parse(args).unwrap() {
            Command::Job { gpu, command, .. } => (gpu, command),
            other => panic!("expected job, got {other:?}"),
        };
        let card = || Some(Some("a".parse().unwrap()));
        for (args, gpu) in [
            (&["job", "cargo", "test"][..], None),
            (&["job", "--gpu", "cargo", "test"], Some(None)),
            (&["job", "--gpu", "--", "cargo", "test"], Some(None)),
            (&["job", "--gpu=a", "cargo", "test"], card()),
            (&["job", "--gpu=A", "--", "cargo", "test"], card()),
        ] {
            assert_eq!(given(args), (gpu, os(&["cargo", "test"])), "{args:?}");
        }
        for blank in ["--gpu=", "--gpu= "] {
            let err = parse(&["job", blank, "true"]).unwrap_err();
            assert_eq!(err.exit_code(), i32::from(crate::exit::USAGE), "{blank:?}");
        }
    }

    #[test]
    fn a_limit_takes_a_count_or_off() {
        for lane in ["medium", "large"] {
            let limit_of = |args: &[&str]| match (lane, parse(args).unwrap()) {
                (
                    "medium",
                    Command::Limit {
                        limit: LimitCommand::Medium(opts),
                    },
                )
                | (
                    "large",
                    Command::Limit {
                        limit: LimitCommand::Large(opts),
                    },
                ) => opts.limit,
                (_, other) => panic!("expected limit {lane}, got {other:?}"),
            };
            assert_eq!(limit_of(&["limit", lane]), None);
            assert_eq!(limit_of(&["limit", lane, "4"]), Some(LimitArg::Jobs(4)));
            assert_eq!(limit_of(&["limit", lane, "007"]), Some(LimitArg::Jobs(7)));
            assert_eq!(limit_of(&["limit", lane, "off"]), Some(LimitArg::Off));
            for bad in ["", "0", "Off", "none", "2.5", "+2", "4294967296"] {
                assert_eq!(
                    parse(&["limit", lane, bad]).unwrap_err().kind(),
                    ErrorKind::ValueValidation,
                    "{bad:?}"
                );
            }
            // Taken for an option, which `limit` has none of.
            assert!(parse(&["limit", lane, "-2"]).is_err());
            assert!(parse(&["limit", lane, "2", "3"]).is_err());
        }
        assert!(parse(&["limit"]).is_err());
    }

    #[test]
    fn the_disk_limit_is_turned_on_or_off() {
        let limit_of = |args: &[&str]| match parse(args).unwrap() {
            Command::Limit {
                limit: LimitCommand::Disk { limit },
            } => limit,
            other => panic!("expected limit disk, got {other:?}"),
        };
        assert_eq!(limit_of(&["limit", "disk"]), None);
        assert_eq!(limit_of(&["limit", "disk", "on"]), Some(DiskLimit::On));
        assert_eq!(limit_of(&["limit", "disk", "off"]), Some(DiskLimit::Off));
        for bad in ["", "Off", "0", "2"] {
            assert!(parse(&["limit", "disk", bad]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn what_was_removed_is_refused_with_its_replacement() {
        for (args, replacement) in [
            (&["job", "--slots", "2", "true"][..], "--size"),
            (&["job", "--slots=2", "--", "true"], "--size"),
            (&["job", "--what", "w", "--slots"], "--size"),
            (&["limit", "jobs"], "gatr limit medium"),
            (&["limit", "jobs", "4"], "gatr limit large"),
            (&["limit", "jobs", "off"], "gatr limit large"),
        ] {
            let err = parse(args).unwrap_err();
            assert_eq!(err.exit_code(), i32::from(crate::exit::USAGE), "{args:?}");
            let text = err.to_string();
            assert!(text.contains(replacement), "{args:?}: {text}");
        }
        // Nothing else gets a tip, nor the same words anywhere else.
        for args in [
            &["job", "--bogus", "true"][..],
            &["jobs"],
            &["help", "jobs"],
            &["perf", "--slots", "2", "true"],
            &["status", "--slots"],
            &["--slots", "2", "job", "true"],
            &["limit", "--slots"],
            &["limit", "medium", "--slots"],
        ] {
            let text = parse(args).unwrap_err().to_string();
            assert!(!text.contains("is gone"), "{args:?}: {text}");
        }
        // The command's own options are its own.
        assert!(parse(&["job", "make", "--slots", "2"]).is_ok());
    }

    #[test]
    fn completions_and_man_emit_non_empty_output() {
        for shell in [
            ShellArg::Bash,
            ShellArg::Zsh,
            ShellArg::Fish,
            ShellArg::Powershell,
            ShellArg::Elvish,
            ShellArg::Nushell,
        ] {
            let mut buf = Vec::new();
            write_completions(shell, &mut buf).unwrap();
            let text = String::from_utf8(buf).unwrap();
            assert!(
                text.contains("perf-release"),
                "{shell:?} lost a subcommand:\n{text}"
            );
            assert!(
                !text.contains(HOLD_SUBCOMMAND),
                "{shell:?} offers a hidden subcommand:\n{text}"
            );
        }

        let mut man_buf = Vec::new();
        write_man(&mut man_buf).unwrap();
        let man_text = String::from_utf8(man_buf).unwrap();
        assert!(man_text.contains(".TH gatr 1"), "missing roff header");
    }

    /// A writer whose every write fails, like stdout into a closed pipe.
    struct BrokenPipe;

    impl Write for BrokenPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    #[test]
    fn completions_and_man_report_a_failed_write_instead_of_panicking() {
        for shell in [
            ShellArg::Bash,
            ShellArg::Zsh,
            ShellArg::Fish,
            ShellArg::Powershell,
            ShellArg::Elvish,
            ShellArg::Nushell,
        ] {
            let err = write_completions(shell, &mut BrokenPipe).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::BrokenPipe, "{shell:?}");
        }
        let err = write_man(&mut BrokenPipe).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn completions_and_man_are_mutually_exclusive_with_other_args() {
        assert!(Cli::try_parse_from(["gatr", "--completions", "bash", "--man"]).is_err());

        let with_subcmd = Cli::try_parse_from(["gatr", "--completions", "bash", "status"]).unwrap();
        assert!(with_subcmd.validate().is_err());

        let man_with_subcmd = Cli::try_parse_from(["gatr", "--man", "status"]).unwrap();
        assert!(man_with_subcmd.validate().is_err());

        assert!(Cli::try_parse_from(["gatr", "--man-dir", "d", "--man"]).is_err());
        assert!(Cli::try_parse_from(["gatr", "--man-dir", "d", "--completions", "bash"]).is_err());

        let man_dir_with_subcmd =
            Cli::try_parse_from(["gatr", "--man-dir", "d", "status"]).unwrap();
        assert!(man_dir_with_subcmd.validate().is_err());
    }
}
