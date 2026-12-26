use std::fs;

use super::*;
use crate::budget;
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
            held_until: None,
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

/// The id of what `id` of `turns` waits for: a measurement for another, a job
/// for its [`Obstacle`].
fn behind<'a>(turns: &'a Turns, id: &str) -> Option<&'a str> {
    let t = turns.ticket(id).unwrap();
    let me = t.waiter().unwrap();
    match t.kind {
        WaiterKind::Job => turns
            .obstacle(&t.record.as_ref().unwrap().owner, me)
            .map(|obstacle| obstacle.id()),
        WaiterKind::Measurement => turns.measurement_ahead(me).map(|t| t.id.as_str()),
    }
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
        turns
            .served
            .record(Kind::of(&owner).unwrap(), owner.fairness_key(), at);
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

/// `t` as the ticket of a job of `size` that takes `gpu`: `None` for no card,
/// `*` for every one.
fn wanting(mut t: TicketView, size: Size, gpu: Option<&str>) -> TicketView {
    let owner = &mut t.record.as_mut().unwrap().owner;
    owner.size = Some(size);
    owner.gpu = gpu.map(|name| match name {
        "*" => Gpu::Every,
        name => Gpu::Card(name.parse().unwrap()),
    });
    t
}

/// A waiting job of a session of its own, `ago` before [`NOW`].
fn gpu_job(id: &str, size: Size, gpu: Option<&str>, ago: u64) -> TicketView {
    wanting(job(id, id, Priority::Normal, NOW - ago), size, gpu)
}

/// The entry of the running job that had the ticket `t`.
fn running(t: &TicketView) -> JobView {
    JobView {
        id: t.id.clone(),
        state: JobState::Running,
        owner: t.record.as_ref().map(|r| r.owner.clone()),
    }
}

#[test]
fn jobs_of_any_size_wait_for_a_card_in_one_order() {
    let mut urgent = gpu_job("urgent", Size::Large, Some("a"), 1);
    urgent.record.as_mut().unwrap().owner.priority = Some(Priority::High);
    let mut turns = turns(vec![
        gpu_job("small", Size::Small, Some("a"), 9),
        gpu_job("other-card", Size::Small, Some("b"), 8),
        gpu_job("medium", Size::Medium, Some("a"), 7),
        gpu_job("every", Size::Small, Some("*"), 6),
        gpu_job("late", Size::Small, Some("b"), 5),
        urgent,
    ]);
    for (id, obstacle) in [
        ("urgent", None),
        ("small", Some("urgent")),
        ("other-card", None),
        ("medium", Some("small")),
        ("every", Some("medium")),
        ("late", Some("every")),
    ] {
        assert_eq!(behind(&turns, id), obstacle, "{id}");
    }
    // Who holds the card is said before who waits for it.
    turns.jobs = vec![running(&gpu_job("holder", Size::Small, Some("a"), 9))];
    for (id, obstacle) in [
        ("urgent", Some("holder")),
        ("every", Some("holder")),
        ("other-card", None),
        ("late", Some("every")),
    ] {
        assert_eq!(behind(&turns, id), obstacle, "{id}");
    }
}

#[test]
fn a_job_whose_card_is_taken_holds_up_nobody_in_its_lane() {
    let mut turns = turns(vec![
        gpu_job("waits", Size::Medium, Some("a"), 9),
        gpu_job("no-card", Size::Medium, None, 8),
        gpu_job("other-card", Size::Medium, Some("b"), 7),
    ]);
    // While its card is free it is the next in the lane.
    assert_eq!(behind(&turns, "waits"), None);
    assert_eq!(behind(&turns, "no-card"), Some("waits"));
    turns.jobs = vec![running(&gpu_job("holder", Size::Small, Some("a"), 9))];
    assert_eq!(behind(&turns, "waits"), Some("holder"));
    assert_eq!(behind(&turns, "no-card"), None);
    assert_eq!(behind(&turns, "other-card"), Some("no-card"));
}

