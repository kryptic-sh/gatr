//! [`Report`] as text, for a reader who may know nothing of `gatr`: what a new
//! job would meet first, then one line for each thing, long text cut. `--json`
//! has it whole.

use std::borrow::Cow;

use super::{
    CardView, DiskView, EntryState, Inside, JobEntry, LaneView, NewJob, PerfState, QueueEntry,
    Report, WaitsFor,
};
use crate::disk::{self, MeanLoad};
use crate::gpu::Gpu;
use crate::hold::{DiskLimit, HoldTimes};
use crate::mode::Mode;
use crate::queue::WaiterKind;
use crate::size::{Lane, Size};
use crate::state::{Owner, sanitize};
use crate::time;

/// The most characters shown of an agent's name and of a session's.
const NAME_MAX_CHARS: usize = 11;
/// The most characters shown of a repository.
const REPO_MAX_CHARS: usize = 28;
/// The most characters shown of a card's name.
const CARD_MAX_CHARS: usize = 16;
/// The most characters shown of what a job is, or of its command.
const WHAT_MAX_CHARS: usize = 60;
/// What a cut text ends with: ASCII, for a console of any code page.
const CUT: &str = "...";

/// A cell with nothing to say.
const NONE: &str = "-";
/// Why a running job that says nothing of itself is in the way.
const UNREADABLE: &str = "a running job's entry cannot be read, so it counts as";
/// A cell of an entry whose record cannot be read.
const UNKNOWN: &str = "?";

pub(super) fn human(report: &Report) -> String {
    let new_job = &report.new_job;
    let mut s = question(new_job.inside.as_ref());
    for (name, job, lane) in [
        ("small:", &new_job.small, None),
        ("medium:", &new_job.medium, Some(Lane::Medium)),
        ("large:", &new_job.large, Some(Lane::Large)),
        ("gpu:", &new_job.gpu, None),
    ] {
        let lane = lane.map(|lane| (lane, report.lanes.of(lane)));
        s.push_str(&format!("  {name:<8}{}\n", new_job_said(job, lane, report)));
    }
    s.push_str(&format!("mode: {}\n", report.mode));
    s.push_str(&perf_lines(report));
    for lane in [Lane::Medium, Lane::Large] {
        s.push_str(&lane_line(lane, report.lanes.of(lane), report.mode));
    }
    // Without a GPU job, the answers above say it all.
    if report
        .gpu
        .iter()
        .any(|c| !c.held_by.is_empty() || !c.waiting.is_empty())
    {
        for view in &report.gpu {
            s.push_str(&card_line(view, report));
        }
    }
    s.push_str(&disk_line(&report.disk));
    let (ended, running): (Vec<_>, Vec<_>) = report
        .jobs
        .iter()
        .partition(|j| j.state == EntryState::Stale);
    s.push_str(&format!(
        "jobs: {} running, {} stale\n",
        running.len(),
        ended.len()
    ));
    s.push_str(&table(
        [
            "YOURS", "SIZE", "PRIORITY", "GPU", "RUNS", "WAITED", "AGENT", "SESSION", "REPO",
            "WHAT",
        ],
        running.into_iter().map(|job| job_row(job, report.now)),
    ));
    let how = if report.queue.is_empty() {
        ""
    } else {
        ", the next first (`gatr priority ID high|normal|low` moves one)"
    };
    s.push_str(&format!("queue: {} waiting{how}\n", report.queue.len()));
    s.push_str(&table(
        [
            "#",
            "YOURS",
            "SIZE",
            "PRIORITY",
            "GPU",
            "WAITED",
            "WAITS FOR",
            "AGENT",
            "SESSION",
            "REPO",
            "ID",
            "WHAT",
        ],
        report.queue.iter().map(|waiter| waiter_row(waiter, report)),
    ));
    s
}

/// What the first lines answer, for a job started `inside` another, if it is.
fn question(inside: Option<&Inside>) -> String {
    let Some(inside) = inside else {
        return "Would a new job of yours start now, at normal priority?\n".to_owned();
    };
    let outer = format!("{} {}", inside.kind.name(), sanitize(&inside.id));
    if inside.left {
        format!(
            "Would a new job started here start now? It is nested in {outer}, and takes no place:\n"
        )
    } else {
        format!(
            "Would a new job started here start now? It is part of {outer}, whatever its size:\n"
        )
    }
}

