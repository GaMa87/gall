//! Keeps commits from being collected without any reference leading to them.
//!
//! Recovery copies and what an undo needs used to be references under `refs/gall/`. Every tool that
//! walks all references (`git log --all`, GitLens) then showed replaced commits as if its reflog
//! view were on. Now the commits are in the reflog of two references, which themselves name a tree:
//! `git gc` keeps what a reflog names, while a walk of all references ignores a tree. Only a walk
//! that asks for reflogs (`git log --reflog`, Gall's Reflog view) finds the commits.
use super::gitgraph::git;
use crate::Result;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Which reflog keeps a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Log {
    /// Recovery copies; never removed by Gall.
    Recovery,
    /// What undo and redo need; trimmed together with the operation journal.
    Undo,
}

impl Log {
    pub(super) const fn reference(self) -> &'static str {
        match self {
            Log::Recovery => "refs/gall/recovery-log",
            Log::Undo => "refs/gall/undo-log",
        }
    }
}

/// Git drops reflog entries after 30 or 90 days unless the repository says otherwise.
pub(super) const EXPIRE: [&str; 2] = [
    "gc.refs/gall/*.reflogExpire",
    "gc.refs/gall/*.reflogExpireUnreachable",
];

static CONFIGURED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Tells Git once per repository never to expire these reflogs. Best effort: without it the
/// entries still live as long as those of any other reflog.
fn configure(root: &Path) {
    let mut done = CONFIGURED.lock().unwrap_or_else(|e| e.into_inner());
    let done = done.get_or_insert_with(HashSet::new);
    if done.contains(root) {
        return;
    }
    let written = super::gitadvanced::common_dir(root)
        .ok()
        .and_then(|dir| std::fs::read_to_string(dir.join("config")).ok())
        .and_then(|text| {
            let (_, section) = text.split_once("[gc \"refs/gall/*\"]")?;
            Some(section.contains("reflogExpireUnreachable"))
        })
        .unwrap_or(false);
    if written
        || EXPIRE
            .iter()
            .all(|key| git(root, &["config", "--local", key, "never"]).is_ok())
    {
        done.insert(root.to_path_buf());
    }
}

/// Keeps `ids` (commits) reachable through the reflog of `log`, with one Git process.
pub(super) fn keep(root: &Path, log: Log, ids: &[&str], message: &str) -> Result<()> {
    let Some(last) = ids.last() else {
        return Ok(());
    };
    configure(root);
    let name = log.reference();
    let tree = format!("{last}^{{tree}}");
    // One transaction each: a transaction can move a reference only once.
    let commands: String = ids
        .iter()
        .copied()
        .chain([tree.as_str()])
        .map(|id| format!("start\nupdate {name} {id}\ncommit\n"))
        .collect();
    if super::gitjournal::update_refs_logged(root, &commands, Some(message)).is_ok() {
        return Ok(());
    }
    // Git before 2.31 takes one transaction per process. Doing a part twice is harmless.
    for id in ids.iter().copied().chain([tree.as_str()]) {
        git(
            root,
            &[
                "-c",
                LOCK_WAIT,
                "update-ref",
                "--no-deref",
                "--create-reflog",
                "-m",
                message,
                name,
                id,
            ],
        )?;
    }
    Ok(())
}

/// Two worktrees may keep something at the same time; Git itself waits only 0.1 s for the lock.
pub(super) const LOCK_WAIT: &str = "core.filesRefLockTimeout=5000";

/// Forgets what the undo log took in before `time` (seconds since 1970).
pub(super) fn trim_undo(root: &Path, time: i64) {
    let _ = git(
        root,
        &[
            "reflog",
            "expire",
            &format!("--expire=@{time} +0000"),
            &format!("--expire-unreachable=@{time} +0000"),
            Log::Undo.reference(),
        ],
    );
}

/// Where earlier versions of Gall kept commits.
const OLD: [&str; 5] = [
    "refs/gall/recovery/",
    "refs/gall/journal/",
    "refs/gall/pull/",
    "refs/gall/wip/",
    "refs/gall/wip-kept/",
];

static SETTLED: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Runs [`migrate`] once per repository, before the first load reads its references: a load that
/// runs next to it sees them change on every attempt and fails. Loads that start meanwhile wait.
/// Best effort, and without a process where Git's files show that there is nothing to move.
pub(super) fn settle(root: &Path) {
    let mut settled = SETTLED.lock().unwrap_or_else(|e| e.into_inner());
    let settled = settled.get_or_insert_with(HashSet::new);
    if !settled.insert(root.to_path_buf()) || !super::gitfacts::may_have_refs(root, &OLD) {
        return;
    }
    let _busy = super::gitfacts::mutating();
    let _ = migrate(root);
}