#[test]
fn only_a_job_that_is_next_in_its_lane_holds_a_card_back() {
    let mut turns = turns(vec![
        gpu_job("first", Size::Medium, None, 9),
        gpu_job("second", Size::Medium, Some("a"), 8),
        gpu_job("small", Size::Small, Some("a"), 7),
    ]);
    assert_eq!(behind(&turns, "second"), Some("first"));
    assert_eq!(behind(&turns, "small"), None);
    turns.queue.remove(0);
    assert_eq!(behind(&turns, "small"), Some("second"));

    // Next in the lane are also those behind jobs whose card is taken.
    turns
        .queue
        .insert(0, gpu_job("blocked", Size::Medium, Some("b"), 9));
    turns.jobs = vec![running(&gpu_job("holder", Size::Small, Some("b"), 9))];
    assert_eq!(behind(&turns, "second"), None);
    assert_eq!(behind(&turns, "small"), Some("second"));
}

#[test]
fn an_ended_job_holds_no_card_and_an_unreadable_one_holds_every() {
    let mut turns = turns(vec![gpu_job("waits", Size::Small, Some("a"), 9)]);
    let mut entry = running(&gpu_job("entry", Size::Small, None, 9));
    for (state, readable, obstacle) in [
        (JobState::Running, true, None),
        (JobState::Running, false, Some("entry")),
        (JobState::Unknown, false, Some("entry")),
        (JobState::Ended, false, None),
    ] {
        entry.state = state;
        if !readable {
            entry.owner = None;
        }
        turns.jobs = vec![entry.clone()];
        assert_eq!(behind(&turns, "waits"), obstacle, "{state:?}, {readable}");
    }
}

#[test]
fn a_nested_gpu_job_waits_only_once_its_parent_has_ended_and_then_goes_first() {
    let mut inner = nested(gpu_job("inner", Size::Small, Some("a"), 1));
    inner.record.as_mut().unwrap().owner.gpu = Some(Gpu::Every);
    let mut turns = turns(vec![gpu_job("waits", Size::Small, Some("a"), 9), inner]);
    let mut parent = running(&gpu_job("parent", Size::Small, Some("*"), 9));
    turns.jobs = vec![parent.clone()];
    assert_eq!(behind(&turns, "inner"), None);
    assert_eq!(behind(&turns, "waits"), Some("parent"));
    parent.state = JobState::Ended;
    turns.jobs = vec![
        parent,
        running(&gpu_job("holder", Size::Small, Some("b"), 9)),
    ];
    assert_eq!(behind(&turns, "inner"), Some("holder"));
    assert_eq!(behind(&turns, "waits"), Some("inner"));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "looks at tens of thousands of queues: too slow under Miri"
)]
fn no_job_waits_for_one_that_goes_after_it() {
    let kinds: Vec<_> = [Size::Small, Size::Medium, Size::Large]
        .into_iter()
        .flat_map(|size| [None, Some("*"), Some("a"), Some("b")].map(|gpu| (size, gpu)))
        .collect();
    let ids = ["1", "2", "3", "4"];
    let mut waited = 0;
    for n in 0..kinds.len().pow(4) {
        let queue = (0u32..).zip(ids).map(|(i, id)| {
            let (size, gpu) = kinds[n / kinds.len().pow(i) % kinds.len()];
            gpu_job(id, size, gpu, 9 - u64::from(i))
        });
        let turns = turns(queue.collect());
        assert_eq!(behind(&turns, "1"), None, "{n}");
        for id in &ids[1..] {
            if let Some(ahead) = behind(&turns, id) {
                assert!(ahead < *id, "{n}: {id} waits for {ahead}");
                waited += 1;
            }
        }
    }
    assert!(waited > 0);
}

