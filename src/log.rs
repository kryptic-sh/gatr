//! Messages to the person or agent that ran `gatr`.
//!
//! They go to stderr as `gatr: TEXT`. A `perf-acquire` holder has no stderr of
//! its own worth writing to (it outlives the command that started it), so it
//! sends them to that command over its stdout pipe as `log TEXT` lines, which
//! the command prints in order with the id.

use std::fmt;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU8, Ordering};

const TO_STDERR: u8 = 0;
const TO_PARENT: u8 = 1;
const MUTED: u8 = 2;

static SINK: AtomicU8 = AtomicU8::new(TO_STDERR);

/// The prefix of a holder's message line on its stdout.
pub const PARENT_LOG_PREFIX: &str = "log ";

/// Send messages to the parent `perf-acquire` over stdout from now on.
pub fn to_parent() {
    SINK.store(TO_PARENT, Ordering::Relaxed);
}

/// Drop messages from now on: the parent that read them has gone.
pub fn mute() {
    SINK.store(MUTED, Ordering::Relaxed);
}

/// Write one message line. A newline inside it is flattened to a space, so a
/// message can never pass for a protocol line. A failed write is dropped:
/// there is nowhere left to report it.
pub fn write(args: fmt::Arguments<'_>) {
    let text = args.to_string().replace(['\n', '\r'], " ");
    match SINK.load(Ordering::Relaxed) {
        TO_STDERR => {
            let _ = writeln!(io::stderr(), "gatr: {text}");
        }
        TO_PARENT => {
            let mut out = io::stdout().lock();
            let _ = writeln!(out, "{PARENT_LOG_PREFIX}{text}").and_then(|()| out.flush());
        }
        _ => {}
    }
}

/// `log!("...", args)`: one message line, as [`write`] says.
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::log::write(format_args!($($arg)*))
    };
}
pub(crate) use log;
