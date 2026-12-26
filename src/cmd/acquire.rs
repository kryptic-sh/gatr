//! `gatr perf-acquire`, `perf-extend` and `perf-release`: a measurement that
//! spans several commands.
//!
//! The process that prints the id exits, so it cannot hold the lock. It
//! starts a **holder**: `gatr` again, detached, running the hidden
//! [`HOLD_SUBCOMMAND`], which takes the lock and keeps it until
//! `perf-release`, its deadline, or its death (the kernel then frees the lock
//! at once). The two talk over the holder's stdio:
//!
//! - holder stdout → `log TEXT` lines to print, then `ready ID` once it holds
//!   the lock; a holder that gives up exits with its status instead.
//! - holder stdin ← [`ACK`] once the id is printed. End of input before that
//!   (`perf-acquire` killed, or it could not print the id) makes the holder
//!   let go: nobody would know the id of a lock it kept.

use std::env;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use super::disk_load::DiskLoad;
use super::{Status, ensure, refuse_inside_job, resolve, setup};
use crate::cli::{HOLD_SUBCOMMAND, MeasureOpts};
use crate::exit;
use crate::gate::{self, Measurement, gate_held, inside_perf, measurement_live_quietly, read_perf};
use crate::identity;
use crate::log::{self, PARENT_LOG_PREFIX, log};
use crate::queue::{TicketView, Watched, queued_jobs, scan_queue_quietly};
use crate::state::{
    DRAIN_MIN, Owner, PERF_EXPIRES_MIN, PerfKind, PerfRecord, read_json, remove_if_exists,
    set_gate_deadline, with_perf_mutex, write_json,
};
use crate::sys;
use crate::time;

/// The holder's line saying it holds the lock, followed by the id.
const READY_PREFIX: &str = "ready ";
/// `perf-acquire`'s line saying it printed the id.
const ACK: &str = "ok";

/// Seconds `perf-acquire` gives a holder it abandons to let go by itself
/// before killing it. It notices at its next look, a poll interval at most.
const ABANDON_WAIT_SECS: u64 = 10;
/// How often `perf-acquire` looks whether an abandoned holder has exited.
const ABANDON_LOOK: Duration = Duration::from_millis(10);

/// Seconds `perf-release` waits for the holder to let go. The holder looks
/// every poll interval, so only a stopped or hung one takes this long.
const RELEASE_WAIT_SECS: u64 = 30;

fn usage_failure(what: impl std::fmt::Display) -> Status {
    log!("{what}");
    exit::USAGE.into()
}