/// Two streams of later jobs, one that wants the lane and one that wants the
/// card, whose jobs overlap so that both are never free at once by chance.
#[test]
fn two_streams_cannot_keep_a_job_from_its_place_and_its_card() {
    let limit = 1;
    let start = |turns: &mut Turns| {
        while let Some(at) = turns.queue.iter().position(|t| {
            let lane = t.record.as_ref().unwrap().owner.lane();
            behind(turns, &t.id).is_none()
                && lane.is_none_or(|lane| budget::running(&turns.jobs, lane, limit) == 0)
        }) {
            let started = turns.queue.remove(at);
            turns.jobs.push(running(&started));
        }
    };
    let mut turns = turns(vec![gpu_job("both", Size::Large, Some("a"), 1000)]);
    turns.jobs = vec![
        running(&gpu_job("lane-0", Size::Large, None, 0)),
        running(&gpu_job("card-0", Size::Small, Some("a"), 0)),
    ];
    let mut ended = Vec::new();
    for n in 1..=10 {
        for (stream, size, gpu) in [
            ("lane", Size::Large, None),
            ("card", Size::Small, Some("a")),
        ] {
            let next = gpu_job(&format!("{stream}-{n}"), size, gpu, 1000 - n);
            turns.queue.push(next);
            let at = turns.jobs.iter().position(|j| j.id.starts_with(stream));
            if let Some(at) = at {
                ended.push(turns.jobs.remove(at).id);
            }
            start(&mut turns);
            if turns.jobs.iter().any(|j| j.id == "both") {
                // One more of the lane's stream went past it meanwhile.
                assert_eq!(ended, ["lane-0", "card-0", "lane-1"]);
                return;
            }
        }
    }
    panic!("it never started; ended: {ended:?}");
}

/// gatr 0.2.0 knows no cards, and its waiters go by arrival alone: a GPU job
/// that waited behind one for its card could be what that one waits for.
#[test]
fn a_ticket_of_0_2_0_holds_no_card_back() {
    let mut old = gpu_job("old", Size::Medium, None, 9);
    let owner = &mut old.record.as_mut().unwrap().owner;
    owner.size = None;
    owner.priority = None;
    owner.slots = Some(1);
    let mut turns = turns(vec![
        old,
        gpu_job("small", Size::Small, Some("*"), 8),
        gpu_job("large", Size::Large, Some("a"), 7),
    ]);
    assert_eq!(behind(&turns, "small"), None);
    assert_eq!(behind(&turns, "large"), Some("small"));

    // Nor is a job behind it in the lane, which holds its card as the next.
    turns.queue[1] = gpu_job("medium", Size::Medium, Some("a"), 8);
    assert_eq!(behind(&turns, "medium"), None);
    assert_eq!(behind(&turns, "large"), Some("medium"));
}

