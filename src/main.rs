#![forbid(unsafe_code)]

use std::io::{self, Write};
use std::process::ExitCode;

use clap::{CommandFactory, Parser};
use gatr::cli::{Cli, write_completions, write_man, write_man_dir};
use gatr::exit;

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

    if let Some(dir) = &cli.man_dir {
        if let Err(err) = write_man_dir(dir) {
            let _ = writeln!(
                io::stderr(),
                "gatr: failed to write man pages to {}: {err}",
                dir.display()
            );
            return ExitCode::from(exit::USAGE);
        }
        return ExitCode::SUCCESS;
    }

    match cli.command {
        // `process::exit` rather than `ExitCode`, which holds only 8 bits: a
        // Windows command's status is 32. Everything is dropped by now.
        Some(cmd) => std::process::exit(gatr::run(cmd)),
        None => Cli::command()
            .error(
                clap::error::ErrorKind::MissingSubcommand,
                "a subcommand is required",
            )
            .exit(),
    }
}
