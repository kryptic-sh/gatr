//! Job sizes and the lanes medium and large jobs run in.

use super::*;

/// The size a [`crowd`] helper runs as.
pub const SIZE: &str = "GATR_TEST_SIZE";

/// The limit of a [`crowd`] helper's lane.
pub const LIMIT: &str = "GATR_TEST_LIMIT";

/// How long a [`crowd`] helper runs at least, watching who runs beside it: long
/// against [`POLL`], so that jobs admitted together are seen together.
const CROWD: Duration = Duration::from_millis(500);

/// The `crowd` helper (see [`helper`]): make `M/crowd/NAME.SIZE`, its size
/// from `GATR_TEST_SIZE`, and for [`CROWD`] count the files of that size, the
/// most it saw written to `M/NAME.seen` once it has removed its own. Until one
/// helper of its size has seen as many as `GATR_TEST_LIMIT`, it stays longer,
/// up to half of [`TIMEOUT`]: on a busy machine they come up far apart.
pub fn crowd(m: &Path, name: &str) {
    let dir = m.join("crowd");
    fs::create_dir_all(&dir).unwrap();
    let size = env::var_os(SIZE).unwrap();
    let mine = dir.join(name).with_extension(&size);
    File::create(&mine).unwrap();
    let limit: usize = env::var(LIMIT).unwrap().parse().unwrap();
    let reached = dir.join(&size).with_extension("reached");
    let start = Instant::now();
    let mut most = 0;
    while start.elapsed() < CROWD || (!reached.exists() && start.elapsed() < TIMEOUT / 2) {
        let beside = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension() == Some(&size))
            .count();
        most = most.max(beside);
        if most >= limit {
            File::create(&reached).unwrap();
        }
        thread::sleep(TICK);
    }
    fs::remove_file(&mine).unwrap();
    fs::write(m.join(format!("{name}.seen")), most.to_string()).unwrap();
}

/// Let gate `name`, `gatr` process `idx`, end, which must succeed.
pub fn finish(e: &Env, idx: usize, name: &str) {
    e.release(name);
    assert_eq!(e.wait(idx), 0, "{}", e.log(name));
}

/// Rewrite the record at `path` as gatr 0.2.0 wrote it: with `slots` job slots
/// (0 for a nested job), and none of the fields that came later.
pub fn as_0_2_0_wrote_it(path: &Path, slots: u32) {
    let mut record: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let fields = record.as_object_mut().unwrap();
    // The first is in every record since.
    let removed = [
        "priority",
        "size",
        "nested_in",
        "job_cpus",
        "admitted",
        "gpu",
    ]
    .map(|key| fields.remove(key));
    assert!(removed[0].is_some(), "already as 0.2.0 wrote it");
    fields.insert("slots".to_owned(), slots.into());
    let tmp = path.with_extension("rewritten");
    fs::write(&tmp, serde_json::to_vec(&record).unwrap()).unwrap();
    fs::rename(&tmp, path).unwrap();
}

#[test]
fn neither_lane_waits_for_the_other() {
    for (full, other) in [("large", "medium"), ("medium", "large")] {
        let e = Env::new();
        assert_eq!(e.limit(full, &["1"]), "1");
        assert_eq!(e.limit(other, &["1"]), "1");
        let a = e.bg_job("a", full);
        e.wait_until("the first job runs", || e.started("a"));
        let b = e.bg_job("b", full);
        e.wait_until("the second job waits", || {
            e.logged("b", &format!("waiting: 1 of 1 {full} job(s) running"))
        });
        let c = e.bg_job("c", other);
        e.wait_until("a job of the other lane starts at once", || e.started("c"));
        assert!(!e.logged("c", "waiting: "), "{}", e.log("c"));
        assert!(!e.started("b"), "a {full} job started over the limit");
        let lanes = e.status_json()["lanes"].clone();
        assert_eq!(lanes["medium"]["running"], 1, "{lanes:#}");
        assert_eq!(lanes["large"]["running"], 1, "{lanes:#}");
        finish(&e, c, "c");
        // The other lane's place is no use to it.
        e.stays_false("the queued job took the other lane's place", || {
            e.started("b")
        });
        finish(&e, a, "a");
        e.wait_until("the queued job starts", || e.started("b"));
        finish(&e, b, "b");
    }
}

