//! Command-line argument definitions, shell completion generation, and man page
//! rendering for `gatr`.

use std::ffi::OsString;
use std::io::{self, Write};

use clap::{Args, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::{Shell, generate};

/// One machine-wide readers/writer lock between heavy agent work and
/// performance measurements.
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

        /// The job slots it holds against the job budget (`gatr limit jobs`),
        /// and so its share of the CPUs under one.
        #[arg(long, value_name = "K", default_value_t = crate::budget::DEFAULT_SLOTS, value_parser = parse_slots)]
        slots: u32,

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
    /// Show the compute mode, who holds the measurement lock, and which jobs
    /// are running.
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
    /// Show or set a machine-wide limit on jobs.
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

    /// Minutes to wait for jobs before giving up: the jobs queued before the
    /// measurement, then the running ones, on one clock that stops while it
    /// waits on another measurement.
    #[arg(long, value_name = "MIN", value_parser = parse_minutes)]
    pub drain: Option<u32>,
}

/// The limits `gatr limit` shows and sets.
#[derive(Debug, Subcommand)]
pub enum LimitCommand {
    /// Show the job budget, or set it: the job slots the running jobs may
    /// hold between them, or `off` for no budget.
    Jobs {
        /// A number of slots, or `off`; omit it to show the current budget.
        #[arg(value_name = "N|off", value_parser = parse_budget)]
        budget: Option<BudgetArg>,
    },
    /// Show the memory cap, or set it: how much memory the running jobs may
    /// use together, or `off` for no cap.
    Memory {
        /// A size with a `K`, `M`, `G` or `T` suffix (powers of 1024), large
        /// enough for `gatr` to run under, or `off`; omit it to show the
        /// current cap.
        #[arg(value_name = "SIZE|off", value_parser = parse_memory)]
        cap: Option<MemoryArg>,
    },
}

/// The memory cap `gatr limit memory` sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryArg {
    /// No cap.
    Off,
    /// This many bytes for the jobs together.
    Bytes(u64),
}

/// Parse a memory cap: `off`, or a size as [`crate::memory::parse_size`]
/// takes it, of at least [`crate::memory::MIN_CAP`].
fn parse_memory(s: &str) -> Result<MemoryArg, String> {
    use crate::memory::{MIN_CAP, format_size, parse_size};
    if s == "off" {
        return Ok(MemoryArg::Off);
    }
    let Some(bytes) = parse_size(s) else {
        return Err(
            "takes a size with a K, M, G or T suffix (powers of 1024), such as \
                    16G, or `off`"
                .to_owned(),
        );
    };
    if bytes < MIN_CAP {
        return Err(format!(
            "takes a cap of at least {}: gatr itself runs under it",
            format_size(MIN_CAP)
        ));
    }
    Ok(MemoryArg::Bytes(bytes))
}

/// The job budget `gatr limit jobs` sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetArg {
    /// No budget: any number of jobs run at once.
    Off,
    /// This many job slots.
    Slots(u32),
}

/// Parse a job budget: `off`, or a count as [`parse_slots`] takes it.
fn parse_budget(s: &str) -> Result<BudgetArg, String> {
    if s == "off" {
        return Ok(BudgetArg::Off);
    }
    parse_slots(s)
        .map(BudgetArg::Slots)
        .map_err(|_| "takes a whole number of slots, at least 1, or `off`".to_owned())
}

/// Parse a count of job slots: ASCII digits only, at least 1.
fn parse_slots(s: &str) -> Result<u32, String> {
    crate::budget::parse_count(s)
        .ok_or_else(|| "takes a whole number of slots, at least 1".to_owned())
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
    /// Reject combinations clap's `exclusive = true` does not catch on its own
    /// (such as `--completions` or `--man` combined with a subcommand).
    pub fn validate(&self) -> Result<(), clap::Error> {
        if self.command.is_some() {
            if self.completions.is_some() {
                return Err(Self::command().error(
                    clap::error::ErrorKind::ArgumentConflict,
                    "the argument '--completions <SHELL>' cannot be used with a subcommand",
                ));
            }
            if self.man {
                return Err(Self::command().error(
                    clap::error::ErrorKind::ArgumentConflict,
                    "the argument '--man' cannot be used with a subcommand",
                ));
            }
        }
        Ok(())
    }
}

