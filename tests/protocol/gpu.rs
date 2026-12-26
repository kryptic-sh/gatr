//! GPU jobs (`gatr job --gpu`): which run together, whose turn it is for a
//! card, low compute mode, and one job inside another. No test uses a GPU: a
//! card is only a name to `gatr`.

use super::*;
use sizes::{LIMIT, SIZE, as_0_2_0_wrote_it, finish};

impl Env {
    /// `gatr job --size SIZE FLAG --what NAME -- <gate NAME>` in the
    /// background, of a session of its own. `flag` is a `--gpu` option.
    fn bg_gpu(&self, name: &str, size: &str, flag: &str) -> usize {
        let args = ["job", "--size", size, flag, "--what", name, "--"];
        self.bg_session(name, &args, name)
    }

    /// [`bg_gpu`](Self::bg_gpu), which must start.
    fn running_gpu(&self, name: &str, size: &str, flag: &str) -> usize {
        let idx = self.bg_gpu(name, size, flag);
        self.wait_until(&format!("{name} runs"), || self.started(name));
        idx
    }

    /// [`bg_gpu`](Self::bg_gpu), which must have to wait for a card.
    fn waiting_gpu(&self, name: &str, size: &str, flag: &str) -> usize {
        let idx = self.bg_gpu(name, size, flag);
        self.wait_until(&format!("{name} waits for the GPU"), || {
            self.logged(name, "waiting: the GPU (")
                || self.logged(name, "waiting: queued for the GPU (")
        });
        idx
    }

    /// What `status --json` says of `card`, `None` for every card.
    fn card(&self, card: Option<&str>) -> Value {
        let json = self.status_json();
        let mut cards = json["gpu"].as_array().unwrap().iter();
        let found = cards.find(|c| c["card"].as_str() == card);
        found
            .unwrap_or_else(|| panic!("no {card:?}: {json:#}"))
            .clone()
    }

    /// The id of the running or waiting job doing `what`.
    fn id_of(&self, what: &str) -> Value {
        let json = self.status_json();
        let all = ["jobs", "queue"].map(|key| json[key].as_array().unwrap().clone());
        let found = all
            .concat()
            .into_iter()
            .find(|j| j["record"]["what"] == what);
        found.unwrap_or_else(|| panic!("no job doing {what}: {json:#}"))["id"].clone()
    }
}

/// Started at the same instant, with nothing queued: only the one step of an
/// admission keeps them apart.
#[test]
fn jobs_for_every_card_started_together_run_one_at_a_time() {
    let e = Env::new();
    let cmds: Vec<_> = ["small", "medium", "large", "small", "medium"]
        .into_iter()
        .zip(0..)
        .map(|(size, i)| {
            let name = format!("{size}{i}");
            let args = ["job", "--size", size, "--gpu", "--"];
            let mut cmd = e.gatr_helper(&args, "crowd", &name);
            // One crowd of all sizes, as nothing but the GPU keeps them apart.
            cmd.env(SIZE, "gpu").env(LIMIT, "1");
            (name, cmd)
        })
        .collect();
    let jobs: Vec<_> = cmds
        .into_iter()
        .map(|(name, cmd)| (e.spawn(&name, cmd), name))
        .collect();
    for (idx, name) in jobs {
        assert_eq!(e.wait(idx), 0, "{}", e.log(&name));
        let seen = fs::read_to_string(e.m.join(format!("{name}.seen"))).unwrap();
        assert_eq!(seen, "1", "GPU jobs that ran while {name} did");
    }
}

#[test]
fn the_next_gpu_job_starts_when_the_one_before_ends_or_is_killed() {
    let e = Env::new();
    let first = e.running_gpu("first", "small", "--gpu");
    let second = e.waiting_gpu("second", "medium", "--gpu");
    e.wait_until("it says who holds the card", || {
        e.logged("second", "waiting: the GPU (every card) is held by job ")
    });
    e.stays_false("it ran beside the first", || e.started("second"));
    finish(&e, first, "first");
    e.wait_until("the second starts", || e.started("second"));

    let third = e.waiting_gpu("third", "large", "--gpu");
    e.kill(second);
    // The command of a killed `gatr` still has the card.
    e.stays_false("it ran beside the command", || e.started("third"));
    e.release("second");
    e.wait_until("the third starts", || e.started("third"));
    finish(&e, third, "third");
}

