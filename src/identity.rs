//! Who is asking: the agent, its session, the repository it works in, and the
//! host. It is for display, but for one thing: waiting jobs take turns by
//! session, or by repository without one (`rank::FairnessKey`).

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use crate::rank::Priority;
use crate::state::{Owner, env_nonempty};
use crate::time;

fn env_string(name: &str) -> Option<String> {
    env_nonempty(name).map(|v| v.to_string_lossy().into_owned())
}

/// `GATR_AGENT`, else the harness the command runs under, else the user name.
///
/// Claude Code's `CLAUDECODE` is confirmed. `GEMINI_CLI` and `OPENCODE` are
/// best-effort: taken from reports of what those harnesses export, not
/// confirmed against their source. Codex sets no marker known to us.
pub fn agent() -> String {
    agent_from(env_string)
}

fn agent_from(get: impl Fn(&str) -> Option<String>) -> String {
    if let Some(agent) = get("GATR_AGENT") {
        return agent;
    }
    for (marker, name) in [
        ("CLAUDECODE", "claude"),
        ("GEMINI_CLI", "gemini"),
        ("OPENCODE", "opencode"),
    ] {
        if get(marker).is_some() {
            return name.to_owned();
        }
    }
    get("USER")
        .or_else(|| get("USERNAME"))
        .unwrap_or_else(|| "unknown".to_owned())
}

/// `GATR_SESSION`, else the harness's session id, else `-`.
///
/// `CLAUDE_CODE_SESSION_ID` is confirmed; `GEMINI_SESSION_ID` is best-effort,
/// as for [`agent`].
pub fn session() -> String {
    session_from(env_string)
}

fn session_from(get: impl Fn(&str) -> Option<String>) -> String {
    [
        "GATR_SESSION",
        "CLAUDE_CODE_SESSION_ID",
        "GEMINI_SESSION_ID",
    ]
    .into_iter()
    .find_map(get)
    .unwrap_or_else(|| "-".to_owned())
}

/// The machine's name, for display.
#[cfg(unix)]
pub fn host() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

/// The machine's name, for display.
#[cfg(windows)]
pub fn host() -> String {
    env_string("COMPUTERNAME").unwrap_or_else(|| "unknown".to_owned())
}

/// The repository `cwd` is in, as `owner/name` from its `origin` URL, read
/// from the git config without running git; else the work tree's directory
/// name; else `cwd`'s own name. `GIT_DIR` and `GIT_WORK_TREE` are honoured as
/// git honours them.
pub fn repo(cwd: &Path) -> String {
    repo_from(cwd, env_nonempty("GIT_DIR"), env_nonempty("GIT_WORK_TREE"))
}

fn repo_from(cwd: &Path, git_dir: Option<OsString>, work_tree: Option<OsString>) -> String {
    let Some((git_dir, top)) = find_git_dir(cwd, git_dir, work_tree) else {
        return base_name(cwd);
    };
    fs::read_to_string(config_path(&git_dir))
        .ok()
        .and_then(|config| origin_url(&config))
        .map_or_else(|| base_name(&top), |url| owner_name(&url))
}

/// The git directory and work tree top for `cwd`: `git_dir` (with
/// `work_tree`) when given, else the nearest `.git` directory, or `.git`
/// file pointing at one (`gitdir: PATH`, as a worktree or submodule has).
fn find_git_dir(
    cwd: &Path,
    git_dir: Option<OsString>,
    work_tree: Option<OsString>,
) -> Option<(PathBuf, PathBuf)> {
    if let Some(git_dir) = git_dir {
        let top = work_tree.map_or_else(|| cwd.to_owned(), |t| cwd.join(t));
        return Some((cwd.join(git_dir), top));
    }
    cwd.ancestors().find_map(|dir| {
        let probe = dir.join(".git");
        if probe.is_dir() {
            return Some((probe, dir.to_owned()));
        }
        let text = fs::read_to_string(&probe).ok()?;
        let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
        (!target.is_empty()).then(|| (dir.join(target), dir.to_owned()))
    })
}

