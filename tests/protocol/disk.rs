//! The disk that `gatr status` shows, that of the directory it is asked in, the
//! jobs that wait while theirs is busy, and those that say that little space is
//! left. The readings come from a file `disk` in the directory a job runs in, so
//! that no test depends on the disk here.

use super::*;
use sizes::finish;

impl Env {
    /// The `disk` line of `gatr status` and the `disk` of its `--json`, with the
    /// command as `change` leaves it, and what it said to stderr.
    fn disk(&self, change: impl Fn(&mut Command)) -> (String, Value, String) {
        let [text, json] = [&["status"][..], &["status", "--json"]].map(|args| {
            let mut cmd = self.gatr();
            change(cmd.args(args));
            let out = cmd.output().unwrap();
            assert_eq!(code(out.status), 0, "{args:?}");
            (
                String::from_utf8(out.stdout).unwrap(),
                String::from_utf8(out.stderr).unwrap(),
            )
        });
        let line = text.0.lines().find(|line| line.starts_with("disk: "));
        let json: Value = serde_json::from_str(&json.0).unwrap();
        let line = line.expect("a line for the disk").to_owned();
        (line, json["disk"].clone(), text.1)
    }
}

/// What the `disk` line ends in while the limit is off, as it is by default.
const LIMIT_OFF: &str = " (limit off: it holds no job back)";

/// The system here, if it only shows the load of a disk.
const ONLY_SHOWN_ON: Option<&str> = if cfg!(target_os = "macos") {
    Some("macOS")
} else {
    None
};

#[test]
fn status_shows_the_load_and_the_free_space_of_the_disk_and_what_is_not_measured() {
    let e = Env::new();
    let gib = 1_u64 << 30;
    for (set, line, latency_ms, in_flight, space, low) in [
        (
            format!("12.345 4.06 {}", gib * 5 / 2),
            "disk: 12.35 ms a request, 4.1 in flight, 2.5 GiB free",
            Some(12.345),
            Some(4.06),
            Some((gib * 5 / 2, gib * 5 / 2)),
            Some(false),
        ),
        (
            format!("- 0 {}/{}", gib * 5 / 2, gib * 1000),
            "disk: no requests, 2.5 GiB free, which is low",
            None,
            Some(0.0),
            Some((gib * 5 / 2, gib * 1000)),
            Some(true),
        ),
        (
            format!("- 0 {gib}"),
            "disk: no requests, 1.0 GiB free",
            None,
            Some(0.0),
            Some((gib, gib)),
            Some(false),
        ),
        (
            "- 7.5 0".to_owned(),
            "disk: no request finished, 7.5 in flight, 0.0 MiB free",
            None,
            Some(7.5),
            Some((0, 0)),
            Some(false),
        ),
        // As on macOS.
        (
            "12.345 - 0".to_owned(),
            "disk: 12.35 ms a request, 0.0 MiB free",
            Some(12.345),
            None,
            Some((0, 0)),
            Some(false),
        ),
        (
            "- - -".to_owned(),
            "disk: load not measured, free space not known",
            None,
            None,
            None,
            None,
        ),
    ] {
        let (text, json, _) = e.disk(|cmd| {
            cmd.env(DISK, &set);
        });
        assert_eq!(text, format!("{line}{LIMIT_OFF}"));
        // The third finishes nothing in the time between the looks.
        let busy = in_flight.is_some_and(|in_flight| in_flight > 2.0);
        let expected = serde_json::json!({
            "latency_ms": latency_ms,
            "requests_in_flight": in_flight,
            "free_bytes": space.map(|(free_bytes, _)| free_bytes),
            "size_bytes": space.map(|(_, size_bytes)| size_bytes),
            "low": low,
            "busy": busy.then_some("working-directory"),
            "limit": "off",
            "damaged": false,
        });
        assert_eq!(json, expected);
    }
}

/// The real disk here, whatever it is: every figure is in `--json`, the
/// free space is known, macOS gives no requests in flight, and with the limit on
/// the line says there that the load is only shown.
#[test]
fn the_disk_here_is_read_and_a_damaged_test_variable_changes_nothing() {
    let e = Env::new();
    for (set, limit) in [(None, "off"), (Some("junk"), "off"), (None, "on")] {
        assert_eq!(e.limit("disk", &[limit]), limit);
        let (line, json, said) = e.disk(|cmd| {
            match set {
                Some(set) => cmd.env(DISK, set),
                None => cmd.env_remove(DISK),
            };
        });
        let bytes = |figure| json[figure].as_u64().unwrap();
        // Little space may be left here.
        let unit = if bytes("free_bytes") < 1 << 30 {
            "MiB"
        } else {
            "GiB"
        };
        let low = if json["low"].as_bool().unwrap() {
            ", which is low"
        } else {
            ""
        };
        let measured = !line.contains("load not measured");
        let holds = match (limit, ONLY_SHOWN_ON) {
            ("off", _) => LIMIT_OFF.to_owned(),
            (_, Some(system)) if measured => {
                format!(" (only shown: on {system} it holds no job back yet)")
            }
            _ => String::new(),
        };
        let end = format!(" {unit} free{low}{holds}");
        assert!(line.ends_with(&end), "{line}");
        assert!(bytes("free_bytes") > 0, "{json:#}");
        assert!(bytes("size_bytes") >= bytes("free_bytes"), "{json:#}");
        for figure in ["latency_ms", "requests_in_flight"] {
            let figure = json.get(figure).expect("each figure, measured or not");
            assert!(figure.is_null() || figure.as_f64().unwrap() >= 0.0);
            assert!(figure.is_null() || measured, "{json:#}");
        }
        let in_flight = !json["requests_in_flight"].is_null();
        assert_eq!(in_flight, measured && !cfg!(target_os = "macos"), "{line}");
        let ignored = "gatr: ignoring GATR_TEST_DISK=junk: not a reading of a disk\n";
        assert_eq!(said, if set.is_some() { ignored } else { "" });
    }
}

#[cfg(target_os = "linux")]
#[test]
fn where_there_is_no_disk_status_says_so_and_does_not_fail() {
    let e = Env::new();
    let (line, json, said) = e.disk(|cmd| {
        cmd.env_remove(DISK)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("TMPDIR")
            .current_dir("/proc");
    });
    let expected = format!("disk: load not measured, free space not known{LIMIT_OFF}");
    assert_eq!(line, expected);
    let unknown = serde_json::json!({
        "latency_ms": null,
        "requests_in_flight": null,
        "free_bytes": null,
        "size_bytes": null,
        "low": null,
        "busy": null,
        "limit": "off",
        "damaged": false,
    });
    assert_eq!(json, unknown);
    assert_eq!(said, "");
}

