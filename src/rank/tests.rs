use std::collections::HashMap;
use std::sync::LazyLock;

use super::Priority::{High, Low, Normal};
use super::*;

const PRIORITIES: [Priority; 3] = [Low, Normal, High];
const MINUTE: u64 = 60_000_000_000;

/// [`PRIORITY_AGE`] in nanoseconds.
fn age() -> u64 {
    u64::try_from(PRIORITY_AGE.as_nanos()).unwrap()
}

/// [`SERVED_KEPT`] in nanoseconds.
fn kept() -> u64 {
    u64::try_from(SERVED_KEPT.as_nanos()).unwrap()
}

fn waiter(priority: Priority, arrived_nanos: u64, id: &str) -> Waiter<'_> {
    Waiter {
        priority,
        arrived_nanos,
        id,
    }
}

/// The only waiting job of a session that has `running` jobs and was served at
/// `served_nanos`.
fn job(waiter: Waiter<'_>, running: usize, served_nanos: Option<u64>) -> WaitingJob<'_> {
    WaitingJob {
        waiter,
        running,
        served_nanos,
        session_arrived_nanos: waiter.arrived_nanos,
    }
}

/// [`job`], whose session has another waiting since `arrived_nanos`.
fn behind_own(job: WaitingJob<'_>, arrived_nanos: u64) -> WaitingJob<'_> {
    WaitingJob {
        session_arrived_nanos: arrived_nanos,
        ..job
    }
}

/// A job of a session that has had nothing.
fn first_job(priority: Priority, arrived_nanos: u64, id: &str) -> WaitingJob<'_> {
    job(waiter(priority, arrived_nanos, id), 0, None)
}

/// A kind of job, as far as [`LastServed`] knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kind {
    size: String,
}

fn kind(size: &str) -> Kind {
    Kind { size: size.into() }
}

fn session(name: &str) -> FairnessKey {
    FairnessKey::new(name, "o/r")
}

#[test]
fn a_priority_reads_back_from_its_name_and_its_json() {
    for (priority, name) in [(Low, "low"), (Normal, "normal"), (High, "high")] {
        assert_eq!(priority.to_string(), name);
        assert_eq!(Priority::from_str(name, false), Ok(priority));
        let json = format!("\"{name}\"");
        assert_eq!(serde_json::to_string(&priority).unwrap(), json);
        assert_eq!(serde_json::from_str::<Priority>(&json).unwrap(), priority);
    }
    assert_eq!(Priority::default(), Normal);
    for wrong in ["", "High", "urgent", " low"] {
        assert!(Priority::from_str(wrong, false).is_err(), "{wrong:?}");
    }
}

#[test]
fn work_without_a_session_counts_by_repository() {
    assert_eq!(
        FairnessKey::new("s", "o/r"),
        FairnessKey::Session("s".into())
    );
    for none in ["", "-"] {
        assert_eq!(
            FairnessKey::new(none, "o/r"),
            FairnessKey::Repository("o/r".into())
        );
    }
}

#[test]
fn a_priority_rises_one_level_at_each_whole_interval_up_to_high() {
    let from = 5 * MINUTE;
    for (priority, by_interval) in [
        (Low, [Low, Normal, High, High]),
        (Normal, [Normal, High, High, High]),
        (High, [High, High, High, High]),
    ] {
        for (intervals, expected) in (0u64..).zip(by_interval) {
            let start = from + intervals * age();
            assert_eq!(priority.aged(from, start), expected);
            assert_eq!(priority.aged(from, start + age() - 1), expected);
        }
    }
}

#[test]
fn a_clock_behind_counts_as_no_wait_and_extreme_times_saturate() {
    for priority in PRIORITIES {
        for (from, now) in [(1, 0), (u64::MAX, 0), (u64::MAX, u64::MAX), (0, 0)] {
            assert_eq!(priority.aged(from, now), priority);
        }
        assert_eq!(priority.aged(0, u64::MAX), High);
    }
}

