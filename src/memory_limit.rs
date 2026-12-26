//! How many medium and large jobs the machine's memory has room for: a bound
//! on the default limits that the CPUs give.

use crate::log::log;
use crate::{state, sys};

/// The memory a medium job is taken to need.
pub const MEDIUM_JOB_BYTES: u64 = 4 << 30;
/// The memory a large job is taken to need.
pub const LARGE_JOB_BYTES: u64 = 8 << 30;
/// Jobs of one size share the machine's memory divided by this: the rest is
/// for the desktop, the page cache and the jobs of the other sizes.
const MEMORY_DIVISOR: u64 = 2;

/// Test knob: the bytes of memory to take the machine to have, so that a test
/// of the default limits does not depend on where it runs.
const TEST_MEMORY_VAR: &str = "GATR_TEST_MEMORY_BYTES";

/// The machine's memory, or `None` when it cannot be read. The error is
/// dropped on purpose: the limits then follow the CPUs alone, as they would
/// without this bound.
pub fn total_bytes() -> Option<u64> {
    if let Some(raw) = state::env_nonempty(TEST_MEMORY_VAR) {
        if let Some(bytes) = raw.to_str().and_then(|s| s.parse().ok()) {
            return Some(bytes);
        }
        log!(
            "ignoring {TEST_MEMORY_VAR}={}: not a number of bytes",
            raw.to_string_lossy()
        );
    }
    sys::total_memory().ok()
}

/// The lower of `cpu_limit` and the number of jobs of `job_bytes` each that
/// half of `total_bytes` holds, which counts as at least 1. Memory that is
/// not known (`None`) lowers nothing.
pub fn lower_to_memory(cpu_limit: u32, total_bytes: Option<u64>, job_bytes: u64) -> u32 {
    total_bytes.map_or(cpu_limit, |total| {
        let fit = (total / MEMORY_DIVISOR / job_bytes).max(1);
        cpu_limit.min(u32::try_from(fit).unwrap_or(u32::MAX))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    /// The medium and large limits that `total` bytes of memory give alone.
    fn by_memory(total: u64) -> (u32, u32) {
        (
            lower_to_memory(u32::MAX, Some(total), MEDIUM_JOB_BYTES),
            lower_to_memory(u32::MAX, Some(total), LARGE_JOB_BYTES),
        )
    }

    #[test]
    fn half_the_memory_is_shared_out_and_one_job_always_fits() {
        for (total, limits) in [
            (0, (1, 1)),
            (GIB, (1, 1)),
            (15 * GIB, (1, 1)),
            (16 * GIB - 1, (1, 1)),
            (16 * GIB, (2, 1)),
            (32 * GIB - 1, (3, 1)),
            (32 * GIB, (4, 2)),
            (60 * GIB, (7, 3)),
            (64 * GIB, (8, 4)),
        ] {
            assert_eq!(by_memory(total), limits, "{total} bytes");
        }
    }

    #[test]
    fn a_count_too_large_for_the_limit_is_clamped() {
        assert_eq!(lower_to_memory(u32::MAX, Some(u64::MAX), 1), u32::MAX);
    }

    #[test]
    fn the_lower_of_the_two_limits_holds() {
        let total = Some(60 * GIB);
        assert_eq!(lower_to_memory(6, total, MEDIUM_JOB_BYTES), 6);
        assert_eq!(lower_to_memory(7, total, MEDIUM_JOB_BYTES), 7);
        assert_eq!(lower_to_memory(8, total, MEDIUM_JOB_BYTES), 7);
    }

    #[test]
    fn unknown_memory_leaves_the_cpu_limit() {
        assert_eq!(lower_to_memory(7, None, MEDIUM_JOB_BYTES), 7);
        assert_eq!(lower_to_memory(3, None, LARGE_JOB_BYTES), 3);
    }

    #[test]
    #[cfg_attr(miri, ignore = "asks the OS for its memory")]
    fn the_memory_of_this_machine_is_known() {
        assert_eq!(total_bytes(), Some(sys::total_memory().unwrap()));
    }
}