/// The variables that name a directory whose disk counts too.
const DIRECTORY_VARS: &[&str] = if cfg!(windows) {
    &["CARGO_TARGET_DIR", "TMPDIR", "TMP", "TEMP"]
} else {
    &["CARGO_TARGET_DIR", "TMPDIR"]
};

/// The longest a job is held and how far apart jobs start on a busy disk, for
/// `gatr`, in seconds.
const HOLD_TIMES: &str = "GATR_TEST_DISK_HOLD";

const BUSY: &str = "20 8 -";
const FREE: &str = "0.1 0 -";

/// What a job says that is held.
const HELD: &str = "waiting: the disk of ";

impl Env {
    /// Give `directory` a disk with `load`, or with one that is not measured.
    fn set_disk(&self, directory: &Path, load: Option<&str>) {
        fs::create_dir_all(directory).unwrap();
        let file = directory.join("disk");
        let Some(load) = load else {
            fs::remove_file(file).unwrap();
            return;
        };
        let tmp = directory.join("disk.tmp");
        fs::write(&tmp, load).unwrap();
        fs::rename(tmp, file).unwrap();
    }

    /// The directory whose disk the jobs here work on.
    fn work(&self) -> PathBuf {
        self.home.join("work")
    }

    /// `cmd` as run in [`work`](Self::work), with the disk that has there.
    fn at_work(&self, mut cmd: Command) -> Command {
        cmd.current_dir(self.work()).env(DISK, "@disk");
        // Not those of the machine, which on Windows has the last two set.
        for variable in ["CARGO_TARGET_DIR", "TMPDIR", "TMP", "TEMP"] {
            cmd.env_remove(variable);
        }
        cmd
    }

    /// `gatr ARGS -- <gate NAME>` at work, in the background.
    fn bg_at_work(&self, args: &[&str], name: &str) -> usize {
        let args = [args, &["--what", name, "--"]].concat();
        self.spawn(name, self.at_work(self.gatr_helper(&args, "gate", name)))
    }

    /// Turn the limit on, and start a large job, whatever the disk is like, that
    /// others run beside.
    fn running_at_work(&self) -> usize {
        assert_eq!(self.limit("disk", &["on"]), "on");
        self.running_with_the_limit_as_it_is()
    }

    /// [`running_at_work`](Self::running_at_work), leaving the limit alone.
    fn running_with_the_limit_as_it_is(&self) -> usize {
        self.set_disk(&self.work(), Some(BUSY));
        assert_eq!(self.limit("medium", &["4"]), "4");
        assert_eq!(self.limit("large", &["4"]), "4");
        let running = self.bg_at_work(&["job", "--size", "large"], "running");
        self.wait_until("a job alone starts at once", || self.started("running"));
        assert!(!self.logged("running", "waiting: "));
        running
    }

    /// Start a job of `size` that is held.
    fn held_at_work(&self, size: &str, name: &str) -> usize {
        let idx = self.bg_at_work(&["job", "--size", size], name);
        self.wait_until("the job is held", || self.logged(name, HELD));
        idx
    }