#[test]
fn jobs_of_one_session_and_priority_go_in_arrival_order() {
    let e = Env::new();
    assert_eq!(e.limit("large", &["1"]), "1");
    let a = e.bg_job("a", "large");
    e.wait_until("the first job runs", || e.started("a"));
    // Queued first, but looking again only every SLOW_POLL.
    let b = e.bg_gate_slow(&["job", "--size", "large", "--what", "b", "--"], "b");
    e.wait_until("the second job waits for a place", || {
        e.logged("b", "waiting: 1 of 1 large job(s) running")
    });
    let c = e.bg_job("c", "large");
    e.wait_until("the third job waits behind the second", || {
        e.logged("c", "waiting: queued behind job ")
            && e.logged("c", ": b; 1 waiting job(s) go before this one\n")
    });
    let b_id = e.status_json()["queue"][0]["id"].clone();
    assert_eq!(
        e.queue_seen(),
        [("b".to_owned(), Value::Null), ("c".to_owned(), b_id)]
    );
    finish(&e, a, "a");
    e.wait_until("a queued job starts", || e.started("b") || e.started("c"));
    assert!(e.started("b"), "the third job overtook the second");
    e.stays_false("the third job ran beside the second", || e.started("c"));
    finish(&e, b, "b");
    e.wait_until("the third job starts", || e.started("c"));
    finish(&e, c, "c");
}

#[test]
fn any_number_of_small_jobs_run_beside_full_lanes() {
    const SMALL: usize = 6;
    let e = Env::new();
    let mut held = Vec::new();
    for size in ["medium", "large"] {
        assert_eq!(e.limit(size, &["1"]), "1");
        held.push((e.bg_job(size, size), size.to_owned()));
        e.wait_until("the lane's job runs", || e.started(size));
        let queued = format!("{size}-queued");
        held.push((e.bg_job(&queued, size), queued.clone()));
        e.wait_until("the next one waits", || {
            e.logged(&queued, "waiting: 1 of 1")
        });
    }
    let small: Vec<_> = (0..SMALL)
        .map(|i| {
            let name = format!("s{i}");
            (e.bg_job(&name, "small"), name)
        })
        .collect();
    e.wait_until("every small job runs", || {
        small.iter().all(|(_, name)| e.started(name))
    });
    let json = e.status_json();
    assert_eq!(json["lanes"]["medium"]["running"], 1, "{json:#}");
    assert_eq!(json["lanes"]["large"]["running"], 1, "{json:#}");
    let sizes = json["jobs"].as_array().unwrap();
    let small_seen = sizes.iter().filter(|j| j["size"] == "small").count();
    assert_eq!(small_seen, SMALL, "{json:#}");
    for (idx, name) in small {
        assert!(!e.logged(&name, "waiting: "), "{}", e.log(&name));
        finish(&e, idx, &name);
    }
    for (idx, name) in held {
        e.wait_until("it runs in its turn", || e.started(&name));
        finish(&e, idx, &name);
    }
}

/// Jobs started at the same instant never exceed a lane's limit, by what each
/// saw running beside it, and reach it. Started together with nothing queued,
/// they take no ticket: only the `budget.lock` mutex keeps their admissions
/// apart.
#[test]
fn concurrent_starts_reach_each_limit_and_never_exceed_it() {
    const JOBS: usize = 6;
    let lanes = [("medium", 3), ("large", 2)];
    let e = Env::new();
    for (size, limit) in lanes {
        assert_eq!(e.limit(size, &[&limit.to_string()]), limit.to_string());
    }
    // Built first, so that they are spawned back to back.
    let cmds: Vec<_> = (0..JOBS)
        .flat_map(|i| lanes.map(|(size, limit)| (size, limit, format!("{size}{i}"))))
        .map(|(size, limit, name)| {
            let mut cmd = e.gatr_helper(&["job", "--size", size, "--"], "crowd", &name);
            cmd.env(SIZE, size).env(LIMIT, limit.to_string());
            (size, name, cmd)
        })
        .collect();
    let jobs: Vec<_> = cmds
        .into_iter()
        .map(|(size, name, cmd)| (size, e.spawn(&name, cmd), name))
        .collect();
    let mut most = BTreeMap::new();
    for (size, idx, name) in jobs {
        assert_eq!(e.wait(idx), 0, "{}", e.log(&name));
        let seen = fs::read_to_string(e.m.join(format!("{name}.seen"))).unwrap();
        let seen: usize = seen.parse().unwrap();
        let most = most.entry(size).or_insert(0);
        *most = seen.max(*most);
    }
    assert_eq!(most, lanes.into(), "the most jobs of each size at once");
}