/// `yes`, or `no, ` and why: `lane` is the job's, if it has one.
fn new_job_said(job: &NewJob, lane: Option<(Lane, &LaneView)>, report: &Report) -> String {
    let Some(waits_for) = job.waits_for else {
        return "yes".to_owned();
    };
    let on = || job.waiting_on.as_deref().map_or(UNKNOWN.into(), sanitize);
    let why = match waits_for {
        WaitsFor::NormalMode => "low compute mode refuses GPU jobs".to_owned(),
        WaitsFor::OuterGpu => format!(
            "refused: job {} is not known to hold every graphics card (start that one with `{}`)",
            on(),
            Gpu::Every.flag()
        ),
        WaitsFor::PerfLock => "a measurement holds the perf lock".to_owned(),
        WaitsFor::CardHeld => {
            let holder = report
                .jobs
                .iter()
                .find(|j| Some(&j.id) == job.waiting_on.as_ref());
            if holder.is_some_and(|holder| holder.record.is_none()) {
                format!("{UNREADABLE} holding every graphics card")
            } else {
                "a running job holds a graphics card".to_owned()
            }
        }
        WaitsFor::Place => match lane {
            Some((_, view)) if view.unreadable > 0 => format!("{UNREADABLE} filling the lane"),
            Some((lane, view)) => {
                format!("{} of {} {lane} job(s) running", view.running, view.limit)
            }
            None => "its lane is full".to_owned(),
        },
        WaitsFor::Disk => format!(
            "the disk of {} is busy: it waits for that for {} at most",
            report
                .disk
                .busy
                .map_or_else(|| UNKNOWN.to_owned(), |d| d.to_string()),
            time::at_most(HoldTimes::in_force().in_all().as_secs())
        ),
        // The jobs that go before it say it all.
        WaitsFor::Jobs | WaitsFor::CardAwaited | WaitsFor::Measurement => String::new(),
    };
    let ahead = match job.jobs_ahead {
        0 => String::new(),
        n => format!("{n} waiting job(s) go before it"),
    };
    let both = if why.is_empty() || ahead.is_empty() {
        ""
    } else {
        ", and "
    };
    format!("no, {why}{both}{ahead}")
}

/// Who holds the measurement lock, and until when at most.
fn perf_lines(report: &Report) -> String {
    let perf = &report.perf;
    // Set whenever the lock is held.
    let deadline = perf.deadline.map(time::iso8601).unwrap_or_default();
    match (&perf.record, perf.state) {
        (_, PerfState::Free) => "perf: free\n".to_owned(),
        (Some(r), state) => {
            let tag = match state {
                PerfState::Lapsed => format!(" [LAPSED: jobs go ahead since {deadline}]"),
                PerfState::Released => " [released: its holder is letting go]".to_owned(),
                _ => String::new(),
            };
            let [agent, session, repo] = who(&r.owner);
            let what = match cut(&sanitize(&r.owner.what), WHAT_MAX_CHARS).as_ref() {
                "" => String::new(),
                what => format!(": {what}"),
            };
            format!(
                "perf: held by {} ({}, session {}) in {}{what}{tag}\n  since {}, {}, pid {}, {} priority{}\n  $ {}\n",
                agent,
                sanitize(&r.owner.id),
                session,
                repo,
                time::iso8601(r.owner.started),
                r.held_until(),
                r.owner.pid,
                r.owner.priority(),
                changed_by(&r.owner).map_or_else(String::new, |by| format!(" (set by {by})")),
                cut(&r.owner.command_line(), WHAT_MAX_CHARS)
            )
        }
        (None, PerfState::Lapsed) => format!(
            "perf: held, with no readable record [LAPSED: jobs go ahead since {deadline}]\n"
        ),
        (None, PerfState::OwnerUnknown) => format!(
            "perf: held, owner unknown (its record cannot be read); jobs go ahead after {deadline}\n"
        ),
        (None, _) => format!("perf: being taken (no record yet); jobs go ahead after {deadline}\n"),
    }
}