#[test]
fn a_card_is_shared_by_nobody_and_two_cards_are_independent() {
    let e = Env::new();
    let a = e.running_gpu("a", "small", "--gpu=Vulkan0");
    let b = e.running_gpu("b", "small", "--gpu=vulkan1");
    assert!(!e.logged("b", "waiting: "), "{}", e.log("b"));
    let again = e.waiting_gpu("again", "small", "--gpu=VULKAN0");
    e.wait_until("it says who holds the card", || {
        e.logged("again", "waiting: the GPU (card vulkan0) is held by job ")
    });
    let every = e.waiting_gpu("every", "small", "--gpu");
    // Its card is free once `b` ends, but `every` goes before it.
    let late = e.waiting_gpu("late", "small", "--gpu=vulkan1");
    // Work without the flag is not held up.
    let plain = e.bg_job("plain", "small");
    e.wait_until("a job without a card runs", || e.started("plain"));
    finish(&e, plain, "plain");

    finish(&e, b, "b");
    e.wait_until("the later job waits behind the one for every card", || {
        e.logged(
            "late",
            "waiting: queued for the GPU (card vulkan1) behind job ",
        ) && e.logged("late", ": every; 1 waiting job(s) go before this one\n")
    });
    e.stays_false("a job shared a card or jumped the queue", || {
        ["again", "every", "late"]
            .iter()
            .any(|name| e.started(name))
    });
    finish(&e, a, "a");
    e.wait_until("the next one for the first card runs", || {
        e.started("again")
    });
    e.stays_false("it did not have every card", || {
        e.started("every") || e.started("late")
    });
    finish(&e, again, "again");
    e.wait_until("the one for every card runs", || e.started("every"));
    e.stays_false("a job ran beside it", || e.started("late"));
    finish(&e, every, "every");
    e.wait_until("the last one runs", || e.started("late"));
    finish(&e, late, "late");
}

#[test]
fn a_job_that_waits_for_the_gpu_holds_no_place_in_its_lane() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["1"]), "1");
    let holder = e.running_gpu("holder", "small", "--gpu");
    let waits = e.waiting_gpu("waits", "medium", "--gpu");
    assert_eq!(e.status_json()["lanes"]["medium"]["running"], 0);
    let later = e.bg_job("later", "medium");
    e.wait_until("a later job of its lane starts", || e.started("later"));
    // The card is free now, and its place taken: it has neither yet.
    finish(&e, holder, "holder");
    e.wait_until("it waits for the place instead", || {
        e.logged("waits", "waiting: 1 of 1 medium job(s) running")
    });
    assert_eq!(e.card(None)["held_by"], serde_json::json!([]));
    // It is the next in the lane, so nobody goes past it to the card.
    let small = e.waiting_gpu("small", "small", "--gpu=a");
    e.stays_false("a later job took the card", || e.started("small"));
    finish(&e, later, "later");
    e.wait_until("it starts with both", || e.started("waits"));
    assert!(!e.started("small"), "a later job took the card");
    finish(&e, waits, "waits");
    e.wait_until("the later one starts", || e.started("small"));
    finish(&e, small, "small");
}

#[test]
fn the_highest_ranked_gpu_job_of_any_size_is_next() {
    let e = Env::new();
    let first = e.running_gpu("first", "small", "--gpu");
    let queue = |name: &str, size: &str, priority: &str| {
        let args = ["job", "--size", size, "--priority", priority, "--gpu"];
        let args = [&args[..], &["--what", name, "--"]].concat();
        let idx = e.bg_session(name, &args, name);
        e.wait_until("it waits", || e.logged(name, "waiting: "));
        idx
    };
    let low = queue("low", "small", "low");
    let normal = queue("normal", "medium", "normal");
    let high = queue("high", "large", "high");
    let mut names = ["high", "normal", "low"].as_slice();
    finish(&e, first, "first");
    for idx in [high, normal, low] {
        e.wait_until("one of them starts", || names.iter().any(|n| e.started(n)));
        let started: Vec<_> = names.iter().filter(|n| e.started(n)).collect();
        assert_eq!(started, [&names[0]]);
        finish(&e, idx, names[0]);
        names = &names[1..];
    }
}

