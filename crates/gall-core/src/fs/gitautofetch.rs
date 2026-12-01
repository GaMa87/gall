//! Fetches the remotes in the background when the Git workspace opens, without disturbing it.
//!
//! The repository token covers every reference, so a plain `git fetch` that lands while the user
//! reviews an action would make that action fail with "Repository changed". The fetch is split:
//!
//! 1. [`fetch`] asks each remote for its branches (`ls-remote --heads`, all remotes at once) and
//!    maps them through the configured refspecs onto the remote-tracking references. When nothing
//!    differs, which is the usual case, the repository is not touched at all.
//! 2. Otherwise it downloads the objects with `git fetch --refmap= <remote> <sources>`, which
//!    stores objects and `FETCH_HEAD` but updates no reference: the token stays the same.
//! 3. [`apply`] moves the remote-tracking references in one `update-ref` transaction checked
//!    against their old values. It needs no network and takes milliseconds, so the workspace
//!    runs it when the user is not in the middle of something.
//!
//! It starts without any action of the user, so it only runs in a repository whose own
//! configuration cannot make Git start a program (see [`may_start_by_itself`]).
//!
//! Only forced refspecs from `refs/heads/` to `refs/remotes/` are followed (the default
//! `+refs/heads/*:refs/remotes/<remote>/*`), and deleted branches are pruned as by the Fetch
//! action. Tags are left to an explicit fetch.
use super::gitgraph::{git, root};
use crate::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A remote-tracking reference to create (`old` is `None`), move, or delete (`new` is `None`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefUpdate {
    pub name: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Incoming {
    /// Downloaded and ready for [`apply`]; empty when every remote was already up to date.
    pub updates: Vec<RefUpdate>,
    /// Remotes that could not be reached, with the reason.
    pub failed: Vec<(String, String)>,
    /// Not run: the repository was looked at less than [`QUIET`] ago, or its configuration
    /// does not allow Git to run there by itself.
    pub skipped: bool,
}

/// Names the program on the other side, whatever the configuration says.
const UPLOAD_PACK: &str = "--upload-pack=git-upload-pack";

/// Opening the workspace again within this time does not ask the remotes again.
const QUIET: Duration = Duration::from_secs(60);
static LAST: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);

fn failure(message: impl Into<String>) -> CoreError {
    CoreError::Other(message.into())
}

/// Looks for new commits on every remote and downloads them; see the module documentation.
/// `force` ignores [`QUIET`] (the user asked, or the network came back).
pub fn fetch(path: &Path, force: bool, cancel: &AtomicBool) -> Result<Incoming> {
    let root = root(path)?;
    if !may_start_by_itself(&root) {
        return Ok(Incoming {
            skipped: true,
            ..Incoming::default()
        });
    }
    {
        let mut last = LAST.lock().unwrap_or_else(|p| p.into_inner());
        let last = last.get_or_insert_with(HashMap::new);
        if !force && last.get(&root).is_some_and(|at| at.elapsed() < QUIET) {
            return Ok(Incoming {
                skipped: true,
                ..Incoming::default()
            });
        }
        last.insert(root.clone(), Instant::now());
    }
    let refspecs = refspecs(&root)?;
    if refspecs.is_empty() {
        return Ok(Incoming::default());
    }
    let local = tracking_refs(&root)?;
    // The remotes answer side by side: one slow remote does not hold up the others.
    let probes: Vec<(String, Result<BTreeMap<String, String>>)> = std::thread::scope(|scope| {
        let workers: Vec<_> = refspecs
            .keys()
            .map(|remote| {
                let root = &root;
                (
                    remote.clone(),
                    scope.spawn(move || remote_heads(root, remote, cancel)),
                )
            })
            .collect();
        workers
            .into_iter()
            .map(|(remote, worker)| {
                let result = worker
                    .join()
                    .unwrap_or_else(|_| Err(failure("Remote lookup failed.")));
                (remote, result)
            })
            .collect()
    });
    let mut incoming = Incoming::default();
    for (remote, heads) in probes {
        let heads = match heads {
            Ok(heads) => heads,
            Err(error) => {
                incoming.failed.push((remote, error.to_string()));
                continue;
            }
        };
        let specs = &refspecs[&remote];
        let updates = plan(specs, &heads, &local);
        if updates.is_empty() {
            continue;
        }
        let wanted: Vec<&str> = updates.iter().filter_map(|u| u.new.as_deref()).collect();
        if !wanted.is_empty() && !connected(&root, &wanted) {
            if let Err(error) = download(&root, &remote, &sources(specs, &updates), cancel) {
                incoming.failed.push((remote, error.to_string()));
                continue;
            }
            if !connected(&root, &wanted) {
                // The remote moved between the two requests; the next look picks it up.
                incoming.failed.push((
                    remote,
                    "The remote changed while it was fetched.".to_owned(),
                ));
                continue;
            }
        }
        incoming.updates.extend(updates);
    }
    Ok(incoming)
}

/// Moves the remote-tracking references found by [`fetch`], all or none, and only where they
/// still are what [`fetch`] saw (another fetch may have moved them meanwhile).
pub fn apply(path: &Path, updates: &[RefUpdate]) -> Result<()> {
    let _busy = super::gitfacts::mutating();
    let root = root(path)?;
    if !may_start_by_itself(&root) {
        return Err(failure(
            "The repository configuration changed. Use Fetch instead.",
        ));
    }
    let id = |id: &str| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit());
    let mut commands = String::new();
    for update in updates {
        let name = &update.name;
        let valid_name = name.starts_with("refs/remotes/")
            && !name.ends_with("/HEAD")
            && !name.contains("..")
            && !name
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c));
        if !valid_name
            || !update.old.as_deref().is_none_or(id)
            || !update.new.as_deref().is_none_or(id)
        {
            return Err(failure("Invalid remote-tracking reference update."));
        }
        commands.push_str(&match (&update.old, &update.new) {
            (Some(old), Some(new)) => format!("update {name} {new} {old}\n"),
            (None, Some(new)) => format!("create {name} {new}\n"),
            (Some(old), None) => format!("delete {name} {old}\n"),
            (None, None) => continue,
        });
    }
    let wanted: Vec<&str> = updates.iter().filter_map(|u| u.new.as_deref()).collect();
    if !wanted.is_empty() && !connected(&root, &wanted) {
        return Err(failure(
            "The fetched commits are no longer complete. Fetch again.",
        ));
    }
    if commands.is_empty() {
        return Ok(());
    }
    super::gitjournal::update_refs(&root, &commands)
}

