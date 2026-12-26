//! Priorities, the turns of the sessions in a lane, and what a measurement
//! waits for.

use super::*;

/// An hour, which raises a waiter by one priority, in nanoseconds.
const HOUR: u64 = 60 * 60 * 1_000_000_000;

fn now_nanos() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(since.as_nanos()).unwrap()
}

impl Env {
    /// [`bg_gate`](Self::bg_gate) as `session`.
    pub fn bg_session(&self, session: &str, args: &[&str], gate: &str) -> usize {
        let mut cmd = self.gatr_helper(args, "gate", gate);
        cmd.env("GATR_SESSION", session);
        self.spawn(gate, cmd)
    }

    /// A large job named `name` of `session` and `priority`, which must have to
    /// wait: returns once it does.
    fn queued_job(&self, session: &str, priority: &str, name: &str) -> usize {
        let args = ["job", "--size", "large", "--priority", priority];
        let args = [&args[..], &["--what", name, "--"]].concat();
        let idx = self.bg_session(session, &args, name);
        self.wait_until("the job waits", || self.logged(name, "waiting: "));
        idx
    }

    /// The one large job that may run, as `session`.
    fn running_job(&self, session: &str, name: &str) -> usize {
        assert_eq!(self.limit("large", &["1"]), "1");
        let args = ["job", "--size", "large", "--what", name, "--"];
        let idx = self.bg_session(session, &args, name);
        self.wait_until("the first job runs", || self.started(name));
        idx
    }

    /// End `running`, and check that of the others in `waiting` the first
    /// starts next.
    fn next_is(&self, running: (usize, &str), waiting: &[&str]) {
        self.release(running.1);
        assert_eq!(self.wait(running.0), 0, "{}", self.log(running.1));
        self.wait_until("one of the others starts", || {
            waiting.iter().any(|name| self.started(name))
        });
        let started: Vec<_> = waiting.iter().filter(|name| self.started(name)).collect();
        assert_eq!(started, [&waiting[0]], "after {}", running.1);
    }

    /// Run the jobs of `line` to their end, the first of which runs, checking
    /// that they start in that order, one at a time.
    fn run_in_order(&self, line: &[(usize, &str)]) {
        let names: Vec<_> = line.iter().map(|(_, name)| *name).collect();
        for (i, running) in line.iter().enumerate() {
            if i + 1 < line.len() {
                self.next_is(*running, &names[i + 1..]);
            } else {
                self.release(running.1);
                assert_eq!(self.wait(running.0), 0, "{}", self.log(running.1));
            }
        }
    }

    /// What `status --json` lists for the waiter doing `what`.
    pub fn waiter(&self, what: &str) -> Value {
        let json = self.status_json();
        let queue = json["queue"].as_array().unwrap();
        let found = queue.iter().find(|w| w["record"]["what"] == what);
        found
            .unwrap_or_else(|| panic!("nobody queued doing {what}: {json:#}"))
            .clone()
    }

    /// The path and the content of the ticket of the waiter doing `what`.
    fn ticket(&self, what: &str) -> (PathBuf, Value) {
        let waiter = self.waiter(what);
        let (id, kind) = (&waiter["id"], &waiter["kind"]);
        let name = format!("{}.{}.json", id.as_str().unwrap(), kind.as_str().unwrap());
        let path = self.state.join("queue").join(name);
        let record = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        (path, record)
    }

    /// Change the ticket of the waiter doing `what` with `change`, under the
    /// mutex that `gatr` takes for it.
    pub fn change_ticket(&self, what: &str, change: impl FnOnce(&mut Value)) {
        let mutex = lock_file(&self.state.join("budget.lock"));
        mutex.lock().unwrap();
        let (path, mut record) = self.ticket(what);
        change(&mut record);
        let tmp = path.with_extension("rewritten");
        fs::write(&tmp, serde_json::to_vec(&record).unwrap()).unwrap();
        fs::rename(&tmp, &path).unwrap();
        mutex.unlock().unwrap();
    }