    /// `gatr status ARGS` at work.
    fn status_at_work(&self, args: &[&str]) -> String {
        let mut cmd = self.at_work(self.gatr());
        let out = cmd.arg("status").args(args).output().unwrap();
        assert_eq!(code(out.status), 0, "{args:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn json_at_work(&self) -> Value {
        serde_json::from_str(&self.status_at_work(&["--json"])).unwrap()
    }
}

#[test]
fn a_large_job_waits_while_the_disk_is_busy_and_starts_once_it_is_free() {
    let e = Env::new();
    let running = e.running_at_work();
    let held = e.held_at_work("large", "held");
    e.stays_false("a job started on a busy disk", || e.started("held"));
    let log = e.log("held");
    assert_eq!(
        log.matches("waiting: ").count(),
        1,
        "it says so once: {log}"
    );
    let says = "waiting: the disk of the working directory is busy (20.00 ms a request, 8.0 in \
                flight); this job waits for it for 5m30s at most; no waiting job goes before \
                this one\n";
    assert!(log.contains(says), "{log}");
    e.set_disk(&e.work(), Some(FREE));
    e.wait_until("it starts once the disk is free", || e.started("held"));
    finish(&e, held, "held");
    finish(&e, running, "running");
}

#[test]
fn what_is_small_nested_or_in_a_measurement_never_waits_for_the_disk() {
    let e = Env::new();
    let running = e.running_at_work();
    let id = e.status_json()["jobs"][0]["id"].clone();
    for (name, args, variable) in [
        ("small", &["job", "--size", "small", "--"][..], None),
        // A process that has left its job.
        (
            "nested",
            &["job", "--size", "large", "--"],
            Some("GATR_JOB_ID"),
        ),
    ] {
        let mut cmd = e.at_work(e.gatr_helper(args, "count", name));
        if let Some(variable) = variable {
            cmd.env(variable, id.as_str().unwrap());
        }
        assert_eq!(e.run(name, cmd), 0, "{}", e.log(name));
        assert!(!e.logged(name, "waiting: "), "{}", e.log(name));
    }
    finish(&e, running, "running");
    let inside = ["perf", "--", env!("CARGO_BIN_EXE_gatr"), "job", "--"];
    let cmd = e.at_work(e.gatr_helper(&inside, "count", "inside"));
    assert_eq!(e.run("inside", cmd), 0, "{}", e.log("inside"));
    assert!(!e.logged("inside", "waiting: "), "{}", e.log("inside"));
}

#[test]
fn a_hold_ends_by_time_on_a_disk_that_stays_busy() {
    let e = Env::new();
    let running = e.running_at_work();
    let args = ["job", "--size", "large", "--what", "held", "--"];
    let mut cmd = e.at_work(e.gatr_helper(&args, "gate", "held"));
    cmd.env(HOLD_TIMES, "3 1");
    let start = Instant::now();
    let held = e.spawn("held", cmd);
    e.wait_until("the job is held", || e.logged("held", HELD));
    e.wait_until("it starts all the same", || e.started("held"));
    let took = start.elapsed();
    assert!(took >= Duration::from_secs(3), "held for only {took:?}");
    finish(&e, held, "held");
    finish(&e, running, "running");
}

#[test]
fn only_one_of_two_held_jobs_starts_when_the_running_one_ends() {
    let e = Env::new();
    let running = e.running_at_work();
    let medium = e.held_at_work("medium", "medium");
    let large = e.held_at_work("large", "large");
    finish(&e, running, "running");
    let started = || ["medium", "large"].map(|name| e.started(name));
    e.wait_until("one of them starts", || started().contains(&true));
    e.stays_false("both started on a busy disk", || started() == [true, true]);
    e.release("medium");
    e.release("large");
    assert_eq!([medium, large].map(|idx| e.wait(idx)), [0, 0]);
}

#[test]
fn a_measurement_behind_a_held_job_goes_on() {
    let e = Env::new();
    let running = e.running_at_work();
    let held = e.held_at_work("medium", "held");
    // Queued after both, the measurement lets them go first. A session's second
    // job would count from the start of its first, so this is of another.
    let args = ["job", "--size", "medium", "--"];
    let mut cmd = e.at_work(e.gatr_helper(&args, "gate", "next"));
    cmd.env("GATR_SESSION", "another");
    let next = e.spawn("next", cmd);
    e.wait_until("the next one waits behind it", || {
        e.logged("next", "waiting: queued behind job ")
    });
    let measurement = e.bg_gate(&["perf", "--"], "measurement");
    e.wait_until("both start for the measurement", || {
        e.started("held") && e.started("next")
    });
    for (idx, name) in [(held, "held"), (next, "next"), (running, "running")] {
        finish(&e, idx, name);
    }
    e.wait_until("the measurement runs", || e.started("measurement"));
    finish(&e, measurement, "measurement");
}

#[test]
fn by_default_a_busy_disk_holds_no_job_back_and_status_says_so() {
    let e = Env::new();
    assert_eq!(e.limit("disk", &[]), "off");
    let running = e.running_with_the_limit_as_it_is();
    let next = e.bg_at_work(&["job", "--size", "large"], "next");
    e.wait_until("the next one starts", || e.started("next"));
    assert!(!e.logged("next", "waiting: "), "{}", e.log("next"));
    let status = e.status_at_work(&[]);
    let line = format!("disk: {BUSY_LOAD}, free space not known{LIMIT_OFF}\n");
    assert!(status.contains(&line), "{status}");
    let json = e.json_at_work();
    assert_eq!(json["disk"]["limit"], "off", "{json:#}");
    assert_eq!(json["disk"]["damaged"], false, "{json:#}");
    // The load is judged all the same.
    assert_eq!(json["disk"]["busy"], "working-directory", "{json:#}");
    for size in ["medium", "large"] {
        assert_eq!(json["new_job"][size]["starts_now"], true, "{json:#}");
    }
    finish(&e, next, "next");
    finish(&e, running, "running");
}

#[test]
fn no_job_waits_for_a_disk_with_the_limit_off() {
    let e = Env::new();
    let running = e.running_at_work();
    let held = e.held_at_work("large", "held");
    assert_eq!(e.limit("disk", &["off"]), "off");
    e.wait_until("the held job starts", || e.started("held"));
    let status = e.status_at_work(&[]);
    let line = format!("disk: {BUSY_LOAD}, free space not known{LIMIT_OFF}\n");
    assert!(status.contains(&line), "{status}");
    let json = e.json_at_work();
    assert_eq!(json["disk"]["limit"], "off", "{json:#}");
    assert_eq!(json["new_job"]["large"]["starts_now"], true, "{json:#}");
    let next = e.bg_at_work(&["job", "--size", "large"], "next");
    e.wait_until("the next one starts", || e.started("next"));
    assert!(!e.logged("next", "waiting: "), "{}", e.log("next"));
    assert_eq!(e.limit("disk", &["on"]), "on");
    assert_eq!(e.limit("disk", &[]), "on");
    e.held_at_work("large", "last");
    for (idx, name) in [(next, "next"), (held, "held"), (running, "running")] {
        finish(&e, idx, name);
    }
}

#[test]
fn the_disk_limit_says_where_it_holds_no_job_back_yet_once_it_is_on() {
    let e = Env::new();
    let says = "a busy disk holds no job back";
    assert_eq!(e.limit("disk", &["off"]), "off");
    assert_eq!(e.limit("disk", &[]), "off");
    assert!(!e.logged("limit", says), "{}", e.log("limit"));
    assert_eq!(e.limit("disk", &["on"]), "on");
    assert_eq!(e.limit("disk", &[]), "on");
    let said = e.log("limit").matches(says).count();
    let holds = cfg!(any(target_os = "linux", windows));
    assert_eq!(said, if holds { 0 } else { 2 });
    if let Some(system) = ONLY_SHOWN_ON {
        let says = format!("on {system} {says} yet");
        assert!(e.logged("limit", &says), "{}", e.log("limit"));
    }
}

#[test]
fn a_damaged_disk_limit_reads_as_on_and_says_so() {
    let e = Env::new();
    e.running_at_work();
    fs::write(e.state.join("disk-limit"), "maybe\n").unwrap();
    assert_eq!(e.limit("disk", &[]), "on");
    let held = e.bg_at_work(&["job", "--size", "large"], "held");
    e.wait_until("the job is held", || e.logged("held", HELD));
    let warning = "unexpected limit file ";
    e.wait_until("the job looks again", || {
        e.json_at_work()["queue"][0]["waits_for"] == "disk"
    });
    assert_eq!(
        e.log("held").matches(warning).count(),
        1,
        "{}",
        e.log("held")
    );
    let status = e.status_at_work(&[]);
    assert!(status.contains(" [DAMAGED: its limit file "), "{status}");
    assert_eq!(e.json_at_work()["disk"]["damaged"], true);
    assert_eq!(e.limit("disk", &["off"]), "off");
    e.wait_until("it starts", || e.started("held"));
    finish(&e, held, "held");
}

#[test]
fn a_busy_disk_holds_a_job_in_low_compute_mode_too() {
    let e = Env::new();
    let running = e.running_at_work();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    let held = e.held_at_work("medium", "held");
    e.set_disk(&e.work(), Some(FREE));
    e.wait_until("it starts", || e.started("held"));
    finish(&e, held, "held");
    finish(&e, running, "running");
}

#[test]
fn low_pressure_starts_a_job_whatever_the_load_of_the_disk() {
    let e = Env::new();
    e.running_at_work();
    e.set_disk(&e.work(), Some("20 8 - some=50"));
    let held = e.held_at_work("large", "held");
    e.set_disk(&e.work(), Some("20 8 - some=3"));
    e.wait_until("it starts", || e.started("held"));
    finish(&e, held, "held");
}

/// Its earlier looks still count, until they are too old.
#[test]
fn a_held_job_whose_disk_vanishes_starts_once_its_last_looks_are_old() {
    let e = Env::new();
    e.running_at_work();
    let held = e.held_at_work("large", "held");
    e.set_disk(&e.work(), None);
    e.stays_false("it forgot its looks", || e.started("held"));
    e.wait_until("it starts", || e.started("held"));
    finish(&e, held, "held");
    let next = e.bg_at_work(&["job", "--size", "large"], "next");
    e.wait_until("one without any look starts", || e.started("next"));
    assert!(!e.logged("next", "waiting: "), "{}", e.log("next"));
    finish(&e, next, "next");
}

#[test]
fn a_job_waits_for_the_disks_of_the_directories_it_builds_in_too() {
    let e = Env::new();
    e.running_at_work();
    e.set_disk(&e.work(), Some(FREE));
    let elsewhere = e.home.join("elsewhere");
    for &variable in DIRECTORY_VARS {
        e.set_disk(&elsewhere, Some(BUSY));
        let args = ["job", "--size", "large", "--"];
        let mut cmd = e.at_work(e.gatr_helper(&args, "gate", variable));
        // Not made yet, so its disk is that of what is above it.
        cmd.env(variable, elsewhere.join("not/made"));
        let held = e.spawn(variable, cmd);
        e.wait_until("the job is held", || e.logged(variable, HELD));
        assert!(!e.started(variable));
        let named = format!("waiting: the disk of {variable} is busy (");
        assert!(e.logged(variable, &named), "{}", e.log(variable));
        let mut cmd = e.at_work(e.gatr());
        cmd.arg("status").env(variable, &elsewhere);
        let status = String::from_utf8(cmd.output().unwrap().stdout).unwrap();
        // Its own disk is idle, and the answer says which one is not.
        assert!(status.contains("\ndisk: 0.10 ms a request, "), "{status}");
        let answer = format!("medium: no, the disk of {variable} is busy: ");
        assert!(status.contains(&answer), "{status}");
        e.set_disk(&elsewhere, Some(FREE));
        e.wait_until("it starts", || e.started(variable));
        finish(&e, held, variable);
    }
}

#[test]
fn status_says_who_waits_for_the_disk_and_what_a_new_job_would_do() {
    let e = Env::new();
    assert_eq!(e.limit("disk", &["on"]), "on");
    e.set_disk(&e.work(), Some(BUSY));
    // The same disk, with nobody beside.
    let alone = e.json_at_work()["new_job"].clone();
    assert_eq!(alone["large"]["starts_now"], true, "{alone:#}");
    let running = e.running_at_work();
    let json = e.json_at_work();
    for (kind, waits_for) in [
        ("small", Value::Null),
        ("medium", "disk".into()),
        ("large", "disk".into()),
        ("gpu", Value::Null),
    ] {
        let new_job = &json["new_job"][kind];
        assert_eq!(new_job["starts_now"], waits_for.is_null(), "{json:#}");
        assert_eq!(new_job["waits_for"], waits_for, "{json:#}");
        assert_eq!(new_job["waiting_on"], Value::Null, "{json:#}");
        assert_eq!(new_job["jobs_ahead"], 0, "{json:#}");
    }
    let text = e.status_at_work(&[]);
    let answer = "\n  large:  no, the disk of the working directory is busy: it waits for that for \
                  5m30s at most\n";
    assert!(text.contains(answer), "{text}");

    // As a new job does.
    let held = e.held_at_work("large", "held");
    let since = now();
    let (json, text) = (e.json_at_work(), e.status_at_work(&[]));
    let waiter = &json["queue"][0];
    assert_eq!(waiter["waits_for"], "disk", "{json:#}");
    let until = waiter["held_until"].as_u64().unwrap();
    assert!(
        (since + 230..=since + 331).contains(&until),
        "{until}, {since}"
    );
    let waits_for = queue_row(&text, "held").waits_for.to_owned();
    assert!(waits_for.starts_with("its disk, 5m"), "{text}");
    assert!(waits_for.ends_with("s at most"), "{text}");
    // It goes by what the job said, not by the disk that `status` is asked on.
    let idle = e.home.join("idle");
    e.set_disk(&idle, Some(FREE));
    let mut cmd = e.at_work(e.gatr());
    let out = cmd.args(["status", "--json"]).current_dir(&idle).output();
    let elsewhere: Value = serde_json::from_slice(&out.unwrap().stdout).unwrap();
    assert_eq!(elsewhere["disk"]["busy"], Value::Null, "{elsewhere:#}");
    assert_eq!(elsewhere["queue"][0]["waits_for"], "disk", "{elsewhere:#}");
    assert_eq!(elsewhere["new_job"]["medium"]["starts_now"], true);
    // The next of its lane waits behind it, and says so.
    assert_eq!(json["new_job"]["large"]["waits_for"], "jobs", "{json:#}");
    assert_eq!(json["new_job"]["large"]["jobs_ahead"], 1, "{json:#}");
    assert_eq!(json["new_job"]["medium"]["waits_for"], "disk", "{json:#}");

    // A place that is gone counts before the disk.
    assert_eq!(e.limit("large", &["1"]), "1");
    let waiter = &e.json_at_work()["queue"][0];
    assert_eq!(waiter["waits_for"], "place", "{waiter:#}");
    assert_eq!(waiter["held_until"], Value::Null, "{waiter:#}");
    finish(&e, running, "running");
    e.wait_until("it starts with nobody beside", || e.started("held"));
    finish(&e, held, "held");
}

#[test]
fn a_job_waits_for_a_disk_that_finishes_nothing() {
    let e = Env::new();
    e.running_at_work();
    e.set_disk(&e.work(), Some("- 50 -"));
    let held = e.held_at_work("medium", "held");
    let says = " is busy (at least 100.00 ms a request, 50.0 in flight); ";
    assert!(e.logged("held", says), "{}", e.log("held"));
    e.set_disk(&e.work(), Some(FREE));
    e.wait_until("it starts", || e.started("held"));
    finish(&e, held, "held");
}

/// The time that the second and the third wait behind the first is theirs too.
#[test]
fn a_lane_stands_for_one_hold_and_then_starts_its_jobs_apart() {
    const LONGEST: u64 = 10;
    const APART: u64 = 2;
    let e = Env::new();
    e.running_at_work();
    let names = ["first", "second", "third"];
    for name in names {
        let args = ["job", "--size", "medium", "--what", name, "--"];
        let mut cmd = e.at_work(e.gatr_helper(&args, "gate", name));
        cmd.env(HOLD_TIMES, format!("{LONGEST} {APART}"));
        e.spawn(name, cmd);
        e.wait_until("it waits", || e.logged(name, "waiting: "));
    }
    e.wait_until("all of them start", || {
        names.iter().all(|name| e.started(name))
    });
    let [first, second, third] = names.map(|name| {
        let entry = fs::read_to_string(e.job_json(name)).unwrap();
        let entry: Value = serde_json::from_str(&entry).unwrap();
        let at = |field: &str| entry[field].as_u64().unwrap();
        (at("started"), at("admitted"))
    });
    let held = first.1 - first.0;
    assert!(held >= LONGEST - 1, "the first was held for only {held} s");
    let apart = [second.1 - first.1, third.1 - second.1];
    assert!(apart.iter().all(|secs| *secs >= APART), "{apart:?} s apart");
    let lane = third.1 - first.1;
    assert!(lane < LONGEST, "the third started {lane} s after the first");
}

/// The measurement lets `first` go before it. `later` came after it, but goes
/// before `first`, whose session was served lately.
#[test]
fn a_job_ahead_of_one_that_a_measurement_waits_for_does_not_wait_for_the_disk() {
    let e = Env::new();
    let running = e.running_at_work();
    assert_eq!(e.limit("medium", &["1"]), "1");
    e.set_disk(&e.work(), Some(FREE));
    let of = |session: &str, name: &str| {
        let args = ["job", "--size", "medium", "--what", name, "--"];
        let mut cmd = e.at_work(e.gatr_helper(&args, "gate", name));
        cmd.env("GATR_SESSION", session);
        e.spawn(name, cmd)
    };
    let place = of("served", "place");
    e.wait_until("the lane is full", || e.started("place"));
    e.set_disk(&e.work(), Some(BUSY));
    let first = of("served", "first");
    e.wait_until("the first waits", || e.logged("first", "waiting: "));
    let measurement = e.bg_gate(&["perf", "--"], "measurement");
    e.wait_until("the measurement lets it go first", || {
        e.logged("measurement", "waiting: 1 queued job(s) go first")
    });
    let later = of("other", "later");
    e.wait_until("the later one waits", || e.logged("later", "waiting: "));
    finish(&e, place, "place");
    e.wait_until("the later one starts", || e.started("later"));
    assert!(!e.logged("later", HELD), "{}", e.log("later"));
    finish(&e, later, "later");
    e.wait_until("the first one starts", || e.started("first"));
    assert!(!e.logged("first", HELD), "{}", e.log("first"));
    finish(&e, first, "first");
    finish(&e, running, "running");
    e.wait_until("the measurement runs", || e.started("measurement"));
    finish(&e, measurement, "measurement");
}

/// Each looks at its disk in turn, long before its next poll.
#[test]
fn jobs_that_arrive_together_on_a_free_disk_do_not_wait_a_poll_for_each_other() {
    let e = Env::new();
    e.running_at_work();
    e.set_disk(&e.work(), Some(FREE));
    let names = ["a", "b", "c", "d"];
    for name in names {
        let args = ["job", "--size", "medium", "--what", name, "--"];
        let mut cmd = e.at_work(e.gatr_helper(&args, "gate", name));
        // Far longer than their looks take together.
        cmd.env("GATR_POLL", "20");
        e.spawn(name, cmd);
    }
    e.wait_until("all of them start", || {
        names.iter().all(|name| e.started(name))
    });
    for name in names {
        assert!(!e.logged(name, "waiting: "), "{}", e.log(name));
    }
}

/// What a job says that starts with little space left.
const LOW: &str = "gatr: low disk space: ";

/// 3 GiB left of 1000.
const LOW_SPACE: &str = "- - 3221225472/1073741824000";

#[test]
fn a_medium_or_large_job_says_once_that_little_space_is_left_and_runs() {
    let e = Env::new();
    let says = |directory| {
        format!(
            "{LOW}3.0 GiB left for {directory}; \
             delete build output and temporary files that you no longer need\n"
        )
    };
    let elsewhere = e.home.join("elsewhere");
    e.set_disk(&elsewhere, Some(LOW_SPACE));
    let named = DIRECTORY_VARS.iter().copied().map(Some);
    for variable in std::iter::once(None).chain(named) {
        let here = if variable.is_none() { LOW_SPACE } else { FREE };
        e.set_disk(&e.work(), Some(here));
        for size in ["medium", "large"] {
            let mut cmd = e.at_work(e.gatr_helper(&["job", "--size", size, "--"], "count", "job"));
            if let Some(variable) = variable {
                cmd.env(variable, elsewhere.join("not/made"));
            }
            assert_eq!(e.run("job", cmd), 0, "{}", e.log("job"));
            let log = e.log("job");
            assert!(
                log.contains(&says(variable.unwrap_or("the working directory"))),
                "{log}"
            );
            assert_eq!(log.matches(LOW).count(), 1, "{log}");
        }
    }
}

#[test]
fn nothing_is_said_of_space_that_is_enough_or_not_known_nor_by_other_work() {
    let e = Env::new();
    e.set_disk(&e.work(), Some(LOW_SPACE));
    let outer = e.bg_at_work(&["job", "--size", "small"], "outer");
    e.wait_until("the outer job starts", || e.started("outer"));
    let id = e.status_json()["jobs"][0]["id"].clone();
    let large = &["job", "--size", "large", "--"][..];
    let enough = "- - 1072668082176/1073741824000";
    for (name, args, space, parent) in [
        (
            "small",
            &["job", "--size", "small", "--"][..],
            LOW_SPACE,
            None,
        ),
        // A process that has left its job.
        ("nested", large, LOW_SPACE, id.as_str()),
        ("enough", large, enough, None),
        ("unknown", large, "- - -", None),
    ] {
        e.set_disk(&e.work(), Some(space));
        let mut cmd = e.at_work(e.gatr_helper(args, "count", name));
        if let Some(parent) = parent {
            cmd.env("GATR_JOB_ID", parent);
        }
        assert_eq!(e.run(name, cmd), 0, "{}", e.log(name));
        assert!(!e.logged(name, LOW), "{}", e.log(name));
    }
    finish(&e, outer, "outer");
    e.set_disk(&e.work(), Some(LOW_SPACE));
    let inside = ["perf", "--", env!("CARGO_BIN_EXE_gatr"), "job", "--"];
    let cmd = e.at_work(e.gatr_helper(&inside, "count", "inside"));
    assert_eq!(e.run("inside", cmd), 0, "{}", e.log("inside"));
    assert!(!e.logged("inside", LOW), "{}", e.log("inside"));
}

#[test]
fn a_job_that_waited_goes_by_the_space_that_is_left_when_it_starts() {
    let e = Env::new();
    let running = e.running_at_work();
    let held = e.held_at_work("large", "held");
    e.set_disk(&e.work(), Some("0.1 0 3221225472/1073741824000"));
    e.wait_until("it starts", || e.started("held"));
    let log = e.log("held");
    let [waited, said] = [HELD, LOW].map(|line| log.find(line));
    assert!(waited.is_some() && waited < said, "{log}");
    finish(&e, held, "held");
    finish(&e, running, "running");
}

/// How a measurement's lines about its disks start.
const AT_START: &str = "gatr: disk at the start: ";
const AT_END: &str = "gatr: disk at the end: ";

/// The figures of [`BUSY`] and [`FREE`], and what is said of a busy disk.
const BUSY_LOAD: &str = "20.00 ms a request, 8.0 in flight";
const FREE_LOAD: &str = "0.10 ms a request, 0.0 in flight";
const SPOILS: &str = " is busy, so the numbers may suffer";

impl Env {
    /// Start a measurement at work, and wait until its command runs.
    fn measuring_at_work(&self) -> usize {
        let idx = self.bg_at_work(&["perf"], "measured");
        self.wait_until("the measurement runs", || self.started("measured"));
        idx
    }