/// `medium: 2 of 7 running, 1 waiting`, where the limit comes from when it is
/// not simply the one set, and what is wrong with it.
fn lane_line(lane: Lane, view: &LaneView, mode: Mode) -> String {
    let source = match (mode, view.set) {
        (Mode::LowCompute, Some(set)) if set > view.limit => {
            format!(" (low compute mode; set: {set})")
        }
        (Mode::LowCompute, _) => " (low compute mode)".to_owned(),
        (Mode::Normal, None) => " (default)".to_owned(),
        (Mode::Normal, Some(_)) => String::new(),
    };
    let damaged = if view.damaged {
        " [DAMAGED: its limit file cannot be read as a count; read as the lowest limit]"
    } else {
        ""
    };
    // One that cannot be read counts for as many as the limit allows.
    let over = if view.unreadable > 0 {
        format!(" [FULL: {UNREADABLE} filling the lane]")
    } else if view.over {
        " [OVER: more run than the limit; none starts until fewer do]".to_owned()
    } else {
        String::new()
    };
    let unreadable = u64::try_from(view.unreadable).unwrap_or(u64::MAX);
    let known = view
        .running
        .saturating_sub(unreadable.saturating_mul(view.limit.into()));
    format!(
        "{lane}: {known} of {} running{source}, {} waiting{damaged}{over}\n",
        view.limit, view.waiting
    )
}

/// `gpu, card a: a job would wait; held for 12m by claude in o/r; wanted by #2, #5`.
fn card_line(view: &CardView, report: &Report) -> String {
    let now = match view.waits_for {
        None => "a job would start now",
        Some(WaitsFor::NormalMode) => "refused in low compute mode",
        Some(WaitsFor::OuterGpu) => "refused inside this job",
        Some(
            WaitsFor::PerfLock
            | WaitsFor::Measurement
            | WaitsFor::Jobs
            | WaitsFor::Place
            | WaitsFor::CardHeld
            | WaitsFor::CardAwaited
            | WaitsFor::Disk,
        ) => "a job would wait",
    };
    let list = |what: &str, items: Vec<String>| {
        if items.is_empty() {
            String::new()
        } else {
            format!("; {what} {}", items.join(", "))
        }
    };
    let holders = view.held_by.iter().map(|holder| {
        let lasts = holder.since.map(|since| lasted(since, report.now));
        let job = report.jobs.iter().find(|job| job.id == holder.id);
        format!(
            "for {} by {}",
            lasts.as_deref().unwrap_or(UNKNOWN),
            job.and_then(|job| job.record.as_ref())
                .map_or_else(|| sanitize(&holder.id).into_owned(), short_owner)
        )
    });
    let waiters = view.waiting.iter().map(|id| place_of(Some(id), report));
    format!(
        "gpu, {}: {now}{}{}\n",
        gpu_name(&Gpu::from(view.card.clone())),
        list("held", holders.collect()),
        list("wanted by", waiters.collect())
    )
}

/// `disk: 12.34 ms a request, 4.1 in flight, 219.4 GiB free`, or what of it is
/// not measured, whether the space is low, what is wrong with its limit or that
/// it is off, and whether the load is only shown.
fn disk_line(disk: &DiskView) -> String {
    let load = if disk.measured {
        let load = MeanLoad {
            latency_ms: disk.latency_ms,
            at_least: false,
            requests_in_flight: disk.requests_in_flight,
        };
        load.to_string()
    } else {
        "load not measured".to_owned()
    };
    let free = disk.free_bytes.map_or_else(
        || "free space not known".to_owned(),
        |bytes| format!("{} free", disk::human_bytes(bytes)),
    );
    let low = if disk.low == Some(true) {
        ", which is low"
    } else {
        ""
    };
    let limit = match (disk.limit, disk.damaged) {
        (limit, true) => {
            format!(" [DAMAGED: its limit file is neither on nor off; read as {limit}]")
        }
        (DiskLimit::Off, false) => " (limit off: it holds no job back)".to_owned(),
        (DiskLimit::On, false) => String::new(),
    };
    let only_shown = match disk::ONLY_SHOWN_ON {
        Some(system) if disk.only_shown && disk.limit == DiskLimit::On => {
            format!(" (only shown: on {system} it holds no job back yet)")
        }
        _ => String::new(),
    };
    format!("disk: {load}, {free}{low}{limit}{only_shown}\n")
}