    /// The ticket of a waiter of gatr 0.2.0 doing `old`, of the kind of the one
    /// doing `like`, of a session of its own and arriving now. It counts until
    /// the lock returned is dropped.
    fn waiter_of_0_2_0(&self, like: &str) -> File {
        let (path, mut record) = self.ticket(like);
        let kind = self.waiter(like)["kind"].as_str().unwrap().to_owned();
        record["id"] = "old".into();
        record["what"] = "old".into();
        record["session"] = "old".into();
        record["arrived"] = now_nanos().into();
        let lock = lock_file(&path.with_file_name(format!("old.{kind}.lock")));
        lock.lock().unwrap();
        lock.set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        // Written aside, so that no look sees it with a priority.
        let aside = self.m.join("old.json");
        fs::write(&aside, serde_json::to_vec(&record).unwrap()).unwrap();
        super::sizes::as_0_2_0_wrote_it(&aside, 1);
        fs::rename(&aside, path.with_file_name(format!("old.{kind}.json"))).unwrap();
        lock
    }

    /// `gatr priority ID LEVEL` for the waiter doing `what`, as `session`.
    fn set_priority(&self, session: &str, what: &str, level: &str) {
        let id = self.waiter(what)["id"].clone();
        let mut cmd = self.gatr();
        cmd.args(["priority", id.as_str().unwrap(), level])
            .env("GATR_SESSION", session);
        assert_eq!(self.run("priority", cmd), 0, "{}", self.log("priority"));
    }
}

/// The names in the queue of `status --json`, in its order.
fn order(e: &Env) -> Vec<String> {
    e.queue_seen().into_iter().map(|(what, _)| what).collect()
}

#[test]
fn a_lane_is_served_by_priority() {
    let e = Env::new();
    let first = e.running_job("s0", "first");
    let low = e.queued_job("s1", "low", "low");
    let normal = e.queued_job("s2", "normal", "normal");
    let high = e.queued_job("s3", "high", "high");
    assert_eq!(order(&e), ["high", "normal", "low"]);
    assert_eq!(e.waiter("low")["priority"], "low");
    assert_eq!(queue_row(&e.status(), "high").priority, "high");
    e.next_is((first, "first"), &["high", "normal", "low"]);
    assert_eq!(e.status_json()["jobs"][0]["priority"], "high");
    e.run_in_order(&[(high, "high"), (normal, "normal"), (low, "low")]);
}

#[test]
fn measurements_go_by_priority() {
    let e = Env::new();
    let id = e.acquire(&["--priority", "low"]);
    assert_eq!(e.perf_json().unwrap()["priority"], "low");
    let mut line = Vec::new();
    for level in ["low", "normal", "high"] {
        let args = ["perf", "--priority", level, "--what", level, "--"];
        line.insert(0, (e.bg_gate(&args, level), level));
        e.wait_until("it waits", || e.logged(level, "waiting: "));
    }
    assert_eq!(order(&e), ["high", "normal", "low"]);
    assert_eq!(e.run_gatr("release", &["perf-release", &id]), 0);
    e.wait_until("the first one runs", || {
        line.iter().any(|(_, name)| e.started(name))
    });
    assert!(e.started("high"), "a lower one ran first");
    e.run_in_order(&line);
}

#[test]
fn sessions_take_turns_where_a_lane_has_one_slot() {
    let e = Env::new();
    let a1 = e.running_job("a", "a1");
    let a2 = e.queued_job("a", "normal", "a2");
    let a3 = e.queued_job("a", "normal", "a3");
    let b1 = e.queued_job("b", "normal", "b1");
    let b2 = e.queued_job("b", "normal", "b2");
    e.run_in_order(&[(a1, "a1"), (b1, "b1"), (a2, "a2"), (b2, "b2"), (a3, "a3")]);
}

