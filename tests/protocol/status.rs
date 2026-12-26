//! What an agent sees: the answers `gatr status` begins with, its lines for the
//! running and the waiting jobs, and what a job says while it waits.

use super::*;
use sizes::finish;

/// A line of the table of waiters.
pub struct QueueRow<'a> {
    pub position: &'a str,
    pub yours: &'a str,
    pub size: &'a str,
    pub priority: &'a str,
    pub gpu: &'a str,
    pub waits_for: &'a str,
    pub id: &'a str,
}

/// The line of the waiter doing `what`, whose text ends with that.
pub fn queue_row<'a>(status: &'a str, what: &str) -> QueueRow<'a> {
    let (_, queue) = status.split_once("\nqueue: ").expect("a queue");
    let cells = cells(queue, what);
    let [
        position,
        yours,
        size,
        priority,
        gpu,
        _waited,
        waits_for,
        _agent,
        _session,
        _repo,
        id,
        _what,
    ] = cells[..]
    else {
        panic!("{what} has other columns: {cells:?}");
    };
    QueueRow {
        position,
        yours,
        size,
        priority,
        gpu,
        waits_for,
        id,
    }
}

/// The cells of the first line of `text` whose last cell is `last`, alone or
/// after a remark in brackets.
fn cells<'a>(text: &'a str, last: &str) -> Vec<&'a str> {
    let ends = [format!("  {last}"), format!("] {last}")];
    let line = text
        .lines()
        .find(|line| ends.iter().any(|end| line.ends_with(end)));
    line.unwrap_or_else(|| panic!("no line for {last}: {text}"))
        .split("  ")
        .map(str::trim)
        .filter(|cell| !cell.is_empty())
        .collect()
}

/// The lines before the mode: what `status` answers for a new job.
fn answers(status: &str) -> Vec<&str> {
    let (answers, _) = status.split_once("\nmode: ").expect("a mode");
    answers.lines().skip(1).map(str::trim).collect()
}