#[test]
fn a_job_ages_from_the_later_of_its_arrival_and_its_sessions_last_service() {
    let (early, late) = (5 * MINUTE, 9 * MINUTE);
    for (arrived, served, from) in [
        (late, None, late),
        (late, Some(early), late),
        (early, Some(late), late),
    ] {
        let job = job(waiter(Low, arrived, "j"), 0, served);
        assert_eq!(job.rank(from + age() - 1).effective.0, Low);
        assert_eq!(job.rank(from + age()).effective.0, Normal);
    }
}

#[test]
fn a_new_job_does_not_age_with_an_older_one_of_its_session() {
    let now = 9 * age();
    let new = behind_own(first_job(Normal, now, "new"), 0);
    assert_eq!(new.rank(now).effective.0, Normal);
}

#[test]
fn a_service_ahead_of_the_clock_counts_as_now() {
    let now = 9 * age();
    let ahead = job(waiter(Low, 0, "j"), 0, Some(now + MINUTE));
    let just_served = job(waiter(Low, 0, "j"), 0, Some(now));
    assert_eq!(ahead.rank(now), just_served.rank(now));
}

#[test]
fn each_rule_of_the_job_order_decides_before_the_next() {
    let now = 10 * age();
    let ago = |minutes: u64| now - minutes * MINUTE;
    for (rule, first, second) in [
        (
            "effective priority before running jobs",
            job(waiter(High, ago(0), "z"), 9, Some(ago(0))),
            first_job(Normal, ago(1), "a"),
        ),
        (
            "fewer running before served longer ago",
            job(waiter(Normal, ago(0), "z"), 1, Some(ago(0))),
            job(waiter(Normal, ago(9), "a"), 2, Some(ago(9))),
        ),
        (
            "never served before served",
            first_job(High, ago(0), "z"),
            job(waiter(High, ago(1), "a"), 0, Some(ago(59))),
        ),
        (
            "served an interval ago as if never, whatever still runs",
            job(waiter(High, ago(70), "z"), 1, Some(ago(60))),
            first_job(High, ago(59), "a"),
        ),
        (
            "served longer ago before ageing longer",
            job(waiter(Normal, ago(0), "z"), 0, Some(ago(2))),
            job(waiter(Normal, ago(3), "a"), 0, Some(ago(1))),
        ),
        (
            "without a recent service, ageing longer before the given priority",
            first_job(Normal, ago(61), "z"),
            first_job(High, ago(60), "a"),
        ),
        (
            "a session ages from its first waiting job",
            behind_own(first_job(High, ago(0), "z"), ago(9)),
            first_job(High, ago(8), "a"),
        ),
        (
            "a service an interval ago still tells since when a session ages",
            first_job(High, ago(61), "z"),
            job(waiter(High, ago(99), "a"), 0, Some(ago(60))),
        ),
        (
            "of one session, the given priority before arrival",
            behind_own(job(waiter(High, ago(0), "z"), 0, Some(ago(65))), ago(61)),
            job(waiter(Normal, ago(61), "a"), 0, Some(ago(65))),
        ),
        (
            "arrival before id",
            job(waiter(Normal, ago(3), "z"), 0, Some(ago(1))),
            job(waiter(Normal, ago(2), "a"), 0, Some(ago(1))),
        ),
        (
            "id last",
            first_job(Normal, ago(1), "a"),
            first_job(Normal, ago(1), "b"),
        ),
    ] {
        assert!(first.rank(now) < second.rank(now), "{rule}");
        assert!(second.waits_behind(&first, now), "{rule}");
        assert!(!first.waits_behind(&second, now), "{rule}");
    }
}

