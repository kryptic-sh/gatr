//! The CPUs, the priority and the parallelism a command really has: by its
//! job's size, as other jobs come and go, and through a switch of mode.

use super::*;

pub const SIZES: [&str; 3] = ["small", "medium", "large"];

/// Fewer than this and nothing is set aside, as the README gives it.
const SHARED_LEAST: usize = 6;

/// How many of `cpus` CPUs the medium and large jobs share.
pub fn shared_of(cpus: usize) -> usize {
    match cpus.checked_sub((cpus / 16).max(1) + 2) {
        Some(shared) if shared >= SHARED_LEAST => shared,
        _ => cpus,
    }
}

/// Every CPU this machine lets a process run on.
#[cfg(target_os = "linux")]
fn machine_cpus() -> Vec<usize> {
    let every: Vec<usize> = (0..rustix::thread::CpuSet::MAX_CPU).collect();
    run_on(&every);
    cpu_set(field(&probe_values(), "cpus"))
}

/// Run this thread, and so what it starts, on `cpus`.
#[cfg(target_os = "linux")]
fn run_on(cpus: &[usize]) {
    let mut set = rustix::thread::CpuSet::new();
    for &cpu in cpus {
        set.set(cpu);
    }
    rustix::thread::sched_setaffinity(None, &set).unwrap();
}

/// Run this test, and so what it starts, on `of`'s pick of the machine's CPUs,
/// whatever it was given: a suite run as a gatr job may be moved at any time
/// by a gatr 0.2.0 on the machine, which leaves alone a set with gaps, as `of`
/// is given where there are CPUs enough for one.
#[cfg(target_os = "linux")]
fn settle_on(of: impl Fn(&[usize]) -> &[usize]) {
    /// Enough for every second one to have some set aside.
    const GAPS_FROM: usize = 18;
    let mut cpus = machine_cpus();
    if cpus.len() >= GAPS_FROM {
        cpus = cpus.into_iter().step_by(2).collect();
    }
    run_on(of(&cpus));
}

/// Settle this test on CPUs nobody moves it from, and probe it. Elsewhere than
/// on Linux it stays where it is.
pub fn settled() -> BTreeMap<String, String> {
    #[cfg(target_os = "linux")]
    settle_on(|cpus| cpus);
    let own = probe_values();
    if cpu_count(&own) == shared_of(cpu_count(&own)) {
        cannot_tell("CPUs set aside from medium and large jobs");
    }
    own
}

/// The CPUs a probe names. `None` on macOS, which has no CPU affinity.
fn cpus_seen(probe: &BTreeMap<String, String>) -> Option<Vec<usize>> {
    #[cfg(target_os = "linux")]
    return Some(cpu_set(field(probe, "cpus")));
    #[cfg(windows)]
    return Some(mask_cpus(field(probe, "affinity")));
    #[cfg(target_os = "macos")]
    {
        let _ = probe;
        None
    }
}

/// Check that `probe` has the CPUs of a job of `size`, started from `own`.
pub fn assert_cpus_of(
    size: &str,
    own: &BTreeMap<String, String>,
    probe: &BTreeMap<String, String>,
    what: &str,
) {
    let (Some(all), Some(seen)) = (cpus_seen(own), cpus_seen(probe)) else {
        return;
    };
    let small = &all[all.len().saturating_sub(2)..];
    if size == "small" {
        assert_eq!(seen, small, "{what}: not on the two highest CPUs");
        return;
    }
    let shared = shared_of(all.len());
    if shared == all.len() {
        assert_eq!(seen, all, "{what}: not on every CPU");
        return;
    }
    assert_eq!(seen.len(), shared, "{what}: {seen:?} of {all:?}");
    assert!(seen.iter().all(|c| all.contains(c)), "{what}: {seen:?}");
    assert!(!seen.contains(&all[0]), "{what}: on the desktop's CPUs");
    assert!(
        !seen.iter().any(|c| small.contains(c)),
        "{what}: on the small jobs' CPUs"
    );
}

