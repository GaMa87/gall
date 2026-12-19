//! Whether Git may run a repository's hooks.
//!
//! A hook is a program that comes with the repository folder, so Gall runs none until the user
//! allows them for that repository ([`allow`], kept in Gall's own settings: nothing inside a
//! repository can turn them on). Once allowed, the commands the user starts (commit, merge,
//! rebase, switch, push…) run with the repository's hooks as in a terminal. Everything else
//! (status, history, background fetch, the recovery references) never runs one.
//!
//! Hooks are files in the hooks folder (`core.hooksPath`) and, since Git 2.54, settings
//! (`hook.<name>.event` and `.command`). The folder is replaced by the null device; the settings
//! are switched off per event (`hook.<event>.enabled`), which older versions of Git ignore.

use super::gitgraph::{git, root};
use crate::util::sync::LockExt;
use crate::{CoreError, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The hooks Git runs in a local repository.
const EVENTS: [&str; 16] = [
    "pre-commit",
    "pre-merge-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "pre-rebase",
    "post-rewrite",
    "post-checkout",
    "post-merge",
    "pre-push",
    "applypatch-msg",
    "pre-applypatch",
    "post-applypatch",
    "reference-transaction",
    "post-index-change",
    "pre-auto-gc",
];

/// The repositories (see [`key`]) whose hooks may run.
static ALLOWED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Takes over the choices of the settings: repository → whether its hooks run.
pub fn allow(choices: &BTreeMap<String, bool>) {
    *ALLOWED.locked() = choices
        .iter()
        .filter(|(_, on)| **on)
        .map(|(repository, _)| repository.clone())
        .collect();
}

/// What names a repository in the settings: its common Git directory, the same for all its
/// worktrees, which share the hooks. A submodule has its own.
fn key(root: &Path) -> Option<String> {
    let common = super::gitfacts::common_dir(root)?;
    let common = crate::nav::path::canonicalize(&common).ok()?;
    Some(common.to_string_lossy().into_owned())
}

/// Whether the user allowed the hooks of the repository at `root` (a work tree root).
pub(super) fn allowed(root: &Path) -> bool {
    // Most users allow none: then nothing is read from the disk.
    if ALLOWED.locked().is_empty() {
        return false;
    }
    key(root).is_some_and(|key| ALLOWED.locked().contains(&key))
}

/// The arguments that keep Git from running any hook.
pub(super) fn off(dir: &Path) -> Vec<String> {
    let mut args = vec![
        "-c".to_owned(),
        format!("core.hooksPath={}", super::gitexec::null_device(dir)),
    ];
    for event in EVENTS {
        args.push("-c".to_owned());
        args.push(format!("hook.{event}.enabled=false"));
    }
    args
}

/// [`off`], or nothing for a command of the user's in a repository whose hooks are allowed.
pub(super) fn switches<S: AsRef<str>>(dir: &Path, args: &[S]) -> Vec<String> {
    if runs_hooks(args) && allowed(dir) {
        Vec::new()
    } else {
        off(dir)
    }
}

/// The commands that run hooks in a terminal and that Gall starts only for the user. Not
/// `fetch` (also a background call), nor `update-ref`, `add`, `stash` and `reset`, which Gall
/// runs for its own bookkeeping many times in one action.
fn runs_hooks<S: AsRef<str>>(args: &[S]) -> bool {
    let mut args = args.iter().map(AsRef::as_ref);
    let mut command = args.next();
    while command == Some("-c") {
        args.next();
        command = args.next();
    }
    match command {
        Some(
            "commit" | "merge" | "rebase" | "cherry-pick" | "revert" | "switch" | "checkout"
            | "push",
        ) => true,
        Some("worktree") => args.next() == Some("add"),
        Some("hook") => args.next() == Some("run"),
        _ => false,
    }
}

/// The hooks of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hooks {
    /// The name of the repository in the settings (see [`allow`]).
    pub repository: String,
    /// The events a hook is set up for, such as `commit-msg`.
    pub events: Vec<String>,
}