#[test]
fn measurements_go_by_effective_priority_then_arrival_then_id() {
    let now = 10 * age();
    let ago = |minutes: u64| now - minutes * MINUTE;
    for (rule, first, second) in [
        (
            "priority before arrival",
            waiter(High, ago(0), "z"),
            waiter(Normal, ago(59), "a"),
        ),
        (
            "raised by its wait",
            waiter(Normal, ago(60), "z"),
            waiter(High, ago(59), "a"),
        ),
        (
            "id last",
            waiter(Normal, ago(1), "a"),
            waiter(Normal, ago(1), "b"),
        ),
    ] {
        assert!(
            first.measurement_rank(now) < second.measurement_rank(now),
            "{rule}"
        );
    }
}

#[test]
fn a_measurement_lets_jobs_go_first_by_effective_priority_then_ageing_then_id() {
    let arrived = 100 * MINUTE;
    for (job, measurement, now, expected) in [
        // Of the same priority: earlier, or at the same instant by id.
        (first_job(Normal, arrived - 1, "z"), Normal, arrived, true),
        (first_job(Normal, arrived, "a"), Normal, arrived, true),
        (first_job(Normal, arrived, "z"), Normal, arrived, false),
        (
            first_job(Normal, arrived + 1, "a"),
            Normal,
            arrived + 1,
            false,
        ),
        // A service after the measurement arrived puts an earlier job behind
        // it.
        (
            job(waiter(Normal, 0, "a"), 0, Some(arrived - 1)),
            Normal,
            arrived + 1,
            true,
        ),
        (
            job(waiter(Normal, 0, "a"), 0, Some(arrived + 1)),
            Normal,
            arrived + 1,
            false,
        ),
        // An older job of its session does not take a later one along.
        (
            behind_own(first_job(High, arrived + 1, "a"), arrived - 1),
            High,
            arrived + 1,
            false,
        ),
        // Of another: the higher one, whichever came first.
        (first_job(Low, arrived - 1, "a"), Normal, arrived, false),
        (first_job(High, arrived + 1, "z"), Normal, arrived + 1, true),
        // The measurement's ageing counts, from the instant it rises.
        (
            first_job(High, arrived + 1, "a"),
            Normal,
            arrived + age() - 1,
            true,
        ),
        (
            first_job(High, arrived + 1, "a"),
            Normal,
            arrived + age(),
            false,
        ),
        // And the job's, from its session's last service.
        (
            first_job(Normal, arrived - 1, "z"),
            High,
            arrived - 1 + age(),
            true,
        ),
        (
            job(waiter(Normal, arrived - 1, "z"), 0, Some(arrived)),
            High,
            arrived - 1 + age(),
            false,
        ),
    ] {
        let measurement = waiter(measurement, arrived, "m");
        assert_eq!(
            job.goes_before_measurement(&measurement, now),
            expected,
            "{job:?} before {measurement:?} at {now}"
        );
    }
}

/// Every combination of a priority, arrivals and a last service around the
/// boundaries, and a number of running jobs, each with an id of its own.
fn combinations() -> Vec<WaitingJob<'static>> {
    /// Not in the order of any other key.
    static IDS: LazyLock<Vec<String>> =
        LazyLock::new(|| (0..144).map(|n| format!("{:03}", n * 31 % 144)).collect());
    let mut all = Vec::new();
    for priority in PRIORITIES {
        for arrived in [0, age() - 1, age(), 3 * age()] {
            for session_arrived in [0, arrived] {
                for running in [0, 1] {
                    for served in [None, Some(0), Some(2 * age())] {
                        let waiter = waiter(priority, arrived, &IDS[all.len()]);
                        all.push(behind_own(job(waiter, running, served), session_arrived));
                    }
                }
            }
        }
    }
    assert_eq!(all.len(), IDS.len());
    if cfg!(miri) {
        // Miri looks for undefined behaviour, not for a missed case, and takes
        // minutes over all of them.
        return all.into_iter().step_by(13).collect();
    }
    all
}

