//! `gatr` — machine-wide lock that keeps heavy agent work out of performance
//! runs.

#![deny(unsafe_code)]

mod budget;
pub mod cli;
mod cmd;
pub mod exit;
mod gate;
mod identity;
mod limit;
mod log;
mod memory_limit;
mod mode;
mod queue;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "the queue does not order by priority yet")
)]
mod rank;
#[cfg(any(windows, test))]
mod resolve;
mod run;
mod share;
mod size;
mod state;
#[allow(unsafe_code)]
mod sys;
mod time;

pub use cmd::{Status, run};
