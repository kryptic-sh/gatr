use std::fs;

use super::*;
use crate::queue::TicketRecord;
use crate::rank::{PRIORITY_AGE, Priority};

const HOUR: u64 = PRIORITY_AGE.as_secs() * 1_000_000_000;
const NOW: u64 = 1000 * HOUR;

/// The ticket of `id`, of `session` and `priority`, which arrived at `arrived`.
fn ticket(
    id: &str,
    kind: WaiterKind,
    session: &str,
    priority: Priority,
    arrived: u64,
) -> TicketView {
    let owner = Owner {
        session: session.into(),
        size: (kind == WaiterKind::Job).then_some(Size::Medium),
        priority: Some(priority),
        ..crate::identity::owner(id.into(), "h".into(), None, &[])
    };
    TicketView {
        id: id.into(),
        kind,
        live: true,
        deadline: None,
        record: Some(TicketRecord {
            owner,
            since: 0,
            arrived,
            stall_ms: 0,
        }),
    }
}

fn job(id: &str, session: &str, priority: Priority, arrived: u64) -> TicketView {
    ticket(id, WaiterKind::Job, session, priority, arrived)
}

fn measurement(id: &str, priority: Priority, arrived: u64) -> TicketView {
    ticket(id, WaiterKind::Measurement, "m", priority, arrived)
}

/// `t` as the ticket of a nested job.
fn nested(mut t: TicketView) -> TicketView {
    let owner = &mut t.record.as_mut().unwrap().owner;
    owner.size = None;
    owner.nested_in = Some("parent".into());
    t
}

fn turns(queue: Vec<TicketView>) -> Turns {
    Turns {
        queue,
        jobs: Vec::new(),
        served: LastServed::default(),
        watched: None,
        now_nanos: NOW,
    }
}

fn ids(tickets: Vec<&TicketView>) -> Vec<&str> {
    tickets.into_iter().map(|t| t.id.as_str()).collect()
}

/// The ids of the jobs that measurement `id` of `turns` lets go first.
fn first_for<'a>(turns: &'a Turns, id: &str) -> Vec<&'a str> {
    ids(turns.jobs_first(turns.ticket(id).unwrap().waiter().unwrap()))
}

/// The id of what `id` of `turns` waits behind, of its own kind.
fn behind<'a>(turns: &'a Turns, id: &str) -> Option<&'a str> {
    let t = turns.ticket(id).unwrap();
    let me = t.waiter().unwrap();
    let ahead = match t.kind {
        WaiterKind::Job => turns.job_ahead(&t.record.as_ref().unwrap().owner, me),
        WaiterKind::Measurement => turns.measurement_ahead(me),
    };
    ahead.map(|t| t.id.as_str())
}

#[test]
fn the_queue_reads_in_the_order_it_stands_in() {
    let mut unreadable = job("unreadable", "s", Priority::High, NOW - 50);
    unreadable.record = None;
    let mut gone = job("gone", "s", Priority::High, NOW - 50);
    gone.live = false;
    let turns = turns(vec![
        unreadable,
        gone,
        job("low", "a", Priority::Low, NOW - 9),
        measurement("m-normal", Priority::Normal, NOW - 7),
        job("normal", "b", Priority::Normal, NOW - 8),
        job("later", "c", Priority::Normal, NOW - 6),
        measurement("m-high", Priority::High, NOW - 5),
        job("high", "d", Priority::High, NOW - 4),
        nested(job("nested", "e", Priority::Normal, NOW - 3)),
    ]);
    // Every measurement lets `nested` go first, though it came last, and
    // `unreadable`, which has no known place.
    let order = [
        "nested",
        "m-high",
        "high",
        "normal",
        "m-normal",
        "later",
        "low",
        "unreadable",
    ];
    assert_eq!(ids(turns.in_order()), order);
    assert_eq!(first_for(&turns, "m-high"), ["unreadable", "nested"]);
    let mut first = first_for(&turns, "m-normal");
    first.sort_unstable();
    assert_eq!(first, ["high", "nested", "normal", "unreadable"]);
    for (id, ahead) in [
        ("high", None),
        ("normal", Some("high")),
        ("later", Some("normal")),
        ("low", Some("later")),
        ("nested", None),
        ("m-high", None),
        ("m-normal", Some("m-high")),
    ] {
        assert_eq!(behind(&turns, id), ahead, "{id}");
    }
}

#[test]
fn a_nested_job_goes_before_every_measurement() {
    let turns = turns(vec![
        measurement("before", Priority::Low, NOW - 3),
        nested(job("nested", "s", Priority::Normal, NOW - 2)),
        measurement("after", Priority::High, NOW - 1),
    ]);
    assert_eq!(first_for(&turns, "before"), ["nested"]);
    assert_eq!(first_for(&turns, "after"), ["nested"]);
}

/// Whether it came before or after: left out only when it came later, it could
/// still close a circle through a third waiter.
#[test]
fn a_waiter_of_0_2_0_holds_back_none_of_its_kind() {
    let old = |mut t: TicketView| {
        t.record.as_mut().unwrap().owner.priority = None;
        t
    };
    let turns = turns(vec![
        old(job("old-j1", "a", Priority::Normal, NOW - 9)),
        old(measurement("old-m1", Priority::Normal, NOW - 8)),
        job("j", "b", Priority::Low, NOW - 7),
        measurement("m", Priority::Low, NOW - 6),
        old(job("old-j2", "c", Priority::Normal, NOW - 5)),
        old(measurement("old-m2", Priority::Normal, NOW - 4)),
    ]);
    assert_eq!(behind(&turns, "j"), None);
    assert_eq!(behind(&turns, "m"), None);
    // A measurement still lets the jobs go first: no job waits for it.
    assert_eq!(first_for(&turns, "m"), ["old-j1", "j", "old-j2"]);
}