pub fn perf_acquire(opts: MeasureOpts) -> Result<Status, Status> {
    let paths = setup()?;
    if let Some(id) = inside_perf(&paths) {
        return Err(usage_failure(format_args!("already inside perf lock {id}")));
    }
    refuse_inside_job(&paths)?;
    let exe = env::current_exe()
        .map_err(|err| usage_failure(format_args!("cannot find the gatr executable: {err}")))?;
    let mut cmd = Command::new(exe);
    cmd.arg(HOLD_SUBCOMMAND);
    // Each option and its value as one word, so a value that starts with
    // `-` (`--what=-O3`) cannot be read as an option.
    if let Some(what) = &opts.what {
        let mut arg = OsString::from("--what=");
        arg.push(what);
        cmd.arg(arg);
    }
    if let Some(expires) = opts.expires {
        cmd.arg(format!("--expires={expires}"));
    }
    if let Some(drain) = opts.drain {
        cmd.arg(format!("--drain={drain}"));
    }
    if let Some(priority) = opts.priority {
        cmd.arg(format!("--priority={priority}"));
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    sys::detach_command(&mut cmd);
    let mut holder = cmd
        .spawn()
        .map_err(|err| usage_failure(format_args!("cannot start the lock holder: {err}")))?;
    let Some(out) = holder.stdout.take() else {
        return Err(abandon(holder, "the lock holder has no stdout"));
    };
    for line in BufReader::new(out).lines() {
        let Ok(line) = line else { break };
        if let Some(text) = line.strip_prefix(PARENT_LOG_PREFIX) {
            log!("{text}");
        } else if let Some(id) = line.strip_prefix(READY_PREFIX) {
            return Ok(hand_over(holder, id));
        }
    }
    // The holder gave up (its status says why: DRAIN, LOST, ...) or died.
    match holder.wait() {
        Ok(status) => match status.code() {
            Some(0) => Err(usage_failure(
                "the lock holder exited without taking the lock",
            )),
            Some(code) => Err(code),
            None => Err(usage_failure(format_args!(
                "the lock holder was killed ({status})"
            ))),
        },
        Err(err) => Err(usage_failure(format_args!(
            "cannot wait for the lock holder: {err}"
        ))),
    }
}

/// Make the holder let go, and fail with `why`.
///
/// Closing its stdin tells it to release the lock and remove its record; it
/// is killed (which frees the lock but leaves the record for `clean`) only
/// if it has not exited within [`ABANDON_WAIT_SECS`].
fn abandon(mut holder: Child, why: &str) -> Status {
    drop(holder.stdin.take());
    let give_up = Instant::now() + Duration::from_secs(ABANDON_WAIT_SECS);
    let exited = loop {
        match holder.try_wait() {
            Ok(Some(_)) => break true,
            Ok(None) if Instant::now() < give_up => thread::sleep(ABANDON_LOOK),
            _ => break false,
        }
    };
    if !exited {
        // An error here means it exited after all: nothing left to stop.
        let _ = holder.kill();
        let _ = holder.wait();
    }
    usage_failure(format_args!("{why}; released the lock"))
}

/// Print the id, then tell the holder it was handed over.
fn hand_over(mut holder: Child, id: &str) -> Status {
    let printed = {
        let mut out = io::stdout().lock();
        writeln!(out, "{id}").and_then(|()| out.flush())
    };
    if let Err(err) = printed {
        return abandon(holder, &format!("cannot print the perf lock id ({err})"));
    }
    let acked = match holder.stdin.take() {
        Some(mut stdin) => writeln!(stdin, "{ACK}").and_then(|()| stdin.flush()),
        None => Err(io::Error::other("no stdin")),
    };
    match acked {
        Ok(()) => 0,
        Err(err) => abandon(
            holder,
            &format!("cannot hand the lock to its holder ({err})"),
        ),
    }
}

/// The holder: take the lock, report the id, keep the lock until released.
pub fn hold(opts: MeasureOpts) -> Result<Status, Status> {
    log::to_parent();
    sys::detach_self().map_err(|err| usage_failure(format_args!("cannot detach: {err}")))?;
    let paths = ensure(resolve()?)?;

    // Watches stdin: `true` when perf-acquire acknowledges the id, `false`
    // (and `gone`) when it ends first.
    let gone = Arc::new(AtomicBool::new(false));
    let (acked_tx, acked_rx) = mpsc::channel();
    {
        let gone = Arc::clone(&gone);
        thread::spawn(move || {
            for line in io::stdin().lock().lines() {
                match line {
                    Ok(line) if line == ACK => {
                        let _ = acked_tx.send(true);
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            gone.store(true, Ordering::SeqCst);
            let _ = acked_tx.send(false);
        });
    }

    let host = identity::host();
    let owner = Owner {
        priority: Some(opts.priority.unwrap_or_default()),
        ..identity::owner(
            identity::new_id(&host),
            host,
            opts.what,
            &[OsString::from("perf-acquire")],
        )
    };
    let mut disks = DiskLoad::new();
    let measurement = Measurement::acquire(
        &paths,
        owner,
        PerfKind::PerfAcquire,
        opts.drain.unwrap_or(DRAIN_MIN),
        opts.expires.unwrap_or(PERF_EXPIRES_MIN),
        &|| gone.load(Ordering::SeqCst),
    )?;
    // Not at the end: `perf-release` is another process, elsewhere maybe, and
    // nobody reads what this one says by then.
    disks.say_at_start();

    let ready = {
        let mut out = io::stdout().lock();
        writeln!(out, "{READY_PREFIX}{}", measurement.id).and_then(|()| out.flush())
    };
    if ready.is_err() || !matches!(acked_rx.recv(), Ok(true)) {
        measurement.release();
        return Err(exit::USAGE.into());
    }
    // perf-acquire has printed the id and exits: nobody reads from here on.
    log::mute();

    loop {
        gate::sleep();
        match measurement.record() {
            Some(record) if record.released => {
                measurement.release();
                return Ok(0);
            }
            Some(record) if !record.lapsed(time::now()) => {}
            // Lapsed: jobs go past it already, so holding on only keeps the
            // next measurement waiting. Or the record is no longer ours.
            _ => {
                measurement.release();
                return Ok(exit::LOST.into());
            }
        }
    }
}

/// What `perf-extend` found under the mutex.
enum Extend {
    NotHeld,
    /// The measurement's own lock, or the queue, could not be looked at: why.
    Untried(String),
    Lapsed,
    Draining,
    /// Refused: the expiry would move later while these jobs are queued.
    Queued(Vec<TicketView>),
    Extended(u64),
}

/// What `perf-release` found under the mutex.
enum Release {
    NotHeld,
    /// The measurement's own lock could not be tried: why.
    Untried(String),
    Lapsed,
    ByPerf,
    /// Asked; the holder's pid, for the message if it does not let go.
    Asked(u32),
}

fn lost(id: &str, when: &str) -> Status {
    log!("LOST: perf lock {id} {when}: what it measured may come from a busy machine");
    exit::LOST.into()
}

const NOT_HELD: &str = "is not held: it lapsed, was released, or never existed";

pub fn perf_extend(id: &str, expires: Option<u32>) -> Result<Status, Status> {
    let paths = setup()?;
    let minutes = expires.unwrap_or(PERF_EXPIRES_MIN);
    // Logged once the mutex is let go.
    let mut said = None;
    let mut queue_said = Vec::new();
    let found = with_perf_mutex(&paths, || {
        let Some(mut record) = read_json::<PerfRecord>(&paths.perf)? else {
            return Ok(Extend::NotHeld);
        };
        let now = time::now();
        // A record a killed measurement left is nobody's to extend, and its
        // deadline is not the one jobs read for whoever holds `gate` now.
        if record.owner.id != id || record.released {
            return Ok(Extend::NotHeld);
        }
        match live(&paths, id, &mut said) {
            Ok(true) => {}
            Ok(false) => return Ok(Extend::NotHeld),
            Err(why) => return Ok(Extend::Untried(why)),
        }
        if record.lapsed(now) {
            return Ok(Extend::Lapsed);
        }
        if record.draining {
            return Ok(Extend::Draining);
        }
        let expires = time::after_minutes(now, minutes);
        // Jobs never take the mutex, so one that queues just after this
        // look still waits for the new expiry: the refusal covers the jobs
        // already queued, not one arriving in that instant.
        if record.expires.is_none_or(|current| expires > current) {
            let queue = match scan_queue_quietly(&paths, false) {
                Ok((queue, warnings)) => {
                    queue_said = warnings;
                    queue
                }
                Err(err) => {
                    return Ok(Extend::Untried(format!(
                        "cannot read {}: {err}",
                        paths.queue.display()
                    )));
                }
            };
            // Judged by the wall clock: a one-shot look has watched nothing.
            // After a suspend or a forward clock step a waiting job can then
            // look stalled before it has looked again, and an extension get
            // through that it would not a moment later.
            let wall = Some(Watched::wall_clock(SystemTime::now()));
            let jobs: Vec<_> = queued_jobs(&queue, wall).into_iter().cloned().collect();
            if !jobs.is_empty() {
                return Ok(Extend::Queued(jobs));
            }
        }
        record.expires = Some(expires);
        set_gate_deadline(&paths.open_gate()?, record.deadline())?;
        write_json(&paths.perf, &record)?;
        Ok(Extend::Extended(expires))
    });
    for warning in said.into_iter().chain(queue_said) {
        log!("{warning}");
    }
    let found = found.map_err(|err| {
        usage_failure(format_args!(
            "cannot rewrite {}: {err}",
            paths.perf.display()
        ))
    })?;
    match found {
        Extend::Queued(jobs) => {
            log!(
                "perf lock {id} keeps its expiry: {} job(s) are queued behind it, \
                 and an extension would keep them waiting longer:",
                jobs.len()
            );
            for job in &jobs {
                log!("  {}", job.describe());
            }
            Err(exit::QUEUED.into())
        }
        Extend::Extended(expires) => {
            log!("perf lock {id} now expires at {}", time::iso8601(expires));
            Ok(0)
        }
        Extend::NotHeld => Err(lost(id, NOT_HELD)),
        Extend::Untried(why) => Err(usage_failure(why)),
        Extend::Lapsed => Err(lost(id, "lapsed before this extension")),
        Extend::Draining => Err(usage_failure(format_args!(
            "perf lock {id} is still waiting for its jobs to drain; its expiry starts when the drain ends"
        ))),
    }
}

pub fn perf_release(id: &str) -> Result<Status, Status> {
    let paths = setup()?;
    // Logged once the mutex is let go.
    let mut said = None;
    let found = with_perf_mutex(&paths, || {
        let Some(mut record) = read_json::<PerfRecord>(&paths.perf)? else {
            return Ok(Release::NotHeld);
        };
        // A record a killed measurement left: nobody holds that lock.
        if record.owner.id != id {
            return Ok(Release::NotHeld);
        }
        match live(&paths, id, &mut said) {
            Ok(true) => {}
            Ok(false) => return Ok(Release::NotHeld),
            Err(why) => return Ok(Release::Untried(why)),
        }
        if record.kind == PerfKind::Perf {
            return Ok(Release::ByPerf);
        }
        let lapsed = record.lapsed(time::now());
        if !record.released {
            record.released = true;
            write_json(&paths.perf, &record)?;
        }
        Ok(if lapsed {
            Release::Lapsed
        } else {
            Release::Asked(record.owner.pid)
        })
    });
    if let Some(warning) = said {
        log!("{warning}");
    }
    let found = found.map_err(|err| {
        usage_failure(format_args!(
            "cannot rewrite {}: {err}",
            paths.perf.display()
        ))
    })?;
    match found {
        Release::Asked(pid) => wait_for_holder(&paths, id, pid),
        Release::NotHeld => Err(lost(id, NOT_HELD)),
        Release::Untried(why) => Err(usage_failure(why)),
        Release::Lapsed => Err(lost(id, "lapsed before this release")),
        Release::ByPerf => Err(usage_failure(format_args!(
            "perf lock {id} belongs to `gatr perf`, which releases it when its command exits"
        ))),
    }
}

/// Whether measurement `id` holds the lock, for a caller holding the
/// `perf.lock` mutex: what the probe would log goes to `said`, for the caller
/// to log once it has let go. A probe that fails says so, naming the lock file
/// rather than leaving the caller to blame `perf.json`.
fn live(paths: &crate::state::Paths, id: &str, said: &mut Option<String>) -> Result<bool, String> {
    let (live, warning) = measurement_live_quietly(paths, id)
        .map_err(|err| format!("cannot try {}: {err}", paths.perf_lock(id).display()))?;
    *said = warning;
    Ok(live)
}

/// Wait until the holder has let go of `gate`, so that the caller's next step
/// never finds the lock still held: the holder releases `gate` before it
/// removes the record, so a record gone (or another's) means `gate` is free.
fn wait_for_holder(paths: &crate::state::Paths, id: &str, pid: u32) -> Result<Status, Status> {
    let give_up = Instant::now() + Duration::from_secs(RELEASE_WAIT_SECS);
    loop {
        if read_perf(paths).is_none_or(|r| r.owner.id != id) {
            return Ok(0);
        }
        if !gate_held(paths).unwrap_or(true) {
            // The holder died after the release was asked: its record is
            // left over, and nobody holds the lock.
            with_perf_mutex(paths, || {
                if read_perf(paths).is_some_and(|r| r.owner.id == id) {
                    remove_if_exists(&paths.perf)?;
                }
                Ok(())
            })
            .map_err(|err| {
                usage_failure(format_args!(
                    "cannot remove {}: {err}",
                    paths.perf.display()
                ))
            })?;
            return Ok(0);
        }
        if Instant::now() >= give_up {
            return Err(usage_failure(format_args!(
                "the holder of perf lock {id} (pid {pid}) has not let go after {RELEASE_WAIT_SECS}s; \
                 it lets go when it next looks"
            )));
        }
        gate::sleep();
    }
}