fn job_row(job: &JobEntry, now: u64) -> [String; 10] {
    let tag = match job.state {
        EntryState::Unknown => "[UNKNOWN: its lock cannot be tried] ",
        _ => "",
    };
    let Some(owner) = &job.record else {
        let mut row = [UNKNOWN; 10].map(str::to_owned);
        row[9] = format!("{tag}{} (its entry cannot be read)", sanitize(&job.id));
        return row;
    };
    let [agent, session, repo] = who(owner);
    [
        yes_or_none(job.yours),
        size_said(job.size),
        job.priority
            .map_or_else(|| NONE.to_owned(), |p| p.to_string()),
        gpu_said(owner),
        lasted(owner.admitted.unwrap_or(owner.started), now),
        owner
            .admitted
            .map_or_else(|| UNKNOWN.to_owned(), |at| lasted(owner.started, at)),
        agent,
        session,
        repo,
        format!("{tag}{}", what_said(owner)),
    ]
}

fn waiter_row(waiter: &QueueEntry, report: &Report) -> [String; 12] {
    let tag = if waiter.stalled {
        "[STALLED: it stopped looking, and the others soon go past it] "
    } else {
        ""
    };
    let position = waiter.position.to_string();
    let id = sanitize(&waiter.id).into_owned();
    let size = match waiter.kind {
        WaiterKind::Measurement => "measurement".to_owned(),
        WaiterKind::Job => size_said(waiter.size),
    };
    let (Some(owner), Some(since)) = (&waiter.record, waiter.since) else {
        let mut row = [UNKNOWN; 12].map(str::to_owned);
        row[0] = position;
        row[10] = id;
        row[11] = format!("{tag}(queuing)");
        return row;
    };
    let priority = match (waiter.priority, waiter.effective_priority) {
        (None, _) => NONE.to_owned(),
        (Some(given), Some(now)) if now != given => format!("{given} (now {now})"),
        (Some(given), _) => given.to_string(),
    };
    let [agent, session, repo] = who(owner);
    [
        position,
        yes_or_none(waiter.yours),
        size,
        priority,
        gpu_said(owner),
        lasted(since, report.now),
        waits_for_said(waiter, owner, report),
        agent,
        session,
        repo,
        id,
        format!("{tag}{}", what_said(owner)),
    ]
}

/// What `waiter`, which `owner` describes, waits for.
fn waits_for_said(waiter: &QueueEntry, owner: &Owner, report: &Report) -> String {
    let place = || place_of(waiter.waiting_on.as_ref(), report);
    let card = || owner.gpu.as_ref().map_or_else(String::new, gpu_name);
    match waiter.waits_for {
        None => "nothing, starts next".to_owned(),
        // Refused, not made to wait: no waiter has these.
        Some(WaitsFor::NormalMode | WaitsFor::OuterGpu) => UNKNOWN.to_owned(),
        Some(WaitsFor::PerfLock) => "the perf lock".to_owned(),
        Some(WaitsFor::Measurement | WaitsFor::Jobs) => place(),
        Some(WaitsFor::Place) => format!("a {} place", size_said(waiter.size)),
        Some(WaitsFor::CardHeld) => format!("{}, in use", card()),
        Some(WaitsFor::CardAwaited) => format!("{}, after {}", card(), place()),
        Some(WaitsFor::Disk) => {
            let until = waiter.held_until.unwrap_or(report.now);
            let left = until.saturating_sub(report.now);
            format!("its disk, {} at most", time::at_most(left))
        }
    }
}

/// `#3`, the place in the queue of waiter `id`.
fn place_of(id: Option<&String>, report: &Report) -> String {
    let waiter = report.queue.iter().find(|w| Some(&w.id) == id);
    waiter.map_or_else(|| UNKNOWN.to_owned(), |w| format!("#{}", w.position))
}

/// How long it is from `since` to `now`.
fn lasted(since: u64, now: u64) -> String {
    time::short_duration(now.saturating_sub(since))
}

fn yes_or_none(yes: bool) -> String {
    if yes { "yes" } else { NONE }.to_owned()
}

/// A job's size; one that has none is part of another.
fn size_said(size: Option<Size>) -> String {
    size.map_or_else(|| "nested".to_owned(), |size| size.to_string())
}

