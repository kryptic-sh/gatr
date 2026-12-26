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
    e.stop(e.pid(b));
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

    // Nothing changes, so nothing more is said over many looks.
    let said = e.log("last");
    e.stays_false("it said the same again", || e.log("last") != said);

    finish(&e, first, "first");
    e.wait_until("it says that one went", || {
        e.logged("last", ": after; 1 waiting job(s) go before this one\n")
    });
    let id = e.waiter("last")["id"].as_str().unwrap().to_owned();
    let hint = format!("gatr: `gatr status` shows the queue; `gatr priority {id} LEVEL` ");
    assert_eq!(e.log("last").matches(&hint).count(), 1, "{}", e.log("last"));
    assert!(!e.logged("first", "gatr priority"), "it never waited");

    // As the hint says.
    assert_eq!(e.run_gatr("priority", &["priority", &id, "high"]), 0);
    e.wait_until("it is next now", || {
        e.logged("last", "running; no waiting job goes before this one\n")
    });
    assert_eq!(e.log("last").matches("gatr priority").count(), 1);
    for (idx, name) in [(next, "next"), (last, "last"), (after, "after")] {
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