#[test]
fn low_compute_mode_runs_one_medium_and_one_large_job() {
    let e = Env::new();
    // Set higher: capped. Unset: the same cap.
    assert_eq!(e.limit("medium", &["4"]), "4");
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    for size in ["medium", "large"] {
        let first = format!("{size}1");
        let next = format!("{size}2");
        let a = e.bg_job(&first, size);
        e.wait_until("the first job runs", || e.started(&first));
        assert!(e.logged(&first, "parallelism 1"), "{}", e.log(&first));
        let b = e.bg_job(&next, size);
        e.wait_until("the next one waits", || {
            e.logged(&next, &format!("waiting: 1 of 1 {size} job(s) running"))
        });
        e.stays_false("it started over the cap", || e.started(&next));
        let status = e.status();
        for want in [
            "\nmedium: ",
            " of 1 running (low compute mode; set: 4), ",
            "\nlarge: ",
            " of 1 running (low compute mode), ",
        ] {
            assert!(status.contains(want), "status lacks {want:?}: {status}");
        }
        finish(&e, a, &first);
        e.wait_until("the next one starts", || e.started(&next));
        finish(&e, b, &next);
    }
    let small: Vec<_> = ["s1", "s2", "s3"].map(|n| (e.bg_job(n, "small"), n)).into();
    e.wait_until("small jobs run together", || {
        small.iter().all(|(_, name)| e.started(name))
    });
    for (idx, name) in small {
        finish(&e, idx, name);
    }
}

/// Little memory lowers the default limits for whoever asks: `status`,
/// `gatr limit` and a job that wants to start. One that is set stays.
#[test]
fn little_memory_lowers_the_default_limits_everywhere() {
    let e = Env::new();
    let little = |name: &str, args: &[&str]| {
        let mut cmd = e.gatr();
        cmd.args(args).env(MEMORY, "1");
        assert_eq!(e.run(name, cmd), 0, "{}", e.log(name));
        e.log(name)
    };
    for size in ["medium", "large"] {
        assert_eq!(e.limit(size, &["2"]), "2");
        assert!(
            little("status", &["status"]).contains(&format!("{size}: 0 of 2 running, 0 waiting\n"))
        );
        let names = ["1", "2", "3"].map(|n| format!("{size}{n}"));
        let running = [&names[0], &names[1]].map(|name| (e.bg_job(name, size), name));
        e.wait_until("both jobs run", || {
            running.iter().all(|(_, name)| e.started(name))
        });
        let said = little("off", &["limit", size, "off"]);
        assert!(said.contains("until fewer than 1 run"), "{said}");
        let status = little("status", &["status"]);
        let line = format!("{size}: 2 of 1 running (default), 0 waiting [OVER: ");
        assert!(status.contains(&line), "{status}");
        let mut cmd = e.gatr_helper(&["job", "--size", size, "--"], "gate", &names[2]);
        cmd.env(MEMORY, "1");
        let next = e.spawn(&names[2], cmd);
        e.wait_until("the next one waits for the lowered limit", || {
            e.logged(&names[2], &format!("waiting: 2 of 1 {size} job(s) running"))
        });
        for (idx, name) in running {
            finish(&e, idx, name);
        }
        e.wait_until("it starts once none runs", || e.started(&names[2]));
        finish(&e, next, &names[2]);
    }
}