/// The hooks Git would run in the repository around `path`.
pub fn list(path: &Path) -> Result<Hooks> {
    let root = root(path)?;
    let repository =
        key(&root).ok_or_else(|| CoreError::Other("The Git directory is not readable".into()))?;
    // Fails when nothing matches, which is the usual case.
    let settings = git(
        &root,
        &[
            "config",
            "-z",
            "--show-scope",
            "--get-regexp",
            r"^(core\.hookspath|hook\..*\.(event|command|enabled))$",
        ],
    )
    .unwrap_or_default();
    let settings = own_settings(&settings);
    let folder = if settings.iter().any(|(key, _)| *key == "core.hookspath") {
        configured_folder(&root)
    } else {
        Some(Path::new(&repository).join("hooks"))
    };
    let configured = configured_events(&settings);
    let events = EVENTS
        .into_iter()
        .filter(|event| {
            configured.contains(event)
                || (!switched_off(&settings, event)
                    && folder
                        .as_deref()
                        .is_some_and(|folder| has_hook(folder, event)))
        })
        .map(str::to_owned)
        .collect();
    Ok(Hooks { repository, events })
}

/// `config -z --show-scope`: `scope NUL key LF value NUL`, without what Gall itself set on the
/// command line ([`off`]).
fn own_settings(text: &str) -> Vec<(&str, &str)> {
    let mut parts = text.split('\0');
    let mut settings = Vec::new();
    while let (Some(scope), Some(entry)) = (parts.next(), parts.next()) {
        if scope != "command" {
            // A key without `=` has no value and means true.
            settings.push(entry.split_once('\n').unwrap_or((entry, "true")));
        }
    }
    settings
}

/// The folder of `core.hooksPath`, with `~` resolved by the Git that runs the hooks.
fn configured_folder(root: &Path) -> Option<PathBuf> {
    let text = git(
        root,
        &[
            "config",
            "-z",
            "--show-scope",
            "--type=path",
            "--get-regexp",
            r"^core\.hookspath$",
        ],
    )
    .ok()?;
    let (_, value) = own_settings(&text).pop()?;
    Some(root.join(super::gitexec::host_path(root, value)))
}

fn is_false(value: &str) -> bool {
    ["false", "no", "off", "0", ""]
        .iter()
        .any(|word| value.eq_ignore_ascii_case(word))
}

/// `hook.<name>.<variable>` → (name, variable).
fn hook_setting(key: &str) -> Option<(&str, &str)> {
    key.strip_prefix("hook.")?.rsplit_once('.')
}

/// Whether `hook.<name>.enabled` is false; `name` is a hook or an event.
fn switched_off(settings: &[(&str, &str)], name: &str) -> bool {
    settings
        .iter()
        .rev()
        .find(|(key, _)| hook_setting(key) == Some((name, "enabled")))
        .is_some_and(|(_, value)| is_false(value))
}

/// The events of the hooks that are settings.
fn configured_events<'a>(settings: &[(&'a str, &'a str)]) -> BTreeSet<&'a str> {
    let mut hooks: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut commands = BTreeSet::new();
    for (key, value) in settings {
        match hook_setting(key) {
            // An empty value forgets the events before it.
            Some((name, "event")) if value.is_empty() => {
                hooks.remove(name);
            }
            Some((name, "event")) => {
                hooks.entry(name).or_default().insert(value);
            }
            Some((name, "command")) => {
                commands.insert(name);
            }
            _ => {}
        }
    }
    hooks
        .into_iter()
        .filter(|(name, _)| commands.contains(name) && !switched_off(settings, name))
        .flat_map(|(_, events)| events)
        .filter(|event| !switched_off(settings, event))
        .collect()
}

