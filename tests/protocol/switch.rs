//! Switches of mode that overlap, that are stopped, or that were cut short:
//! the running jobs end up in the mode that is on.

use super::*;

/// The jobs these tests keep running, by name and size: more than one, as a
/// switch stopped between two leaves them apart.
const JOBS: [(&str, &str); 2] = [("a", "medium"), ("b", "large")];

/// `gatr mode MODE` in the background, logging as `name`.
fn bg_mode(e: &Env, name: &str, mode: &str) -> usize {
    let mut cmd = e.gatr();
    cmd.args(["mode", mode]);
    e.spawn(name, cmd)
}

/// Start [`JOBS`], each probed once.
fn start_jobs(e: &Env) -> [usize; 2] {
    JOBS.map(|(name, size)| {
        let idx = e.prober(name, size);
        e.probe(&format!("{name}.0.probe"));
        idx
    })
}

/// Check that every job, asked for the `k`th time, is as `mode` has it.
fn assert_all_in(e: &Env, own: &BTreeMap<String, String>, mode: &str, k: usize, what: &str) {
    for (name, size) in JOBS {
        let probe = e.ask(name, k);
        let what = format!("{what}: job {name} in {mode} mode");
        if mode == "low-compute" {
            assert_low(own, &probe, &what);
        } else {
            assert_cpus_of(size, own, &probe, &what);
        }
    }
}

fn end_jobs(e: &Env, jobs: [usize; 2]) {
    for (idx, (name, _)) in jobs.into_iter().zip(JOBS) {
        e.end(idx, name);
    }
}

/// The mode that is not `mode`.
#[cfg(target_os = "linux")]
fn other(mode: &str) -> &'static str {
    if mode == "normal" {
        "low-compute"
    } else {
        "normal"
    }
}

/// A switch whose stderr is a full pipe nobody reads has already done its
/// work and let go of the mutex when it stops there, so that the next one runs
/// to its end, and is the last word.
#[cfg(target_os = "linux")]
#[test]
fn a_switch_stopped_at_its_stderr_does_not_undo_the_next_one() {
    use std::io::{Read, Write};
    let own = settled();
    for last in ["normal", "low-compute"] {
        let first = other(last);
        let e = Env::new();
        assert_eq!(e.mode(&[last]), last);
        let jobs = start_jobs(&e);

        let (mut reader, mut writer) = std::io::pipe().unwrap();
        rustix::io::ioctl_fionbio(&writer, true).unwrap();
        while writer.write(&[b'.'; 4096]).is_ok() {}
        while writer.write(b".").is_ok() {}
        rustix::io::ioctl_fionbio(&writer, false).unwrap();
        let mut stalled = e.gatr();
        stalled
            .args(["mode", first])
            .stdout(Stdio::null())
            .stderr(writer);
        let mut child = stalled.spawn().unwrap();
        // The command holds the pipe open too.
        drop(stalled);
        e.wait_until("the first switch wrote its mode", || e.mode(&[]) == first);
        assert_eq!(e.mode(&[last]), last);
        assert!(child.try_wait().unwrap().is_none(), "it was not stalled");
        let mut said = String::new();
        reader.read_to_string(&mut said).unwrap();
        assert!(child.wait().unwrap().success(), "{said}");
        assert!(said.contains("gatr: job "), "{said}");

        assert_eq!(e.mode(&[]), last);
        assert_all_in(&e, &own, last, 1, "after both");
        end_jobs(&e, jobs);
    }
}

/// A switch holds off the next one until the jobs have followed it. The first
/// is held up between the two by an entry whose description is a FIFO nobody
/// writes to.
#[cfg(target_os = "linux")]
#[test]
fn a_switch_waits_until_the_jobs_have_followed_the_one_before() {
    use rustix::fs::{CWD, FileType, Mode, mknodat};
    let own = settled();
    for last in ["normal", "low-compute"] {
        let first = other(last);
        let e = Env::new();
        assert_eq!(e.mode(&[last]), last);
        let jobs = start_jobs(&e);
        let fifo = e.state.join("jobs").join("held.json");
        mknodat(CWD, &fifo, FileType::Fifo, Mode::RUSR | Mode::WUSR, 0).unwrap();
        File::create(fifo.with_extension("lock")).unwrap();

        let one = bg_mode(&e, "one", first);
        e.wait_until("the first switch wrote its mode", || e.mode(&[]) == first);
        let two = bg_mode(&e, "two", last);
        e.stays_false("the second switch did not wait", || e.mode(&[]) == last);

        // Opened once the first reads it, and gone before the second looks.
        let writer = OpenOptions::new().write(true).open(&fifo).unwrap();
        fs::remove_file(&fifo).unwrap();
        drop(writer);
        assert_eq!(e.wait(one), 0, "{}", e.log("one"));
        assert_eq!(e.wait(two), 0, "{}", e.log("two"));
        assert_eq!(e.mode(&[]), last);
        assert_all_in(&e, &own, last, 1, "after both");
        end_jobs(&e, jobs);
    }
}

/// Behind a switch that is stopped, the next one gives up having changed
/// nothing, and jobs start as ever.
#[test]
fn a_switch_behind_a_stopped_one_gives_up() {
    let e = Env::new();
    fs::create_dir_all(&e.state).unwrap();
    let mutex = lock_file(&e.state.join("mode.lock"));
    mutex.lock().unwrap();
    let s = bg_mode(&e, "s", "low-compute");
    e.probe_job("j", true);
    assert_eq!(e.wait(s), i32::from(exit::USAGE), "{}", e.log("s"));
    assert!(e.logged("s", "has not finished after"), "{}", e.log("s"));
    assert_eq!(e.mode(&[]), "normal", "the mode changed all the same");
    mutex.unlock().unwrap();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
}

/// Setting the mode that is on already has the running jobs follow it, where a
/// switch that was killed on its way left them behind.
#[test]
fn setting_the_mode_again_repairs_the_running_jobs() {
    let own = settled();
    let e = Env::new();
    let jobs = start_jobs(&e);
    let file = e.state.join("mode");
    fs::write(&file, "low-compute\n").unwrap();
    assert_eq!(e.mode(&["low-compute"]), "low-compute");
    assert_all_in(&e, &own, "low-compute", 1, "set again");
    fs::remove_file(&file).unwrap();
    assert_eq!(e.mode(&["normal"]), "normal");
    assert_all_in(&e, &own, "normal", 2, "set again");
    end_jobs(&e, jobs);
}
