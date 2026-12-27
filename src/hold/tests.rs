use std::path::PathBuf;

use super::*;
use crate::budget::{Admission, Admitted, Machine, Waiting, admit, write_limit};
use crate::disk::{COUNTERS_MAY_HOLD, Directory, MeanLoad};
use crate::gpu::Gpu;
use crate::identity::{self, new_test_id};
use crate::queue::{Ticket, TicketRecord, WaiterKind, now_nanos};
use crate::rank::Priority;
use crate::size::{Lane, Size};
use crate::state::{read_json, write_json};

const SEC: u64 = 1_000_000_000;

/// A disk that is busy.
const BUSY: Option<Busy> = Some(Busy {
    directory: Directory::Working,
    load: MeanLoad {
        latency_ms: Some(20.0),
        at_least: false,
        requests_in_flight: Some(8.0),
    },
});

/// By the disk under the crate, so it can fail only on a system where the
/// counters may not hold a job.
#[test]
#[cfg_attr(miri, ignore = "finding the disk makes system calls that Miri lacks")]
fn a_job_looks_at_no_disk_that_may_not_hold_it() {
    let mut holding = Holding::default();
    holding.read_disk();
    let watch = holding.watch.expect("made at the first look");
    assert!(COUNTERS_MAY_HOLD || watch.is_empty());
}

/// The limit on each lane, more than any test here runs in one: the default
/// follows the CPUs and the memory of the machine, down to one.
const PLACES: u32 = 4;

/// A state directory in which jobs ask to be admitted, with the limit on.
struct World {
    _dir: tempfile::TempDir,
    paths: Paths,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::at(dir.path().join("state"));
        for lane in [Lane::Medium, Lane::Large] {
            write_limit(&paths, lane, Some(PLACES)).unwrap();
        }
        DiskLimit::On.write(&paths).unwrap();
        Self { _dir: dir, paths }
    }

    /// Ask for `job` with what it knows of its disk.
    fn ask(&self, job: &mut Asker, disk: Asking) -> Admission {
        self.ask_and_find(job, disk).0
    }

    /// [`ask`](Self::ask), with what the answer means for its time.
    fn ask_and_find(&self, job: &mut Asker, mut disk: Asking) -> (Admission, Found) {
        // Its limits are set, so the machine does not matter.
        let machine = Machine::with_cpus(1);
        let Asker {
            owner,
            ticket,
            queued,
        } = job;
        let (admission, said) = admit(&self.paths, owner, ticket, queued, None, machine, &mut disk);
        assert_eq!(said, [""; 0]);
        (admission.unwrap(), disk.found)
    }

    /// Admit `job`, whatever its disk is like, as if `secs` ago.
    fn running(&self, job: &mut Asker, secs: u64) -> Admitted {
        let free = Asking::after_a_look(None, None);
        let Admission::Admitted(admitted) = self.ask(job, free) else {
            panic!("{} waits", job.owner.id);
        };
        self.let_in_ago(job, secs);
        admitted
    }

    /// Have running `job` let in `secs` earlier than it was.
    fn let_in_ago(&self, job: &Asker, secs: u64) {
        let path = self.paths.job_json(&job.owner.id);
        let mut entry: Owner = read_json(&path).unwrap().unwrap();
        entry.admitted = entry.admitted.map(|at| at - secs);
        write_json(&path, &entry).unwrap();
    }

    /// Where the queue keeps the record of `job`.
    fn record_path(&self, job: &Asker) -> PathBuf {
        self.paths.queue.join(format!("{}.job.json", job.owner.id))
    }

    fn record(&self, job: &Asker) -> TicketRecord {
        read_json(&self.record_path(job)).unwrap().unwrap()
    }
}

/// A job that asks to be admitted.
struct Asker {
    owner: Owner,
    ticket: Option<Ticket>,
    queued: Option<u64>,
}