impl Env {
    /// `gatr status ARGS` as `session`.
    fn status_as(&self, session: &str, args: &[&str]) -> String {
        let mut cmd = self.gatr();
        cmd.arg("status").args(args).env("GATR_SESSION", session);
        let out = cmd.output().unwrap();
        assert_eq!(code(out.status), 0, "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// What `status --json` says of a new job of `kind`: whether it starts, what
    /// for it waits, and behind how many.
    fn new_job(&self, kind: &str) -> (bool, Value, u64) {
        let job = self.status_json()["new_job"][kind].clone();
        (
            job["starts_now"].as_bool().unwrap(),
            job["waits_for"].clone(),
            job["jobs_ahead"].as_u64().unwrap(),
        )
    }

    /// Start a job of `kind`, as `gatr job`, of the session `status` is asked
    /// by here, and check that it does as `status` says now: it starts, or it
    /// waits. It is ended either way.
    fn new_job_does_as_status_says(&self, kind: &str, name: &str) {
        let says = self.new_job(kind).0;
        let queued = self.queue_seen().len();
        let args: &[&str] = match kind {
            "gpu" => &["job", "--size", "small", "--gpu", "--what", name, "--"],
            _ => &["job", "--size", kind, "--what", name, "--"],
        };
        let idx = self.bg_gate(args, name);
        self.wait_until("it starts or waits", || {
            self.started(name) || self.logged(name, "waiting: ")
        });
        let waited = self.logged(name, "waiting: ");
        assert_eq!(!waited, says, "{kind}: {}", self.log(name));
        if waited {
            self.kill(idx);
            // Windows frees its ticket only late.
            self.wait_until("it is gone from the queue", || {
                self.queue_seen().len() == queued
            });
        } else {
            finish(self, idx, name);
        }
    }
}

const KINDS: [&str; 4] = ["small", "medium", "large", "gpu"];

const GATR: &str = env!("CARGO_BIN_EXE_gatr");

/// The first line of `status` as run in `gatr OUTER -- gatr status`, and its
/// answers.
fn status_inside(e: &Env, outer: &[&str]) -> (String, Vec<bool>) {
    let (status, text) = e.output("inside", &[outer, &["--", GATR, "status"]].concat());
    assert_eq!(status, 0, "{outer:?}: {}", e.log("inside"));
    let question = text.lines().next().unwrap().to_owned();
    let says = answers(&text);
    (
        question,
        says.iter().map(|line| line.ends_with(" yes")).collect(),
    )
}

/// Each case as a real job started in the same place finds it: it runs its
/// command at once, or is refused, and never waits.
#[test]
fn inside_a_job_or_a_measurement_status_says_what_a_job_there_does() {
    let e = Env::new();
    for size in ["medium", "large"] {
        assert_eq!(e.limit(size, &["1"]), "1");
    }
    let medium = &["job", "--size", "medium"];
    for (outer, part_of, gpu) in [
        (&medium[..], "It is part of job ", false),
        (
            &["job", "--size", "small", "--gpu=a"],
            "It is part of job ",
            false,
        ),
        (
            &["job", "--size", "small", "--gpu"],
            "It is part of job ",
            true,
        ),
        (&["perf"], "It is part of measurement ", true),
    ] {
        let (question, says) = status_inside(&e, outer);
        assert!(question.contains(part_of), "{outer:?}: {question}");
        assert_eq!(says, [true, true, true, gpu], "{outer:?}");
        for (i, kind) in KINDS.into_iter().enumerate() {
            let inner = match kind {
                "gpu" => "--gpu".to_owned(),
                size => format!("--size={size}"),
            };
            let args = [outer, &["--", GATR, "job", &inner, "--"]].concat();
            let name = format!("{kind}-{}", outer.concat());
            let status = e.run(&name, e.gatr_helper(&args, "count", &name));
            assert_eq!(status == 0, says[i], "{args:?}: {}", e.log(&name));
            assert!(!e.logged(&name, "waiting: "), "{}", e.log(&name));
        }
    }
    // Why the GPU job is refused, and what `--json` says.
    let (_, text) = e.output("why", &[medium, &["--", GATR, "status"][..]].concat());
    assert!(
        text.contains(" is not known to hold every graphics card (start that one with `--gpu`)\n"),
        "{text}"
    );
    let args = [
        "job", "--size", "small", "--gpu=a", "--", GATR, "status", "--json",
    ];
    let (_, json) = e.output("json", &args);
    let json: Value = serde_json::from_str(&json).unwrap();
    let id = &json["jobs"][0]["id"];
    let inside = serde_json::json!({"kind": "job", "id": id, "left": false});
    assert_eq!(json["new_job"]["inside"], inside);
    assert_eq!(json["new_job"]["gpu"]["waits_for"], "outer-gpu");
    assert_eq!(json["new_job"]["gpu"]["waiting_on"], *id);
    // It holds card a, and not the others.
    let starts: Vec<_> = json["gpu"].as_array().unwrap().iter().collect();
    assert_eq!(starts[0]["starts_now"], false, "{json:#}");
    assert_eq!(starts[0]["waits_for"], "outer-gpu", "{json:#}");
    assert_eq!(starts[1]["card"], "a", "{json:#}");
    assert_eq!(starts[1]["starts_now"], true, "{json:#}");
}

/// The command of a measurement that spans several names it in `GATR_PERF_ID`.
#[test]
fn a_command_of_an_acquired_measurement_may_start_jobs_and_no_other_may() {
    let e = Env::new();
    let id = e.acquire(&[]);
    let status = |name: &str| {
        let mut cmd = e.gatr();
        cmd.args(["status", "--json"]).env("GATR_PERF_ID", name);
        let out = cmd.output().unwrap();
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["new_job"].clone()
    };
    for (name, starts) in [(id.as_str(), true), ("another", false)] {
        let new_job = status(name);
        for kind in KINDS {
            assert_eq!(new_job[kind]["starts_now"], starts, "{name}, {kind}");
        }
        assert_eq!(new_job["inside"].is_null(), !starts, "{new_job:#}");
    }
    assert_eq!(status(&id)["inside"]["kind"], "measurement");
    assert_eq!(e.run_gatr("release", &["perf-release", &id]), 0);
    let ended = status(&id);
    assert!(ended["inside"].is_null(), "{ended:#}");
}

/// A process that has left the job it was started in, by its environment here:
/// a job it starts is nested, and waits for no place but for a measurement.
#[test]
fn a_job_that_left_its_parent_would_wait_only_for_a_measurement() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["1"]), "1");
    for (name, flag, gpu) in [("plain", "--size=medium", false), ("card", "--gpu", true)] {
        assert_eq!(e.mode(&["normal"]), "normal");
        let args = ["job", flag, "--what", name, "--"];
        let j = e.bg_gate(&args, name);
        e.wait_until("the job runs", || e.started(name));
        let id = e.status_json()["jobs"][0]["id"].clone();
        let status = |args: &[&str]| {
            let mut cmd = e.gatr();
            cmd.arg("status")
                .args(args)
                .env("GATR_JOB_ID", id.as_str().unwrap());
            String::from_utf8(cmd.output().unwrap().stdout).unwrap()
        };
        let waits_for = || {
            let json: Value = serde_json::from_str(&status(&["--json"])).unwrap();
            let new_job = &json["new_job"];
            let inside = serde_json::json!({"kind": "job", "id": id, "left": true});
            assert_eq!(new_job["inside"], inside);
            KINDS.map(|kind| new_job[kind]["waits_for"].clone())
        };
        let refused = if gpu { Value::Null } else { "outer-gpu".into() };
        let starts = [Value::Null, Value::Null, Value::Null, refused.clone()];
        assert_eq!(waits_for(), starts, "{name}");
        let text = status(&[]);
        assert!(text.contains(" It is nested in job "), "{text}");
        // As part of a GPU job that runs, it goes on in low compute mode too.
        assert_eq!(e.mode(&["low-compute"]), "low-compute");
        assert_eq!(waits_for(), starts, "{name} in low compute mode");
        assert_eq!(e.mode(&["normal"]), "normal");

        let drains = format!("{name}-perf");
        let p = e.bg_gate(&["perf", "--"], &drains);
        e.wait_until("a measurement drains it", || {
            e.logged(&drains, "waiting for 1 running job(s)")
        });
        let lock = || Value::from("perf-lock");
        let gpu = if gpu { lock() } else { refused };
        assert_eq!(waits_for(), [lock(), lock(), lock(), gpu], "{name}");
        finish(&e, j, name);
        e.wait_until("the measurement runs", || e.started(&drains));
        finish(&e, p, &drains);
    }
}