/// `gatr limit` compares what runs with the limit in force, not only with one
/// it was given: low compute mode's here, shown, set or taken away.
#[test]
fn limit_says_when_more_jobs_run_than_low_compute_mode_allows() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["2"]), "2");
    let jobs = ["a", "b"].map(|name| (e.bg_job(name, "medium"), name));
    e.wait_until("both jobs run", || {
        jobs.iter().all(|(_, name)| e.started(name))
    });
    let times_said = || e.log("limit").matches("more than the limit").count();
    assert_eq!(e.limit("medium", &[]), "2");
    assert_eq!(times_said(), 0, "{}", e.log("limit"));
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    for (i, (args, prints)) in [(&[][..], "2"), (&["4"], "4"), (&["off"], "off")]
        .into_iter()
        .enumerate()
    {
        assert_eq!(e.limit("medium", args), prints);
        assert_eq!(times_said(), i + 1, "{args:?}: {}", e.log("limit"));
        assert_eq!(e.limit("large", &[]), "off");
        assert_eq!(times_said(), i + 1, "large: {}", e.log("limit"));
    }
    for (idx, name) in jobs {
        finish(&e, idx, name);
    }
}

/// A measurement waits for the job that goes before it to start, while jobs
/// that arrive later start wherever their lanes have room; and however many of
/// them keep coming, it takes the lock once that job has started, and then
/// drains them all.
#[test]
fn later_jobs_start_beside_a_waiting_measurement_and_never_hold_it_back() {
    let e = Env::new();
    for size in ["medium", "large"] {
        assert_eq!(e.limit(size, &["1"]), "1");
    }
    let a = e.bg_job("a", "medium");
    e.wait_until("the first job runs", || e.started("a"));
    // As a measurement that ended left it. Else the deadline is when `gate` was
    // made, and jobs go past whoever holds it as lapsed.
    e.set_gate_deadline(now() + 3600);
    let b = e.bg_job("b", "medium");
    e.wait_until("the second job waits", || e.logged("b", "waiting: 1 of 1"));
    let m = e.bg_gate(&["perf", "--what", "m", "--"], "m");
    e.wait_until("the measurement lets the queued job go first", || {
        e.logged("m", "1 queued job(s) go first")
    });
    // Before more jobs wait: their looks can keep a measurement off `gate`.
    e.gate_is_free_between_looks();
    // Of the lane the measurement waits for: behind the job queued in it.
    let c = e.bg_job("c", "medium");
    e.wait_until("a later job of the full lane waits", || {
        e.logged("c", "waiting: queued behind job ")
    });
    // Of the free lane, again and again: each starts at once, waiting neither
    // in the queue nor for a place. It may run into a look of the measurement,
    // which has `gate` for that instant, and then looks again itself.
    let large = |name: &'static str| {
        let idx = e.bg_job(name, "large");
        e.wait_until("a later job starts at once", || e.started(name));
        let log = e.log(name);
        let waited = log.lines().any(|line| {
            line.contains("waiting: ") && !line.contains("waiting: perf lock is being taken")
        });
        assert!(!waited, "{log}");
        idx
    };
    finish(&e, large("l1"), "l1");
    finish(&e, large("l2"), "l2");
    let l3 = large("l3");
    let json = e.status_json_with_gate_free();
    assert_eq!(json["queue"][1]["waiting_on"], json["queue"][0]["id"]);
    assert_eq!(json["queue"][2]["waiting_on"], json["queue"][0]["id"]);

    e.stays_false("the measurement did not wait for the queued job", || {
        e.perf_json().is_some()
    });

    // Small jobs keep coming until the measurement holds the lock.
    e.release("a");
    assert_eq!(e.wait(a), 0, "{}", e.log("a"));
    let end = Instant::now() + TIMEOUT;
    let mut small = Vec::new();
    while e.perf_json().is_none() {
        assert!(Instant::now() < end, "later jobs held the measurement back");
        let name = format!("s{}", small.len());
        small.push((e.bg_job(&name, "small"), name));
        thread::sleep(TICK);
    }
    e.wait_until("the job queued before it has started", || e.started("b"));

    // Now everybody waits, of whatever size, and those running are drained.
    let last = e.bg_job("last", "small");
    e.wait_until(
        "a job waits for the measurement that holds the lock",
        || e.logged("last", "waiting: perf lock held"),
    );
    e.stays_false("the measurement ran beside the jobs", || e.started("m"));
    for (_, name) in &small {
        e.release(name);
    }
    finish(&e, b, "b");
    finish(&e, l3, "l3");
    e.wait_until("the measurement runs", || e.started("m"));
    e.stays_false("a job ran beside the measurement", || {
        e.started("last") || e.started("c")
    });
    finish(&e, m, "m");
    for (idx, name) in [(c, "c"), (last, "last")] {
        e.wait_until("it runs after the measurement", || e.started(name));
        finish(&e, idx, name);
    }
    for (idx, name) in small {
        assert_eq!(e.wait(idx), 0, "{}", e.log(&name));
    }
}