/// The job `name`, in a session of its own.
fn asker(name: &str, size: Size) -> Asker {
    let owner = Owner {
        size: Some(size),
        priority: Some(Priority::default()),
        session: name.into(),
        ..identity::owner(new_test_id(name), "h".into(), None, &[])
    };
    Asker {
        owner,
        ticket: None,
        queued: None,
    }
}

/// On a busy disk, with none of its time used up yet, or `secs` of it.
fn on_a_busy_disk(secs: Option<u64>) -> Asking {
    Asking::after_a_look(secs.map(Duration::from_secs), BUSY)
}

#[track_caller]
fn assert_held(admission: &Admission) {
    let held = matches!(admission, Admission::Waiting(Waiting::DiskBusy { .. }));
    assert!(held, "{}", said(admission));
}

#[track_caller]
fn assert_admitted(admission: &Admission) {
    let admitted = matches!(admission, Admission::Admitted(_));
    assert!(admitted, "{}", said(admission));
}

fn said(admission: &Admission) -> String {
    match admission {
        Admission::Admitted(_) => "it was admitted".to_owned(),
        Admission::Waiting(why) => format!("it waits: {why:?}"),
        Admission::ReadDisk => "it has to look at its disk".to_owned(),
    }
}

#[test]
fn a_job_is_held_until_its_time_is_used_up_and_then_only_kept_apart() {
    let secs = Duration::from_secs;
    let held = |left| Some((Found::Held, secs(left)));
    let kept_apart = |left| Some((Found::KeptApart, secs(left)));
    for (used, kept, let_in_ago, waits) in [
        // Whoever was let in and when.
        (None, None, 0, held(330)),
        (Some(0), None, 100_000, held(330)),
        (Some(299), None, 100_000, held(31)),
        // Then only while the last one let in is new.
        (Some(300), None, 9, kept_apart(30)),
        (Some(300), None, 10, None),
        (Some(100_000), Some(29), 0, kept_apart(1)),
        // And not for ever, however many are let in.
        (Some(300), Some(30), 0, None),
        (Some(u64::MAX), Some(u64::MAX), 0, None),
    ] {
        let asking = Asking {
            kept_apart: kept.map(secs),
            ..Asking::without_a_look(used.map(secs))
        };
        assert_eq!(
            asking.wait(secs(let_in_ago)),
            waits,
            "{used:?} s used up, {kept:?} s kept apart, the last let in {let_in_ago} s ago"
        );
    }
}

#[test]
fn what_a_job_saw_of_its_disk_counts_once() {
    let mut holding = Holding {
        seen: Some((Instant::now(), Seen::Free)),
        ..Holding::default()
    };
    assert!(holding.asking().seen.is_some());
    assert!(holding.asking().seen.is_none());
}

#[test]
fn a_jobs_time_runs_from_its_first_hold_or_the_first_behind_a_held_job() {
    let found = |found| Asking {
        found,
        ..Asking::without_a_look(None)
    };
    for first in [Found::Held, Found::BehindHeld] {
        let mut holding = Holding::default();
        holding.note(found(Found::BehindLooking { ahead: 1 }));
        holding.note(found(Found::Nothing));
        assert_eq!(holding.asking().used, None);
        holding.note(found(first));
        let since = holding.counts_since;
        assert!(since.is_some(), "{first:?}");
        assert_eq!(holding.apart_since, None);
        holding.note(found(Found::KeptApart));
        let apart_since = holding.apart_since;
        assert!(apart_since.is_some());
        for next in [
            Found::Nothing,
            Found::Held,
            Found::BehindHeld,
            Found::KeptApart,
        ] {
            holding.note(found(next));
            assert_eq!(holding.counts_since, since, "{next:?}");
            assert_eq!(holding.apart_since, apart_since, "{next:?}");
        }
    }
}