    /// The lines of `name` about its disks.
    fn disk_lines(&self, name: &str) -> Vec<String> {
        let log = self.log(name);
        let lines = log.lines().filter(|line| line.contains("disk at the "));
        lines.map(str::to_owned).collect()
    }
}

#[test]
fn a_measurement_says_what_its_disk_is_like_at_its_start_and_at_its_end() {
    let e = Env::new();
    e.set_disk(&e.work(), Some(BUSY));
    let measured = e.measuring_at_work();
    let here = "the working directory";
    let start = format!("{AT_START}{BUSY_LOAD} ({here}); the disk of {here}{SPOILS}");
    assert_eq!(e.disk_lines("measured"), std::slice::from_ref(&start));
    e.set_disk(&e.work(), Some(FREE));
    fs::write(e.m.join("measured.exit"), "7").unwrap();
    e.release("measured");
    assert_eq!(e.wait(measured), 7, "the command's own status");
    // Of its last look alone, though the busy ones are not 10 s old.
    let end = format!("{AT_END}{FREE_LOAD} ({here})");
    assert_eq!(e.disk_lines("measured"), [start, end]);
}

#[test]
fn a_measurement_remarks_only_on_a_busy_disk_and_says_nothing_of_one_not_measured() {
    let e = Env::new();
    for (load, said) in [
        (Some(FREE), Some(FREE_LOAD)),
        (Some("- 0 -"), Some("no requests")),
        (Some("- - -"), None),
        (None, None),
    ] {
        // Without a load, that of the case before is removed.
        e.set_disk(&e.work(), load);
        let cmd = e.at_work(e.gatr_helper(&["perf", "--"], "count", "measured"));
        assert_eq!(e.run("measured", cmd), 0, "{}", e.log("measured"));
        let expected = said.map_or_else(Vec::new, |load| {
            [AT_START, AT_END]
                .map(|at| format!("{at}{load} (the working directory)"))
                .to_vec()
        });
        assert_eq!(e.disk_lines("measured"), expected, "{load:?}");
    }
}

/// Unlike a job, which then does not wait.
#[test]
fn low_pressure_does_not_hide_a_busy_disk_from_a_measurement() {
    let e = Env::new();
    e.set_disk(&e.work(), Some("20 8 - some=3"));
    let cmd = e.at_work(e.gatr_helper(&["perf", "--"], "count", "measured"));
    assert_eq!(e.run("measured", cmd), 0, "{}", e.log("measured"));
    let here = "the working directory";
    let start = format!("{AT_START}{BUSY_LOAD} ({here}); the disk of {here}{SPOILS}");
    assert_eq!(e.disk_lines("measured").first(), Some(&start));
}

#[test]
fn a_measurement_says_the_load_of_each_of_its_disks_and_which_one_is_busy() {
    let e = Env::new();
    e.set_disk(&e.work(), Some(FREE));
    let elsewhere = e.home.join("elsewhere");
    e.set_disk(&elsewhere, Some(BUSY));
    let mut cmd = e.at_work(e.gatr_helper(&["perf", "--"], "count", "measured"));
    cmd.env("CARGO_TARGET_DIR", elsewhere.join("not/made"))
        // One disk, so it is said once.
        .env("TMPDIR", &elsewhere);
    assert_eq!(e.run("measured", cmd), 0, "{}", e.log("measured"));
    let loads = format!("{FREE_LOAD} (the working directory); {BUSY_LOAD} (CARGO_TARGET_DIR)");
    let expected = [
        format!("{AT_START}{loads}; the disk of CARGO_TARGET_DIR{SPOILS}"),
        format!("{AT_END}{loads}"),
    ];
    assert_eq!(e.disk_lines("measured"), expected);
}

#[test]
fn tmp_and_temp_count_on_windows_alone_and_once_when_they_name_one_disk() {
    let e = Env::new();
    e.set_disk(&e.work(), Some(FREE));
    let [one, other] = ["one", "other"].map(|name| e.home.join(name));
    e.set_disk(&one, Some(BUSY));
    e.set_disk(&other, Some(FREE));
    for (name, temp, on_windows) in [
        (
            "both",
            &other,
            format!("; {BUSY_LOAD} (TMP); {FREE_LOAD} (TEMP)"),
        ),
        ("same", &one, format!("; {BUSY_LOAD} (TMP)")),
        // Another directory on the disk of the first.
        (
            "below",
            &one.join("not/made"),
            format!("; {BUSY_LOAD} (TMP)"),
        ),
    ] {
        let mut cmd = e.at_work(e.gatr_helper(&["perf", "--"], "count", name));
        cmd.env("TMP", &one).env("TEMP", temp);
        assert_eq!(e.run(name, cmd), 0, "{}", e.log(name));
        let named = if cfg!(windows) {
            on_windows.as_str()
        } else {
            ""
        };
        let end = format!("{AT_END}{FREE_LOAD} (the working directory){named}");
        assert_eq!(e.disk_lines(name).last(), Some(&end));
    }
}

#[test]
fn a_measurement_looks_at_the_disk_only_once_the_running_jobs_have_ended() {
    let e = Env::new();
    let running = e.running_at_work();
    let measured = e.bg_at_work(&["perf"], "measured");
    e.wait_until("the measurement waits for the job", || {
        e.logged("measured", "waiting for 1 running job")
    });
    e.stays_false("it looked while a job ran", || {
        e.logged("measured", AT_START)
    });
    e.set_disk(&e.work(), Some(FREE));
    finish(&e, running, "running");
    e.wait_until("the measurement runs", || e.started("measured"));
    let start = format!("{AT_START}{FREE_LOAD} (the working directory)");
    assert_eq!(e.disk_lines("measured"), [start]);
    finish(&e, measured, "measured");
}

#[test]
fn a_measurement_that_lost_its_lock_says_only_that_at_its_end() {
    let e = Env::new();
    e.set_disk(&e.work(), Some(BUSY));
    let measured = e.measuring_at_work();
    e.set_perf("expires", Value::from(1));
    e.release("measured");
    let status = e.wait(measured);
    assert_eq!(status, i32::from(exit::LOST), "{}", e.log("measured"));
    assert!(!e.logged("measured", AT_END), "{}", e.log("measured"));
}

#[test]
fn a_measurement_of_several_commands_says_what_the_disk_is_like_only_at_its_start() {
    let e = Env::new();
    e.set_disk(&e.work(), Some(BUSY));
    let mut acquire = e.at_work(e.gatr());
    let out = acquire.arg("perf-acquire").output().unwrap();
    assert_eq!(code(out.status), 0);
    let said = String::from_utf8(out.stderr).unwrap();
    let start = format!("{AT_START}{BUSY_LOAD} (the working directory); ");
    assert!(said.contains(&start), "{said}");
    // The id alone, for a script to take.
    let id = String::from_utf8(out.stdout).unwrap();
    assert_eq!(id.lines().count(), 1, "{id}");
    let mut inside = e.at_work(e.gatr_helper(&["perf", "--"], "count", "inside"));
    inside.env("GATR_PERF_ID", id.trim());
    let mut release = e.at_work(e.gatr());
    release.args(["perf-release", id.trim()]);
    for (name, cmd) in [("inside", inside), ("release", release)] {
        assert_eq!(e.run(name, cmd), 0, "{}", e.log(name));
        assert!(e.disk_lines(name).is_empty(), "{}", e.log(name));
    }
}

#[cfg(unix)]
#[test]
fn a_measurement_whose_command_a_signal_ends_says_what_the_disk_is_like_then() {
    let e = Env::new();
    e.set_disk(&e.work(), Some(BUSY));
    let measured = e.measuring_at_work();
    // Passed on to the command.
    signal(e.pid(measured), rustix::process::Signal::TERM);
    assert_eq!(e.wait(measured), 143, "{}", e.log("measured"));
    let end = format!("{AT_END}{BUSY_LOAD} (the working directory)");
    assert_eq!(e.disk_lines("measured").last(), Some(&end));
}

#[cfg(unix)]
fn make_fifo(path: &Path) {
    use std::os::unix::ffi::OsStrExt;

    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: mkfifo only reads the path, which ends in a nul and lives on.
    assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
}

/// Open a FIFO without ever waiting, neither here nor in a later read or write.
/// That is of this opening alone: another of the same FIFO still waits.
#[cfg(unix)]
fn open_fifo(path: &Path, options: &mut OpenOptions) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;