/// A GPU job goes before a measurement as any other job does, also while it
/// waits for its card.
#[test]
fn a_measurement_lets_the_gpu_job_before_it_go_first_and_no_later_one() {
    let e = Env::new();
    let first = e.running_gpu("first", "small", "--gpu");
    let before = e.waiting_gpu("before", "small", "--gpu");
    let m = e.bg_gate(&["perf", "--what", "m", "--"], "m");
    e.wait_until("the measurement lets it go first", || {
        e.logged("m", "1 queued job(s) go first") && e.logged("m", ": before\n")
    });
    let after = e.waiting_gpu("after", "small", "--gpu");
    finish(&e, first, "first");
    e.wait_until("the job before it runs", || e.started("before"));
    e.wait_until("the measurement drains it", || {
        e.logged("m", "waiting for 1 running job(s)")
    });
    finish(&e, before, "before");
    e.wait_until("the measurement runs", || e.started("m"));
    e.stays_false("a GPU job ran beside it", || e.started("after"));
    assert!(!e.logged("m", ": after\n"), "{}", e.log("m"));
    finish(&e, m, "m");
    e.wait_until("the later job runs", || e.started("after"));
    finish(&e, after, "after");
}

#[test]
fn low_compute_mode_refuses_gpu_jobs_and_lets_a_running_one_go_on() {
    let refused = i32::from(exit::LOW_COMPUTE);
    let e = Env::new();
    let runs = e.running_gpu("runs", "small", "--gpu=a");
    let waits = e.waiting_gpu("waits", "small", "--gpu");
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert!(
        e.logged(
            "mode",
            "a running job keeps the GPU (card a) until it ends: "
        ) && e.logged("mode", ": runs\n"),
        "{}",
        e.log("mode")
    );
    assert_eq!(e.wait(waits), refused, "{}", e.log("waits"));
    assert!(e.logged("waits", "low compute mode came on: giving up"));
    let late = e.bg_gpu("late", "small", "--gpu=b");
    assert_eq!(e.wait(late), refused, "{}", e.log("late"));
    assert!(e.logged("late", "low compute mode is on: no GPU jobs"));
    let line = "\ngpu, card a: refused in low compute mode; held for ";
    assert!(e.status().contains(line), "{}", e.status());
    assert_eq!(e.card(Some("a"))["starts_now"], false);
    finish(&e, runs, "runs");
    assert_eq!(e.card(None)["starts_now"], false);

    // One that waits for a measurement gives up too.
    assert_eq!(e.mode(&["normal"]), "normal");
    let held = e.acquire(&[]);
    let queued = e.bg_gpu("queued", "small", "--gpu");
    e.wait_until("it waits for the measurement", || {
        e.logged("queued", "waiting: perf lock held")
    });
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert_eq!(e.wait(queued), refused, "{}", e.log("queued"));
    assert_eq!(e.run_gatr("release", &["perf-release", &held]), 0);
    for name in ["waits", "late", "queued"] {
        assert!(!e.started(name), "{name} ran in low compute mode");
    }
    assert_eq!(e.jobs_count(), 0, "one that was refused left its entry");
    assert!(
        e.queue_seen().is_empty(),
        "one that gave up left its ticket"
    );
}

/// The mode comes on after the job looked at it and before it is registered:
/// here while another process holds the mutex of the admissions.
#[test]
fn no_gpu_job_slips_past_a_switch_to_low_compute_mode() {
    let e = Env::new();
    fs::create_dir_all(&e.state).unwrap();
    let mutex = lock_file(&e.state.join("budget.lock"));
    mutex.lock().unwrap();
    let j = e.bg_gate(&["job", "--gpu", "--"], "j");
    e.wait_until("the job is on its way", || e.logged("j", "no --size given"));
    e.stays_false("it did not wait for the mutex", || e.started("j"));
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    mutex.unlock().unwrap();
    let status = e.wait(j);
    assert_eq!(status, i32::from(exit::LOW_COMPUTE), "{}", e.log("j"));
    assert!(!e.started("j"), "it ran in low compute mode");
    assert_eq!(e.jobs_count(), 0, "it left its entry");
}