#[test]
fn a_gpu_job_without_a_ticket_goes_by_the_arrival_it_is_given() {
    let turns = turns(vec![gpu_job("queued", Size::Medium, Some("a"), 5)]);
    let me = gpu_job("me", Size::Small, Some("a"), 0);
    let owner = me.record.unwrap().owner;
    for (arrived, obstacle) in [(NOW - 9, None), (NOW - 1, Some("queued"))] {
        let found = turns.obstacle(&owner, turns.myself(&owner, Some(arrived)));
        assert_eq!(found.map(|o| o.id()), obstacle);
    }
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
        let owner = owner(&turns, id);
        let kind = Kind::of(&owner).unwrap();
        turns.served.record(kind, owner.fairness_key(), at);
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

/// Session s waits for card a with a medium job, while its other medium jobs
/// come and go past it and session t keeps two small jobs for the card going.
#[test]
fn a_session_does_not_lose_its_turn_for_a_card_by_its_other_jobs() {
    const MINUTE: u64 = 60_000_000_000;
    let of = |id: String, session, size, gpu, at| {
        wanting(job(&id, session, Priority::Normal, at), size, gpu)
    };
    let start = |turns: &mut Turns, id: &str| {
        let at = turns.queue.iter().position(|t| t.id == id).unwrap();
        let entry = running(&turns.queue.remove(at));
        let owner = entry.owner.as_ref().unwrap();
        let kind = Kind::of(owner).unwrap();
        turns
            .served
            .record(kind, owner.fairness_key(), turns.now_nanos);
        turns.jobs.push(entry);
    };
    for other in [None, Some("b")] {
        let mut turns = turns(vec![of("t0".into(), "t", Size::Small, Some("a"), NOW)]);
        start(&mut turns, "t0");
        let waits = of("waits".into(), "s", Size::Medium, Some("a"), NOW + 1);
        turns.queue.push(waits);
        let mut started = 0;
        for n in 1..=5 {
            turns.now_nanos = NOW + n * MINUTE;
            let now = turns.now_nanos;
            let next = of(format!("t{n}"), "t", Size::Small, Some("a"), now);
            turns.queue.push(next);
            let past = format!("past{n}");
            turns
                .queue
                .push(of(past.clone(), "s", Size::Medium, other, now));
            assert_eq!(behind(&turns, &past), None, "it does not go past");
            turns.jobs.retain(|j| !j.id.starts_with("past"));
            start(&mut turns, &past);

            // The job of t that has the card ends.
            turns.now_nanos += 1;
            turns.jobs.retain(|j| !j.id.starts_with('t'));
            if behind(&turns, "waits").is_none() {
                break;
            }
            start(&mut turns, &format!("t{n}"));
            started += 1;
        }
        assert_eq!(started, 0, "jobs of t that went first, beside {other:?}");
    }
}

#[test]
fn a_service_is_stored_with_the_cards_and_read_without() {
    let kind = |gpu| Kind {
        size: Size::Medium,
        gpu,
    };
    let key = || crate::rank::FairnessKey::new("s", "o/r");
    let mut served = LastServed::default();
    served.record(kind(None), key(), 1);
    served.record(kind(Some(Gpu::Every)), key(), 2);
    served.record(kind(Some(Gpu::Card("a".parse().unwrap()))), key(), 3);
    let json = r#"[{"size":"medium","session":"s","served_nanos":1},{"size":"medium","gpu":"every","session":"s","served_nanos":2},{"size":"medium","gpu":{"card":"a"},"session":"s","served_nanos":3}]"#;
    assert_eq!(serde_json::to_string(&served).unwrap(), json);
    let read = serde_json::from_str::<LastServed<Kind>>(json).unwrap();
    assert_eq!(read, served);
}

#[test]
fn a_waiting_job_counts_those_before_it_that_want_its_lane_or_its_card_once() {
    let mut turns = turns(vec![
        gpu_job("both", Size::Medium, Some("a"), 9),
        gpu_job("lane", Size::Medium, None, 8),
        gpu_job("other-lane", Size::Large, None, 7),
        gpu_job("other-card", Size::Small, Some("b"), 6),
        gpu_job("me", Size::Medium, Some("a"), 5),
        gpu_job("later", Size::Medium, Some("a"), 4),
        nested(job("nested", "n", Priority::Normal, NOW - 1)),
    ]);
    let ahead = |turns: &Turns, id: &str| {
        let t = turns.ticket(id).unwrap();
        turns.jobs_ahead(&t.record.as_ref().unwrap().owner, t.waiter().unwrap())
    };
    for (id, count) in [
        ("both", 0),
        ("lane", 1),
        ("other-lane", 0),
        ("other-card", 0),
        ("me", 2),
        ("later", 3),
        ("nested", 0),
    ] {
        assert_eq!(ahead(&turns, id), count, "{id}");
    }
    // Without its card, `both` leaves the lane to the others, but not the card.
    turns.jobs = vec![running(&gpu_job("holder", Size::Small, Some("a"), 9))];
    assert_eq!(ahead(&turns, "lane"), 0);
    assert_eq!(ahead(&turns, "me"), 2);
}

#[test]
fn a_waiter_goes_by_a_priority_that_rises_as_it_waits() {
    let turns = turns(vec![
        job("aged", "a", Priority::Low, NOW - HOUR),
        measurement("aged-m", Priority::Normal, NOW - HOUR),
        job("new", "b", Priority::Low, NOW - 1),
        nested(job("nested", "c", Priority::Normal, NOW - HOUR)),
    ]);
    for (id, effective) in [
        ("aged", Some(Priority::Normal)),
        ("aged-m", Some(Priority::High)),
        ("new", Some(Priority::Low)),
        ("nested", None),
    ] {
        let t = turns.ticket(id).unwrap();
        assert_eq!(turns.effective_priority(t), effective, "{id}");
    }
}