#[test]
fn how_long_a_job_ran_and_waited_is_shown_from_its_record() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["1"]), "1");
    let args = ["job", "--size", "medium", "--gpu=a", "--what", "run", "--"];
    let run = e.bg_gate(&args, "run");
    e.wait_until("it runs", || e.started("run"));
    let wait = e.bg_job("wait", "medium");
    e.wait_until("the next one waits", || e.logged("wait", "waiting: "));
    // The time that passes until `status` looks is far below the minutes shown.
    let t = now();
    e.set_job("run", "started", (t - 10_800 - 420).into());
    e.set_job("run", "admitted", (t - 10_800).into());
    e.change_ticket("wait", |ticket| ticket["since"] = (t - 5_400).into());
    let status = e.status();
    let (jobs, queue) = status.split_once("\nqueue: ").unwrap();
    assert_eq!(cells(jobs, "run")[4..6], ["3h00m", "7m"], "{status}");
    assert_eq!(cells(queue, "wait")[5], "1h30m", "{status}");
    assert!(status.contains("; held for 3h00m by "), "{status}");
    // An entry that says no time of its start ran since it was made, as far as
    // is known.
    e.set_job("run", "admitted", Value::Null);
    let status = e.status();
    let (jobs, _) = status.split_once("\nqueue: ").unwrap();
    assert_eq!(cells(jobs, "run")[4..6], ["3h07m", "?"], "{status}");
    finish(&e, run, "run");
    e.wait_until("the next one runs", || e.started("wait"));
    finish(&e, wait, "wait");
}