/// Whether Git may contact the remotes of this repository without the user asking. The
/// configuration inside a repository from someone else, such as an unpacked archive, can
/// name programs that Git starts while it fetches (`remote.<name>.uploadpack`,
/// `credential.helper`, `core.gitProxy` and others). So every setting of the repository
/// itself, included files too, has to be known as harmless here: a new or unknown one
/// counts as unsafe. The user's own and the system's settings are trusted. The Fetch
/// action is not limited by this.
fn may_start_by_itself(root: &Path) -> bool {
    git(root, &["config", "--list", "--show-scope", "-z"])
        .is_ok_and(|list| repository_settings_are_harmless(&list))
}

/// `list` is `git config --list --show-scope -z`: a scope, then `key\nvalue`, each ended by
/// NUL. A key without `=` has no value line.
fn repository_settings_are_harmless(list: &str) -> bool {
    let mut fields = list.split('\0');
    while let (Some(scope), Some(setting)) = (fields.next(), fields.next()) {
        if matches!(scope, "local" | "worktree") {
            let (key, value) = setting.split_once('\n').unwrap_or((setting, ""));
            if !is_harmless(key, value) {
                return false;
            }
        }
    }
    true
}

/// Git prints section and variable names in lower case; the name between them keeps its case.
fn is_harmless(key: &str, value: &str) -> bool {
    let Some((section, rest)) = key.split_once('.') else {
        return false;
    };
    let name = rest.rsplit('.').next().unwrap_or(rest);
    match section {
        // `fsmonitor` and `hookspath` are replaced on the command line of every call here.
        "core" => matches!(
            name,
            "repositoryformatversion"
                | "filemode"
                | "bare"
                | "logallrefupdates"
                | "ignorecase"
                | "precomposeunicode"
                | "symlinks"
                | "autocrlf"
                | "eol"
                | "safecrlf"
                | "quotepath"
                | "longpaths"
                | "protecthfs"
                | "protectntfs"
                | "untrackedcache"
                | "fsmonitor"
                | "hookspath"
                | "commitgraph"
                | "multipackindex"
                | "sparsecheckout"
                | "sparsecheckoutcone"
                | "splitindex"
                | "preloadindex"
                | "fscache"
                | "excludesfile"
                | "attributesfile"
                | "editor"
                | "pager"
                | "abbrev"
                | "compression"
                | "loosecompression"
                | "bigfilethreshold"
                | "whitespace"
                | "trustctime"
                | "checkstat"
                | "sharedrepository"
                | "worktree"
        ),
        "remote" => match name {
            // `<helper>::<address>` makes Git run the program `git-remote-<helper>`.
            "url" | "pushurl" => !names_a_remote_helper(value),
            "fetch" | "push" | "prune" | "prunetags" | "tagopt" | "mirror" | "pushdefault"
            | "followremotehead" | "skipdefaultupdate" | "skipfetchall" | "gh-resolved"
            | "promisor" | "partialclonefilter" => true,
            _ => false,
        },
        // The included settings are listed too and checked like the others.
        "include" | "includeif" => name == "path",
        "credential" => matches!(name, "username" | "usehttppath"),
        // Used by other commands only; none of these runs during a fetch.
        "advice" | "alias" | "apply" | "blame" | "branch" | "color" | "column" | "commit"
        | "diff" | "difftool" | "extensions" | "feature" | "filter" | "format" | "gc"
        | "gitflow" | "gui" | "index" | "init" | "lfs" | "log" | "maintenance" | "merge"
        | "mergetool" | "notes" | "pack" | "pull" | "push" | "rebase" | "rerere" | "stash"
        | "status" | "submodule" | "tag" | "user" | "versionsort" | "worktree" => true,
        // `url.*.insteadOf` rewrites addresses; `http`, `ssh`, `protocol`, `fetch` and
        // `transfer` change how Git connects; anything else is unknown.
        _ => false,
    }
}