#[test]
fn a_job_that_waited_for_hours_goes_before_a_later_urgent_one() {
    let e = Env::new();
    let first = e.running_job("s0", "first");
    let urgent = e.queued_job("s1", "high", "urgent");
    let low = e.queued_job("s2", "low", "low");
    assert_eq!(order(&e), ["urgent", "low"]);
    // One hour takes it to normal, the second to high.
    e.change_ticket("low", |t| t["arrived"] = (now_nanos() - 2 * HOUR).into());
    assert_eq!(order(&e), ["low", "urgent"]);
    e.run_in_order(&[(first, "first"), (low, "low"), (urgent, "urgent")]);
}

/// Of the jobs waiting, a measurement lets those go first that rank before it,
/// and takes the lock while the others still wait.
#[test]
fn a_measurement_lets_only_the_jobs_before_it_go_first() {
    let e = Env::new();
    let first = e.running_job("s0", "first");
    let low = e.queued_job("s1", "low", "low");
    let normal = e.queued_job("s2", "normal", "normal");
    let m = e.bg_gate(&["perf", "--what", "m", "--"], "m");
    e.wait_until("the measurement lets one job go first", || {
        e.logged("m", "1 queued job(s) go first") && e.logged("m", ": normal\n")
    });
    let later = e.queued_job("s3", "normal", "later");
    let high = e.queued_job("s4", "high", "high");
    e.wait_until("it lets the urgent one go first too", || {
        e.logged("m", "2 queued job(s) go first") && e.logged("m", ": high\n")
    });
    assert_eq!(order(&e), ["high", "normal", "m", "later", "low"]);
    e.next_is((first, "first"), &["high", "normal", "later", "low"]);
    e.stays_false("it took the lock before the jobs that go first", || {
        e.perf_json().is_some()
    });
    e.next_is((high, "high"), &["normal", "later", "low"]);
    e.wait_until("the measurement drains the last of them", || {
        e.logged("m", "waiting for 1 running job(s)")
    });
    e.release("normal");
    assert_eq!(e.wait(normal), 0, "{}", e.log("normal"));
    e.wait_until("the measurement runs", || e.started("m"));
    e.stays_false("a job ran beside it", || {
        e.started("later") || e.started("low")
    });
    for never in [": later\n", ": low\n"] {
        assert!(!e.logged("m", never), "it waited: {}", e.log("m"));
    }
    e.next_is((m, "m"), &["later", "low"]);
    e.run_in_order(&[(later, "later"), (low, "low")]);
}

/// The older jobs of a session go before a measurement only until the session
/// is served: from then on they have waited for less long than it.
#[test]
fn a_session_served_since_a_measurement_came_holds_it_back_no_longer() {
    let e = Env::new();
    let first = e.running_job("s0", "first");
    let a1 = e.queued_job("a", "normal", "a1");
    let a2 = e.queued_job("a", "normal", "a2");
    let m = e.bg_gate(&["perf", "--what", "m", "--"], "m");
    e.wait_until("the measurement lets both jobs go first", || {
        e.logged("m", "2 queued job(s) go first")
    });
    assert_eq!(order(&e), ["a1", "a2", "m"]);
    e.next_is((first, "first"), &["a1", "a2"]);
    e.wait_until("it takes the lock with the second still waiting", || {
        e.logged("m", "waiting for 1 running job(s)")
    });
    assert_eq!(order(&e), ["a2"]);
    e.next_is((a1, "a1"), &["m", "a2"]);
    e.run_in_order(&[(m, "m"), (a2, "a2")]);
}