/// A job gives its ticket back only after it is registered, and `status` can
/// look in between: here the ticket is still there.
#[test]
fn a_job_that_just_started_is_not_shown_as_waiting_too() {
    let e = Env::new();
    let j = e.bg_job("j", "medium");
    e.wait_until("it runs", || e.started("j"));
    let entry = e.job_json("j");
    let id = entry.file_stem().unwrap().to_str().unwrap();
    let mut record: Value = serde_json::from_slice(&fs::read(&entry).unwrap()).unwrap();
    for (field, value) in [("since", now()), ("arrived", 1), ("stall_ms", 60_000)] {
        record[field] = value.into();
    }
    let queue = e.state.join("queue");
    let ticket = |id: &str| {
        let lock = lock_file(&queue.join(format!("{id}.job.lock")));
        lock.lock().unwrap();
        lock.set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        let json = serde_json::to_vec(&record).unwrap();
        fs::write(queue.join(format!("{id}.job.json")), json).unwrap();
        lock
    };
    let _own = ticket(id);
    let json = e.status_json();
    assert_eq!(json["queue"], serde_json::json!([]), "{json:#}");
    assert_eq!(json["lanes"]["medium"]["waiting"], 0, "{json:#}");
    let _other = ticket("other");
    assert_eq!(e.status_json()["queue"].as_array().unwrap().len(), 1);
    finish(&e, j, "j");
}

#[test]
fn a_running_job_whose_entry_cannot_be_read_is_said_to_fill_the_lanes() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["3"]), "3");
    let j = e.bg_job("j", "small");
    e.wait_until("it runs", || e.started("j"));
    fs::write(e.job_json("j"), "junk").unwrap();
    let status = e.status();
    let why = "a running job's entry cannot be read, so it counts as";
    assert_eq!(
        answers(&status),
        [
            "small:  yes".to_owned(),
            format!("medium: no, {why} filling the lane"),
            format!("large:  no, {why} filling the lane"),
            format!("gpu:    no, {why} holding every graphics card"),
        ]
    );
    let line = format!("\nmedium: 0 of 3 running, 0 waiting [FULL: {why} filling the lane]\n");
    assert!(status.contains(&line), "{status}");
    assert!(status.contains(" (its entry cannot be read)\n"), "{status}");
    let json = e.status_json();
    assert_eq!(json["lanes"]["medium"]["unreadable"], 1, "{json:#}");
    finish(&e, j, "j");
}

#[test]
fn a_long_description_of_a_measurement_is_cut_too() {
    let e = Env::new();
    let long = "y".repeat(300);
    let p = e.bg_gate(&["perf", "--what", &long, "--"], "p");
    e.wait_until("it runs", || e.started("p"));
    let status = e.status();
    let id = e.perf_json().unwrap()["id"].as_str().unwrap().to_owned();
    let line = status
        .lines()
        .find(|line| line.starts_with("perf: "))
        .unwrap();
    assert!(line.contains(&format!("({id}, session ")), "{line}");
    assert!(
        line.ends_with(&format!(": {}...", "y".repeat(57))),
        "{line}"
    );
    finish(&e, p, "p");
}

