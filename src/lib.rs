//! `gatr` — one machine-wide readers/writer lock between heavy agent work and
//! performance measurements.

#![deny(unsafe_code)]

mod budget;
pub mod cli;
mod cmd;
pub mod exit;
mod gate;
mod identity;
mod limit;
mod log;
mod memory;
mod mode;
mod queue;
#[cfg(any(windows, test))]
mod resolve;
mod run;
mod state;
#[allow(unsafe_code)]
mod sys;
mod time;

pub use cmd::{Status, run};