/// Check that `probe` has the CPUs and the priority of a job of `size` that
/// started in normal mode from `own`.
pub fn assert_sized(
    size: &str,
    own: &BTreeMap<String, String>,
    probe: &BTreeMap<String, String>,
    what: &str,
) {
    assert_cpus_of(size, own, probe, what);
    #[cfg(unix)]
    {
        let own_nice: i32 = field(own, "nice").parse().unwrap();
        // The suite may itself run at a higher one, as a large job.
        let want = match size {
            "small" => own_nice,
            "medium" => own_nice.max(5),
            _ => own_nice.max(10),
        };
        assert_eq!(field(probe, "nice"), want.to_string(), "{what}: niceness");
        for key in ["io", "darwinbg"] {
            assert_eq!(probe.get(key), own.get(key), "{what}: {key}");
        }
    }
    #[cfg(windows)]
    {
        let want = match size {
            "small" => field(own, "winprio"),
            "medium" => "BelowNormal",
            _ => "Idle",
        };
        assert_eq!(field(probe, "winprio"), want, "{what}: priority class");
    }
}

impl Env {
    /// A job of `size` that probes itself as `name` whenever asked.
    pub fn prober(&self, name: &str, size: &str) -> usize {
        self.spawn(
            name,
            self.gatr_helper(
                &["job", "--size", size, "--what", name, "--"],
                "probes",
                name,
            ),
        )
    }

    /// What prober `name` sees now, asked for the `k`th time (from 1).
    pub fn ask(&self, name: &str, k: usize) -> BTreeMap<String, String> {
        self.touch(&format!("{name}.{k}.ask"));
        self.probe(&format!("{name}.{k}.probe"))
    }

    pub fn end(&self, idx: usize, name: &str) {
        self.release(name);
        assert_eq!(self.wait(idx), 0, "{}", self.log(name));
    }
}

/// Never resized: a program may ask for its CPUs twice, and break when the
/// answers differ.
#[test]
fn a_job_keeps_its_cpus_and_priority_as_others_come_and_go() {
    let own = settled();
    for size in SIZES {
        let e = Env::new();
        for lane in ["medium", "large"] {
            assert_eq!(e.limit(lane, &["2"]), "2");
        }
        let a = e.prober("a", size);
        let alone = e.probe("a.0.probe");
        assert_sized(size, &own, &alone, &format!("a {size} job alone"));
        let others = SIZES.map(|other| (e.prober(other, other), other));
        for (_, other) in others {
            let probe = e.probe(&format!("{other}.0.probe"));
            assert_sized(other, &own, &probe, &format!("{other} beside {size}"));
        }
        assert_eq!(e.ask("a", 1), alone, "{size}: changed as others started");
        for (idx, other) in others {
            e.end(idx, other);
        }
        assert_eq!(e.ask("a", 2), alone, "{size}: changed as others ended");
        e.end(a, "a");
        let said = if cfg!(target_os = "macos") {
            "not pinned to CPUs (macOS"
        } else {
            ", pinned to CPUs "
        };
        assert!(e.logged("a", said), "{}", e.log("a"));
    }
}

#[test]
fn a_measurement_and_its_commands_keep_every_cpu_and_the_priority() {
    let own = settled();
    let e = Env::new();
    let gatr = env!("CARGO_BIN_EXE_gatr");
    for (name, args) in [
        ("perf", &["perf", "--"][..]),
        (
            "inside",
            &["perf", "--", gatr, "job", "--size", "large", "--"],
        ),
    ] {
        assert_eq!(e.run(name, e.gatr_helper(args, "probe", name)), 0);
        assert_eq!(e.probe(&format!("{name}.probe")), own, "{name}");
    }
}

#[test]
fn a_job_inside_another_has_the_limits_of_the_outer_one() {
    let own = settled();
    let e = Env::new();
    let gatr = env!("CARGO_BIN_EXE_gatr");
    for (outer, inner) in [("small", "large"), ("large", "small")] {
        let args = [
            "job", "--size", outer, "--", gatr, "job", "--size", inner, "--",
        ];
        assert_eq!(e.run(outer, e.gatr_helper(&args, "probe", outer)), 0);
        let probe = e.probe(&format!("{outer}.probe"));
        assert_sized(outer, &own, &probe, &format!("{inner} inside {outer}"));
    }
}