#[test]
fn status_begins_with_whether_a_job_of_each_kind_would_start_now() {
    let e = Env::new();
    for size in ["medium", "large"] {
        assert_eq!(e.limit(size, &["1"]), "1");
    }
    let yes = ["small:  yes", "medium: yes", "large:  yes", "gpu:    yes"];
    assert_eq!(answers(&e.status()), yes);
    for kind in KINDS {
        assert_eq!(e.new_job(kind), (true, Value::Null, 0), "{kind}");
        e.new_job_does_as_status_says(kind, &format!("{kind}-free"));
    }

    // One lane full, the other with a queue, and a card in use.
    let medium = e.bg_job("medium", "medium");
    let large = e.bg_job("large", "large");
    let gpu = e.bg_gate(&["job", "--size", "small", "--gpu=a", "--"], "gpu");
    e.wait_until("all run", || {
        ["medium", "large", "gpu"].iter().all(|n| e.started(n))
    });
    let queued = e.bg_session(
        "other",
        &[
            "job",
            "--size",
            "large",
            "--priority",
            "high",
            "--what",
            "queued",
            "--",
        ],
        "queued",
    );
    e.wait_until("one waits", || e.logged("queued", "waiting: "));
    assert_eq!(
        answers(&e.status()),
        [
            "small:  yes",
            "medium: no, 1 of 1 medium job(s) running",
            "large:  no, 1 waiting job(s) go before it",
            "gpu:    no, a running job holds a graphics card",
        ]
    );
    assert_eq!(e.new_job("medium"), (false, "place".into(), 0));
    assert_eq!(e.new_job("large"), (false, "jobs".into(), 1));
    assert_eq!(e.new_job("gpu"), (false, "card-held".into(), 0));
    for kind in KINDS {
        e.new_job_does_as_status_says(kind, &format!("{kind}-busy"));
    }
    for (idx, name) in [(medium, "medium"), (large, "large"), (gpu, "gpu")] {
        finish(&e, idx, name);
    }
    e.wait_until("it runs", || e.started("queued"));
    finish(&e, queued, "queued");
}

/// The turns of a session are counted for each size and card, and so are those
/// of the job that `status` answers for.
#[test]
fn a_new_job_is_judged_by_the_turns_of_its_own_kind() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["1"]), "1");
    let medium = |session: &str, more: &[&str], name: &str| {
        let args = [&["job", "--size", "medium", "--what", name], more, &["--"]].concat();
        e.bg_session(session, &args, name)
    };
    let first = medium("t", &[], "first");
    e.wait_until("the first job runs", || e.started("first"));
    finish(&e, first, "first");
    let gpu = medium("s", &["--gpu=a"], "gpu");
    e.wait_until("the other session's GPU job runs", || e.started("gpu"));
    let next = medium("t", &[], "next");
    e.wait_until("the next one waits", || e.logged("next", "waiting: "));
    let answer = |session: &str| {
        let json: Value = serde_json::from_str(&e.status_as(session, &["--json"])).unwrap();
        json["new_job"]["medium"]["waits_for"].clone()
    };
    // `s` got no job without a card yet, and `t` did. By the size alone, `s`
    // would go last: it was served later, and has a job running.
    assert_eq!(answer("s"), "place");
    assert_eq!(answer("t"), "jobs");
    finish(&e, gpu, "gpu");
    e.wait_until("it runs", || e.started("next"));
    finish(&e, next, "next");
}

#[test]
fn no_job_would_start_beside_a_measurement_until_it_lapses() {
    let e = Env::new();
    let p = e.bg_gate(&["perf", "--"], "p");
    e.wait_until("the measurement runs", || e.started("p"));
    let id = e.perf_json().unwrap()["id"].clone();
    for (line, kind) in answers(&e.status()).into_iter().zip(KINDS) {
        assert!(
            line.ends_with(" no, a measurement holds the perf lock"),
            "{line}"
        );
        assert_eq!(e.new_job(kind), (false, "perf-lock".into(), 0));
        e.new_job_does_as_status_says(kind, kind);
    }
    let json = e.status_json();
    assert_eq!(json["new_job"]["small"]["waiting_on"], id);
    assert!(json["now"].as_u64().unwrap() <= now());
    // It keeps the lock until its command ends.
    e.set_perf("expires", 1.into());
    assert_eq!(e.status_json()["perf"]["state"], "lapsed");
    for kind in KINDS {
        assert_eq!(e.new_job(kind), (true, Value::Null, 0), "{kind}");
    }
    e.release("p");
    assert_eq!(e.wait(p), i32::from(exit::LOST), "{}", e.log("p"));
}

#[test]
fn low_compute_mode_would_refuse_a_gpu_job_and_no_other() {
    let e = Env::new();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert_eq!(
        answers(&e.status()),
        [
            "small:  yes",
            "medium: yes",
            "large:  yes",
            "gpu:    no, low compute mode refuses GPU jobs",
        ]
    );
    assert_eq!(e.new_job("gpu"), (false, "normal-mode".into(), 0));
    assert_eq!(e.run_gatr("gpu", &["job", "--gpu", "--", "x"]), 5);
}

