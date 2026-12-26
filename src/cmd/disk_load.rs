//! What a measurement says of the load of its disks. The writes of the jobs it
//! waited for can go on for minutes after they have ended, and slow it down. It
//! only says so: it neither waits for a disk nor fails because of one, and says
//! nothing of one whose load is not measured.

use crate::disk::Watch;
use crate::log::log;
use crate::sys::SignalGuard;

/// How many looks the load at the start is the mean of. One is noisy, and
/// writes come in bursts, so it could take a busy disk for a free one or the
/// other way round. Each takes `LOOKS_APART` in `disk.rs`, in which nothing is
/// measured yet.
const START_LOOKS: u32 = 5;

/// At the end one look has to do: it holds the lock, for which jobs may be
/// waiting by then, and nothing is judged by it.
const END_LOOKS: u32 = 1;

/// The disks of a measurement.
pub struct DiskLoad(Watch);

impl DiskLoad {
    /// The disks that a job started here would work on. To find them can hang on
    /// a mount that does not answer, so for a caller that holds no lock yet: the
    /// looks themselves touch none of the directories. May log.
    pub fn new() -> Self {
        Self(Watch::new())
    }

    /// Say what the load is as the measurement starts, and whether that may spoil
    /// it. The lock is held then, and a write to a stderr that nobody reads can
    /// block: so this is for a caller that a signal still ends.
    pub fn say_at_start(&mut self) {
        let busy = self.0.look_anew(START_LOOKS);
        let Some(loads) = self.loads() else {
            return;
        };
        let remark = busy.map_or_else(String::new, |busy| {
            format!(
                "; the disk of {} is busy, so the numbers may suffer",
                busy.directory
            )
        });
        log!("disk at the start: {loads}{remark}");
    }

    /// What to say of the load now that the measured command has ended, if it is
    /// measured. The caller says it once it has let go of the lock, as the write
    /// can block.
    pub fn look_at_end(&mut self) -> Option<String> {
        // Nothing is left that a signal could stop, and `gatr` is about to end by
        // itself: one that comes now must not replace the command's status.
        // Should the guard fail, the look is still worth it.
        let _guard = SignalGuard::install();
        self.0.look_anew(END_LOOKS);
        let loads = self.loads()?;
        Some(format!("disk at the end: {loads}"))
    }

    /// The load of each disk, as the last looks saw it, with a directory that is
    /// on it; `None` when none is measured.
    fn loads(&self) -> Option<String> {
        let loads: Vec<_> = self
            .0
            .loads()
            .map(|(directory, load)| format!("{load} ({directory})"))
            .collect();
        (!loads.is_empty()).then(|| loads.join("; "))
    }
}