/// Each size, whether it started before low compute mode came on or during it.
#[test]
fn a_job_of_each_size_follows_the_mode_and_comes_back() {
    let own = settled();
    for started_low in [false, true] {
        let e = Env::new();
        if started_low {
            assert_eq!(e.mode(&["low-compute"]), "low-compute");
        }
        let jobs = SIZES.map(|size| (e.prober(size, size), size));
        for (_, size) in jobs {
            e.probe(&format!("{size}.0.probe"));
        }
        if !started_low {
            assert_eq!(e.mode(&["low-compute"]), "low-compute");
        }
        for (_, size) in jobs {
            let what = format!("{size} in low compute mode");
            assert_low(&own, &e.ask(size, 1), &what);
        }
        assert_eq!(e.mode(&["normal"]), "normal");
        assert!(!e.logged("mode", "WARNING"), "{}", e.log("mode"));
        for (idx, size) in jobs {
            let back = e.ask(size, 2);
            let what = format!("{size} back in normal mode, started low: {started_low}");
            assert_cpus_of(size, &own, &back, &what);
            #[cfg(unix)]
            assert_eq!(field(&back, "nice"), "19", "{what}: lowered unprivileged?");
            #[cfg(windows)]
            assert_sized(
                size,
                &[
                    ("winprio".to_owned(), "Normal".to_owned()),
                    ("affinity".to_owned(), field(&own, "affinity").to_owned()),
                ]
                .into(),
                &back,
                &what,
            );
            e.end(idx, size);
        }
    }
}

/// By weight, a large job for two medium ones, among those running as it
/// starts, and at least what its size is meant to have.
#[test]
fn parallelism_follows_the_sizes_of_the_jobs_running() {
    let own = settled();
    let shared = shared_of(cpu_count(&own));
    let e = Env::new();
    for lane in ["medium", "large"] {
        assert_eq!(e.limit(lane, &["9"]), "9");
    }
    let mut held = Vec::new();
    let mut beside = 0;
    for (i, next) in ["small", "large", "medium", "large"]
        .into_iter()
        .enumerate()
    {
        for (size, weight, least) in [("medium", 1, 2), ("large", 2, 4)] {
            let name = format!("{size}{i}");
            let probe = e.probe_job_with(&name, &["job", "--size", size, "--"], true);
            let want = (shared * weight / (beside + weight)).max(least).min(shared);
            for var in PARALLELISM {
                let what = format!("{var} of a {size} job beside {beside}");
                assert_eq!(field(&probe, var), want.to_string(), "{what}");
            }
        }
        let name = format!("held{i}");
        held.push((e.bg_job(&name, next), name.clone()));
        e.wait_until("the next job runs", || e.started(&name));
        beside += match next {
            "small" => 0,
            "medium" => 1,
            _ => 2,
        };
    }
    for (idx, name) in held {
        e.end(idx, &name);
    }
}

/// Where too few would be left, nothing is set aside.
#[cfg(target_os = "linux")]
#[test]
fn on_few_cpus_medium_and_large_jobs_have_them_all() {
    for n in 1..=4 {
        settle_on(|cpus| &cpus[..n.min(cpus.len())]);
        let own = probe_values();
        let all = cpu_set(field(&own, "cpus"));
        let e = Env::new();
        for (size, parallelism) in [("small", 1), ("medium", all.len()), ("large", all.len())] {
            let probe = e.probe_job_with(size, &["job", "--size", size, "--"], true);
            assert_sized(size, &own, &probe, &format!("{size} on {all:?}"));
            let jobs = field(&probe, "CARGO_BUILD_JOBS");
            assert_eq!(jobs, parallelism.to_string(), "{size} on {all:?}");
        }
        let jobs = SIZES.map(|size| {
            let name = format!("{size}-p");
            (e.prober(&name, size), size, name)
        });
        for (_, _, name) in &jobs {
            e.probe(&format!("{name}.0.probe"));
        }
        assert_eq!(e.mode(&["low-compute"]), "low-compute");
        for (_, size, name) in &jobs {
            assert_low(&own, &e.ask(name, 1), &format!("{size} on {all:?}"));
        }
        assert_eq!(e.mode(&["normal"]), "normal");
        for (idx, size, name) in jobs {
            assert_cpus_of(size, &own, &e.ask(&name, 2), &format!("{size} on {all:?}"));
            e.end(idx, &name);
        }
    }
}