fn names_a_remote_helper(address: &str) -> bool {
    address.split_once("::").is_some_and(|(helper, _)| {
        !helper.is_empty()
            && helper
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
    })
}

/// A refspec of `remote.<name>.fetch`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refspec {
    force: bool,
    negative: bool,
    src: String,
    dst: Option<String>,
}

fn parse_refspec(text: &str) -> Option<Refspec> {
    let (negative, text) = match text.strip_prefix('^') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (force, text) = match text.strip_prefix('+') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (src, dst) = match text.split_once(':') {
        Some((src, dst)) => (src, Some(dst.to_owned()).filter(|d| !d.is_empty())),
        None => (text, None),
    };
    (!src.is_empty()).then(|| Refspec {
        force,
        negative,
        src: src.to_owned(),
        dst,
    })
}

impl Refspec {
    /// Followed in the background: forced, from branches onto remote-tracking references.
    fn followed(&self) -> bool {
        self.force
            && !self.negative
            && self.src.starts_with("refs/heads/")
            && self
                .dst
                .as_deref()
                .is_some_and(|dst| dst.starts_with("refs/remotes/"))
            && self.src.matches('*').count()
                == self.dst.as_deref().map_or(0, |d| d.matches('*').count())
            && self.src.matches('*').count() <= 1
    }
}

/// `name` matched against `from` (at most one `*`, which matches any text including `/`) and
/// written in the shape of `to`.
fn map_name(from: &str, to: &str, name: &str) -> Option<String> {
    match from.split_once('*') {
        Some((prefix, suffix)) => {
            let middle = name
                .strip_prefix(prefix)?
                .strip_suffix(suffix)
                .filter(|_| name.len() >= prefix.len() + suffix.len())?;
            Some(to.replacen('*', middle, 1))
        }
        None => (name == from).then(|| to.to_owned()),
    }
}