/// A new job has not watched the stopped one stall, so it waits for it at first,
/// though `status` marks it as stalled.
#[cfg(unix)]
#[test]
fn a_new_job_would_wait_behind_a_stalled_one_at_first() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["1"]), "1");
    let a = e.bg_job("a", "medium");
    e.wait_until("the first job runs", || e.started("a"));
    let b = e.bg_job("b", "medium");
    e.wait_until("the second waits", || e.logged("b", "waiting: "));
    e.stop_outside_mutex(b);
    e.wait_until("its ticket is stalled", || {
        e.status_json()["queue"][0]["stalled"] == true
    });
    finish(&e, a, "a");
    assert_eq!(e.new_job("medium"), (false, "jobs".into(), 1));
    let c = e.bg_job("c", "medium");
    e.wait_until("a new job waits behind it", || {
        e.logged("c", "waiting: queued behind job ")
    });
    e.wait_until("it goes past", || e.started("c"));
    finish(&e, c, "c");
    e.cont(e.pid(b));
    e.wait_until("the resumed job runs", || e.started("b"));
    finish(&e, b, "b");
}

#[test]
fn the_jobs_of_the_callers_session_come_first_and_are_marked() {
    let e = Env::new();
    let small = |session: &str, name: &str| {
        let args = ["job", "--size", "small", "--what", name, "--"];
        let idx = e.bg_session(session, &args, name);
        e.wait_until("it runs", || e.started(name));
        idx
    };
    let jobs = [("s1", "one"), ("s2", "two"), ("s1", "three")]
        .map(|(session, name)| (small(session, name), name));
    for (session, mine, other) in [
        ("s1", &["one", "three"][..], "two"),
        ("s2", &["two"], "one"),
    ] {
        let status = e.status_as(session, &[]);
        for name in mine {
            assert_eq!(cells(&status, name)[0], "yes", "{status}");
            let line = |what: &str| status.find(&format!("  {what}\n")).unwrap();
            assert!(line(name) < line(other), "{status}");
        }
        assert_eq!(cells(&status, other)[0], "-", "{status}");
        let json: Value = serde_json::from_str(&e.status_as(session, &["--json"])).unwrap();
        let yours: Vec<_> = json["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|job| job["yours"].as_bool().unwrap())
            .collect();
        assert!(yours.is_sorted_by(|a, b| a >= b), "{json:#}");
        assert_eq!(yours.iter().filter(|y| **y).count(), mine.len());
    }
    for (idx, name) in jobs {
        finish(&e, idx, name);
    }
}

#[test]
fn a_waiter_is_shown_at_its_place_with_what_it_waits_for() {
    let e = Env::new();
    assert_eq!(e.limit("large", &["1"]), "1");
    let large = |session: &str, priority: &str, name: &str| {
        let args = ["job", "--size", "large", "--priority", priority];
        let args = [&args[..], &["--what", name, "--"]].concat();
        e.bg_session(session, &args, name)
    };
    let first = large("s0", "normal", "first");
    e.wait_until("it runs", || e.started("first"));
    let mut waiting = Vec::new();
    for (session, priority, name) in [
        ("s1", "low", "low"),
        ("s2", "normal", "normal"),
        ("s3", "high", "high"),
    ] {
        waiting.insert(0, (large(session, priority, name), name));
        e.wait_until("it waits", || e.logged(name, "waiting: "));
    }
    // Aged by an hour: the priority given stays, beside the one it goes by.
    let hour = 60 * 60 * 1_000_000_000_u64;
    e.change_ticket("low", |t| {
        let arrived = t["arrived"].as_u64().unwrap();
        t["arrived"] = (arrived - hour).into();
    });
    let status = e.status_as("s2", &[]);
    assert!(
        status.contains("\nlarge: 1 of 1 running, 3 waiting\n"),
        "{status}"
    );
    let json = e.status_json();
    assert_eq!(json["lanes"]["large"]["waiting"], 3, "{json:#}");
    let queue = json["queue"].as_array().unwrap();
    // By the time it began to age, `low` goes before `normal`.
    for (i, (name, yours, priority, effective, waits_for, kind)) in [
        ("high", "-", "high", "high", "a large place", "place"),
        ("low", "-", "low (now normal)", "normal", "#1", "jobs"),
        ("normal", "yes", "normal", "normal", "#2", "jobs"),
    ]
    .into_iter()
    .enumerate()
    {
        let row = queue_row(&status, name);
        assert_eq!(row.position, (i + 1).to_string(), "{status}");
        assert_eq!(row.yours, yours, "{status}");
        assert_eq!(row.size, "large", "{status}");
        assert_eq!(row.priority, priority, "{status}");
        assert_eq!(row.gpu, "-", "{status}");
        assert_eq!(row.waits_for, waits_for, "{status}");
        let entry = &queue[i];
        assert_eq!(entry["id"], row.id, "the id cannot be used as shown");
        assert_eq!(entry["record"]["what"], name, "{json:#}");
        assert_eq!(entry["position"], i + 1, "{json:#}");
        assert_eq!(entry["effective_priority"], effective, "{json:#}");
        assert_eq!(entry["waits_for"], kind, "{json:#}");
        assert_eq!(entry["jobs_ahead"], i, "{json:#}");
    }
    finish(&e, first, "first");
    let order = [waiting[0], waiting[2], waiting[1]];
    for (idx, name) in order {
        e.wait_until("it runs in its turn", || e.started(name));
        finish(&e, idx, name);
    }
}

/// One line for each job and waiter, however long its texts are and whatever
/// ended without removing its entry.
#[test]
fn status_has_one_short_line_for_each_job() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["1"]), "1");
    let long = "x".repeat(300);
    let run = e.bg_gate(&["job", "--size", "medium", "--what", &long, "--"], "run");
    e.wait_until("it runs", || e.started("run"));
    let wait = e.bg_gate(&["job", "--size", "medium", "--"], "wait");
    e.wait_until("it waits", || e.logged("wait", "waiting: "));
    let before = e.status().lines().count();
    // Two entries whose jobs ended, as a killed `gatr` leaves them.
    for id in ["ended1", "ended2"] {
        File::create(e.state.join("jobs").join(format!("{id}.lock"))).unwrap();
    }
    let status = e.status();
    assert_eq!(status.lines().count(), before, "{status}");
    assert!(status.contains("\njobs: 1 running, 2 stale\n"), "{status}");
    assert!(!status.contains("ended1"), "{status}");
    assert!(
        status.contains(&format!("  {}...\n", "x".repeat(57))),
        "{status}"
    );
    // Without a `--what`, the command says what it is.
    let (_, queue) = status.split_once("\nqueue: ").unwrap();
    assert!(queue.contains("  $ "), "{status}");
    let json = e.status_json();
    let mut jobs = json["jobs"].as_array().unwrap().iter();
    assert!(jobs.any(|job| job["record"]["what"] == long), "{json:#}");
    finish(&e, run, "run");
    e.wait_until("the other runs", || e.started("wait"));
    finish(&e, wait, "wait");
}