/// A thread that chose its own CPUs keeps them, one or a run of them: a switch
/// moves only threads on exactly the CPUs gatr put the job on, and so does one
/// to the mode already on.
#[cfg(target_os = "linux")]
#[test]
fn a_job_that_chose_its_cpus_keeps_them() {
    let own = settled();
    let all = cpu_set(field(&own, "cpus"));
    for n in [1, 2] {
        if all.len() <= n {
            cannot_tell("a thread on CPUs of its own choice");
        }
        let chosen = &all[..n.min(all.len())];
        let e = Env::new();
        let mut cmd = e.gatr_helper(&["job", "--what", "p", "--"], "probes", "p");
        let list: Vec<_> = chosen.iter().map(usize::to_string).collect();
        cmd.env(PIN, list.join(","));
        let p = e.spawn("p", cmd);
        let cpus = |probe: &BTreeMap<String, String>| cpu_set(field(probe, "cpus"));
        assert_eq!(cpus(&e.probe("p.0.probe")), chosen);
        assert_eq!(e.mode(&["normal"]), "normal");
        assert_eq!(cpus(&e.ask("p", 1)), chosen, "moved with no change of mode");
        assert_eq!(e.mode(&["low-compute"]), "low-compute");
        let low = e.ask("p", 2);
        assert_eq!(cpus(&low), chosen, "moved by low compute mode");
        assert_eq!(field(&low, "nice"), "19", "the pinned job was not niced");
        assert_eq!(e.mode(&["normal"]), "normal");
        assert_eq!(cpus(&e.ask("p", 3)), chosen, "moved by normal mode");
        e.end(p, "p");
    }
}

/// A nested job that has left its parent registers with its parent's CPUs, so
/// that a switch of mode moves it like its parent, started in either mode.
#[cfg(target_os = "linux")]
#[test]
fn a_nested_job_that_left_its_parent_records_its_cpus() {
    let own = settled();
    for mode in ["normal", "low-compute"] {
        let e = Env::new();
        assert_eq!(e.mode(&[mode]), mode);
        let script = format!(
            r#"eval "exec ${{GATR_JOB_FD}}>&-"; "$GATR_TEST_BIN" job --what inner -- "$0" {}"#,
            HELPER_ARGS.join(" ")
        );
        let mut cmd = e.gatr();
        cmd.args(["job", "--size", "medium", "--what", "outer", "--"])
            .args(["sh", "-c", &script])
            .arg(env::current_exe().unwrap())
            .env(ROLE, "probes")
            .env(NAME, "j");
        let j = e.spawn("j", cmd);
        let first = e.probe("j.0.probe");
        let record = |what: &str| -> Value {
            serde_json::from_slice(&fs::read(e.job_json(what)).unwrap()).unwrap()
        };
        let (outer, inner) = (record("outer"), record("inner"));
        for key in ["cpus", "job_cpus"] {
            assert!(outer[key].is_array(), "{outer:#}");
            assert_eq!(inner[key], outer[key], "{key} in {mode} mode");
        }
        if mode == "normal" {
            assert_sized("medium", &own, &first, "a nested job");
            assert_eq!(e.mode(&["low-compute"]), "low-compute");
        }
        assert_low(&own, &e.ask("j", 1), "a nested job in low compute mode");
        assert_eq!(e.mode(&["normal"]), "normal");
        assert_cpus_of("medium", &own, &e.ask("j", 2), "a nested job back");
        e.end(j, "j");
    }
}