/// The updates that bring the remote-tracking references of one remote to `heads` (branch →
/// commit on the remote). `local` holds the non-symbolic remote-tracking references.
fn plan(
    specs: &[Refspec],
    heads: &BTreeMap<String, String>,
    local: &BTreeMap<String, String>,
) -> Vec<RefUpdate> {
    let excluded = |src: &str| {
        specs
            .iter()
            .filter(|s| s.negative)
            .any(|s| map_name(&s.src, "", src).is_some())
    };
    let followed: Vec<&Refspec> = specs.iter().filter(|s| s.followed()).collect();
    let mut desired = BTreeMap::new();
    for (src, id) in heads.iter().filter(|(src, _)| !excluded(src)) {
        if let Some(dst) = followed
            .iter()
            .find_map(|s| map_name(&s.src, s.dst.as_deref()?, src))
        {
            desired.entry(dst).or_insert_with(|| id.clone());
        }
    }
    let mut updates: Vec<RefUpdate> = desired
        .iter()
        .filter(|(dst, id)| local.get(*dst) != Some(id))
        .map(|(dst, id)| RefUpdate {
            name: dst.clone(),
            old: local.get(dst).cloned(),
            new: Some(id.clone()),
        })
        .collect();
    let pruned = local.iter().filter(|(name, _)| {
        !desired.contains_key(*name)
            && !name.ends_with("/HEAD")
            && followed.iter().any(|s| {
                s.dst
                    .as_deref()
                    .and_then(|dst| map_name(dst, &s.src, name))
                    .is_some_and(|src| !excluded(&src))
            })
    });
    updates.extend(pruned.map(|(name, id)| RefUpdate {
        name: name.clone(),
        old: Some(id.clone()),
        new: None,
    }));
    updates
}

/// The fetch refspecs of every remote, by remote name.
fn refspecs(root: &Path) -> Result<BTreeMap<String, Vec<Refspec>>> {
    // Exits with 1 when no remote has a fetch refspec.
    let text = git(
        root,
        &["config", "-z", "--get-regexp", r"^remote\..*\.fetch$"],
    )
    .unwrap_or_default();
    Ok(parse_config_refspecs(&text))
}

fn parse_config_refspecs(text: &str) -> BTreeMap<String, Vec<Refspec>> {
    let mut remotes: BTreeMap<String, Vec<Refspec>> = BTreeMap::new();
    for record in text.split('\0').filter(|r| !r.is_empty()) {
        let Some((key, value)) = record.split_once('\n') else {
            continue;
        };
        let Some(remote) = key
            .strip_prefix("remote.")
            .and_then(|k| k.strip_suffix(".fetch"))
            .filter(|r| !r.is_empty() && !r.starts_with('-'))
        else {
            continue;
        };
        if let Some(spec) = parse_refspec(value.trim()) {
            remotes.entry(remote.to_owned()).or_default().push(spec);
        }
    }
    remotes.retain(|_, specs| specs.iter().any(Refspec::followed));
    remotes
}

/// Remote-tracking references that are not symbolic (`refs/remotes/origin/HEAD` usually is).
fn tracking_refs(root: &Path) -> Result<BTreeMap<String, String>> {
    let text = git(
        root,
        &[
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(symref)",
            "refs/remotes/",
        ],
    )?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut parts = line.split('\0');
            let (name, id, symref) = (parts.next()?, parts.next()?, parts.next().unwrap_or(""));
            symref.is_empty().then(|| (name.to_owned(), id.to_owned()))
        })
        .collect())
}

fn remote_heads(
    root: &Path,
    remote: &str,
    cancel: &AtomicBool,
) -> Result<BTreeMap<String, String>> {
    let bytes = super::gitnetwork::ls_remote(
        root,
        &["ls-remote", UPLOAD_PACK, "--heads", "--", remote],
        cancel,
    )?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(id, name)| matches!(id.len(), 40 | 64) && name.starts_with("refs/heads/"))
        .map(|(id, name)| (name.to_owned(), id.to_owned()))
        .collect())
}

