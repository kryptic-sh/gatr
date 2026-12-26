//! Exit statuses `gatr` returns besides a wrapped command's own.

/// A usage error, or a failure inside `gatr` itself.
pub const USAGE: u8 = 2;

/// A measurement's lock lapsed before it was released, so what it measured may
/// come from a busy machine.
pub const LOST: u8 = 3;

/// `perf` or `perf-acquire` gave up waiting for running jobs to drain, having
/// measured nothing.
pub const DRAIN: u8 = 4;

/// `perf`, `perf-acquire` or `job --gpu` refused or gave up because low compute
/// mode is on.
pub const LOW_COMPUTE: u8 = 5;

/// `perf-extend` refused to move the expiry later while jobs are queued
/// behind the measurement; the hold keeps the expiry it had.
pub const QUEUED: u8 = 6;
