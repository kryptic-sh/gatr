//! Running the wrapped command and reporting its status.

use std::ffi::OsString;
use std::io;
use std::process::Command;

use crate::exit;
use crate::log::log;
use crate::sys;

/// The status a shell gives a command it could not start: 127 when it does
/// not exist, 126 otherwise.
fn spawn_failure(argv: &[OsString], err: &io::Error) -> i32 {
    log!("cannot run {}: {err}", argv[0].to_string_lossy());
    if err.kind() == io::ErrorKind::NotFound {
        127
    } else {
        126
    }
}

/// The [`Command`] that runs `argv`, `argv[0]` found as `std` finds it. On
/// Windows gatr finds it itself (see [`crate::resolve::command`]).
#[cfg(unix)]
fn command(argv: &[OsString]) -> io::Result<Command> {
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..]);
    Ok(cmd)
}

#[cfg(windows)]
use crate::resolve::command;

/// Run `argv` in this process's process group, with `prepare` setting up its
/// [`Command`] first, and return its exit status (128+N for signal N on
/// Unix). What `prepare` returns is kept until the command has been spawned,
/// then dropped: a descriptor it is to inherit, say.
///
/// While it runs, the terminal's interrupt does not end `gatr` and a
/// termination request is passed on to the command (see [`sys::SignalGuard`]),
/// so `gatr` normally outlives the command and cleans up after it.
pub fn run<T>(argv: &[OsString], prepare: impl FnOnce(&mut Command) -> T) -> i32 {
    let guard = match sys::SignalGuard::install() {
        Ok(guard) => guard,
        Err(err) => {
            log!("cannot install signal handlers: {err}");
            return exit::USAGE.into();
        }
    };
    let mut cmd = match command(argv) {
        Ok(cmd) => cmd,
        Err(err) => return spawn_failure(argv, &err),
    };
    let kept = prepare(&mut cmd);
    let spawned = cmd.spawn();
    drop(kept);
    let mut child = match spawned {
        Ok(child) => child,
        Err(err) => return spawn_failure(argv, &err),
    };
    guard.set_child(child.id());
    // Forwarding stops once the command has exited and before it is reaped,
    // so a late signal can never reach a process that reused its pid.
    if let Err(err) = guard.wait_exited(child.id()) {
        log!("cannot wait for {}: {err}", argv[0].to_string_lossy());
    }
    let status = child.wait();
    drop(guard);
    match status {
        Ok(status) => sys::exit_code(status),
        Err(err) => {
            log!("cannot wait for {}: {err}", argv[0].to_string_lossy());
            exit::USAGE.into()
        }
    }
}

/// Run `argv` as it is, already covered by an enclosing job or measurement:
/// `exec` on Unix, so nothing of `gatr` is left in between.
#[cfg(unix)]
pub fn run_direct(argv: &[OsString]) -> i32 {
    use std::os::unix::process::CommandExt;
    let err = match command(argv) {
        Ok(mut cmd) => cmd.exec(),
        Err(err) => err,
    };
    spawn_failure(argv, &err)
}

/// Run `argv` as it is, already covered by an enclosing job or measurement:
/// spawn it and return its status, as Windows has no `exec`.
#[cfg(windows)]
pub fn run_direct(argv: &[OsString]) -> i32 {
    let guard = match sys::SignalGuard::install() {
        Ok(guard) => guard,
        Err(err) => {
            log!("cannot install a console control handler: {err}");
            return exit::USAGE.into();
        }
    };
    let status = command(argv).and_then(|mut cmd| cmd.status());
    drop(guard);
    match status {
        Ok(status) => sys::exit_code(status),
        Err(err) => spawn_failure(argv, &err),
    }
}