/// Where the desktop keeps two CPUs, they are one core's: a build on the
/// sibling of a CPU leaves that only half free.
#[cfg(target_os = "linux")]
#[test]
fn the_desktop_keeps_both_cpus_of_a_core() {
    let siblings = |cpu: usize| {
        let path = format!("/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list");
        fs::read_to_string(path).map_or_else(|_| Vec::new(), |list| cpu_set(list.trim()))
    };
    let every = machine_cpus();
    if every.len() < 32 || siblings(every[0]).len() != 2 {
        cannot_tell("the desktop's CPUs being one core");
        return;
    }
    // What the job records is judged, not what this test has: a gatr 0.2.0 may
    // move this test before the job starts (see `settle_on`), so try again.
    for i in 0..20 {
        run_on(&every);
        let e = Env::new();
        let j = e.bg_job("j", "large");
        e.wait_until("the job runs", || e.started("j"));
        let record: Value = serde_json::from_slice(&fs::read(e.job_json("j")).unwrap()).unwrap();
        e.end(j, "j");
        let recorded = |key: &str| -> Vec<usize> {
            let cpus = record[key].as_array().unwrap().iter();
            cpus.map(|cpu| usize::try_from(cpu.as_u64().unwrap()).unwrap())
                .collect()
        };
        if recorded("cpus") != every {
            assert!(i < 19, "moved each time: {record:#}");
            continue;
        }
        let job_cpus = recorded("job_cpus");
        for cpu in siblings(every[0]) {
            assert!(!job_cpus.contains(&cpu), "a job on CPU {cpu}: {job_cpus:?}");
        }
        break;
    }
}

/// The arguments the `inside` helper runs `gatr` with, separated by spaces.
const INSIDE_ARGS: &str = "GATR_TEST_INSIDE_ARGS";

/// How many CPUs the `inside` helper has its job's record name.
const RECORDED: &str = "GATR_TEST_RECORDED_CPUS";

/// The helper that runs `gatr` in a job. It can first rewrite which CPUs the
/// job's record says its `gatr` could use, and leaves those the job runs on:
/// what `gatr` counts then shows on a machine of any size. What it prints goes
/// to `M/inside.out`, apart from what the test harness prints here.
pub fn gatr_inside(m: &Path) -> i32 {
    if let Ok(recorded) = env::var(RECORDED) {
        let id = env::var("GATR_JOB_ID").unwrap();
        let jobs = Path::new(&env::var_os("GATR_DIR").unwrap()).join("jobs");
        let path = jobs.join(format!("{id}.json"));
        let mut record: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert!(record["cpus"].is_array(), "{record:#}");
        record["cpus"] = (0..recorded.parse().unwrap())
            .collect::<Vec<usize>>()
            .into();
        fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    }
    let status = Command::new(env::var_os(BIN).unwrap())
        .args(env::var(INSIDE_ARGS).unwrap().split(' '))
        .stdout(File::create(m.join("inside.out")).unwrap())
        .status()
        .unwrap();
    code(status)
}

/// What `gatr ARGS` prints and logs in a job of `size`, whose record names
/// `recorded` CPUs, or those `gatr` recorded.
fn inside(e: &Env, size: &str, args: &str, recorded: Option<usize>) -> (String, String) {
    let mut cmd = e.gatr_helper(&["job", "--size", size, "--"], "inside", "inside");
    cmd.env(INSIDE_ARGS, args);
    if let Some(recorded) = recorded {
        cmd.env(RECORDED, recorded.to_string());
    }
    let out = cmd.output().unwrap();
    let log = String::from_utf8(out.stderr).unwrap();
    assert_eq!(code(out.status), 0, "gatr {args} in a {size} job: {log}");
    (fs::read_to_string(e.m.join("inside.out")).unwrap(), log)
}

/// The CPUs of a large machine, for a job's record: enough for a default limit
/// above 1 in both lanes. No more, as a Windows affinity mask holds no more.
const MANY_CPUS: usize = 64;