/// The config file that holds `git_dir`'s remotes: a linked worktree's
/// `commondir` names the main repository's git directory, whose config it
/// shares.
fn config_path(git_dir: &Path) -> PathBuf {
    if let Ok(common) = fs::read_to_string(git_dir.join("commondir")) {
        let common = git_dir.join(common.trim());
        let config = common.join("config");
        if config.is_file() {
            return config;
        }
    }
    git_dir.join("config")
}

/// The first `url` of `[remote "origin"]` in a git config file's text.
fn origin_url(config: &str) -> Option<String> {
    let mut in_origin = false;
    for line in config.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            // Section names are case-insensitive; subsection names are not.
            let header = header.split(']').next().unwrap_or_default().trim();
            in_origin = header
                .split_once(char::is_whitespace)
                .is_some_and(|(section, sub)| {
                    section.eq_ignore_ascii_case("remote") && sub.trim() == "\"origin\""
                });
            continue;
        }
        if !in_origin {
            continue;
        }
        if let Some((key, value)) = line.split_once('=')
            && key.trim().eq_ignore_ascii_case("url")
        {
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value);
            return Some(value.to_owned());
        }
    }
    None
}

/// `owner/name` from a remote URL (`https://host/owner/name.git`,
/// `git@host:owner/name`), or the URL itself when it has no such two parts.
fn owner_name(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    if let Some((prefix, name)) = trimmed.rsplit_once('/') {
        let owner = prefix.rsplit(['/', ':']).next().unwrap_or_default();
        if !owner.is_empty() && !name.is_empty() {
            return format!("{owner}/{name}");
        }
    }
    url.to_owned()
}