#[test]
fn a_lane_serves_the_sessions_in_turns() {
    let mut turns = turns(vec![
        job("a1", "a", Priority::Normal, NOW - 9),
        job("a2", "a", Priority::Normal, NOW - 8),
        job("b1", "b", Priority::Normal, NOW - 7),
        job("c1", "c", Priority::Normal, NOW - 6),
    ]);
    assert_eq!(ids(turns.in_order()), ["a1", "a2", "b1", "c1"]);
    let mut serve = |id: &str, at| {
        let owner = turns
            .ticket(id)
            .unwrap()
            .record
            .as_ref()
            .unwrap()
            .owner
            .clone();
        turns.served.record(Size::Medium, owner.fairness_key(), at);
    };
    serve("b1", NOW - 3);
    serve("a1", NOW - 2);
    assert_eq!(ids(turns.in_order()), ["c1", "b1", "a1", "a2"]);

    // One of b's still runs: a goes first, though it was served later.
    let running = turns.ticket("b1").unwrap().record.clone().unwrap().owner;
    let entry = |state| JobView {
        id: "running".into(),
        state,
        owner: Some(running.clone()),
    };
    turns.jobs = vec![entry(JobState::Ended)];
    assert_eq!(ids(turns.in_order()), ["c1", "b1", "a1", "a2"]);
    turns.jobs = vec![entry(JobState::Running)];
    assert_eq!(ids(turns.in_order()), ["c1", "a1", "a2", "b1"]);
}

#[test]
fn only_what_its_ticket_says_by_now_changes_the_priority_of_an_owner() {
    let mut raised = job("j", "s", Priority::High, NOW - 5);
    let by = crate::state::ChangedBy {
        agent: "a".into(),
        session: "other".into(),
        repo: "o/r".into(),
    };
    raised.record.as_mut().unwrap().owner.priority_set_by = Some(by.clone());
    let turns = turns(vec![raised]);
    let owner = |id: &str| job(id, "s", Priority::Low, 0).record.unwrap().owner;
    let changed = turns.with_own_priority(&owner("j"));
    assert_eq!(changed.priority(), Priority::High);
    assert_eq!(changed.priority_set_by, Some(by));
    let me = owner("j");
    assert_eq!(turns.myself(&me, Some(1)).priority, Priority::High);
    assert_eq!(turns.myself(&me, Some(1)).arrived_nanos, NOW - 5);

    // Without a ticket, what the owner says, from its arrival or from now.
    let other = owner("other");
    assert_eq!(turns.with_own_priority(&other), other);
    assert_eq!(turns.myself(&other, Some(1)).arrived_nanos, 1);
    assert_eq!(turns.myself(&other, None).arrived_nanos, NOW);
    // The clock went back since.
    assert_eq!(turns.myself(&other, Some(NOW + 1)).arrived_nanos, NOW);
    assert_eq!(turns.myself(&other, None).priority, Priority::Low);
}

#[test]
fn a_damaged_file_of_services_reads_as_nobody_served() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path().to_owned());
    let read = || Turns::of(&paths, Vec::new(), Vec::new(), None);
    let (missing, warning) = read();
    assert_eq!((missing.served, warning), (LastServed::default(), None));
    fs::write(&paths.last_served, r#"[{"size":"huge"}]"#).unwrap();
    let (damaged, warning) = read();
    assert_eq!(damaged.served, LastServed::default());
    assert!(warning.unwrap().contains("last-served.json"));
}

#[test]
fn a_session_is_counted_for_each_size_apart() {
    let large = |mut t: TicketView| {
        t.record.as_mut().unwrap().owner.size = Some(Size::Large);
        t
    };
    // By its large job a has waited longer, by its medium one b has.
    let mut turns = turns(vec![
        large(job("a-large", "a", Priority::Normal, NOW - 9)),
        job("b", "b", Priority::Normal, NOW - 8),
        job("a", "a", Priority::Normal, NOW - 7),
    ]);
    assert_eq!(behind(&turns, "a"), Some("b"));
    assert_eq!(behind(&turns, "b"), None);

    // Both were served, a first, and a large job of a runs.
    let owner = |turns: &Turns, id: &str| turns.ticket(id).unwrap().record.clone().unwrap().owner;
    for (id, at) in [("a", NOW - 3), ("b", NOW - 2)] {
        let key = owner(&turns, id).fairness_key();
        turns.served.record(Size::Medium, key, at);
    }
    turns.jobs = vec![JobView {
        id: "running".into(),
        state: JobState::Running,
        owner: Some(owner(&turns, "a-large")),
    }];
    assert_eq!(behind(&turns, "a"), None);
    assert_eq!(behind(&turns, "b"), Some("a"));
}

#[test]
fn the_last_job_before_a_measurement_is_the_last_by_rank() {
    let turns = turns(vec![
        job("normal", "a", Priority::Normal, NOW - 3),
        job("high", "b", Priority::High, NOW - 2),
        measurement("m", Priority::Normal, NOW - 1),
    ]);
    let m = turns.ticket("m").unwrap().waiter().unwrap();
    assert_eq!(turns.last_job_first(m).unwrap().id, "normal");
}