#[test]
fn gatr_priority_moves_a_waiting_job() {
    let e = Env::new();
    let first = e.running_job("s0", "first");
    let b = e.queued_job("s1", "normal", "b");
    let c = e.queued_job("s2", "normal", "c");
    assert_eq!(order(&e), ["b", "c"]);

    // By its own session, which is not worth a note; then by another.
    e.set_priority("s2", "c", "low");
    assert!(e.logged("priority", "is now low (it was normal)"));
    let c_now = e.waiter("c");
    assert_eq!(c_now["priority"], "low", "{c_now:#}");
    assert_eq!(c_now["record"]["priority_set_by"], Value::Null);
    e.set_priority("lead", "c", "high");
    let c_now = e.waiter("c");
    assert_eq!(c_now["priority"], "high", "{c_now:#}");
    assert_eq!(c_now["record"]["priority_set_by"]["session"], "lead");
    let status = e.status();
    assert_eq!(queue_row(&status, "c").priority, "high", "{status}");
    assert!(status.contains("  [priority set by "), "{status}");
    assert!(status.contains(", session lead, in "), "{status}");
    assert_eq!(order(&e), ["c", "b"]);
    e.set_priority("s1", "c", "high");
    assert!(e.logged("priority", "is high already"));

    // It is taken along into the entry.
    e.next_is((first, "first"), &["c", "b"]);
    let entry = e.status_json()["jobs"][0].clone();
    assert_eq!(entry["priority"], "high", "{entry:#}");
    assert_eq!(entry["record"]["priority_set_by"]["session"], "lead");
    e.run_in_order(&[(c, "c"), (b, "b")]);
}

#[test]
fn gatr_priority_moves_a_waiting_measurement() {
    let e = Env::new();
    let first = e.running_job("s0", "first");
    let b = e.queued_job("s1", "normal", "b");
    let m = e.bg_gate(&["perf", "--what", "m", "--"], "m");
    e.wait_until("it lets the job go first", || {
        e.logged("m", "1 queued job(s) go first")
    });
    e.set_priority("lead", "m", "high");
    e.wait_until("it takes the lock with the job still waiting", || {
        e.logged("m", "waiting for 1 running job(s)")
    });
    let record = e.perf_json().unwrap();
    assert_eq!(record["priority"], "high", "{record:#}");
    assert_eq!(record["priority_set_by"]["session"], "lead");
    e.next_is((first, "first"), &["m", "b"]);
    let id = record["id"].as_str().unwrap();
    let refused = e.run_gatr("late", &["priority", id, "low"]);
    assert_eq!(refused, i32::from(exit::USAGE));
    assert!(e.logged("late", "has started already"), "{}", e.log("late"));
    e.run_in_order(&[(m, "m"), (b, "b")]);
}

#[test]
fn gatr_priority_refuses_what_does_not_wait() {
    let e = Env::new();
    let first = e.running_job("s0", "first");
    let nested = e.queued_job("s1", "normal", "nested");
    let refused = |id: &str, why: &str| {
        let status = e.run_gatr("p", &["priority", id, "high"]);
        assert_eq!(status, i32::from(exit::USAGE), "{}", e.log("p"));
        assert!(e.logged("p", why), "{}", e.log("p"));
    };
    refused("nobody", "no job or measurement \"nobody\" waits");
    refused("", "no job or measurement \"\" waits");
    refused("../jobs/x", "no job or measurement \"../jobs/x\" waits");
    let running = e.status_json()["jobs"][0]["id"].clone();
    refused(running.as_str().unwrap(), "has started already");
    e.change_ticket("nested", |t| t["nested_in"] = "outer".into());
    let (path, before) = e.ticket("nested");
    refused(before["id"].as_str().unwrap(), "is part of job outer");
    let after: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(before, after, "a refused change was made");
    e.run_in_order(&[(first, "first"), (nested, "nested")]);
}

#[test]
fn the_priority_of_a_measurement_inside_another_is_ignored_aloud() {
    let e = Env::new();
    let gatr = env!("CARGO_BIN_EXE_gatr");
    let args = ["perf", "--", gatr, "perf", "--priority", "high", "--"];
    assert_eq!(e.run("p", e.gatr_helper(&args, "count", "p")), 0);
    let said = "ignoring --priority high: this is part of measurement ";
    assert!(e.logged("p", said), "{}", e.log("p"));
}