/// A job of any size queued during a hold starts before a measurement queued
/// after it, though the measurement always looks first after the release.
#[test]
fn a_job_of_any_size_goes_before_a_measurement_queued_after_it() {
    // Each size alone, so that none is let go for another's sake, and side by
    // side, as each takes a SLOW_POLL.
    let cases = ["small", "medium", "large"].map(|size| {
        let e = Env::new();
        let id = e.acquire(&["--what", "held"]);
        let j = e.bg_gate_slow(&["job", "--size", size, "--"], "j");
        e.wait_until("the job waits for the hold", || {
            e.logged("j", "waiting: perf lock held")
        });
        let m = e.bg_gate(&["perf", "--"], "m");
        e.wait_until("the measurement waits for the hold", || {
            e.logged("m", "waiting: perf lock held")
        });
        assert_eq!(e.run_gatr("release", &["perf-release", &id]), 0);
        (e, size, j, m)
    });
    for (e, size, j, m) in cases {
        e.wait_until("the job or the measurement runs", || {
            e.started("j") || e.started("m")
        });
        assert!(!e.started("m"), "it went before the {size} job");
        e.wait_until("the measurement drains the job", || {
            e.logged("m", "waiting for 1 running job(s)")
        });
        finish(&e, j, "j");
        e.wait_until("the measurement runs", || e.started("m"));
        finish(&e, m, "m");
    }
}

#[test]
fn an_entry_and_a_ticket_of_0_2_0_read_as_medium() {
    let e = Env::new();
    for size in ["medium", "large"] {
        assert_eq!(e.limit(size, &["1"]), "1");
    }
    let old = e.bg_job("old", "large");
    e.wait_until("the old job runs", || e.started("old"));
    as_0_2_0_wrote_it(&e.job_json("old"), 1);
    let json = e.status_json();
    assert_eq!(json["jobs"][0]["size"], "medium", "{json:#}");
    assert_eq!(json["jobs"][0]["priority"], "normal", "{json:#}");
    assert_eq!(json["lanes"]["medium"]["running"], 1, "{json:#}");
    assert_eq!(json["lanes"]["large"]["running"], 0, "{json:#}");
    let l1 = e.bg_job("l1", "large");
    e.wait_until("the large lane is free of it", || e.started("l1"));

    let waiter = e.bg_job("waiter", "large");
    e.wait_until("the next large job waits", || {
        e.logged("waiter", "waiting: 1 of 1 large job(s) running")
    });
    let id = e.status_json()["queue"][0]["id"].clone();
    let id = id.as_str().unwrap();
    as_0_2_0_wrote_it(&e.state.join("queue").join(format!("{id}.job.json")), 1);
    let json = e.status_json();
    assert_eq!(json["queue"][0]["size"], "medium", "{json:#}");
    assert_eq!(json["queue"][0]["priority"], "normal", "{json:#}");
    let next = e.bg_job("next", "medium");
    e.wait_until("a medium job waits for the old entry", || {
        e.logged("next", "waiting: 1 of 1 medium job(s) running")
    });
    finish(&e, l1, "l1");
    e.wait_until("the waiter runs", || e.started("waiter"));
    finish(&e, waiter, "waiter");
    assert!(!e.started("next"), "a job started beside the old one");
    finish(&e, old, "old");
    e.wait_until("the medium job runs", || e.started("next"));
    finish(&e, next, "next");
}