/// The default limits are the machine's, also seen from inside a job, which
/// has fewer CPUs: those its `gatr` recorded.
#[test]
fn status_inside_a_job_shows_the_limits_outside() {
    settled();
    let e = Env::new();
    let limits = |json: &Value| {
        ["medium", "large"].map(|lane| json["lanes"][lane]["limit"].as_u64().unwrap())
    };
    let seen_inside = |size: &str, recorded| -> [u64; 2] {
        let (out, _) = inside(&e, size, "status --json", recorded);
        limits(&serde_json::from_str(&out).unwrap())
    };
    for mode in ["normal", "low-compute"] {
        assert_eq!(e.mode(&[mode]), mode);
        let outside = limits(&e.status_json());
        for size in SIZES {
            assert_eq!(seen_inside(size, None), outside, "{size} job, {mode} mode");
        }
    }
    if cfg!(target_os = "macos") {
        cannot_tell("a job's recorded CPUs, which macOS has none of");
        return;
    }
    assert_eq!(e.mode(&["normal"]), "normal");
    for size in SIZES {
        let [few, many] = [1, MANY_CPUS].map(|cpus| seen_inside(size, Some(cpus)));
        assert!(
            many[0] > few[0] && many[1] > few[1],
            "a {size} job recorded with 1 CPU sees limits {few:?}, with {MANY_CPUS} {many:?}"
        );
    }
}

/// `gatr limit` counts the CPUs as `status` does: the few of the small job it
/// runs in would make the default limit smaller, and warn of jobs within it.
#[test]
fn limit_inside_a_job_compares_with_the_limit_outside() {
    settled();
    if cfg!(target_os = "macos") {
        cannot_tell("a job's recorded CPUs, which macOS has none of");
        return;
    }
    let e = Env::new();
    assert_eq!(e.limit("medium", &["2"]), "2");
    let jobs = ["a", "b"].map(|name| (e.bg_job(name, "medium"), name));
    e.wait_until("both jobs run", || {
        jobs.iter().all(|(_, name)| e.started(name))
    });
    assert_eq!(e.limit("medium", &["off"]), "off");
    for (recorded, over) in [(1, true), (MANY_CPUS, false)] {
        let (out, log) = inside(&e, "small", "limit medium", Some(recorded));
        assert_eq!(out, "off\n");
        let says_so = log.contains("more than the limit");
        assert_eq!(says_so, over, "{recorded} CPUs recorded: {log}");
    }
    for (idx, name) in jobs {
        e.release(name);
        assert_eq!(e.wait(idx), 0, "{}", e.log(name));
    }
}

/// A nested job that has left its parent, on CPUs it chose, is back on them
/// after low compute mode, though its parent's turn comes too: low compute
/// mode has both on the same two. So is one gatr 0.2.0 recorded, which marked a
/// nested job only by its 0 slots.
#[cfg(target_os = "linux")]
#[test]
fn a_nested_job_that_chose_its_cpus_comes_back_to_them() {
    let own = settled();
    let all = cpu_set(field(&own, "cpus"));
    let chosen = &all[all.len().saturating_sub(3)..];
    if chosen == all {
        cannot_tell("a nested job's own CPUs");
    }
    let list: Vec<_> = chosen.iter().map(usize::to_string).collect();
    for of_0_2_0 in [false, true] {
        let e = Env::new();
        let script = format!(
            r#"eval "exec ${{GATR_JOB_FD}}>&-"; taskset -c {} "$GATR_TEST_BIN" job --what inner -- "$0" {}"#,
            list.join(","),
            HELPER_ARGS.join(" ")
        );
        let mut cmd = e.gatr();
        cmd.args(["job", "--size", "medium", "--what", "outer", "--"])
            .args(["sh", "-c", &script])
            .arg(env::current_exe().unwrap())
            .env(ROLE, "probes")
            .env(NAME, "j");
        let j = e.spawn("j", cmd);
        let cpus = |probe: &BTreeMap<String, String>| cpu_set(field(probe, "cpus"));
        assert_eq!(cpus(&e.probe("j.0.probe")), chosen);
        if of_0_2_0 {
            super::sizes::as_0_2_0_wrote_it(&e.job_json("inner"), 0);
        }
        assert_eq!(e.mode(&["low-compute"]), "low-compute");
        assert_low(&own, &e.ask("j", 1), "the nested job in low compute mode");
        assert_eq!(e.mode(&["normal"]), "normal");
        assert_eq!(cpus(&e.ask("j", 2)), chosen, "moved to its parent's CPUs");
        e.end(j, "j");
    }
}
