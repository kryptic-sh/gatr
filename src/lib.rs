//! `gatr` — machine-wide lock that keeps heavy agent work out of performance
//! runs.

#![deny(unsafe_code)]

mod budget;
pub mod cli;
mod cmd;
mod disk;
pub mod exit;
mod gate;
mod gpu;
mod hold;
mod identity;
mod limit;
mod log;
mod memory_limit;
mod mode;
mod queue;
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
mod turns;

pub use cmd::{Status, run};