/// The branches on the remote behind the created and moved references of `updates`.
fn sources(specs: &[Refspec], updates: &[RefUpdate]) -> Vec<String> {
    let followed: Vec<&Refspec> = specs.iter().filter(|s| s.followed()).collect();
    let sources: BTreeSet<String> = updates
        .iter()
        .filter(|u| u.new.is_some())
        .filter_map(|u| {
            followed
                .iter()
                .find_map(|s| map_name(s.dst.as_deref()?, &s.src, &u.name))
        })
        .collect();
    sources.into_iter().collect()
}

/// Downloads `sources` (branches of `remote`) without updating any reference: `--refmap=`
/// drops the configured destinations, so only the objects and `FETCH_HEAD` are written.
fn download(root: &Path, remote: &str, sources: &[String], cancel: &AtomicBool) -> Result<()> {
    // Bounded command lines (Windows allows 32 767 characters).
    for chunk in sources.chunks(100) {
        let mut args: Vec<String> = [
            "-c",
            "gc.auto=0",
            "-c",
            "maintenance.auto=false",
            "-c",
            "fetch.writeCommitGraph=false",
            "fetch",
            "--progress",
            "--refmap=",
            UPLOAD_PACK,
            "--no-tags",
            "--no-recurse-submodules",
            "--",
            remote,
        ]
        .map(str::to_owned)
        .to_vec();
        args.extend(chunk.iter().cloned());
        let (success, output) = super::gitnetwork::transfer(root, &args, cancel, &|_| {})?;
        if !success {
            return Err(failure(output.trim().to_owned()));
        }
    }
    Ok(())
}