/// 0.2.0 marked a nested job only by its 0 slots.
#[test]
fn a_nested_entry_and_ticket_of_0_2_0_take_no_place() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["1"]), "1");
    let old = e.bg_job("old", "medium");
    e.wait_until("the old job runs", || e.started("old"));
    as_0_2_0_wrote_it(&e.job_json("old"), 0);
    let json = e.status_json();
    assert_eq!(json["jobs"][0]["size"], Value::Null, "{json:#}");
    assert_eq!(json["lanes"]["medium"]["running"], 0, "{json:#}");
    let m = e.bg_job("m", "medium");
    e.wait_until("the lane is free of it", || e.started("m"));

    let waiter = e.bg_job("waiter", "medium");
    let full = "waiting: 1 of 1 medium job(s) running";
    e.wait_until("the next job waits", || e.logged("waiter", full));
    let id = e.status_json()["queue"][0]["id"].clone();
    let ticket = format!("{}.job.json", id.as_str().unwrap());
    as_0_2_0_wrote_it(&e.state.join("queue").join(ticket), 0);
    let json = e.status_json();
    assert_eq!(json["queue"][0]["size"], Value::Null, "{json:#}");
    let next = e.bg_job("next", "medium");
    e.wait_until("a later job waits", || e.logged("next", "waiting: "));
    assert!(e.logged("next", full), "{}", e.log("next"));
    for (idx, name) in [(old, "old"), (m, "m")] {
        finish(&e, idx, name);
    }
    // Either may be first.
    e.release("waiter");
    finish(&e, next, "next");
    finish(&e, waiter, "waiter");
}

#[test]
fn a_job_without_a_size_is_medium_and_says_so() {
    let e = Env::new();
    let j = e.bg_gate(&["job", "--"], "j");
    e.wait_until("the job runs", || e.started("j"));
    assert_eq!(e.status_json()["jobs"][0]["record"]["size"], "medium");
    let choices = "no --size given (small, medium or large): running as medium\n";
    assert_eq!(e.log("j").matches(choices).count(), 1, "{}", e.log("j"));
    finish(&e, j, "j");
    let k = e.bg_job("k", "medium");
    e.wait_until("the sized job runs", || e.started("k"));
    assert!(!e.logged("k", "--size"), "{}", e.log("k"));
    finish(&e, k, "k");
}

#[test]
fn the_size_of_a_job_inside_another_is_ignored_aloud() {
    let e = Env::new();
    assert_eq!(e.limit("large", &["1"]), "1");
    let inner = [env!("CARGO_BIN_EXE_gatr"), "job", "--size", "large", "--"];
    for (name, outer, part_of, registered) in [
        ("job", &["job", "--size", "large", "--"][..], "job", "1"),
        ("perf", &["perf", "--"], "measurement", "0"),
    ] {
        let args = [outer, &inner].concat();
        assert_eq!(e.run(name, e.gatr_helper(&args, "count", name)), 0);
        let said = format!("ignoring --size large: this is part of {part_of} ");
        assert!(e.logged(name, &said), "{}", e.log(name));
        let count = fs::read_to_string(e.m.join(format!("{name}.count"))).unwrap();
        assert_eq!(count, registered, "jobs registered inside {name}");
    }
    // One that names no size has none to ignore, and is told no choices.
    let inner = [env!("CARGO_BIN_EXE_gatr"), "job", "--"];
    let args = [&["job", "--size", "small", "--"][..], &inner].concat();
    assert_eq!(e.run("quiet", e.gatr_helper(&args, "count", "quiet")), 0);
    assert!(!e.logged("quiet", "--size"), "{}", e.log("quiet"));
}