/// The instants the combinations are compared at: at the first ones, some have
/// yet to arrive; the last service is a recent one at some and not at others.
fn instants() -> [u64; 5] {
    [0, 2 * age(), 2 * age() + age() / 2, 3 * age(), 9 * age()]
}

#[test]
fn the_waiting_jobs_form_one_line() {
    let all = combinations();
    for now in instants() {
        // Placed by how many it waits behind, each job waits behind just those
        // before it: total, antisymmetric and transitive.
        let place = |a: &WaitingJob<'_>| all.iter().filter(|b| a.waits_behind(b, now)).count();
        let places: Vec<_> = all.iter().map(place).collect();
        for (a, a_place) in all.iter().zip(&places) {
            for (b, b_place) in all.iter().zip(&places) {
                assert_eq!(a.waits_behind(b, now), a_place > b_place, "{a:?} and {b:?}");
                assert_eq!(a == b, a_place == b_place, "{a:?} and {b:?}");
            }
        }
    }
}

#[test]
fn raising_a_waiter_never_puts_another_before_it() {
    let all = combinations();
    for now in instants() {
        for before in &all {
            for raised in PRIORITIES {
                if raised <= before.waiter.priority {
                    continue;
                }
                let mut after = *before;
                after.waiter.priority = raised;
                assert!(after.waiter.measurement_rank(now) <= before.waiter.measurement_rank(now));
                for other in all.iter().filter(|other| *other != before) {
                    assert!(
                        before.waits_behind(other, now) || !after.waits_behind(other, now),
                        "{before:?} and {other:?}"
                    );
                    assert!(
                        after.goes_before_measurement(&other.waiter, now)
                            || !before.goes_before_measurement(&other.waiter, now),
                        "{before:?} and measurement {other:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn the_last_service_is_kept_for_each_kind_of_job_and_session() {
    let mut served = LastServed::default();
    served.record(kind("medium"), session("a"), 1);
    served.record(kind("large"), session("a"), 2);
    served.record(kind("medium"), session("b"), 3);
    served.record(kind("medium"), session("a"), 4);
    assert_eq!(served.time(&kind("medium"), &session("a"), 9), Some(4));
    assert_eq!(served.time(&kind("large"), &session("a"), 9), Some(2));
    assert_eq!(served.time(&kind("medium"), &session("b"), 9), Some(3));
    assert_eq!(served.time(&kind("large"), &session("b"), 9), None);
    // One line for each, however often it is served.
    assert_eq!(served.0.len(), 3);
}

#[test]
fn the_last_service_reads_back_from_its_json() {
    let mut served = LastServed::default();
    served.record(kind("medium"), FairnessKey::new("same", "o/r"), 1);
    served.record(kind("medium"), FairnessKey::new("-", "same"), 2);
    let json = r#"[{"size":"medium","session":"same","served_nanos":1},{"size":"medium","repository":"same","served_nanos":2}]"#;
    assert_eq!(serde_json::to_string(&served).unwrap(), json);
    assert_eq!(
        serde_json::from_str::<LastServed<Kind>>(json).unwrap(),
        served
    );
}

#[test]
fn a_service_is_forgotten_and_dropped_once_it_is_too_old() {
    let mut served = LastServed::default();
    served.record(kind("medium"), session("a"), MINUTE);
    let end = MINUTE + kept();
    assert_eq!(
        served.time(&kind("medium"), &session("a"), end - 1),
        Some(MINUTE)
    );
    assert_eq!(served.time(&kind("medium"), &session("a"), end), None);
    served.record(kind("medium"), session("b"), end - 1);
    assert_eq!(served.0.len(), 2);
    served.record(kind("medium"), session("b"), end);
    assert_eq!(served.0.len(), 1);
}

#[test]
fn a_recorded_time_ahead_of_the_clock_is_set_back_by_the_next_record() {
    let mut served = LastServed::default();
    served.record(kind("medium"), session("a"), 9 * age());
    assert_eq!(
        served.time(&kind("medium"), &session("a"), age()),
        Some(age())
    );
    assert_eq!(
        served.time(&kind("medium"), &session("a"), 2 * age()),
        Some(2 * age())
    );
    served.record(kind("medium"), session("b"), 2 * age());
    assert_eq!(
        served.time(&kind("medium"), &session("a"), 3 * age()),
        Some(2 * age())
    );
}

/// Forgetting a service must not raise the session's jobs, and a job's ageing
/// has to be over by then.
#[test]
fn a_service_is_kept_until_every_priority_has_risen_to_high() {
    for priority in PRIORITIES {
        assert_eq!(priority.aged(0, kept()), High);
    }
}

/// A job of a simulated lane, or a measurement; times are in minutes.
#[derive(Clone)]
struct LaneJob {
    id: String,
    session: String,
    priority: Priority,
    arrives: u64,
    runs: u64,
}

impl LaneJob {
    fn waiter(&self) -> Waiter<'_> {
        waiter(self.priority, self.arrives * MINUTE, &self.id)
    }
}

fn lane_job(id: &str, session: &str, priority: Priority, arrives: u64, runs: u64) -> LaneJob {
    LaneJob {
        id: id.into(),
        session: session.into(),
        priority,
        arrives,
        runs,
    }
}

/// The lane limits simulated: under Miri, which is slow, just the smallest.
const SLOTS: &[usize] = if cfg!(miri) { &[1] } else { &[1, 3] };

/// `count` jobs that all arrive at minute 0.
fn backlog(session: &str, priority: Priority, count: usize, runs: u64) -> Vec<LaneJob> {
    (0..count)
        .map(|n| lane_job(&format!("{session}{n:03}"), session, priority, 0, runs))
        .collect()
}

/// A job in each of `minutes`, each from a session of its own.
fn new_sessions(
    priority: Priority,
    minutes: impl Iterator<Item = u64>,
) -> impl Iterator<Item = LaneJob> {
    minutes.map(move |minute| {
        let id = format!("new{minute:03}");
        lane_job(&id, &id, priority, minute, STREAM_MINUTES)
    })
}

/// How long a job of [`new_sessions`] runs. No divisor of an interval, so a
/// slot is not free at the instant a waiter rises.
const STREAM_MINUTES: u64 = 7;

/// The minute in which the job or measurement `id` starts, where a lane of
/// `slots` is offered `jobs`, beside `measurements`.
///
/// Each minute, as many waiting jobs start as there are free slots; whichever
/// waits behind no other goes first. The first measurement in line starts as
/// soon as no job goes before it, ahead of the jobs that could start in the
/// same minute, which is the worst case for them: from there no other waiter
/// starts until the running jobs have ended and it has run.
fn simulate(slots: usize, jobs: &[LaneJob], measurements: &[LaneJob], id: &str) -> Option<u64> {
    let mut waiting: Vec<&LaneJob> = jobs.iter().collect();
    let mut measurements: Vec<&LaneJob> = measurements.iter().collect();
    let mut running: Vec<(u64, &LaneJob)> = Vec::new();
    let mut held_until = 0;
    let mut last_served = LastServed::default();
    for minute in 0..500 {
        let now = minute * MINUTE;
        running.retain(|(ends, _)| *ends > minute);
        if minute < held_until {
            continue;
        }
        let measurement = measurements
            .iter()
            .copied()
            .filter(|m| m.arrives <= minute)
            .min_by_key(|m| m.waiter().measurement_rank(now));
        loop {
            let full = running.len() == slots;
            if full && measurement.is_none() {
                break;
            }
            let mut first_arrivals: HashMap<&str, u64> = HashMap::new();
            for job in &waiting {
                let first = first_arrivals.entry(&job.session).or_insert(job.arrives);
                *first = job.arrives.min(*first);
            }
            let here: Vec<_> = waiting
                .iter()
                .filter(|j| j.arrives <= minute)
                .map(|j| WaitingJob {
                    waiter: j.waiter(),
                    running: running
                        .iter()
                        .filter(|(_, r)| r.session == j.session)
                        .count(),
                    served_nanos: last_served.time(&kind("size"), &session(&j.session), now),
                    session_arrived_nanos: first_arrivals[j.session.as_str()] * MINUTE,
                })
                .collect();
            let gate = measurement.filter(|m| {
                let measurement = m.waiter();
                !here
                    .iter()
                    .any(|j| j.goes_before_measurement(&measurement, now))
            });
            if let Some(measurement) = gate {
                if measurement.id == id {
                    return Some(minute);
                }
                let drained = running.iter().map(|(ends, _)| *ends).max();
                held_until = drained.unwrap_or(minute) + measurement.runs;
                measurements.retain(|m| m.id != measurement.id);
                break;
            }
            let first = here
                .iter()
                .copied()
                .reduce(|a, b| if a.waits_behind(&b, now) { b } else { a });
            let Some(first) = first.filter(|_| !full) else {
                break;
            };
            let place = waiting.iter().position(|j| j.id == first.waiter.id);
            let started = waiting.remove(place.expect("it was waiting"));
            if started.id == id {
                return Some(minute);
            }
            last_served.record(kind("size"), session(&started.session), now);
            running.push((minute + started.runs, started));
        }
    }
    None
}

#[test]
fn the_first_job_of_a_session_goes_before_the_backlog_of_another() {
    for &slots in SLOTS {
        let mut jobs = backlog("a", Normal, 20 * slots, 5);
        jobs.push(lane_job("b", "b", Normal, 41, 5));
        assert_eq!(simulate(slots, &jobs, &[], "b"), Some(45));
    }
}

#[test]
fn the_backlog_of_long_jobs_goes_before_a_newcomer_once_more_at_most() {
    // The last is longer than an hour or two, for which a service might seem
    // worth keeping.
    for runs in [60, 90, 180] {
        let mut jobs = backlog("a", Normal, 4, runs);
        jobs.push(lane_job("b", "b", Normal, 5, 5));
        assert_eq!(simulate(1, &jobs, &[], "b"), Some(2 * runs));
    }
}

#[test]
fn an_urgent_job_goes_before_a_backlog_that_has_waited_for_hours() {
    for &slots in SLOTS {
        for session in ["a", "b"] {
            // Both sessions have been served; the urgent job is one of theirs.
            let mut jobs = backlog("a", Normal, 30 * slots, 10);
            jobs.push(lane_job("b", "b", Normal, 0, 10));
            jobs.push(lane_job("urgent", session, High, 201, 5));
            assert_eq!(simulate(slots, &jobs, &[], "urgent"), Some(210));
        }
    }
}

#[test]
fn an_urgent_job_waits_for_one_aged_job_of_each_other_session_at_most() {
    // Beside few sessions, theirs have not aged. Beside nine, each has a job
    // that has waited for more than an hour by its turn.
    for (others, start) in [(3, 210), (9, 300)] {
        // Enough to last until then.
        let count = 30 / (others + 1) + 2;
        let mut jobs = backlog("z", Normal, count, 10);
        for n in 0..others {
            jobs.extend(backlog(&format!("a{n}"), Normal, count, 10));
        }
        jobs.push(lane_job("urgent", "z", High, 201, 5));
        assert_eq!(
            simulate(1, &jobs, &[], "urgent"),
            Some(start),
            "beside {others} sessions"
        );
    }
}

#[test]
fn an_urgent_job_goes_before_the_aged_backlog_of_its_own_session() {
    // The next turn of its session comes after 45, 100 and 90 minutes.
    for (sessions, runs, turn) in [(3, 15, 45), (5, 20, 100), (1, 90, 90)] {
        let mut jobs = backlog("own", Normal, 6, runs);
        jobs[0].priority = High;
        for n in 1..sessions {
            jobs.extend(backlog(&format!("s{n}"), High, 6, runs));
        }
        jobs.push(lane_job("urgent", "own", High, 5, 5));
        assert_eq!(
            simulate(1, &jobs, &[], "urgent"),
            Some(turn),
            "{sessions} sessions"
        );
    }
}

#[test]
fn a_session_that_is_served_nothing_starts_once_it_has_risen_to_high() {
    for &slots in SLOTS {
        for (priority, high_after) in [(Low, 120), (Normal, 60), (High, 0)] {
            // Every slot is taken as it arrives, and urgent work keeps coming.
            let mut jobs = backlog("busy", High, slots, STREAM_MINUTES);
            jobs.push(lane_job("patient", "patient", priority, 1, 5));
            jobs.extend(new_sessions(High, (2..150).step_by(2)));
            let start = simulate(slots, &jobs, &[], "patient").expect("it starts");
            let high = 1 + high_after;
            assert!(
                (high..=high + STREAM_MINUTES).contains(&start),
                "{priority}, {slots} slots: started at minute {start}"
            );
        }
    }
}

#[test]
fn new_sessions_hold_a_served_one_back_for_one_interval() {
    let mut jobs = backlog("served", High, 2, 5);
    jobs.extend(new_sessions(High, (1..90).step_by(5)));
    let start = simulate(1, &jobs, &[], "served001").expect("it starts");
    let interval = age() / MINUTE;
    assert!(
        (interval..interval + STREAM_MINUTES).contains(&start),
        "started at minute {start}"
    );
}

#[test]
fn a_job_that_never_ends_holds_its_session_back_for_one_interval() {
    const NEVER: u64 = u64::MAX / 2;
    let mut jobs = vec![
        lane_job("endless", "a", High, 0, NEVER),
        lane_job("next", "a", High, 0, 5),
    ];
    // Too much for the other slot, so one of them always waits.
    for n in 0..5 {
        jobs.extend(backlog(&format!("s{n}"), High, 5, 20));
    }
    assert_eq!(simulate(2, &jobs, &[], "next"), Some(60));
}

#[test]
fn a_session_with_a_job_running_goes_after_one_without_until_then() {
    let mut jobs = vec![
        lane_job("long", "a", High, 0, 90),
        lane_job("next", "a", High, 0, 5),
    ];
    // Served again and again, so always later than the other session.
    jobs.extend(backlog("b", High, 20, 5));
    assert_eq!(simulate(2, &jobs, &[], "next"), Some(60));
}

/// A measurement that runs for ten minutes.
fn measurement(id: &str, priority: Priority, arrives: u64) -> LaneJob {
    lane_job(id, "measuring", priority, arrives, 10)
}

#[test]
fn a_session_that_holds_its_own_low_job_back_holds_back_nobody_else() {
    for &slots in SLOTS {
        let mut jobs = backlog("x", High, slots, 5);
        jobs.push(lane_job("low", "x", Low, 1, 5));
        jobs.push(lane_job("b", "b", Normal, 3, 5));
        // Enough urgent jobs of the first session to fill the lane.
        for minute in (5..100).step_by(5) {
            for n in 0..slots {
                jobs.push(lane_job(&format!("x{minute}-{n}"), "x", High, minute, 5));
            }
        }
        let measurements = [measurement("m", Normal, 2)];
        let start = |id| simulate(slots, &jobs, &measurements, id);
        assert_eq!(start("m"), Some(2));
        assert_eq!(start("b"), Some(65));
    }
}

#[test]
fn an_urgent_job_goes_before_low_ones_and_a_measurement_that_waits_for_them() {
    for session in ["low", "other"] {
        // Low too, the measurement waits until the second of them starts at 30:
        // the others then age from later than it does. So an urgent job goes
        // before both until then, and after that waits until it has run.
        for (arrives, alone, beside) in [(10, 30, 30), (45, 60, 70)] {
            let mut jobs = backlog("low", Low, 20, 30);
            jobs.push(lane_job("urgent", session, High, arrives, 5));
            let measurements = [measurement("m", Low, 1)];
            assert_eq!(simulate(1, &jobs, &[], "urgent"), Some(alone));
            assert_eq!(simulate(1, &jobs, &measurements, "urgent"), Some(beside));
        }
    }
}

#[test]
fn a_measurement_waits_for_one_job_of_each_session_of_an_earlier_backlog() {
    for &slots in SLOTS {
        for sessions in [1, 4] {
            let mut jobs = Vec::new();
            for n in 0..sessions {
                jobs.extend(backlog(&format!("s{n}"), Normal, 20 * slots / sessions, 5));
            }
            // The backlog lasts until 100. By the time its first session has a
            // turn again, each was served since the measurement arrived. One
            // given low has to rise to their priority as well.
            let round = 5 * u64::try_from(sessions.div_ceil(slots)).unwrap();
            for (given, start) in [(Low, 61), (Normal, round), (High, 1)] {
                assert_eq!(
                    simulate(slots, &jobs, &[measurement("m", given, 1)], "m"),
                    Some(start),
                    "{given} behind {sessions} sessions"
                );
            }
        }
    }
}

/// The measurement waits for a job that each new session goes before, though
/// none of those goes before the measurement.
#[test]
fn new_sessions_hold_a_measurement_and_the_job_it_waits_for_back_for_one_interval() {
    for &slots in SLOTS {
        for given in [Normal, High] {
            let mut jobs = backlog("served", given, slots, 5);
            jobs.push(lane_job("job", "served", given, 1, 5));
            jobs.extend(new_sessions(given, 3..90));
            let measurements = [measurement("m", given, 2)];
            for id in ["job", "m"] {
                let start = simulate(slots, &jobs, &measurements, id).expect("it starts");
                assert!(
                    (60..=62 + STREAM_MINUTES).contains(&start),
                    "{id}, {given}: started at minute {start}"
                );
            }
        }
    }
}

#[test]
fn a_stream_of_measurements_holds_a_job_back_only_until_it_has_risen_to_theirs() {
    for &slots in SLOTS {
        for (measured, given, risen) in [
            (Normal, Normal, 0),
            (Normal, Low, 60),
            (High, Normal, 60),
            (High, Low, 120),
        ] {
            // One always waits: each takes ten minutes.
            let measurements: Vec<_> = (0..150)
                .step_by(5)
                .map(|minute| measurement(&format!("m{minute:03}"), measured, minute))
                .collect();
            let jobs = [lane_job("job", "job", given, 1, 5)];
            let start = simulate(slots, &jobs, &measurements, "job").expect("it starts");
            assert!(
                (1 + risen..=11 + risen).contains(&start),
                "{given} beside {measured}: started at minute {start}"
            );
        }
    }
}

#[test]
fn old_jobs_behind_the_urgent_ones_of_their_sessions_hold_no_measurement_back() {
    for sessions in [3, 4, 6] {
        let mut jobs = Vec::new();
        for n in 0..sessions {
            let session = format!("s{n}");
            jobs.push(lane_job(&format!("old{n}"), &session, Normal, 0, 20));
            // One always waits, so the old one never gets a turn.
            jobs.extend(backlog(&session, High, 500 / (20 * sessions) + 2, 20));
        }
        // It is high at 61, and by the time the first session has a turn again,
        // each was served since it arrived.
        let round = 20 * u64::try_from(sessions).unwrap();
        assert_eq!(
            simulate(1, &jobs, &[measurement("m", Normal, 1)], "m"),
            Some(round.max(61)),
            "{sessions} sessions"
        );
    }
}