/// A path's last component, or the path itself when it has none (`/`).
fn base_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// A new id: `UTCTIME-HOST-PID-RANDOM`, with anything outside
/// [`crate::state::valid_id`]'s alphabet replaced by `_`.
pub fn new_id(host: &str) -> String {
    use std::hash::{BuildHasher, RandomState};
    // A fresh RandomState is seeded from the OS's randomness: enough to tell
    // apart two ids made in the same second by the same pid.
    let random = RandomState::new().hash_one(std::process::id()) as u32;
    let raw = format!(
        "{}-{host}-{}-{random:08x}",
        time::compact(time::now()),
        std::process::id()
    );
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// A new id that starts with `name`, for a test that registers a job: on Windows
/// the id names a job object, and with a fixed one a test would meet that of
/// another, which runs in a process of its own.
#[cfg(test)]
pub fn new_test_id(name: &str) -> String {
    format!("{name}-{}", new_id("h"))
}

/// The record describing this process doing `what` with `command`.
pub fn owner(id: String, host: String, what: Option<String>, command: &[OsString]) -> Owner {
    let cwd = env::current_dir().unwrap_or_default();
    Owner {
        id,
        agent: agent(),
        session: session(),
        host,
        repo: repo(&cwd),
        cwd: cwd.to_string_lossy().into_owned(),
        what: what.unwrap_or_default(),
        command: command
            .iter()
            .map(|w| w.to_string_lossy().into_owned())
            .collect(),
        pid: std::process::id(),
        started: time::now(),
        admitted: None,
        job_object: None,
        cpus: None,
        job_cpus: None,
        size: None,
        priority: Some(Priority::default()),
        priority_set_by: None,
        nested_in: None,
        gpu: None,
        slots: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn agent_prefers_the_override_then_the_harness_then_the_user() {
        assert_eq!(agent_from(env_of(&[("USER", "u")])), "u");
        assert_eq!(agent_from(env_of(&[("USERNAME", "w")])), "w");
        assert_eq!(agent_from(env_of(&[])), "unknown");
        assert_eq!(
            agent_from(env_of(&[("CLAUDECODE", "1"), ("USER", "u")])),
            "claude"
        );
        assert_eq!(agent_from(env_of(&[("GEMINI_CLI", "1")])), "gemini");
        assert_eq!(agent_from(env_of(&[("OPENCODE", "1")])), "opencode");
        assert_eq!(
            agent_from(env_of(&[("GATR_AGENT", "me"), ("CLAUDECODE", "1")])),
            "me"
        );
    }

    #[test]
    fn session_prefers_the_override_then_the_harness() {
        assert_eq!(session_from(env_of(&[])), "-");
        assert_eq!(
            session_from(env_of(&[("CLAUDE_CODE_SESSION_ID", "c")])),
            "c"
        );
        assert_eq!(session_from(env_of(&[("GEMINI_SESSION_ID", "g")])), "g");
        assert_eq!(
            session_from(env_of(&[
                ("GATR_SESSION", "s"),
                ("CLAUDE_CODE_SESSION_ID", "c")
            ])),
            "s"
        );
    }

    #[test]
    fn owner_name_from_remote_urls() {
        for (url, want) in [
            ("https://github.com/kryptic-sh/gatr.git", "kryptic-sh/gatr"),
            ("https://github.com/kryptic-sh/gatr/", "kryptic-sh/gatr"),
            ("git@github.com:kryptic-sh/gatr.git", "kryptic-sh/gatr"),
            ("ssh://git@host:22/o/n", "o/n"),
            ("/srv/git/repo.git", "git/repo"),
            ("repo", "repo"),
        ] {
            assert_eq!(owner_name(url), want, "{url}");
        }
    }

    #[test]
    fn origin_url_reads_only_the_origin_section() {
        let config = "\
[core]
\turl = nope
[remote \"upstream\"]
\turl = https://example.com/up/stream
; comment
[Remote \"origin\"] # trailing
\tfetch = +refs/heads/*:refs/remotes/origin/*
\tURL = \"git@example.com:o/n.git\"
\turl = https://example.com/second/url
";
        assert_eq!(
            origin_url(config).as_deref(),
            Some("git@example.com:o/n.git")
        );
        assert_eq!(origin_url("[remote \"Origin\"]\nurl = x\n"), None);
        assert_eq!(origin_url(""), None);
    }

    #[test]
    fn repo_follows_gitdir_files_and_commondir() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        let git = main.join(".git");
        fs::create_dir_all(git.join("worktrees").join("wt")).unwrap();
        fs::write(
            git.join("config"),
            "[remote \"origin\"]\n\turl = https://github.com/o/main.git\n",
        )
        .unwrap();
        let sub = main.join("src").join("deep");
        fs::create_dir_all(&sub).unwrap();
        assert_eq!(repo_from(&sub, None, None), "o/main");

        // A linked worktree: `.git` is a file naming its git dir, whose
        // `commondir` points back at the main repository's.
        let wt = tmp.path().join("wt");
        fs::create_dir_all(&wt).unwrap();
        let wt_git = git.join("worktrees").join("wt");
        fs::write(wt.join(".git"), format!("gitdir: {}\n", wt_git.display())).unwrap();
        fs::write(wt_git.join("commondir"), "../..\n").unwrap();
        assert_eq!(repo_from(&wt, None, None), "o/main");

        // No origin: the work tree's directory name.
        let bare = tmp.path().join("plain");
        fs::create_dir_all(bare.join(".git")).unwrap();
        fs::create_dir_all(bare.join("x")).unwrap();
        assert_eq!(repo_from(&bare.join("x"), None, None), "plain");

        // GIT_DIR and GIT_WORK_TREE name them outright.
        assert_eq!(
            repo_from(&bare, Some(git.clone().into()), Some(main.clone().into())),
            "o/main"
        );
        assert_eq!(
            repo_from(
                &bare,
                Some(bare.join(".git").into()),
                Some(wt.clone().into())
            ),
            "wt"
        );
    }

    #[test]
    fn new_ids_are_valid_and_differ() {
        let a = new_id("my host/x");
        let b = new_id("my host/x");
        assert!(crate::state::valid_id(&a), "{a}");
        assert!(a.contains("-my_host_x-"), "{a}");
        assert_ne!(a, b);
    }
}
