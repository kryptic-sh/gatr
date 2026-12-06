//! Windows: a detached holder, and a console control handler while a command
//! runs.
//!
//! Not run locally: CI's windows runner is the only verification.

use std::io;
use std::os::windows::process::CommandExt;
use std::process::{Command, ExitStatus};

use windows_sys::Win32::Foundation::{FALSE, HANDLE_FLAG_INHERIT, SetHandleInformation, TRUE};
use windows_sys::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE, SetConsoleCtrlHandler,
};
use windows_sys::core::BOOL;

// Process creation flags (winbase.h), fixed by the Win32 ABI.
const DETACHED_PROCESS: u32 = 0x0000_0008;
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Ctrl+C and Ctrl+Break reach every process on the console, the command too:
/// gatr outlives them and reports the command's status. Close, logoff and
/// shutdown keep their default handling.
unsafe extern "system" fn survive(ctrl: u32) -> BOOL {
    if ctrl == CTRL_C_EVENT || ctrl == CTRL_BREAK_EVENT {
        TRUE
    } else {
        FALSE
    }
}

/// Console control handling for the time a command runs; see [`survive`].
/// A handler is not inherited, unlike ignoring Ctrl+C with a null handler,
/// so the command keeps its default handling. Dropping it removes the
/// handler.
pub struct SignalGuard;

impl SignalGuard {
    pub fn install() -> io::Result<SignalGuard> {
        // SAFETY: `survive` has the signature PHANDLER_ROUTINE requires and
        // touches no state.
        if unsafe { SetConsoleCtrlHandler(Some(survive), TRUE) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(SignalGuard)
    }

    /// Nothing to forward on Windows: there is no SIGTERM to pass on.
    pub fn set_child(&self, _pid: u32) {}

    /// Nothing to stop forwarding on Windows; the caller's wait does the
    /// waiting.
    pub fn wait_exited(&self, _pid: u32) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for SignalGuard {
    fn drop(&mut self) {
        // SAFETY: removes the handler `install` added.
        unsafe {
            SetConsoleCtrlHandler(Some(survive), FALSE);
        }
    }
}

/// On Windows the holder is detached when it is created.
pub fn detach_self() -> io::Result<()> {
    Ok(())
}

/// Create the holder without a console and in a process group of its own, so
/// the console's Ctrl+C does not reach it, and stop it inheriting this
/// process's own standard handles: a caller reading this process's output to
/// the end would otherwise wait for the holder to exit.
pub fn detach_command(cmd: &mut Command) {
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle returns this process's handle (or null or
        // INVALID_HANDLE_VALUE, which SetHandleInformation rejects harmlessly);
        // clearing its inherit flag changes nothing about its use here.
        unsafe {
            let handle = GetStdHandle(which);
            SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0);
        }
    }
}

/// A command's exit code, all 32 bits of it.
pub fn exit_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(crate::exit::USAGE.into())
}
