#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use gatr::cli::{Cli, Command, write_completions, write_man};
use gatr::exit;

/// Report that `sub` has no implementation in this build, as a usage-class
/// failure.
fn not_implemented(sub: &str) -> ExitCode {
    let _ = writeln!(io::stderr(), "gatr: {sub} is not implemented in this build");
    ExitCode::from(exit::USAGE)
}

fn run_subcommand(cmd: Command) -> ExitCode {
    match cmd {
        Command::Job { .. } => not_implemented("job"),
        Command::Perf { .. } => not_implemented("perf"),
        Command::PerfAcquire { .. } => not_implemented("perf-acquire"),
        Command::PerfExtend { .. } => not_implemented("perf-extend"),
        Command::PerfRelease { .. } => not_implemented("perf-release"),
        Command::Status => not_implemented("status"),
        Command::Clean => not_implemented("clean"),
        Command::Mode { .. } => not_implemented("mode"),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Err(err) = cli.validate() {
        err.exit();
    }

    if let Some(shell) = cli.completions {
        let mut stdout = io::stdout().lock();
        if let Err(err) = write_completions(shell, &mut stdout) {
            let _ = writeln!(io::stderr(), "gatr: failed to write completions: {err}");
            return ExitCode::from(exit::USAGE);
        }
        return ExitCode::SUCCESS;
    }

    if cli.man {
        let mut stdout = io::stdout().lock();
        if let Err(err) = write_man(&mut stdout) {
            let _ = writeln!(io::stderr(), "gatr: failed to write man page: {err}");
            return ExitCode::from(exit::USAGE);
        }
        return ExitCode::SUCCESS;
    }

    match cli.command {
        Some(cmd) => run_subcommand(cmd),
        None => Cli::command()
            .error(
                clap::error::ErrorKind::MissingSubcommand,
                "a subcommand is required",
            )
            .exit(),
    }
}