#[test]
fn a_gpu_job_inside_another_job_runs_only_if_that_one_holds_the_card() {
    let e = Env::new();
    // The flags of the outer and the inner job, and what the outer one is told
    // to take, or how many jobs are registered while the inner one runs.
    for (i, (outer, inner, seen)) in [
        (&["job", "--gpu"][..], "--gpu", Ok("1")),
        (&["job", "--gpu"], "--gpu=a", Ok("1")),
        (&["job", "--gpu=a"], "--gpu=A", Ok("1")),
        (&["perf"], "--gpu", Ok("0")),
        (&["job", "--gpu=a"], "--gpu=b", Err("with `--gpu` instead")),
        (&["job", "--gpu=a"], "--gpu", Err("with `--gpu` instead")),
        (&["job"], "--gpu", Err("with `--gpu` instead")),
        (&["job"], "--gpu=a", Err("with `--gpu=a` instead")),
    ]
    .into_iter()
    .enumerate()
    {
        let name = format!("n{i}");
        let inner = ["--", env!("CARGO_BIN_EXE_gatr"), "job", inner, "--"];
        let args = [outer, &inner].concat();
        let status = e.run(&name, e.gatr_helper(&args, "count", &name));
        let count = fs::read_to_string(e.m.join(format!("{name}.count"))).ok();
        let log = e.log(&name);
        match seen {
            Ok(registered) => {
                assert_eq!(status, 0, "{args:?}: {log}");
                assert_eq!(count.as_deref(), Some(registered), "{args:?}");
            }
            Err(told) => {
                assert_eq!(status, i32::from(exit::USAGE), "{args:?}: {log}");
                assert!(log.contains(told), "{args:?}: {log}");
                assert_eq!(count, None, "{args:?} ran");
            }
        }
        assert!(!log.contains("waiting: "), "{args:?}: {log}");
    }
}

/// An entry that cannot be read keeps others from the cards, but is no leave to
/// use them: another job may have had one before the entry was damaged.
#[test]
fn a_gpu_job_inside_a_job_with_an_unreadable_entry_is_refused() {
    let e = Env::new();
    let holder = e.running_gpu("holder", "small", "--gpu");
    let args = ["job", "--size", "small", "--what", "outer", "--"];
    let mut cmd = e.gatr_helper(&args, "nested", "outer");
    cmd.env(NESTED, "--gpu");
    let outer = e.spawn("outer", cmd);
    e.wait_until("the outer job runs", || e.started("outer"));
    fs::write(e.job_json("outer"), "junk").unwrap();
    e.release("outer");
    let status = e.wait(outer);
    assert_eq!(status, i32::from(exit::USAGE), "{}", e.log("outer"));
    let why = "has an unreadable entry, so may not hold the GPU (every card)";
    assert!(e.logged("outer", why), "{}", e.log("outer"));
    assert!(
        !e.m.join("outer.count").exists(),
        "it ran beside the holder"
    );
    finish(&e, holder, "holder");
}

/// The jobs of a session that go past the one waiting for a card do not cost it
/// its turn.
#[test]
fn a_session_keeps_its_turn_for_a_card_while_its_other_jobs_run() {
    let e = Env::new();
    // Room beside the job that goes past.
    assert_eq!(e.limit("medium", &["2"]), "2");
    let gpu = |session: &str, size: &str, name: &str| {
        let args = ["job", "--size", size, "--gpu=a", "--what", name, "--"];
        e.bg_session(session, &args, name)
    };
    let first = gpu("t", "small", "first");
    e.wait_until("the first job runs", || e.started("first"));
    let next = gpu("t", "small", "next");
    e.wait_until("the next one waits", || e.logged("next", "waiting: "));
    let waits = gpu("s", "medium", "waits");
    e.wait_until("the other session's waits", || {
        e.logged("waits", "waiting: ")
    });
    let args = ["job", "--size", "medium", "--what", "past", "--"];
    let past = e.bg_session("s", &args, "past");
    e.wait_until("a job of that session goes past it", || e.started("past"));
    finish(&e, first, "first");
    e.wait_until("one of the two starts", || {
        e.started("waits") || e.started("next")
    });
    assert!(e.started("waits"), "it lost its turn: {}", e.log("waits"));
    for (idx, name) in [(waits, "waits"), (next, "next"), (past, "past")] {
        e.wait_until("it runs", || e.started(name));
        finish(&e, idx, name);
    }
}