/// Write shell completion definitions for `shell` to `out`.
///
/// `clap_complete` panics when its writer fails, so the definitions are
/// generated into memory first and only the copy to `out` can fail, as an
/// error the caller reports.
pub fn write_completions(shell: ShellArg, out: &mut impl Write) -> io::Result<()> {
    let mut cmd = Cli::command();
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

/// Write the generated roff man page (`gatr.1`) to `out`.
pub fn write_man(out: &mut impl Write) -> io::Result<()> {
    clap_mangen::Man::new(Cli::command()).render(out)?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::ErrorKind;

    fn parse(args: &[&str]) -> Result<Command, clap::Error> {
        let cli = Cli::try_parse_from(std::iter::once("gatr").chain(args.iter().copied()))?;
        cli.validate()?;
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
    fn job_slots_default_to_one_and_are_whole_counts() {
        let slots_of = |args: &[&str]| match parse(args).unwrap() {
            Command::Job { slots, .. } => slots,
            other => panic!("expected job, got {other:?}"),
        };
        assert_eq!(slots_of(&["job", "true"]), 1);
        assert_eq!(slots_of(&["job", "--slots", "3", "true"]), 3);
        assert_eq!(slots_of(&["job", "--slots", "007", "true"]), 7);
        for bad in ["", "0", "-1", "+2", "1.5", "two", "4294967296"] {
            assert!(
                parse(&["job", "--slots", bad, "true"]).is_err(),
                "--slots {bad:?} should be rejected"
            );
        }
    }

    #[test]
    fn limit_jobs_takes_a_count_or_off() {
        let budget_of = |args: &[&str]| match parse(args).unwrap() {
            Command::Limit {
                limit: LimitCommand::Jobs { budget },
            } => budget,
            other => panic!("expected limit jobs, got {other:?}"),
        };
        assert_eq!(budget_of(&["limit", "jobs"]), None);
        assert_eq!(
            budget_of(&["limit", "jobs", "4"]),
            Some(BudgetArg::Slots(4))
        );
        assert_eq!(budget_of(&["limit", "jobs", "off"]), Some(BudgetArg::Off));
        for bad in ["0", "Off", "none", "2.5", "+2"] {
            assert_eq!(
                parse(&["limit", "jobs", bad]).unwrap_err().kind(),
                ErrorKind::ValueValidation,
                "{bad:?}"
            );
        }
        // Taken for an option, which `limit jobs` has none of.
        assert!(parse(&["limit", "jobs", "-2"]).is_err());
        assert!(parse(&["limit"]).is_err());
        assert!(parse(&["limit", "jobs", "2", "3"]).is_err());
    }

    #[test]
    fn limit_memory_takes_a_size_or_off() {
        let cap_of = |args: &[&str]| match parse(args).unwrap() {
            Command::Limit {
                limit: LimitCommand::Memory { cap },
            } => cap,
            other => panic!("expected limit memory, got {other:?}"),
        };
        assert_eq!(cap_of(&["limit", "memory"]), None);
        assert_eq!(
            cap_of(&["limit", "memory", "16G"]),
            Some(MemoryArg::Bytes(16 << 30))
        );
        assert_eq!(
            cap_of(&["limit", "memory", "64m"]),
            Some(MemoryArg::Bytes(64 << 20))
        );
        assert_eq!(cap_of(&["limit", "memory", "off"]), Some(MemoryArg::Off));
        for bad in [
            "0", "16", "67108864", "63M", "65535K", "Off", "1.5G", "16GB", "16 G",
        ] {
            assert_eq!(
                parse(&["limit", "memory", bad]).unwrap_err().kind(),
                ErrorKind::ValueValidation,
                "{bad:?}"
            );
        }
        assert!(parse(&["limit", "memory", "-1G"]).is_err());
        assert!(parse(&["limit", "memory", "1G", "2G"]).is_err());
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
            assert!(!buf.is_empty(), "empty completion output for {shell:?}");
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
    }
}