fn has_hook(folder: &Path, event: &str) -> bool {
    let file = folder.join(event);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Git leaves out a hook that is not executable.
        std::fs::metadata(&file)
            .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        file.is_file() || folder.join(format!("{event}.exe")).is_file()
    }
}

/// Whether the repository has a hook for `event` and the user allowed its hooks.
fn runs(root: &Path, event: &str) -> Result<bool> {
    Ok(allowed(root) && list(root)?.events.iter().any(|found| found == event))
}

/// Runs the hook for `event`; false when this Git cannot (`git hook` came with 2.36).
fn run(root: &Path, event: &str, args: &[&str]) -> Result<bool> {
    let command = [&["hook", "run", "--ignore-missing", event, "--"][..], args].concat();
    match git(root, &command) {
        Ok(_) => Ok(true),
        Err(error) if error.to_string().contains("git: 'hook'") => Ok(false),
        Err(error) => Err(error),
    }
}

/// The `pre-commit` hook, for staged changes that Gall commits without `git commit`. An error
/// when the hook refuses them.
pub(super) fn before_commit(root: &Path) -> Result<()> {
    if runs(root, "pre-commit")? {
        run(root, "pre-commit", &[])?;
    }
    Ok(())
}

/// `message` after the `commit-msg` hook, for a commit that Gall writes without `git commit`
/// (rewording or amending an older one) or that Git makes without this hook (a squash in a
/// rebase). Unchanged when the hooks are not allowed or there is none.
pub(super) fn commit_message(root: &Path, message: &str) -> Result<String> {
    if !runs(root, "commit-msg")? {
        return Ok(message.to_owned());
    }
    let io = |error: std::io::Error| {
        CoreError::Other(format!(
            "The message for the commit-msg hook could not be stored: {error}"
        ))
    };
    let dir = super::gitfacts::git_dir(root)
        .ok_or_else(|| CoreError::Other("The Git directory is not readable".into()))?;
    let dir = crate::nav::path::canonicalize(&dir).map_err(io)?;
    // Closed before the hook runs, so that it can replace the file on Windows too.
    let file = tempfile::Builder::new()
        .prefix("gall-commit-msg-")
        .tempfile_in(&dir)
        .map_err(io)?
        .into_temp_path();
    std::fs::write(&file, format!("{}\n", message.trim_end())).map_err(io)?;
    let argument = super::gitexec::path_arg(root, &file)
        .to_string_lossy()
        .into_owned();
    if !run(root, "commit-msg", &[&argument])? {
        return Ok(message.to_owned());
    }
    let changed = std::fs::read_to_string(&file).map_err(io)?;
    if changed.trim().is_empty() {
        return Err(CoreError::Other(
            "The commit-msg hook left an empty commit message".into(),
        ));
    }
    Ok(changed.trim_end().to_owned())
}