#[test]
fn a_job_waiting_for_a_card_in_use_says_when_it_stops_being_next_and_is_again() {
    let e = Env::new();
    let holder = e.running_gpu("holder", "small", "--gpu=a");
    let waits = e.waiting_gpu("waits", "small", "--gpu=a");
    let next = "; no waiting job goes before this one\n";
    let not_next = "; 1 waiting job(s) go before this one\n";
    e.wait_until("it says that it is next", || e.logged("waits", next));
    let high = |name: &str| {
        let args = ["job", "--size", "small", "--priority", "high", "--gpu=a"];
        let idx = e.bg_gate(&[&args[..], &["--what", name, "--"]].concat(), name);
        e.wait_until("it waits", || e.logged(name, "waiting: "));
        idx
    };
    let one = high("one");
    e.wait_until("it says that it is not next", || {
        e.logged("waits", not_next)
    });
    let said = e.log("waits");
    let two = high("two");
    e.stays_false("it said that one more came", || e.log("waits") != said);

    // Of the same priority as those two, it goes first: it came first.
    let id = e.waiter("waits")["id"].as_str().unwrap().to_owned();
    assert_eq!(e.run_gatr("priority", &["priority", &id, "high"]), 0);
    e.wait_until("it says that it is next again", || {
        e.log("waits").matches(next).count() == 2
    });
    finish(&e, holder, "holder");
    for (idx, name) in [(waits, "waits"), (one, "one"), (two, "two")] {
        e.wait_until("it runs in its turn", || e.started(name));
        finish(&e, idx, name);
    }
}

#[test]
fn a_gpu_job_runs_inside_an_acquired_measurement() {
    let e = Env::new();
    let id = e.acquire(&[]);
    let mut cmd = e.gatr_helper(&["job", "--gpu", "--"], "count", "n");
    cmd.env("GATR_PERF_ID", &id);
    assert_eq!(e.run("n", cmd), 0, "{}", e.log("n"));
    let count = fs::read_to_string(e.m.join("n.count")).unwrap();
    assert_eq!(count, "0", "it registered");
    assert_eq!(e.run_gatr("release", &["perf-release", &id]), 0);
}

/// A nested job that left its parent registers; it is refused like one that did
/// not, and else runs at once, also when low compute mode came on since.
#[cfg(unix)]
#[test]
fn a_gpu_job_that_left_its_parent_runs_only_if_that_one_holds_the_card() {
    let e = Env::new();
    for (name, outer, leave, status, registered) in [
        ("left", "--gpu=a", true, 0, Some("2")),
        ("stayed", "--gpu=a", false, 0, Some("1")),
        ("refused", "--gpu=b", true, i32::from(exit::USAGE), None),
    ] {
        assert_eq!(e.mode(&["normal"]), "normal");
        let leave = if leave {
            r#"eval "exec ${GATR_JOB_FD}>&-";"#
        } else {
            ""
        };
        let script = format!(
            r#"touch "$GATR_TEST_M/{name}.up"; {leave}
               while [ ! -e "$GATR_TEST_M/{name}.go" ]; do sleep 0.05; done
               exec "$GATR_TEST_BIN" job --gpu=a -- "$0" {}"#,
            HELPER_ARGS.join(" ")
        );
        let mut cmd = e.gatr();
        cmd.args(["job", outer, "--", "sh", "-c", &script])
            .arg(env::current_exe().unwrap())
            .env(ROLE, "count")
            .env(NAME, name);
        let j = e.spawn(name, cmd);
        e.wait_until("the outer job runs", || {
            e.m.join(format!("{name}.up")).exists()
        });
        assert_eq!(e.mode(&["low-compute"]), "low-compute");
        e.release(name);
        assert_eq!(e.wait(j), status, "{name}: {}", e.log(name));
        let count = fs::read_to_string(e.m.join(format!("{name}.count"))).ok();
        assert_eq!(count.as_deref(), registered, "{name}: {}", e.log(name));
    }
}

