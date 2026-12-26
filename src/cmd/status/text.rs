//! [`Report`] as text, for people.

use super::{CardView, EntryState, LaneView, PerfState, Report};
use crate::gpu::Gpu;
use crate::mode::Mode;
use crate::rank::Priority;
use crate::size::{Lane, Size};
use crate::state::{Owner, sanitize};
use crate::time;

/// The report for people.
pub(super) fn human(report: &Report) -> String {
    let mut s = format!("mode: {}\n", report.mode);
    let perf = &report.perf;
    // Set whenever the lock is held.
    let deadline = perf.deadline.map(time::iso8601).unwrap_or_default();
    match (&perf.record, perf.state) {
        (_, PerfState::Free) => s.push_str("perf: free\n"),
        (Some(r), state) => {
            let tag = match state {
                PerfState::Lapsed => format!(" [LAPSED: jobs go ahead since {deadline}]"),
                PerfState::Released => " [released: its holder is letting go]".to_owned(),
                _ => String::new(),
            };
            s.push_str(&format!("perf: held by {}{tag}\n", r.owner.describe()));
            s.push_str(&format!(
                "  since {}, {}, pid {}{}\n",
                time::iso8601(r.owner.started),
                r.held_until(),
                r.owner.pid,
                priority_said(Some(r.owner.priority()), &r.owner)
            ));
            s.push_str(&format!("  $ {}\n", r.owner.command_line()));
        }
        (None, PerfState::Lapsed) => s.push_str(&format!(
            "perf: held, with no readable record [LAPSED: jobs go ahead since {deadline}]\n"
        )),
        (None, PerfState::OwnerUnknown) => s.push_str(&format!(
            "perf: held, owner unknown (its record cannot be read); jobs go ahead after {deadline}\n"
        )),
        (None, _) => s.push_str(&format!(
            "perf: being taken (no record yet); jobs go ahead after {deadline}\n"
        )),
    }
    let stale = report
        .jobs
        .iter()
        .filter(|j| j.state == EntryState::Stale)
        .count();
    s.push_str(&format!(
        "jobs: {} running, {stale} stale\n",
        report.jobs.len() - stale
    ));
    for (lane, view) in [
        (Lane::Medium, &report.lanes.medium),
        (Lane::Large, &report.lanes.large),
    ] {
        s.push_str(&lane_line(lane, view, report.mode));
    }
    for view in &report.gpu {
        s.push_str(&card_line(view, report.mode));
    }
    for job in &report.jobs {
        let tag = match job.state {
            EntryState::Running => "",
            EntryState::Stale => " [STALE: it ended without removing its entry]",
            EntryState::Unknown => " [UNKNOWN: its lock cannot be tried]",
        };
        match &job.record {
            Some(owner) => {
                s.push_str(&format!("  - {}{tag}\n", owner.describe()));
                s.push_str(&format!(
                    "    since {}, pid {}{}{}{}\n",
                    time::iso8601(owner.started),
                    owner.pid,
                    size_said(job.size),
                    gpu_said(owner),
                    priority_said(job.priority, owner)
                ));
                s.push_str(&format!("    $ {}\n", owner.command_line()));
            }
            None => s.push_str(&format!("  - {} (registering){tag}\n", sanitize(&job.id))),
        }
    }
    s.push_str(&format!("queue: {} waiting\n", report.queue.len()));
    let held = perf.state != PerfState::Free;
    for waiter in &report.queue {
        let kind = waiter.kind.name();
        let tag = if waiter.stalled {
            " [STALLED: it stopped looking; it holds nobody back]"
        } else {
            ""
        };
        let on = match &waiter.waiting_on {
            Some(id) => format!("waiting on {}", sanitize(id)),
            None if held => "waiting on the perf lock".to_owned(),
            None => waiter.size.and_then(Size::lane).map_or_else(
                || "next".to_owned(),
                |lane| format!("waiting for a place in the {lane} lane"),
            ),
        };
        match (&waiter.record, waiter.since) {
            (Some(owner), Some(since)) => {
                s.push_str(&format!("  - {kind}: {}{tag}\n", owner.describe()));
                s.push_str(&format!(
                    "    since {}, {on}, pid {}{}{}{}\n",
                    time::iso8601(since),
                    owner.pid,
                    size_said(waiter.size),
                    gpu_said(owner),
                    priority_said(waiter.priority, owner)
                ));
                s.push_str(&format!("    $ {}\n", owner.command_line()));
            }
            _ => s.push_str(&format!(
                "  - {kind}: {} (queuing), {on}{tag}\n",
                sanitize(&waiter.id)
            )),
        }
    }
    s
}

/// `medium: 2 of 7 running`, where the limit comes from when it is not simply
/// the one set, and what is wrong with it.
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
    let over = if view.over {
        " [OVER: more run than the limit; none starts until fewer do]"
    } else {
        ""
    };
    format!(
        "{lane}: {} of {} running{source}{damaged}{over}\n",
        view.running, view.limit
    )
}

/// `gpu, every card: a job would wait; held by ID since T; waiting: ID, ID`.
fn card_line(view: &CardView, mode: Mode) -> String {
    let gpu = Gpu::from(view.card.clone());
    let now = match (mode, view.starts_now) {
        (Mode::LowCompute, _) => "refused in low compute mode",
        (Mode::Normal, true) => "a job would start now",
        (Mode::Normal, false) => "a job would wait",
    };
    let list = |what: &str, items: Vec<String>| {
        if items.is_empty() {
            String::new()
        } else {
            format!("; {what} {}", items.join(", "))
        }
    };
    let holders = view.held_by.iter().map(|holder| {
        let since = holder.since.map(time::iso8601);
        let since = since.map_or_else(String::new, |since| format!(" since {since}"));
        format!("{}{since}", sanitize(&holder.id))
    });
    let waiters = view.waiting.iter().map(|id| sanitize(id).into_owned());
    format!(
        "gpu, {gpu}: {now}{}{}\n",
        list("held by", holders.collect()),
        list("waiting:", waiters.collect())
    )
}

/// `, high priority` for a job or measurement of that one, which `owner`
/// describes, with who set it if another session did.
fn priority_said(priority: Option<Priority>, owner: &Owner) -> String {
    let Some(priority) = priority else {
        return String::new();
    };
    let by = owner.priority_set_by.as_ref().map(|by| {
        format!(
            " (set by {}, session {}, in {})",
            sanitize(&by.agent),
            sanitize(&by.session),
            sanitize(&by.repo)
        )
    });
    format!(", {priority} priority{}", by.unwrap_or_default())
}

/// `, gpu: card a` for a job that takes that card, else nothing.
fn gpu_said(owner: &Owner) -> String {
    let gpu = owner.gpu.as_ref();
    gpu.map_or_else(String::new, |gpu| format!(", gpu: {gpu}"))
}

/// `, medium` for a job of that size, else nothing.
fn size_said(size: Option<Size>) -> String {
    size.map_or_else(String::new, |size| format!(", {size}"))
}