#[test]
fn the_priority_of_a_job_inside_another_is_ignored_aloud() {
    let e = Env::new();
    let inner = [env!("CARGO_BIN_EXE_gatr"), "job", "--priority", "high"];
    for (name, more, said) in [
        ("one", &["--"][..], "ignoring --priority high: this is"),
        (
            "both",
            &["--size", "large", "--"],
            "ignoring --size large --priority high: this is",
        ),
    ] {
        let args = [&["job", "--size", "small", "--"][..], &inner, more].concat();
        assert_eq!(e.run(name, e.gatr_helper(&args, "count", name)), 0);
        assert!(e.logged(name, said), "{}", e.log(name));
    }
}

/// `--drain` bounds only the wait for the running jobs, so 0 minutes of it are
/// used up by neither a measurement that holds the lock nor a job that goes
/// first and cannot start yet.
#[test]
fn the_drain_counts_from_when_no_queued_job_goes_first() {
    let e = Env::new();
    let id = e.acquire(&[]);
    let p = e.bg_gate(&["perf", "--drain", "0", "--"], "p");
    e.wait_until("it waits for the lock", || {
        e.logged("p", "waiting: perf lock held")
    });
    e.stays_false("it gave up", || e.logged("p", "giving up"));
    assert_eq!(e.run_gatr("release", &["perf-release", &id]), 0);
    e.wait_until("it runs after the hold", || e.started("p"));
    e.release("p");
    assert_eq!(e.wait(p), 0, "{}", e.log("p"));

    let a = e.running_job("s0", "a");
    let b = e.queued_job("s1", "normal", "b");
    let q = e.bg_gate(&["perf", "--drain", "0", "--"], "q");
    e.wait_until("it lets the job go first", || {
        e.logged("q", "1 queued job(s) go first")
    });
    e.stays_false("it gave up in the queue", || e.logged("q", "giving up"));
    e.next_is((a, "a"), &["b"]);
    assert_eq!(e.wait(q), i32::from(exit::DRAIN), "{}", e.log("q"));
    assert!(!e.started("q"), "the measurement ran");
    assert!(
        e.logged("q", "did not drain by") && e.logged("q", ": b\n"),
        "it does not name the job it gave up on: {}",
        e.log("q")
    );
    assert!(e.gate_free(), "the measurement that gave up kept the lock");
    assert!(e.perf_json().is_none(), "it left a record");
    e.run_in_order(&[(b, "b")]);
}

#[test]
fn a_damaged_file_of_services_is_replaced_and_fails_no_job() {
    let e = Env::new();
    let file = e.state.join("last-served.json");
    let a1 = e.running_job("a", "a1");
    let a2 = e.queued_job("a", "normal", "a2");
    let b1 = e.queued_job("b", "normal", "b1");
    assert_eq!(order(&e), ["b1", "a2"]);
    // Nobody was served: by arrival.
    fs::write(&file, "junk").unwrap();
    assert_eq!(order(&e), ["a2", "b1"]);
    assert!(e.logged("status", "last-served.json"));
    e.next_is((a1, "a1"), &["a2", "b1"]);
    assert!(e.logged("a2", "last-served.json"), "{}", e.log("a2"));
    let text = fs::read_to_string(&file).unwrap();
    let served: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(served[0]["session"], "a", "{served:#}");

    // Something in the way of the next one: said by every job, and the last
    // one stays whole.
    fs::create_dir(e.state.join(".last-served.json.tmp")).unwrap();
    e.next_is((a2, "a2"), &["b1"]);
    e.wait_until("the job says it", || {
        e.logged("b1", "cannot write ") && e.logged("b1", "hold a measurement back")
    });
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
    e.run_in_order(&[(b1, "b1")]);
}