#[test]
fn an_entry_of_0_2_0_holds_no_card_and_an_unreadable_one_every_card() {
    let e = Env::new();
    let old = e.bg_job("old", "small");
    e.wait_until("the old job runs", || e.started("old"));
    let entry = e.job_json("old");
    as_0_2_0_wrote_it(&entry, 1);
    assert_eq!(e.card(None)["starts_now"], true);
    let beside = e.running_gpu("beside", "small", "--gpu");
    finish(&e, beside, "beside");

    fs::write(&entry, "junk").unwrap();
    assert_eq!(e.card(None)["starts_now"], false);
    let id = entry.file_stem().unwrap().to_str().unwrap();
    assert_eq!(e.card(None)["held_by"][0]["id"], id);
    let waits = e.waiting_gpu("waits", "small", "--gpu=a");
    e.stays_false("it ran beside a job that may use the GPU", || {
        e.started("waits")
    });
    finish(&e, old, "old");
    e.wait_until("it runs once that one ended", || e.started("waits"));
    finish(&e, waits, "waits");
}

#[test]
fn status_shows_who_holds_each_card_and_who_waits() {
    let e = Env::new();
    assert!(e.status().contains("\n  gpu:    yes\n"), "{}", e.status());
    assert!(!e.status().contains("\ngpu, "), "{}", e.status());
    let empty = serde_json::json!([]);
    assert_eq!(e.status_json()["gpu"].as_array().unwrap().len(), 1);

    let before = now();
    let a = e.running_gpu("a", "small", "--gpu=A");
    let every = e.waiting_gpu("every", "small", "--gpu");
    let b = e.waiting_gpu("b", "small", "--gpu=b");
    let [a_id, every_id, b_id] = ["a", "every", "b"].map(|what| e.id_of(what));
    let card = e.card(Some("a"));
    assert_eq!(card["starts_now"], false);
    assert_eq!(card["held_by"][0]["id"], a_id);
    let since = card["held_by"][0]["since"].as_u64().unwrap();
    assert!((before..=now()).contains(&since), "since {since}");
    assert_eq!(card["waiting"], serde_json::json!([every_id]));
    // Free, but the job for every card goes first.
    let card = e.card(Some("b"));
    assert_eq!(card["starts_now"], false);
    assert_eq!(card["held_by"], empty);
    assert_eq!(card["waiting"], serde_json::json!([every_id, b_id]));
    let card = e.card(None);
    assert_eq!(card["held_by"].as_array().unwrap().len(), 1);
    assert_eq!(card["waiting"], serde_json::json!([every_id, b_id]));
    assert_eq!(
        e.queue_seen(),
        [
            ("every".to_owned(), a_id.clone()),
            ("b".to_owned(), every_id.clone())
        ]
    );
    let status = e.status();
    for want in [
        "\ngpu, every card: a job would wait; held for ",
        "(session a) in ",
        "; wanted by #1, #2\n",
        "\ngpu, card a: a job would wait; held for ",
        "; wanted by #1\n",
        "\ngpu, card b: a job would wait; wanted by #1, #2\n",
        "  small  normal    card a  ",
    ] {
        assert!(status.contains(want), "status lacks {want:?}: {status}");
    }
    for (what, gpu, waits_for) in [
        ("every", "every card", "every card, in use"),
        ("b", "card b", "card b, after #1"),
    ] {
        let row = queue_row(&status, what);
        assert_eq!((row.gpu, row.waits_for), (gpu, waits_for), "{status}");
    }

    for (idx, name) in [(a, "a"), (every, "every"), (b, "b")] {
        e.wait_until("it runs in its turn", || e.started(name));
        finish(&e, idx, name);
    }
    // The time the card is held for counts from the start, not from when the
    // job began to wait.
    let id = e.acquire(&[]);
    assert_eq!(e.card(None)["starts_now"], false);
    let late = e.bg_gpu("late", "small", "--gpu");
    e.wait_until("it waits for the measurement", || {
        e.logged("late", "waiting: perf lock held")
    });
    let arrived = e.waiter("late")["since"].as_u64().unwrap();
    e.wait_until("the clock moves on", || now() > arrived + 1);
    let released = now();
    assert_eq!(e.run_gatr("release", &["perf-release", &id]), 0);
    e.wait_until("it runs", || e.started("late"));
    let since = e.card(None)["held_by"][0]["since"].as_u64().unwrap();
    assert!(since >= released, "since {since}, released at {released}");
    finish(&e, late, "late");
}