/// Every commit in `ids` is present with all its history down to known references.
fn connected(root: &Path, ids: &[&str]) -> bool {
    ids.chunks(200).all(|chunk| {
        let mut args = vec!["rev-list", "--quiet"];
        args.extend(chunk);
        args.extend(["--not", "--all"]);
        git(root, &args).is_ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(text: &str) -> Refspec {
        parse_refspec(text).unwrap()
    }

    fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn plan_creates_moves_and_prunes_only_followed_references() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let c = "c".repeat(40);
        let specs = [
            spec("+refs/heads/*:refs/remotes/origin/*"),
            spec("^refs/heads/secret/*"),
        ];
        let heads = map(&[
            ("refs/heads/main", &b),
            ("refs/heads/new/topic", &c),
            ("refs/heads/secret/x", &a),
        ]);
        let local = map(&[
            ("refs/remotes/origin/main", &a),
            ("refs/remotes/origin/gone", &a),
            ("refs/remotes/origin/secret/y", &a),
            ("refs/remotes/upstream/main", &a),
        ]);
        let updates = plan(&specs, &heads, &local);
        assert_eq!(
            updates,
            vec![
                RefUpdate {
                    name: "refs/remotes/origin/main".into(),
                    old: Some(a.clone()),
                    new: Some(b)
                },
                RefUpdate {
                    name: "refs/remotes/origin/new/topic".into(),
                    old: None,
                    new: Some(c)
                },
                RefUpdate {
                    name: "refs/remotes/origin/gone".into(),
                    old: Some(a),
                    new: None
                },
            ]
        );
        assert!(plan(
            &specs,
            &map(&[("refs/heads/main", &"a".repeat(40))]),
            &map(&[("refs/remotes/origin/main", &"a".repeat(40))])
        )
        .is_empty());
    }

    #[test]
    fn unforced_or_unusual_refspecs_are_not_followed() {
        assert!(!spec("refs/heads/*:refs/remotes/origin/*").followed());
        assert!(!spec("+refs/pull/*:refs/remotes/origin/pr/*").followed());
        assert!(!spec("+refs/heads/*:refs/heads/*").followed());
        assert!(!spec("+refs/heads/main").followed());
        assert!(spec("+refs/heads/main:refs/remotes/origin/main").followed());
        let parsed = parse_config_refspecs(
            "remote.origin.fetch\n+refs/heads/*:refs/remotes/origin/*\0remote.a.b.fetch\n+refs/heads/x:refs/remotes/a.b/x\0remote.mirror.fetch\nrefs/heads/*:refs/remotes/mirror/*\0",
        );
        assert_eq!(parsed.keys().collect::<Vec<_>>(), ["a.b", "origin"]);
    }

    #[test]
    fn only_known_repository_settings_let_the_fetch_start() {
        let list = |scope: &str, setting: &str| format!("{scope}\0{setting}\0");
        // What `git clone` and everyday work write, plus anything of the user's own.
        let usual = [
            "core.repositoryformatversion\n0",
            "core.filemode\ntrue",
            "core.hookspath\n.husky",
            "remote.origin.url\ngit@github.com:o/r.git",
            "remote.origin.url\nssh://[::1]/r.git",
            "remote.origin.fetch\n+refs/heads/*:refs/remotes/origin/*",
            "branch.main.remote\norigin",
            "filter.lfs.process\ngit-lfs filter-process",
            "user.email\na@example.com",
            "includeif.gitdir:~/x/.path\n~/.x",
            "core.bare",
        ];
        let all: String = usual.iter().map(|s| list("local", s)).collect();
        assert!(repository_settings_are_harmless(&all));
        assert!(repository_settings_are_harmless(&list(
            "global",
            "credential.helper\nstore"
        )));
        for setting in [
            "remote.origin.uploadpack\nrun me",
            "remote.origin.receivepack\nrun me",
            "remote.origin.vcs\nx",
            "remote.origin.url\next::sh -c id",
            "remote.origin.url\nfoo::bar",
            "credential.helper\n!run me",
            "credential.https://example.com.helper\n!run me",
            "core.sshcommand\nrun me",
            "core.gitproxy\nrun me",
            "core.askpass\nrun me",
            "core.alternaterefscommand\nrun me",
            "core.somethingnew\n1",
            "url.foo::.insteadof\nhttps://",
            "http.cookiefile\n/tmp/x",
            "protocol.foo.allow\nalways",
            "unknown.key\n1",
        ] {
            for scope in ["local", "worktree"] {
                assert!(
                    !repository_settings_are_harmless(&(all.clone() + &list(scope, setting))),
                    "{scope} {setting}"
                );
            }
        }
    }

    /// A repository whose configuration names a program: nothing is run by itself, also
    /// when the setting comes from a file the configuration includes.
    #[cfg(unix)]
    #[test]
    fn a_repository_that_names_a_program_is_not_contacted() {
        let base = tempfile::tempdir().unwrap();
        let (other, mine) = (base.path().join("other"), base.path().join("mine"));
        for dir in [&other, &mine] {
            std::fs::create_dir(dir).unwrap();
            repo_git(dir, &["init", "-q", "-b", "main"]);
            configure(dir);
            repo_git(dir, &["commit", "-qm", "x", "--allow-empty"]);
        }
        repo_git(&mine, &["remote", "add", "origin", other.to_str().unwrap()]);
        let cancel = AtomicBool::new(false);
        let allowed = fetch(&mine, true, &cancel).unwrap();
        assert!(
            !allowed.skipped && !allowed.updates.is_empty(),
            "{allowed:?}"
        );

        let ran = base.path().join("ran");
        let program = format!("touch '{}'; git-upload-pack", ran.display());
        repo_git(&mine, &["config", "remote.origin.uploadpack", &program]);
        assert!(fetch(&mine, true, &cancel).unwrap().skipped);
        assert!(apply(&mine, &allowed.updates).is_err());

        repo_git(&mine, &["config", "--unset", "remote.origin.uploadpack"]);
        std::fs::write(
            mine.join(".git/more"),
            format!("[remote \"origin\"]\n\tuploadpack = \"{program}\"\n"),
        )
        .unwrap();
        repo_git(&mine, &["config", "include.path", "more"]);
        assert!(fetch(&mine, true, &cancel).unwrap().skipped);
        assert!(!ran.exists());

        // A hook needs no setting: neither the download nor the reference update runs it.
        repo_git(&mine, &["config", "--unset", "include.path"]);
        let hook = mine.join(".git/hooks/reference-transaction");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let incoming = fetch(&mine, true, &cancel).unwrap();
        apply(&mine, &incoming.updates).unwrap();
        assert!(!ran.exists());
    }

    fn repo_git(dir: &Path, args: &[&str]) -> String {
        git(dir, args).unwrap()
    }

    fn configure(dir: &Path) {
        repo_git(dir, &["config", "user.name", "Test"]);
        repo_git(dir, &["config", "user.email", "test@example.com"]);
        repo_git(dir, &["config", "core.autocrlf", "false"]);
    }

    #[test]
    fn fetch_downloads_without_changing_the_token_and_apply_moves_the_references() {
        let base = tempfile::tempdir().unwrap();
        let bare = base.path().join("remote.git");
        let other = base.path().join("other");
        let mine = base.path().join("mine");
        std::fs::create_dir_all(&other).unwrap();
        repo_git(
            base.path(),
            &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
        );
        repo_git(&other, &["init", "-q", "-b", "main"]);
        configure(&other);
        std::fs::write(other.join("file"), "one").unwrap();
        repo_git(&other, &["add", "."]);
        repo_git(&other, &["commit", "-qm", "one"]);
        repo_git(&other, &["remote", "add", "origin", bare.to_str().unwrap()]);
        repo_git(
            &other,
            &["push", "-q", "origin", "main", "main:refs/heads/old"],
        );
        repo_git(
            base.path(),
            &[
                "clone",
                "-q",
                bare.to_str().unwrap(),
                mine.to_str().unwrap(),
            ],
        );
        configure(&mine);
        let cancel = AtomicBool::new(false);

        // Nothing new: the remotes are asked, nothing is downloaded or changed.
        let quiet = fetch(&mine, true, &cancel).unwrap();
        assert!(quiet.updates.is_empty() && quiet.failed.is_empty());
        assert!(fetch(&mine, false, &cancel).unwrap().skipped);

        std::fs::write(other.join("file"), "two").unwrap();
        repo_git(&other, &["commit", "-qam", "two"]);
        repo_git(
            &other,
            &[
                "push",
                "-q",
                "origin",
                "main",
                "main:refs/heads/topic",
                ":refs/heads/old",
            ],
        );
        let tip = repo_git(&other, &["rev-parse", "HEAD"]).trim().to_owned();

        let token = super::super::gitrepository::snapshot(&mine).unwrap().token;
        let incoming = fetch(&mine, true, &cancel).unwrap();
        assert!(incoming.failed.is_empty(), "{:?}", incoming.failed);
        let mut names: Vec<_> = incoming.updates.iter().map(|u| u.name.as_str()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "refs/remotes/origin/main",
                "refs/remotes/origin/old",
                "refs/remotes/origin/topic"
            ]
        );
        assert_eq!(
            super::super::gitrepository::snapshot(&mine).unwrap().token,
            token
        );
        repo_git(&mine, &["cat-file", "-e", &format!("{tip}^{{commit}}")]);

        apply(&mine, &incoming.updates).unwrap();
        assert_eq!(
            repo_git(&mine, &["rev-parse", "refs/remotes/origin/main"]).trim(),
            tip
        );
        assert_eq!(
            repo_git(&mine, &["rev-parse", "refs/remotes/origin/topic"]).trim(),
            tip
        );
        assert!(git(
            &mine,
            &["rev-parse", "--verify", "-q", "refs/remotes/origin/old"]
        )
        .is_err());
        assert!(fetch(&mine, true, &cancel).unwrap().updates.is_empty());
        // Applying the same updates again finds the references moved and changes nothing.
        assert!(apply(&mine, &incoming.updates).is_err());
        assert!(apply(
            &mine,
            &[RefUpdate {
                name: "refs/heads/main".into(),
                old: None,
                new: Some(tip)
            }]
        )
        .is_err());
    }
}