    options.custom_flags(libc::O_NONBLOCK).open(path)
}

/// A stderr that is a pipe which nobody reads until the test does.
#[cfg(unix)]
struct Unread {
    path: PathBuf,
    reader: File,
}

#[cfg(unix)]
impl Unread {
    fn new(e: &Env) -> Self {
        let path = e.home.join("stderr");
        make_fifo(&path);
        let reader = open_fifo(&path, OpenOptions::new().read(true)).unwrap();
        Self { path, reader }
    }

    /// Start `cmd` with this as its stderr; returns its handle.
    fn spawn(&self, e: &Env, name: &str, mut cmd: Command) -> usize {
        let stderr = OpenOptions::new().write(true).open(&self.path).unwrap();
        let child = cmd.stdout(Stdio::null()).stderr(stderr).spawn().unwrap();
        let mut children = e.children.borrow_mut();
        children.push((name.to_owned(), child));
        children.len() - 1
    }

    /// Fill it, so that the next write blocks.
    fn fill(&self) {
        use std::io::{ErrorKind, Write};

        let mut writer = open_fifo(&self.path, OpenOptions::new().write(true)).unwrap();
        // To the last byte: the kernel takes a small write whole or not at all.
        for size in [4096, 1] {
            let full = loop {
                if let Err(err) = writer.write_all(&vec![b'.'; size]) {
                    break err;
                }
            };
            assert_eq!(full.kind(), ErrorKind::WouldBlock);
        }
    }