/// Git reports a failed `post-checkout` hook as a failure of the whole command, although the
/// checkout is complete. `reached` tells whether it is; the steps after it then still run, and
/// the returned text says what the hook reported.
pub(super) fn checkout_result<T>(
    root: &Path,
    result: Result<T>,
    reached: impl FnOnce() -> bool,
) -> Result<Option<String>> {
    match result {
        Ok(_) => Ok(None),
        Err(error) if allowed(root) && reached() => Ok(Some(format!(
            "The checkout is complete, but the post-checkout hook failed: {error}"
        ))),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The choices are shared by the whole process: each test only adds and removes its own.
    struct Allowed(String);
    impl Allowed {
        fn new(root: &Path) -> Self {
            let key = key(root).unwrap();
            ALLOWED.locked().insert(key.clone());
            Self(key)
        }
    }
    impl Drop for Allowed {
        fn drop(&mut self) {
            ALLOWED.locked().remove(&self.0);
        }
    }

    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        git(p, &["init", "-q", "-b", "main"]).unwrap();
        for (key, value) in [
            ("user.name", "Test"),
            ("user.email", "test@example.com"),
            ("core.autocrlf", "false"),
        ] {
            git(p, &["config", key, value]).unwrap();
        }
        dir
    }

    fn hook(root: &Path, event: &str, script: &str) {
        let file = root.join(".git/hooks").join(event);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn subject(root: &Path, revision: &str) -> String {
        git(root, &["log", "-1", "--format=%s", revision])
            .unwrap()
            .trim()
            .to_owned()
    }

    fn commit(root: &Path, message: &str) -> Result<()> {
        use crate::fs::gitworktree::{index_action, workspace, IndexAction};
        std::fs::write(root.join("a.txt"), message).unwrap();
        git(root, &["add", "a.txt"]).unwrap();
        let token = workspace(root).unwrap().token;
        index_action(root, IndexAction::Commit, None, message, &token)
    }

    #[test]
    fn only_commands_of_the_user_run_hooks() {
        for args in [
            &["commit", "-m", "x"][..],
            &["-c", "core.editor=true", "rebase", "--continue"],
            &["-c", "a=b", "-c", "c=d", "merge", "x"],
            &["push", "origin"],
            &["worktree", "add", "x"],
        ] {
            assert!(runs_hooks(args), "{args:?}");
        }
        for args in [
            &["status"][..],
            &["fetch", "origin"],
            &["update-ref", "HEAD"],
            &["log", "commit"],
            &["worktree", "list"],
            &["hook", "list"],
            &["-c", "commit"],
            &[],
        ] {
            assert!(!runs_hooks(args), "{args:?}");
        }
    }

    #[test]
    fn hooks_run_only_in_a_repository_that_is_allowed() {
        let (dir, other) = (repository(), repository());
        for p in [dir.path(), other.path()] {
            hook(p, "commit-msg", r#"printf 'ABC-1: from the hook\n' > "$1""#);
        }
        commit(dir.path(), "first").unwrap();
        assert_eq!(subject(dir.path(), "HEAD"), "first");
        let choice = Allowed::new(dir.path());
        commit(dir.path(), "second").unwrap();
        assert_eq!(subject(dir.path(), "HEAD"), "ABC-1: from the hook");
        commit(other.path(), "other").unwrap();
        assert_eq!(subject(other.path(), "HEAD"), "other");
        drop(choice);
        commit(dir.path(), "third").unwrap();
        assert_eq!(subject(dir.path(), "HEAD"), "third");
    }

    #[test]
    fn a_refusing_hook_stops_the_commit_and_its_output_is_shown() {
        let dir = repository();
        let p = dir.path();
        commit(p, "first").unwrap();
        hook(p, "pre-commit", "echo 'no tabs please' >&2; exit 1");
        let _choice = Allowed::new(p);
        let error = commit(p, "second").unwrap_err().to_string();
        assert!(error.contains("no tabs please"), "{error}");
        assert_eq!(subject(p, "HEAD"), "first");
        // What was staged stays staged.
        let staged = git(p, &["diff", "--cached", "--name-only"]).unwrap();
        assert_eq!(staged.trim(), "a.txt");
    }

    #[test]
    fn rewording_an_older_commit_runs_the_message_hook() {
        let dir = repository();
        let p = dir.path();
        for message in ["first", "second", "third"] {
            commit(p, message).unwrap();
        }
        hook(p, "commit-msg", r#"echo "$(cat "$1"): summary" > "$1""#);
        let _choice = Allowed::new(p);
        let reword = |message: &str| {
            let target = git(p, &["rev-parse", "HEAD~1"]).unwrap();
            let token = crate::fs::gitrepository::snapshot(p).unwrap().token;
            crate::fs::gitrewrite::reword(p, target.trim(), message, &token, Path::new(""))
        };
        reword("ABC-2").unwrap();
        assert_eq!(subject(p, "HEAD~1"), "ABC-2: summary");
        assert_eq!(subject(p, "HEAD"), "third");
        hook(p, "commit-msg", "echo refused >&2; exit 1");
        let error = reword("ABC-3").unwrap_err().to_string();
        assert!(error.contains("refused"), "{error}");
        assert_eq!(subject(p, "HEAD~1"), "ABC-2: summary");
        let left = std::fs::read_dir(p.join(".git"))
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("gall-commit"))
            .count();
        assert_eq!(left, 0);
    }

    #[test]
    fn a_typed_squash_message_passes_the_message_hook() {
        use crate::fs::gitrewrite::{squash_messages, RewriteAction, RewriteEntry};
        let dir = repository();
        let p = dir.path();
        commit(p, "first").unwrap();
        hook(p, "commit-msg", r#"echo "$(cat "$1"): summary" > "$1""#);
        let messages = || {
            let entry = |action, message: &str| RewriteEntry {
                id: String::new(),
                action,
                message: message.into(),
            };
            let entries = vec![
                // Git itself runs the hook for a reword; twice would complete it twice.
                entry(RewriteAction::Reword, "ABC-1"),
                entry(RewriteAction::Squash, "ABC-2"),
                entry(RewriteAction::Squash, ""),
            ];
            let entries = squash_messages(p, entries).unwrap();
            entries.into_iter().map(|e| e.message).collect::<Vec<_>>()
        };
        assert_eq!(messages(), ["ABC-1", "ABC-2", ""]);
        let _choice = Allowed::new(p);
        assert_eq!(messages(), ["ABC-1", "ABC-2: summary", ""]);
    }

    #[test]
    fn amending_an_older_commit_runs_the_commit_hooks() {
        let dir = repository();
        let p = dir.path();
        for message in ["ABC-1", "second", "third"] {
            commit(p, message).unwrap();
        }
        hook(p, "commit-msg", r#"echo "$(cat "$1"): summary" > "$1""#);
        let amend = || {
            let target = git(p, &["rev-parse", "HEAD~2"]).unwrap();
            let token = crate::fs::gitrepository::snapshot(p).unwrap().token;
            crate::fs::gitrewrite::amend_staged(p, target.trim(), &token)
        };
        let stage = |name: &str| {
            std::fs::write(p.join(name), name).unwrap();
            git(p, &["add", name]).unwrap();
        };
        stage("one.txt");
        amend().unwrap();
        assert_eq!(subject(p, "HEAD~2"), "ABC-1");
        let _choice = Allowed::new(p);
        stage("two.txt");
        amend().unwrap();
        assert_eq!(subject(p, "HEAD~2"), "ABC-1: summary");
        assert_eq!(subject(p, "HEAD"), "third");
        // A refusal changes nothing and keeps the changes staged.
        hook(p, "pre-commit", "echo 'no tabs please' >&2; exit 1");
        stage("three.txt");
        let head = git(p, &["rev-parse", "HEAD"]).unwrap();
        let error = amend().unwrap_err().to_string();
        assert!(error.contains("no tabs please"), "{error}");
        // A hook that stages more asks for another look instead of leaving it out.
        hook(p, "pre-commit", "echo more > more.txt; git add more.txt");
        let error = amend().unwrap_err().to_string();
        assert!(error.contains("Review the staged changes"), "{error}");
        assert_eq!(git(p, &["rev-parse", "HEAD"]).unwrap(), head);
        let staged = git(p, &["diff", "--cached", "--name-only"]).unwrap();
        assert_eq!(
            staged.lines().collect::<Vec<_>>(),
            ["more.txt", "three.txt"]
        );
    }

    #[test]
    fn a_failing_post_checkout_hook_does_not_undo_the_switch() {
        let dir = repository();
        let p = dir.path();
        commit(p, "first").unwrap();
        git(p, &["branch", "topic"]).unwrap();
        hook(p, "post-checkout", "echo 'hook trouble' >&2; exit 1");
        let _choice = Allowed::new(p);
        let head = git(p, &["rev-parse", "HEAD"]).unwrap();
        let error = crate::fs::gitgraph::switch(p, "topic", true, "", "")
            .unwrap_err()
            .to_string();
        assert!(error.contains("checkout is complete"), "{error}");
        assert!(error.contains("hook trouble"), "{error}");
        let branch = git(p, &["symbolic-ref", "--short", "HEAD"]).unwrap();
        assert_eq!(branch.trim(), "topic");
        // A switch that Git refuses is reported as before.
        let error = crate::fs::gitgraph::switch(p, head.trim(), true, "", "")
            .unwrap_err()
            .to_string();
        assert!(!error.contains("checkout is complete"), "{error}");
    }

    #[test]
    fn the_hooks_of_a_repository_are_listed() {
        let dir = repository();
        let p = dir.path();
        let _ = std::fs::remove_dir_all(p.join(".git/hooks"));
        assert!(list(p).unwrap().events.is_empty());
        hook(p, "commit-msg", "true");
        std::fs::write(p.join(".git/hooks/pre-push.sample"), "x").unwrap();
        std::fs::write(p.join(".git/hooks/jira_credentials.yml"), "x").unwrap();
        let found = list(p).unwrap();
        assert_eq!(found.events, ["commit-msg"]);
        assert_eq!(Some(found.repository), key(p));
        // Another folder replaces the usual one.
        std::fs::create_dir(p.join("my hooks")).unwrap();
        std::fs::rename(
            p.join(".git/hooks/commit-msg"),
            p.join("my hooks/pre-commit"),
        )
        .unwrap();
        git(p, &["config", "core.hooksPath", "my hooks"]).unwrap();
        assert_eq!(list(p).unwrap().events, ["pre-commit"]);
    }

    #[test]
    fn hooks_in_settings_are_read_like_git_does() {
        let text = "local\0hook.lint.event\npre-commit\0local\0hook.lint.event\npre-push\0local\0hook.lint.command\nlint\0\
                    local\0hook.off.event\npost-merge\0local\0hook.off.command\nx\0local\0hook.off.enabled\nfalse\0\
                    local\0hook.bare.event\npost-commit\0command\0hook.pre-commit.enabled\nfalse\0\
                    global\0hook.pre-push.enabled\noff\0";
        let settings = own_settings(text);
        assert_eq!(
            configured_events(&settings).into_iter().collect::<Vec<_>>(),
            ["pre-commit"]
        );
        assert!(switched_off(&settings, "pre-push"));
    }

    #[test]
    fn a_worktree_shares_the_choice_of_its_repository() {
        let dir = repository();
        let p = dir.path();
        commit(p, "first").unwrap();
        let place = tempfile::tempdir().unwrap();
        let tree = place.path().join("tree");
        git(
            p,
            &["worktree", "add", "-q", "--detach", &tree.to_string_lossy()],
        )
        .unwrap();
        assert_eq!(key(p), key(&tree));
    }

    /// Git 2.54 and newer read hooks from the settings, which `core.hooksPath` does not cover.
    #[test]
    fn hooks_in_settings_run_only_when_allowed() {
        let dir = repository();
        let p = dir.path();
        commit(p, "first").unwrap();
        git(p, &["config", "hook.probe.event", "pre-commit"]).unwrap();
        git(p, &["config", "hook.probe.command", "echo ran >ran.txt"]).unwrap();
        commit(p, "second").unwrap();
        assert!(!p.join("ran.txt").exists());
        let supported = std::process::Command::new(crate::fs::gitstatus::program())
            .arg("-C")
            .arg(p)
            .args(["hook", "list", "pre-commit"])
            .output()
            .is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains("probe"));
        if !supported {
            return; // This Git knows no hooks in settings.
        }
        let _choice = Allowed::new(p);
        commit(p, "third").unwrap();
        assert!(p.join("ran.txt").exists());
    }
}