/// `every card`, or `card a` with a long name cut.
fn gpu_name(gpu: &Gpu) -> String {
    let max = CARD_MAX_CHARS + "card ".len();
    cut(&gpu.to_string(), max).into_owned()
}

fn gpu_said(owner: &Owner) -> String {
    let gpu = owner.gpu.as_ref();
    gpu.map_or_else(|| NONE.to_owned(), gpu_name)
}

/// The agent, the session and the repository of `owner`, cut.
fn who(owner: &Owner) -> [String; 3] {
    [
        (&owner.agent, NAME_MAX_CHARS),
        (&owner.session, NAME_MAX_CHARS),
        (&owner.repo, REPO_MAX_CHARS),
    ]
    .map(|(text, max)| cut(&sanitize(text), max).into_owned())
}

/// `claude (session 1234) in o/r`, cut.
fn short_owner(owner: &Owner) -> String {
    let [agent, session, repo] = who(owner);
    format!("{agent} (session {session}) in {repo}")
}

/// Who changed the priority of `owner`, if another session did.
fn changed_by(owner: &Owner) -> Option<String> {
    let by = owner.priority_set_by.as_ref()?;
    Some(format!(
        "{}, session {}, in {}",
        cut(&sanitize(&by.agent), NAME_MAX_CHARS),
        cut(&sanitize(&by.session), NAME_MAX_CHARS),
        cut(&sanitize(&by.repo), REPO_MAX_CHARS)
    ))
}

/// What `owner` says it is, or its command if it says nothing, after who
/// changed its priority.
fn what_said(owner: &Owner) -> String {
    let changed =
        changed_by(owner).map_or_else(String::new, |by| format!("[priority set by {by}] "));
    let what = if owner.what.is_empty() {
        format!("$ {}", owner.command_line())
    } else {
        sanitize(&owner.what).into_owned()
    };
    format!("{changed}{}", cut(&what, WHAT_MAX_CHARS))
}

/// `text`, or its start and [`CUT`] where it has more than `max` characters.
fn cut(text: &str, max: usize) -> Cow<'_, str> {
    if text.chars().nth(max).is_none() {
        return Cow::Borrowed(text);
    }
    let kept: String = text.chars().take(max.saturating_sub(CUT.len())).collect();
    Cow::Owned(kept + CUT)
}

/// `rows` in columns under `header`, two spaces in; nothing without rows. The
/// last column is as long as it is: free text there moves no other.
///
/// Every character counts as one column. A terminal draws some as two (CJK,
/// emoji) or none (combining marks), so a row with those in a name is shifted:
/// their widths need a table that std does not have.
fn table<const N: usize>(header: [&str; N], rows: impl Iterator<Item = [String; N]>) -> String {
    let rows: Vec<_> = std::iter::once(header.map(str::to_owned))
        .chain(rows)
        .collect();
    if rows.len() == 1 {
        return String::new();
    }
    let width = |column: usize| {
        let cells = rows.iter().map(|row| row[column].chars().count());
        cells.max().unwrap_or(0)
    };
    let widths: [usize; N] = std::array::from_fn(width);
    let mut s = String::new();
    for row in &rows {
        let cells: Vec<_> = row
            .iter()
            .zip(widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        s.push_str("  ");
        s.push_str(cells.join("  ").trim_end());
        s.push('\n');
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_between_characters_to_the_length_given() {
        assert_eq!(cut("abcdef", 6), "abcdef");
        assert_eq!(cut("abcdefg", 6), "abc...");
        assert_eq!(cut("\u{e9}\u{e9}\u{e9}\u{e9}\u{e9}", 4), "\u{e9}...");
        assert_eq!(cut("", 6), "");
    }

    #[test]
    fn a_table_pads_each_column_to_the_most_characters_in_it() {
        let row = |cells: [&str; 3]| cells.map(str::to_owned);
        let rows = [row(["1", "\u{e9}t\u{e9}s", "x y"]), row(["22", "b", ""])];
        assert_eq!(
            table(["#", "B", "C"], rows.into_iter()),
            "  #   B     C\n  1   \u{e9}t\u{e9}s  x y\n  22  b\n"
        );
        assert_eq!(table(["#", "B", "C"], std::iter::empty()), "");
    }
}