    /// Read what is there now into `said`.
    fn read(&self, said: &mut Vec<u8>) {
        use std::io::Read;

        // Ends in an error once it is empty, with what was read in `said`.
        let _ = (&self.reader).read_to_end(said);
    }
}

/// A look at the disk that lasts until the test gives it its reading.
#[cfg(unix)]
impl Env {
    /// Let the next look at the disk at work last.
    fn block_look(&self) {
        let disk = self.work().join("disk");
        if disk.exists() {
            fs::remove_file(&disk).unwrap();
        }
        make_fifo(&disk);
    }

    /// Wait until that look reads.
    fn blocked_look(&self) -> BlockedLook<'_> {
        let opened = RefCell::new(None);
        self.wait_until("it looks at the disk", || {
            // Fails, rather than waits, while nobody reads.
            let disk = open_fifo(&self.work().join("disk"), OpenOptions::new().write(true));
            *opened.borrow_mut() = disk.ok();
            opened.borrow().is_some()
        });
        let look = BlockedLook {
            e: self,
            writer: opened.into_inner().unwrap(),
        };
        // The look may still be opening it. On macOS a signal ends an open even
        // if somebody writes by then (`_sleep` in XNU's bsd/kern/kern_synch.c),
        // and what the look opens next has no writer once the test is done. So
        // fill it: there is room again only once the look has read.
        let filler = vec![b' '; MORE_THAN_A_FIFO_HOLDS];
        look.write(&filler);
        self.wait_until("the look reads", || look.write(&filler).is_some());
        look
    }
}