/// A nested job that has left its parent registers, with its parent's id and
/// no size: here it would otherwise wait for its parent's own place.
#[cfg(unix)]
#[test]
fn a_nested_job_that_left_its_parent_has_no_size() {
    let e = Env::new();
    assert_eq!(e.limit("large", &["1"]), "1");
    let script = format!(
        r#"eval "exec ${{GATR_JOB_FD}}>&-"; exec "$GATR_TEST_BIN" job --size large --priority high --what inner -- "$0" {}"#,
        HELPER_ARGS.join(" ")
    );
    let mut cmd = e.gatr();
    cmd.args(["job", "--size", "large", "--what", "outer", "--"])
        .args(["sh", "-c", &script])
        .arg(env::current_exe().unwrap())
        .env(ROLE, "gate")
        .env(NAME, "j");
    let j = e.spawn("j", cmd);
    e.wait_until("the nested job runs", || e.started("j"));
    let ignored = "(ignoring --size large --priority high)";
    assert!(e.logged("j", ignored), "{}", e.log("j"));
    let json = e.status_json();
    let jobs = json["jobs"].as_array().unwrap();
    let find = |what: &str| jobs.iter().find(|j| j["record"]["what"] == what).unwrap();
    assert_eq!(find("inner")["size"], Value::Null, "{json:#}");
    assert_eq!(find("inner")["priority"], Value::Null, "{json:#}");
    assert_eq!(find("inner")["record"]["priority"], "normal", "{json:#}");
    assert_eq!(find("inner")["record"]["nested_in"], find("outer")["id"]);
    assert_eq!(json["lanes"]["large"]["running"], 1, "{json:#}");
    finish(&e, j, "j");
}

/// Small jobs run at parallelism 1, and take no share from the others.
#[test]
fn small_jobs_take_no_share_of_the_cpus() {
    let cpus = cpu_count(&settled());
    let e = Env::new();
    assert_eq!(e.limit("medium", &["2"]), "2");
    let small = e.bg_job("small", "small");
    e.wait_until("the small job runs", || e.started("small"));
    let capped = e.probe_job_with("capped", &["job", "--size", "small", "--"], true);
    for var in PARALLELISM {
        assert_eq!(field(&capped, var), "1", "{var} of a small job");
    }
    assert_eq!(field(&capped, "MAKEFLAGS"), "-j1");
    let alone = e.probe_job("alone", true);
    let want = share_of(cpus, 1).to_string();
    assert_eq!(field(&alone, "CARGO_BUILD_JOBS"), want);
    let a = e.bg_job("a", "medium");
    e.wait_until("a medium job runs", || e.started("a"));
    let beside = e.probe_job("beside", true);
    let want = share_of(cpus, 2).to_string();
    assert_eq!(field(&beside, "CARGO_BUILD_JOBS"), want);
    finish(&e, a, "a");
    finish(&e, small, "small");
}

#[test]
fn an_old_budget_file_is_ignored_and_cleaned_away() {
    let e = Env::new();
    fs::create_dir_all(&e.state).unwrap();
    let budget = e.state.join("budget");
    fs::write(&budget, "1\n").unwrap();
    for size in ["medium", "large"] {
        assert_eq!(e.limit(size, &[]), "off");
        assert_eq!(e.limit(size, &["2"]), "2");
    }
    let jobs = ["a", "b"].map(|name| (e.bg_job(name, "medium"), name));
    e.wait_until("more jobs run than the old budget allowed", || {
        e.started("a") && e.started("b")
    });
    assert!(budget.exists(), "removed before anyone asked");
    assert_eq!(e.run_gatr("clean", &["clean"]), 0, "{}", e.log("clean"));
    assert!(!budget.exists(), "clean kept the old budget");
    assert!(
        e.logged("clean", "gatr limit medium N"),
        "{}",
        e.log("clean")
    );
    assert_eq!(e.limit("medium", &[]), "2", "clean removed a limit");
    assert_eq!(e.run_gatr("clean", &["clean"]), 0);
    assert!(!e.logged("clean", "budget"), "{}", e.log("clean"));
    for (idx, name) in jobs {
        finish(&e, idx, name);
    }
}