#[test]
fn a_job_behind_one_that_looks_at_its_disk_asks_again_soon_while_the_queue_moves() {
    let found = |found| Asking {
        found,
        ..Asking::without_a_look(None)
    };
    let mut holding = Holding::default();
    assert_eq!(holding.pause(), None);
    let behind = |ahead| found(Found::BehindLooking { ahead });
    // The further back, the more seldom.
    holding.note(behind(3));
    assert_eq!(holding.pause(), Some(AGAIN_SOON * 3));
    let Some(since) = Instant::now().checked_sub(gate::poll()) else {
        return;
    };
    // One that never gets done with it is waited for like any other.
    holding.behind_looking = Some((3, since));
    holding.note(behind(3));
    assert_eq!(holding.pause(), None);
    // But where the queue moves, it goes on.
    holding.note(behind(1));
    assert_eq!(holding.pause(), Some(AGAIN_SOON));
    holding.note(behind(1_000_000));
    assert_eq!(holding.pause(), Some(gate::poll()));
    holding.note(found(Found::BehindHeld));
    assert_eq!(holding.pause(), None);
}

#[test]
fn the_test_knob_takes_two_whole_numbers() {
    let times = |longest, apart| {
        Some(HoldTimes {
            longest: Duration::from_secs(longest),
            apart: Duration::from_secs(apart),
        })
    };
    assert_eq!(HoldTimes::parse("6 3"), times(6, 3));
    for odd in ["", "6", "6 ", "6 3 1", "x 3", "6 -3", "6 1.5"] {
        assert_eq!(HoldTimes::parse(odd), None, "{odd:?}");
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn the_disk_limit_is_off_unless_it_was_turned_on() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths::at(dir.path().join("state"));
    assert_eq!(DiskLimit::read_quietly(&paths), (DiskLimit::Off, None));
    assert!(!paths.dir.exists(), "a look created the state");
    for limit in [DiskLimit::On, DiskLimit::Off] {
        limit.write(&paths).unwrap();
        assert_eq!(DiskLimit::read_quietly(&paths), (limit, None));
    }
    fs::write(&paths.disk_limit, "on\r\n").unwrap();
    assert_eq!(DiskLimit::read_quietly(&paths), (DiskLimit::On, None));
    for damaged in ["", "off off\n", "Off\n", "off\n\n", "0\n"] {
        fs::write(&paths.disk_limit, damaged).unwrap();
        let (limit, warning) = DiskLimit::read_quietly(&paths);
        assert_eq!(limit, DiskLimit::On, "{damaged:?}");
        assert!(warning.unwrap().contains("unexpected limit file"));
    }
    fs::remove_file(&paths.disk_limit).unwrap();
    // A directory in its place cannot be read.
    fs::create_dir(&paths.disk_limit).unwrap();
    let (limit, warning) = DiskLimit::read_quietly(&paths);
    assert_eq!(limit, DiskLimit::On);
    assert!(warning.unwrap().contains("cannot read"));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn only_a_job_that_the_disk_may_hold_is_asked_to_look_at_it() {
    let w = World::new();
    let unseen = Asking::without_a_look(None);
    // Small jobs that run are no reason.
    let _small = w.running(&mut asker("small", Size::Small), 100);
    let mut first = asker("first", Size::Medium);
    let admission = w.ask(&mut first, unseen);
    assert_admitted(&admission);
    w.let_in_ago(&first, 100);
    for size in [Size::Medium, Size::Large] {
        let mut job = asker(&format!("{size}"), size);
        assert!(matches!(w.ask(&mut job, unseen), Admission::ReadDisk));
        assert!(job.ticket.is_some(), "a later job could take its place");
        assert_eq!(w.record(&job).held_until, None);
        // With its time used up and no new start, it need not look.
        let over = Asking::without_a_look(Some(LONGEST_HOLD));
        assert_admitted(&w.ask(&mut job, over));
    }
    assert_admitted(&w.ask(&mut asker("another", Size::Small), unseen));
    let mut nested = asker("nested", Size::Large);
    nested.owner.size = None;
    nested.owner.nested_in = Some(first.owner.id.clone());
    assert_admitted(&w.ask(&mut nested, unseen));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn a_held_job_says_so_once_and_starts_when_the_disk_is_free() {
    let w = World::new();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let mut job = asker("job", Size::Medium);
    let before = crate::time::now();
    let admission = w.ask(&mut job, on_a_busy_disk(None));
    let Admission::Waiting(Waiting::DiskBusy { busy, left }) = admission else {
        panic!("{}", said(&admission));
    };
    let longest = LONGEST_HOLD + STARTS_APART * APART_AT_MOST;
    assert_eq!((Some(busy), left), (BUSY, longest));
    let until = w.record(&job).held_until.expect("it says that it is held");
    let expected = before + longest.as_secs();
    assert!((expected..expected + 60).contains(&until), "{until}");
    let written = fs::read(w.record_path(&job)).unwrap();
    let admission = w.ask(&mut job, on_a_busy_disk(Some(100)));
    let Admission::Waiting(Waiting::DiskBusy { left, .. }) = admission else {
        panic!("{}", said(&admission));
    };
    assert_eq!(left, longest - Duration::from_secs(100));
    let again = fs::read(w.record_path(&job)).unwrap();
    assert_eq!(written, again, "it was written again");
    // As a gatr that does not know the field leaves it, or once that is past.
    for lost in [None, Some(before - 1)] {
        let mut record = w.record(&job);
        record.held_until = lost;
        write_json(&w.record_path(&job), &record).unwrap();
        assert_held(&w.ask(&mut job, on_a_busy_disk(Some(100))));
        let until = w.record(&job).held_until.expect("it says so again");
        assert!(until > before + 200, "{until}");
    }
    let free = Asking::after_a_look(Some(Duration::from_secs(100)), None);
    assert_admitted(&w.ask(&mut job, free));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn a_job_kept_apart_later_than_it_said_says_until_when_again() {
    let w = World::new();
    let _running = w.running(&mut asker("running", Size::Large), 0);
    let mut job = asker("job", Size::Medium);
    // It waited for a place since, until shortly before the time it said.
    let nearly_all = LONGEST_HOLD + STARTS_APART * APART_AT_MOST - Duration::from_secs(5);
    assert_held(&w.ask(&mut job, on_a_busy_disk(Some(295))));
    let mut record = w.record(&job);
    let now = crate::time::now();
    record.held_until = Some(now + 5);
    write_json(&w.record_path(&job), &record).unwrap();
    let (admission, found) = w.ask_and_find(&mut job, Asking::after_a_look(Some(nearly_all), BUSY));
    assert_held(&admission);
    assert_eq!(found, Found::KeptApart);
    let until = w.record(&job).held_until.unwrap();
    let expected = now + (STARTS_APART * APART_AT_MOST).as_secs();
    assert!((expected..expected + 60).contains(&until), "{until}, {now}");
}

/// Two jobs of different lanes wait for no place of each other.
#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn two_held_jobs_do_not_start_together_when_the_last_running_one_ends() {
    let w = World::new();
    let running = w.running(&mut asker("running", Size::Large), 100);
    let [mut a, mut b] = [asker("a", Size::Medium), asker("b", Size::Large)];
    for job in [&mut a, &mut b] {
        assert_held(&w.ask(job, on_a_busy_disk(None)));
    }
    drop(running);
    let first = w.ask(&mut a, on_a_busy_disk(Some(5)));
    assert_admitted(&first);
    assert_held(&w.ask(&mut b, on_a_busy_disk(Some(5))));
    drop(first);
    assert_admitted(&w.ask(&mut b, on_a_busy_disk(Some(5))));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn two_jobs_whose_hold_ends_together_start_one_after_the_other() {
    let w = World::new();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let [mut a, mut b] = [asker("a", Size::Medium), asker("b", Size::Large)];
    let used = |used| Asking::after_a_look(Some(used), BUSY);
    let a_second = Duration::from_secs(1);
    for job in [&mut a, &mut b] {
        assert_held(&w.ask(job, used(LONGEST_HOLD - a_second)));
    }
    let admission = w.ask(&mut a, used(LONGEST_HOLD));
    assert_admitted(&admission);
    let kept_apart = |kept| Asking {
        kept_apart: Some(kept),
        ..used(LONGEST_HOLD)
    };
    let longest = STARTS_APART * APART_AT_MOST;
    let (admission, found) = w.ask_and_find(&mut b, used(LONGEST_HOLD));
    assert_held(&admission);
    assert_eq!(found, Found::KeptApart);
    // A free disk ends that at once.
    let free = Asking {
        seen: Some((Instant::now(), Seen::Free)),
        ..kept_apart(a_second)
    };
    assert_admitted(&w.ask(&mut b, free));
    // It ended at once, and asks anew.
    assert_held(&w.ask(&mut b, kept_apart(longest - a_second)));
    // Those let in all the time cannot keep it waiting for good.
    assert_admitted(&w.ask(&mut b, kept_apart(longest)));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn a_held_job_keeps_its_place_in_its_lane_and_its_card() {
    let w = World::new();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let mut held = asker("held", Size::Medium);
    held.owner.gpu = Some(Gpu::Every);
    assert_held(&w.ask(&mut held, on_a_busy_disk(None)));
    // On a free disk, both of them.
    let free = Asking::after_a_look(None, None);
    let mut later = asker("later", Size::Medium);
    let admission = w.ask(&mut later, free);
    let Admission::Waiting(Waiting::Behind { id, .. }) = &admission else {
        panic!("{}", said(&admission));
    };
    assert_eq!(*id, held.owner.id);
    let mut card = asker("card", Size::Small);
    card.owner.gpu = Some(Gpu::Every);
    let admission = w.ask(&mut card, free);
    let Admission::Waiting(Waiting::CardAwaited { id, .. }) = &admission else {
        panic!("{}", said(&admission));
    };
    assert_eq!(*id, held.owner.id);
    // The other lane is free to go.
    assert_admitted(&w.ask(&mut asker("other", Size::Large), free));
    assert_admitted(&w.ask(&mut held, free));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn a_job_that_a_queued_measurement_lets_go_first_is_not_held() {
    let measurement = |name: &str, priority| Owner {
        size: None,
        priority,
        ..asker(name, Size::Medium).owner
    };
    let normal = Some(Priority::Normal);
    // The measurement came after the job, or before it.
    for (priority, arrives_after, held) in [
        (normal, true, false),
        (normal, false, true),
        (Some(Priority::High), true, true),
        (Some(Priority::Low), false, false),
        // As gatr 0.2.0 records it.
        (None, false, false),
    ] {
        let w = World::new();
        let _running = w.running(&mut asker("running", Size::Large), 100);
        let mut job = asker("job", Size::Medium);
        assert_held(&w.ask(&mut job, on_a_busy_disk(None)));
        let arrived = w.record(&job).arrived;
        let at = if arrives_after {
            now_nanos()
        } else {
            arrived - SEC
        };
        let owner = measurement("m", priority);
        let joined = Ticket::join_quietly(&w.paths, &owner, WaiterKind::Measurement, at);
        let ticket = joined.ticket.unwrap();
        let admission = w.ask(&mut job, on_a_busy_disk(Some(1)));
        if held {
            assert_held(&admission);
            // Its record cannot be read any more: nobody knows whom it lets go.
            let record = format!("{}.measurement.json", owner.id);
            fs::write(w.paths.queue.join(record), "{").unwrap();
            assert_admitted(&w.ask(&mut job, on_a_busy_disk(Some(1))));
        } else {
            assert_admitted(&admission);
        }
        drop(ticket);
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn without_a_limit_set_no_job_is_held_or_looks() {
    let w = World::new();
    fs::remove_file(&w.paths.disk_limit).unwrap();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    for (name, disk) in [
        ("busy", on_a_busy_disk(None)),
        ("unseen", Asking::without_a_look(None)),
    ] {
        let mut job = asker(name, Size::Medium);
        assert_admitted(&w.ask(&mut job, disk));
        assert!(job.ticket.is_none(), "it queued first");
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn with_the_limit_off_no_job_is_held_or_looks() {
    let w = World::new();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let mut job = asker("job", Size::Medium);
    assert_held(&w.ask(&mut job, on_a_busy_disk(None)));
    DiskLimit::Off.write(&w.paths).unwrap();
    assert_admitted(&w.ask(&mut job, Asking::without_a_look(None)));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn a_job_waits_for_its_place_before_it_looks_at_the_disk() {
    let w = World::new();
    write_limit(&w.paths, Lane::Large, Some(1)).unwrap();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let mut job = asker("job", Size::Large);
    let admission = w.ask(&mut job, Asking::without_a_look(None));
    let full = matches!(admission, Admission::Waiting(Waiting::Full { .. }));
    assert!(full, "{}", said(&admission));
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn time_behind_a_held_job_counts_and_one_that_only_looks_is_soon_gone() {
    let w = World::new();
    write_limit(&w.paths, Lane::Medium, Some(1)).unwrap();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let [mut first, mut second, mut third] =
        ["first", "second", "third"].map(|name| asker(name, Size::Medium));
    let unseen = Asking::without_a_look(None);
    let behind = |job: &mut Asker, expected| {
        let (admission, found) = w.ask_and_find(job, unseen);
        let waits = matches!(admission, Admission::Waiting(Waiting::Behind { .. }));
        assert!(waits, "{}", said(&admission));
        assert_eq!(found, expected, "{}", job.owner.id);
    };
    assert!(matches!(w.ask(&mut first, unseen), Admission::ReadDisk));
    behind(&mut second, Found::BehindLooking { ahead: 1 });
    assert_held(&w.ask(&mut first, on_a_busy_disk(None)));
    // Also for one that is not the next.
    behind(&mut second, Found::BehindHeld);
    behind(&mut third, Found::BehindHeld);
    // It was held, and now waits for a place.
    let mut urgent = asker("urgent", Size::Medium);
    urgent.owner.priority = Some(Priority::High);
    let place = w.running(&mut urgent, 100);
    urgent.ticket = None;
    behind(&mut second, Found::Nothing);
    drop(place);
    behind(&mut second, Found::BehindHeld);
    DiskLimit::Off.write(&w.paths).unwrap();
    behind(&mut second, Found::Nothing);
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn time_behind_a_job_held_with_its_card_counts() {
    let w = World::new();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let mut held = asker("held", Size::Medium);
    held.owner.gpu = Some(Gpu::Every);
    assert_held(&w.ask(&mut held, on_a_busy_disk(None)));
    let mut card = asker("card", Size::Large);
    card.owner.gpu = Some(Gpu::Every);
    let (admission, found) = w.ask_and_find(&mut card, Asking::without_a_look(None));
    let waits = matches!(admission, Admission::Waiting(Waiting::CardAwaited { .. }));
    assert!(waits, "{}", said(&admission));
    assert_eq!(found, Found::BehindHeld);
}

/// `first` goes before the measurement, and `later` before `first`, as its session
/// was not served yet, but not before the measurement.
#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn a_job_ahead_of_one_that_a_measurement_waits_for_is_not_held() {
    for by_card in [false, true] {
        for measured in [false, true] {
            let w = World::new();
            let _running = w.running(&mut asker("running", Size::Large), 100);
            let size = if by_card { Size::Small } else { Size::Medium };
            let of_served = |name: &str| {
                let mut job = asker(name, size);
                job.owner.session = "served".into();
                job.owner.gpu = by_card.then_some(Gpu::Every);
                job
            };
            if !by_card {
                write_limit(&w.paths, Lane::Medium, Some(1)).unwrap();
            }
            let place = w.running(&mut of_served("place"), 100);
            let mut first = of_served("first");
            let admission = w.ask(&mut first, on_a_busy_disk(None));
            assert!(
                matches!(admission, Admission::Waiting(_)),
                "{}",
                said(&admission)
            );
            let measurement = Owner {
                size: None,
                ..asker("m", Size::Medium).owner
            };
            let _ticket = measured.then(|| {
                let kind = WaiterKind::Measurement;
                let joined = Ticket::join_quietly(&w.paths, &measurement, kind, now_nanos());
                joined.ticket.unwrap()
            });
            drop(place);
            let mut later = asker("later", Size::Medium);
            later.owner.gpu = by_card.then_some(Gpu::Every);
            let admission = w.ask(&mut later, on_a_busy_disk(None));
            if measured {
                assert_admitted(&admission);
            } else {
                assert_held(&admission);
            }
        }
    }
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn what_a_job_saw_too_long_ago_counts_for_nothing() {
    let w = World::new();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let Some(at) = Instant::now().checked_sub(WINDOW + Duration::from_secs(1)) else {
        return;
    };
    let old = Asking {
        seen: Some((at, Seen::Free)),
        ..Asking::without_a_look(None)
    };
    let admission = w.ask(&mut asker("job", Size::Medium), old);
    assert!(
        matches!(admission, Admission::ReadDisk),
        "{}",
        said(&admission)
    );
}

#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn time_behind_a_job_that_the_disk_may_not_hold_any_more_does_not_count() {
    let w = World::new();
    let _running = w.running(&mut asker("running", Size::Large), 100);
    let [mut first, mut second] = ["first", "second"].map(|name| asker(name, Size::Medium));
    assert_held(&w.ask(&mut first, on_a_busy_disk(None)));
    let unseen = Asking::without_a_look(None);
    assert_eq!(w.ask_and_find(&mut second, unseen).1, Found::BehindHeld);
    // It lets the first go before it, which so starts at its next look.
    let measurement = Owner {
        size: None,
        ..asker("m", Size::Medium).owner
    };
    let kind = WaiterKind::Measurement;
    let joined = Ticket::join_quietly(&w.paths, &measurement, kind, now_nanos());
    let _ticket = joined.ticket.unwrap();
    assert_eq!(w.ask_and_find(&mut second, unseen).1, Found::Nothing);
}

/// One keeps the lane and one the card, in either order.
#[test]
#[cfg_attr(
    miri,
    ignore = "takes the blocking budget.lock flock, which Miri cannot emulate"
)]
fn time_behind_a_held_job_counts_also_behind_one_that_only_looks() {
    let unseen = Asking::without_a_look(None);
    for lane_held in [true, false] {
        let w = World::new();
        let _running = w.running(&mut asker("running", Size::Large), 100);
        let mut lane = asker("lane", Size::Medium);
        let mut card = asker("card", Size::Large);
        card.owner.gpu = Some(Gpu::Every);
        let (held, looks) = if lane_held {
            (&mut lane, &mut card)
        } else {
            (&mut card, &mut lane)
        };
        assert_held(&w.ask(held, on_a_busy_disk(None)));
        assert!(matches!(w.ask(looks, unseen), Admission::ReadDisk));
        // Whoever wants both waits for both.
        let mut both = asker("both", Size::Medium);
        both.owner.gpu = Some(Gpu::Every);
        assert_eq!(w.ask_and_find(&mut both, unseen).1, Found::BehindHeld);
        // The lane alone is not the held one's where that has the card.
        let expected = if lane_held {
            Found::BehindHeld
        } else {
            Found::BehindLooking { ahead: 1 }
        };
        let mut other = asker("other", Size::Medium);
        assert_eq!(
            w.ask_and_find(&mut other, unseen).1,
            expected,
            "{lane_held}"
        );
    }
}