#[test]
fn status_json_escapes_every_control_character() {
    let e = Env::new();
    let text = "a\x1b\u{7f}\u{80}\u{9b}\u{9f}\u{202a}\u{202e}\u{2066}\u{2069}\t\n\u{e9}\\z";
    let args = ["job", "--size", "small", "--what", text, "--"];
    let j = e.bg_session(text, &args, "j");
    e.wait_until("it runs", || e.started("j"));
    let (status, json) = e.output("status", &["status", "--json"]);
    assert_eq!(status, 0, "{}", e.log("status"));
    let raw = |c: char| {
        (c.is_control() && c != '\n')
            || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    assert!(!json.contains(raw), "{json:?}");
    let parsed: Value = serde_json::from_str(&json).unwrap();
    let record = &parsed["jobs"][0]["record"];
    assert_eq!(record["what"], text);
    assert_eq!(record["session"], text);
    finish(&e, j, "j");
}

#[test]
fn a_waiting_job_says_how_many_go_first_and_once_how_to_change_that() {
    let e = Env::new();
    assert_eq!(e.limit("large", &["1"]), "1");
    let large = |name: &str| {
        let args = ["job", "--size", "large", "--what", name, "--"];
        e.bg_session(name, &args, name)
    };
    let first = large("first");
    e.wait_until("it runs", || e.started("first"));
    let next = large("next");
    e.wait_until("it is next", || {
        let full = "waiting: 1 of 1 large job(s) running; no waiting job goes before this one\n";
        e.logged("next", full)
    });
    let after = large("after");
    e.wait_until("another is behind it", || {
        e.logged("after", ": next; 1 waiting job(s) go before this one\n")
    });
    let last = large("last");
    let behind_two = ": after; 2 waiting job(s) go before this one\n";
    e.wait_until("the last is behind both", || e.logged("last", behind_two));
    let id = e.waiter("last")["id"].as_str().unwrap().to_owned();
    let hint = format!("gatr: `gatr status` shows the queue; `gatr priority {id} LEVEL` ");
    // To the end of the line, which is written apart from its text.
    e.wait_until("it gives the hint", || {
        e.logged("last", &hint) && e.logged("last", " changes this job's priority\n")
    });

    // However the queue before it moves, it says no more while it is behind
    // others: first nothing changes, then one of the two goes, then one more
    // comes that goes before both. Each lasts for many looks, or it could miss it.
    let said = e.log("last");
    e.stays_false("it said the same again", || e.log("last") != said);
    finish(&e, first, "first");
    e.wait_until("the next one runs", || e.started("next"));
    e.wait_until("one is before it", || e.waiter("last")["jobs_ahead"] == 1);
    e.stays_false("it said that one went", || e.log("last") != said);
    let args = [
        "job",
        "--size",
        "large",
        "--priority",
        "high",
        "--what",
        "urgent",
        "--",
    ];
    let urgent = e.bg_session("urgent", &args, "urgent");
    e.wait_until("two are before it again", || {
        e.waiter("last")["jobs_ahead"] == 2
    });
    e.stays_false("it said that one more came", || e.log("last") != said);
    assert!(!e.logged("first", "gatr priority"), "it never waited");

    // As the hint says.
    assert_eq!(e.run_gatr("priority", &["priority", &id, "high"]), 0);
    e.wait_until("it is next now", || {
        e.logged("last", "running; no waiting job goes before this one\n")
    });
    assert_eq!(e.log("last").matches("gatr priority").count(), 1);
    finish(&e, next, "next");
    // `urgent` and `last` are of one priority: the first to arrive goes first.
    for (idx, name) in [(last, "last"), (urgent, "urgent"), (after, "after")] {
        e.wait_until("it runs in its turn", || e.started(name));
        finish(&e, idx, name);
    }
}

#[test]
fn a_job_waiting_for_a_measurement_says_how_many_go_first() {
    let e = Env::new();
    let id = e.acquire(&[]);
    let jobs = ["one", "two"].map(|name| {
        let args = ["job", "--size", "medium", "--what", name, "--"];
        let idx = e.bg_session(name, &args, name);
        e.wait_until("it waits", || e.logged(name, "gatr priority "));
        (idx, name)
    });
    for (name, ahead) in [
        ("one", "); no waiting job goes before this one\n"),
        ("two", "); 1 waiting job(s) go before this one\n"),
    ] {
        assert!(e.logged(name, "waiting: perf lock held by "));
        assert!(e.logged(name, ahead), "{}", e.log(name));
        assert_eq!(e.log(name).matches("waiting: ").count(), 1);
    }
    assert_eq!(e.run_gatr("release", &["perf-release", &id]), 0);
    for (idx, name) in jobs {
        e.release(name);
        assert_eq!(e.wait(idx), 0, "{}", e.log(name));
    }
}