/// A job of gatr 0.2.0 waits behind every one that came before it. One of this
/// version that ranks after it goes ahead all the same, or both would wait.
#[test]
fn a_job_does_not_wait_behind_one_of_0_2_0() {
    let e = Env::new();
    assert_eq!(e.limit("medium", &["1"]), "1");
    let medium = |name: &str| {
        let args = ["job", "--size", "medium", "--what", name, "--"];
        e.bg_session("x", &args, name)
    };
    let first = medium("first");
    e.wait_until("the first job runs", || e.started("first"));
    let new = medium("new");
    e.wait_until("the second job waits", || {
        e.logged("new", "waiting: 1 of 1")
    });
    let _old = e.waiter_of_0_2_0("new");
    assert_eq!(e.waiter("old")["priority"], "normal");
    assert_eq!(order(&e), ["old", "new"], "it does not rank first");

    let (path, before) = e.ticket("old");
    for level in ["high", "normal"] {
        let args = ["priority", before["id"].as_str().unwrap(), level];
        assert_eq!(e.run_gatr("p", &args), i32::from(exit::USAGE));
        assert!(e.logged("p", "was queued by gatr 0.2.0"), "{}", e.log("p"));
    }
    let after: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(before, after, "a refused change was made");

    e.run_in_order(&[(first, "first"), (new, "new")]);
}

/// The same for measurements.
#[test]
fn a_measurement_does_not_wait_behind_one_of_0_2_0() {
    let e = Env::new();
    let id = e.acquire(&[]);
    let args = ["perf", "--priority", "low", "--what", "new", "--"];
    let new = e.bg_gate(&args, "new");
    e.wait_until("it waits", || e.logged("new", "waiting: perf lock held"));
    let _old = e.waiter_of_0_2_0("new");
    assert_eq!(order(&e), ["old", "new"], "it does not rank first");
    assert_eq!(e.run_gatr("release", &["perf-release", &id]), 0);
    e.wait_until("the measurement runs", || e.started("new"));
    e.run_in_order(&[(new, "new")]);
}

/// The clock went back under a waiter: here its arrival goes forward instead.
/// Each stands behind another meanwhile, so that it goes on waiting.
#[test]
fn a_waiter_that_arrived_in_the_future_arrives_now() {
    let e = Env::new();
    let arrives_now = |what: &str| {
        let future = now_nanos() + 1000 * HOUR;
        e.change_ticket(what, |t| t["arrived"] = future.into());
        let arrived = || e.ticket(what).1["arrived"].as_u64().unwrap();
        e.wait_until("it arrives now", || arrived() <= now_nanos());
        let since = e.waiter(what)["since"].as_u64().unwrap();
        assert!(since <= now(), "{what} waits since {since}");
    };

    let first = e.running_job("s0", "first");
    let b = e.queued_job("s1", "normal", "b");
    let c = e.queued_job("s2", "normal", "c");
    arrives_now("b");
    let d = e.queued_job("s3", "normal", "d");
    assert_eq!(order(&e), ["c", "b", "d"]);
    e.run_in_order(&[(first, "first"), (c, "c"), (b, "b"), (d, "d")]);

    let first = e.running_job("s4", "second");
    let b = e.queued_job("s5", "normal", "before");
    let m = e.bg_gate(&["perf", "--what", "m", "--"], "m");
    e.wait_until("the measurement waits", || e.logged("m", "go first"));
    arrives_now("m");
    let c = e.queued_job("s6", "normal", "after");
    assert_eq!(order(&e), ["before", "m", "after"]);
    e.next_is((first, "second"), &["before", "m", "after"]);
    e.wait_until("the measurement drains it", || {
        e.logged("m", "waiting for 1 running job(s)")
    });
    e.run_in_order(&[(b, "before"), (m, "m"), (c, "after")]);
}