/// More than any system puts in a FIFO by default: on Linux 16 pages, which can
/// have 64 KiB.
#[cfg(unix)]
const MORE_THAN_A_FIFO_HOLDS: usize = 2 << 20;

/// A look that reads its FIFO, and has been given only blanks so far, which count
/// for nothing in a reading. It lasts while this is there.
#[cfg(unix)]
struct BlockedLook<'a> {
    e: &'a Env,
    writer: File,
}

#[cfg(unix)]
impl BlockedLook<'_> {
    /// Write what there is room for, and return how much that was; `None` for
    /// nothing. Fails if the look has ended.
    fn write(&self, bytes: &[u8]) -> Option<usize> {
        use std::io::{ErrorKind, Write};

        match (&self.writer).write(bytes) {
            Ok(written) => Some(written),
            Err(err) if err.kind() == ErrorKind::WouldBlock => None,
            Err(err) => panic!("the look at the disk has ended without its reading: {err}"),
        }
    }

    /// Give the look its reading, which ends it.
    fn give(self, reading: &str) {
        self.e.wait_until("there is room for the reading", || {
            // So few bytes are taken whole or not at all.
            let written = self.write(reading.as_bytes());
            written.is_some_and(|written| {
                assert_eq!(written, reading.len());
                true
            })
        });
    }
}