/// Moves the references that earlier versions of Gall left behind into the reflogs. A reference is
/// deleted only once its commit is kept, and only if it still names that commit.
fn migrate(root: &Path) -> Result<()> {
    let format = "--format=%(refname) %(objectname) %(objecttype) %(creatordate:unix)";
    let listed = git(root, &[&["for-each-ref", format][..], &OLD].concat())?;
    let (mut recovery, mut undo, mut changes) = (Vec::new(), Vec::new(), String::new());
    for line in listed.lines() {
        let mut parts = line.split(' ');
        let (Some(name), Some(id), Some("commit")) = (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let created = parts.next().and_then(|t| t.parse().ok()).unwrap_or(0);
        if name.starts_with("refs/gall/journal/") || name.starts_with("refs/gall/pull/") {
            undo.push(id);
        } else {
            recovery.push(id);
        }
        if let Some(branch) = name.strip_prefix("refs/gall/wip/") {
            let marker = super::gitwip::marker(branch, id, created);
            changes.push_str(&format!("update {marker} {id}^{{tree}}\n"));
        }
        changes.push_str(&format!("delete {name} {id}\n"));
    }
    if changes.is_empty() {
        return Ok(());
    }
    keep(root, Log::Recovery, &recovery, "Gall recovery")?;
    keep(root, Log::Undo, &undo, "Gall undo")?;
    super::gitjournal::update_refs(root, &changes)
}

/// The commits a log keeps, oldest first.
#[cfg(test)]
pub(super) fn kept(root: &Path, log: Log) -> Vec<String> {
    let file = super::gitadvanced::common_dir(root)
        .unwrap()
        .join("logs")
        .join(log.reference());
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split(' ').nth(1))
        .filter(|id| git(root, &["cat-file", "-t", id]).is_ok_and(|t| t.trim() == "commit"))
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
pub(super) fn recovered(root: &Path, id: &str) -> bool {
    kept(root, Log::Recovery)
        .iter()
        .any(|kept| kept == id.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        let p = d.path();
        git(p, &["init", "-q", "-b", "main"]).unwrap();
        for (key, value) in [("user.name", "T"), ("user.email", "t@example.com")] {
            git(p, &["config", key, value]).unwrap();
        }
        git(p, &["commit", "-q", "--allow-empty", "-m", "one"]).unwrap();
        d
    }

    /// A commit that nothing leads to, not even the reflog of HEAD.
    fn loose(p: &Path, subject: &str) -> String {
        git(
            p,
            &["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", subject],
        )
        .unwrap()
        .trim()
        .to_owned()
    }

    fn all(p: &Path) -> String {
        git(p, &["log", "--all", "--format=%H %D"]).unwrap()
    }

    #[test]
    fn kept_commits_survive_gc_and_no_walk_of_all_references_shows_them() {
        let d = repository();
        let p = d.path();
        let before = all(p);
        let (a, b, lost) = (loose(p, "a"), loose(p, "b"), loose(p, "lost"));
        keep(p, Log::Recovery, &[&a], "first").unwrap();
        keep(p, Log::Undo, &[&b], "second").unwrap();
        assert_eq!(all(p), before);
        let expire = [
            "-c",
            "gc.reflogExpire=now",
            "-c",
            "gc.reflogExpireUnreachable=now",
        ];
        git(p, &[&expire[..], &["gc", "-q", "--prune=now"]].concat()).unwrap();
        assert!(git(p, &["cat-file", "-e", &a]).is_ok());
        assert!(git(p, &["cat-file", "-e", &b]).is_ok());
        assert!(git(p, &["cat-file", "-e", &lost]).is_err());
        let reflog = git(p, &["log", "--all", "--reflog", "--format=%H"]).unwrap();
        assert!(reflog.contains(&a) && reflog.contains(&b));
    }

    #[test]
    fn old_references_are_moved_into_the_logs() {
        let d = repository();
        let p = d.path();
        let before = all(p);
        let ids: Vec<String> = ["r", "j", "w", "k", "p"].map(|s| loose(p, s)).into();
        for (name, id) in [
            format!("recovery/{}", ids[0]),
            format!("journal/{}", ids[1]),
            "wip/topic%2Fone".into(),
            "wip-kept/main/17".into(),
            "pull/12".into(),
        ]
        .iter()
        .zip(&ids)
        {
            git(p, &["update-ref", &format!("refs/gall/{name}"), id]).unwrap();
        }
        assert_ne!(all(p), before);
        migrate(p).unwrap();
        assert_eq!(all(p), before);
        let sorted = |mut list: Vec<String>| {
            list.sort();
            list
        };
        let pick = |at: &[usize]| sorted(at.iter().map(|i| ids[*i].clone()).collect());
        assert_eq!(sorted(kept(p, Log::Recovery)), pick(&[0, 2, 3]));
        assert_eq!(sorted(kept(p, Log::Undo)), pick(&[1, 4]));
        let wip = super::super::gitwip::list(p).unwrap();
        assert_eq!((wip.len(), wip[0].branch.as_str()), (1, "topic/one"));
        assert_eq!(wip[0].id, ids[2]);
        // Nothing is left to do.
        let refs = git(p, &["for-each-ref"]).unwrap();
        migrate(p).unwrap();
        assert_eq!(git(p, &["for-each-ref"]).unwrap(), refs);
    }

    #[test]
    fn the_undo_log_forgets_only_what_is_old() {
        let d = repository();
        let p = d.path();
        let (old, new) = (loose(p, "old"), loose(p, "new"));
        keep(p, Log::Undo, &[&old], "old").unwrap();
        let file = p.join(".git/logs").join(Log::Undo.reference());
        let aged: String = std::fs::read_to_string(&file)
            .unwrap()
            .lines()
            .map(|line| {
                let (head, message) = line.split_once('\t').unwrap();
                let mut words: Vec<&str> = head.split(' ').collect();
                let at = words.len() - 2;
                words[at] = "1500000000";
                format!("{}\t{message}\n", words.join(" "))
            })
            .collect();
        std::fs::write(&file, aged).unwrap();
        keep(p, Log::Undo, &[&new], "new").unwrap();
        trim_undo(p, 1_600_000_000);
        assert_eq!(kept(p, Log::Undo), [new]);
    }
}
