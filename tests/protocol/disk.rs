//! The disk that `gatr status` shows: that of the directory it is asked in.

use super::*;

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

#[test]
fn status_shows_the_load_and_the_free_space_of_the_disk_and_what_is_not_measured() {
    let e = Env::new();
    let gib = 1_u64 << 30;
    for (set, line, latency_ms, in_flight, free_bytes) in [
        (
            format!("12.345 4.06 {}", gib * 5 / 2),
            "disk: 12.35 ms a request, 4.1 in flight, 2.5 GiB free",
            Some(12.345),
            Some(4.06),
            Some(gib * 5 / 2),
        ),
        (
            format!("- 0 {gib}"),
            "disk: no requests, 1.0 GiB free",
            None,
            Some(0.0),
            Some(gib),
        ),
        (
            "- 7.5 0".to_owned(),
            "disk: no request finished, 7.5 in flight, 0.0 GiB free",
            None,
            Some(7.5),
            Some(0),
        ),
        (
            "- - -".to_owned(),
            "disk: load not measured, free space not known",
            None,
            None,
            None,
        ),
    ] {
        let (text, json, _) = e.disk(|cmd| {
            cmd.env(DISK, &set);
        });
        assert_eq!(text, line);
        let expected = serde_json::json!({
            "latency_ms": latency_ms,
            "requests_in_flight": in_flight,
            "free_bytes": free_bytes,
        });
        assert_eq!(json, expected);
    }
}

/// The real disk here, whatever it is: all three figures are in `--json`, the
/// free space is known, and the load is that of no other system than Linux.
#[test]
fn the_disk_here_is_read_and_a_damaged_test_variable_changes_nothing() {
    let e = Env::new();
    for set in [None, Some("junk")] {
        let (line, json, said) = e.disk(|cmd| {
            match set {
                Some(set) => cmd.env(DISK, set),
                None => cmd.env_remove(DISK),
            };
        });
        assert!(line.ends_with(" GiB free"), "{line}");
        assert!(json["free_bytes"].as_u64().unwrap() > 0, "{json:#}");
        for figure in ["latency_ms", "requests_in_flight"] {
            let figure = json.get(figure).expect("each figure, measured or not");
            assert!(figure.is_null() || figure.as_f64().unwrap() >= 0.0);
            assert!(figure.is_null() || cfg!(target_os = "linux"), "{json:#}");
        }
        let ignored = "gatr: ignoring GATR_TEST_DISK=junk: not a reading of a disk\n";
        assert_eq!(said, if set.is_some() { ignored } else { "" });
    }
}

#[cfg(target_os = "linux")]
#[test]
fn where_there_is_no_disk_status_says_so_and_does_not_fail() {
    let e = Env::new();
    let (line, json, said) = e.disk(|cmd| {
        cmd.env_remove(DISK).current_dir("/proc");
    });
    assert_eq!(line, "disk: load not measured, free space not known");
    let unknown = serde_json::json!({
        "latency_ms": null,
        "requests_in_flight": null,
        "free_bytes": null,
    });
    assert_eq!(json, unknown);
    assert_eq!(said, "");
}