/// The only thing it reads is the free space, once it is let in.
#[cfg(unix)]
#[test]
fn by_default_a_job_does_not_look_at_its_disk_before_it_starts() {
    let e = Env::new();
    let running = e.running_with_the_limit_as_it_is();
    e.block_look();
    let next = e.bg_at_work(&["job", "--size", "large"], "next");
    let look = e.blocked_look();
    let status = e.status_json();
    assert_eq!(status["jobs"].as_array().unwrap().len(), 2, "{status:#}");
    assert_eq!(status["queue"], serde_json::json!([]), "{status:#}");
    // Another look would find nobody to give it a reading, and never end.
    look.give(BUSY);
    e.wait_until("it starts", || e.started("next"));
    finish(&e, next, "next");
    finish(&e, running, "running");
}

#[cfg(unix)]
#[test]
fn the_load_at_the_start_is_the_mean_of_several_looks() {
    let e = Env::new();
    fs::create_dir_all(e.work()).unwrap();
    e.block_look();
    let measured = e.bg_at_work(&["perf"], "measured");
    let first = e.blocked_look();
    // For all looks but the first.
    e.set_disk(&e.work(), Some(FREE));
    first.give(BUSY);
    e.wait_until("the measurement runs", || e.started("measured"));
    let start = format!("{AT_START}4.08 ms a request, 1.6 in flight (the working directory)");
    assert_eq!(e.disk_lines("measured"), [start]);
    finish(&e, measured, "measured");
}

#[cfg(unix)]
#[test]
fn a_signal_during_the_look_at_the_end_changes_no_status_and_no_job_starts_before_it() {
    for sent in [rustix::process::Signal::INT, rustix::process::Signal::TERM] {
        let e = Env::new();
        e.set_disk(&e.work(), Some(FREE));
        let measured = e.measuring_at_work();
        e.block_look();
        e.release("measured");
        let look = e.blocked_look();
        assert!(!e.gate_free(), "it let go of the lock before the look");
        signal(e.pid(measured), sent);
        look.give(BUSY);
        assert_eq!(e.wait(measured), 0, "{sent:?}: {}", e.log("measured"));
        let end = format!("{AT_END}{BUSY_LOAD} (the working directory)");
        assert_eq!(e.disk_lines("measured").last(), Some(&end));
        assert!(e.gate_free());
    }
}

#[cfg(unix)]
#[test]
fn a_measurement_whose_stderr_nobody_reads_lets_go_of_the_lock_and_keeps_its_status() {
    let e = Env::new();
    e.set_disk(&e.work(), Some(FREE));
    let stderr = Unread::new(&e);
    let cmd = e.at_work(e.gatr_helper(&["perf", "--"], "gate", "measured"));
    let measured = stderr.spawn(&e, "measured", cmd);
    e.wait_until("the measurement runs", || e.started("measured"));
    stderr.fill();
    fs::write(e.m.join("measured.exit"), "7").unwrap();
    e.release("measured");
    e.wait_until("the lock is free though nobody reads", || e.gate_free());
    assert_eq!(
        e.run_gatr(
            "next",
            &["job", "--", env!("CARGO_BIN_EXE_gatr"), "--version"]
        ),
        0
    );
    let ended = e.children.borrow_mut()[measured].1.try_wait().unwrap();
    assert_eq!(ended, None, "its last line did not block");
    let said = RefCell::new(Vec::new());
    let end = format!("{AT_END}{FREE_LOAD} (the working directory)\n");
    e.wait_until("it says the rest once somebody reads", || {
        stderr.read(&mut said.borrow_mut());
        String::from_utf8_lossy(&said.borrow()).ends_with(&end)
    });
    assert_eq!(e.wait(measured), 7);
}

/// There the lock is held, so that a signal has to end it.
#[cfg(unix)]
#[test]
fn a_signal_ends_a_measurement_whose_first_line_nobody_reads_and_frees_the_lock() {
    for (args, sent, status) in [
        (&["perf"][..], rustix::process::Signal::INT, 130),
        (&["perf"], rustix::process::Signal::TERM, 143),
        (&["perf-acquire"], rustix::process::Signal::TERM, 143),
    ] {
        let e = Env::new();
        e.set_disk(&e.work(), Some(BUSY));
        let stderr = Unread::new(&e);
        stderr.fill();
        let cmd = match args {
            ["perf"] => e.gatr_helper(&["perf", "--"], "gate", "measured"),
            _ => {
                let mut cmd = e.gatr();
                cmd.args(args);
                cmd
            }
        };
        let measured = stderr.spawn(&e, "measured", e.at_work(cmd));
        e.wait_until("it holds the lock", || !e.gate_free());
        // Longer than its looks take.
        e.stays_false("its first line did not block", || {
            let ended = e.children.borrow_mut()[measured].1.try_wait().unwrap();
            e.started("measured") || ended.is_some()
        });
        assert!(!e.gate_free());
        signal(e.pid(measured), sent);
        assert_eq!(e.wait(measured), status, "{args:?}");
        e.wait_until("the lock is free", || e.gate_free());
        assert!(!e.started("measured"));
    }
}
