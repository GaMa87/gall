//! Repository maintenance: the installed Git and its newest release, the size of the object
//! database, lock files that a crashed Git left behind, lost objects, and Git's scheduled
//! background maintenance. Read only when the Maintenance tab of the repository tools opens.
use super::gitadvanced::{
    branch_name, concrete_commit, main_and_common, run_idle, worktree_git_dir, Request,
};
use super::gitgraph::{git, joined, root};
use crate::util::sync::LockExt;
use crate::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

fn fail(message: impl Into<String>) -> CoreError {
    CoreError::Other(message.into())
}

/// Where the installed Git comes from, which decides how it is updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum GitKind {
    GitForWindows,
    Apple,
    Homebrew,
    MacPorts,
    Wsl,
    Linux,
    Other,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledGit {
    /// `2.47.1.windows.1`, `2.39.5 (Apple Git-154)`.
    pub version: String,
    pub kind: GitKind,
    /// The command line that updates it, run in a terminal by [`run_update`].
    pub update: Option<String>,
    pub hint: String,
}

/// `git count-objects -v`, sizes in bytes.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Objects {
    pub loose: u64,
    pub loose_bytes: u64,
    pub packs: u64,
    pub pack_bytes: u64,
    pub in_pack: u64,
    pub prune_packable: u64,
    pub garbage: u64,
    pub garbage_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LockFile {
    pub path: String,
    /// Relative to the Git directory, with `/`.
    pub name: String,
    pub age_seconds: u64,
    pub bytes: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub repository: String,
    /// The common Git directory (`.git` of the main worktree).
    pub git_dir: String,
    pub config: String,
    pub exclude: String,
    pub global_config: Option<String>,
    pub git: InstalledGit,
    pub objects: Objects,
    pub locks: Vec<LockFile>,
    /// Git processes that Gall did not start; None where they cannot be seen (WSL).
    pub git_processes: Option<usize>,
    /// What the last automatic `gc` reported; while the file exists Git skips automatic cleanup.
    pub gc_log: Option<String>,
    pub commit_graph: bool,
    /// The repository is in `maintenance.repo`, so Git's scheduled maintenance covers it.
    pub background: bool,
    /// The effective value of each setting in [`SETTINGS`] that is set, with its scope.
    pub settings: BTreeMap<String, Setting>,
    pub https_remotes: bool,
    pub ssh_remotes: bool,
    /// With SSH remotes on this computer: whether `~/.ssh` holds a key or a client configuration.
    pub ssh_key: Option<bool>,
    pub ssh_folder: Option<String>,
    /// Local branches whose upstream was deleted on the remote, except the current one.
    pub gone_branches: Vec<String>,
    pub shallow: bool,
    /// With `filter=lfs` in `.gitattributes`: whether Git LFS is installed.
    pub lfs: Option<bool>,
    /// `core.hooksPath` when the folder it names does not exist.
    pub hooks_missing: Option<String>,
    pub index_bytes: u64,
    pub stashes: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    pub value: String,
    /// `system`, `global`, `local` or `worktree`.
    pub scope: String,
}

/// The settings the health check looks at (as `git config --list` spells them).
const SETTINGS: &[&str] = &[
    "user.name",
    "user.email",
    "user.signingkey",
    "commit.gpgsign",
    "credential.helper",
    "core.sshcommand",
    "core.longpaths",
    "core.untrackedcache",
    "core.hookspath",
    "rerere.enabled",
    "fetch.prune",
];

/// Settings the tab may change, and the values a credential helper may take: a helper
/// starting with `!` is a shell command, which a button must never write.
const WRITABLE: &[&str] = &[
    "user.name",
    "user.email",
    "credential.helper",
    "core.longpaths",
    "core.untrackedCache",
    "rerere.enabled",
    "fetch.prune",
];
const HELPERS: &[&str] = &[
    "manager",
    "manager-core",
    "wincred",
    "osxkeychain",
    "libsecret",
    "cache",
];

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConfigChange {
    pub key: String,
    pub value: String,
    /// The user's global configuration; otherwise this repository's.
    pub global: bool,
}

struct ConfigEntry {
    scope: String,
    origin: String,
    key: String,
    value: String,
}

/// `git config --list --show-scope --show-origin -z`: `scope NUL origin NUL key LF value NUL`;
/// a key without `=` has no LF. Settings given on Gall's own command line are left out.
fn parse_config(text: &str) -> Vec<ConfigEntry> {
    let mut parts = text.split('\0');
    let mut entries = Vec::new();
    while let (Some(scope), Some(origin), Some(item)) = (parts.next(), parts.next(), parts.next()) {
        if scope == "command" {
            continue;
        }
        let (key, value) = item.split_once('\n').unwrap_or((item, "true"));
        entries.push(ConfigEntry {
            scope: scope.to_owned(),
            origin: origin.to_owned(),
            key: key.to_ascii_lowercase(),
            value: value.to_owned(),
        });
    }
    entries
}

fn effective(entries: &[ConfigEntry]) -> BTreeMap<String, Setting> {
    let mut settings = BTreeMap::new();
    for entry in entries
        .iter()
        .filter(|e| SETTINGS.contains(&e.key.as_str()))
    {
        // An empty `credential.helper` clears the helpers configured before it.
        if entry.value.is_empty() {
            settings.remove(&entry.key);
            continue;
        }
        settings.insert(
            entry.key.clone(),
            Setting {
                value: entry.value.clone(),
                scope: entry.scope.clone(),
            },
        );
    }
    settings
}

/// `https://…` and `ssh://…`/`user@host:path` remote URLs; local paths are neither.
fn remote_kinds(entries: &[ConfigEntry]) -> (bool, bool) {
    let urls = entries
        .iter()
        .filter(|e| e.key.starts_with("remote.") && e.key.ends_with(".url"))
        .map(|e| e.value.as_str());
    let (mut https, mut ssh) = (false, false);
    for url in urls {
        let lower = url.to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            https = true;
        } else if lower.starts_with("ssh://")
            || lower.starts_with("git+ssh://")
            || (!lower.contains("://")
                && url.split_once(':').is_some_and(|(host, _)| {
                    host.contains('@') || (host.len() > 1 && !host.contains(['/', '\\']))
                }))
        {
            ssh = true;
        }
    }
    (https, ssh)
}

/// `for-each-ref --format=%(HEAD)%00%(refname:short)%00%(upstream:track)`: branches whose
/// upstream is gone, the checked-out one left out.
fn gone_branches(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split('\0');
            let (head, name, track) = (parts.next()?, parts.next()?, parts.next()?);
            (head != "*" && track == "[gone]").then(|| name.to_owned())
        })
        .collect()
}

fn ssh_key(folder: &Path) -> bool {
    std::fs::read_dir(folder).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            name == "config" || (name.starts_with("id_") && !name.ends_with(".pub"))
        })
    })
}

/// Looks for the installed Git program again before the next Git command (after an update).
pub fn forget_git_program() {
    super::gitstatus::forget_program();
}

pub fn overview(path: &Path) -> Result<Overview> {
    let root = root(path)?;
    let git_dir =
        worktree_git_dir(&root).ok_or_else(|| fail("The Git directory is not readable"))?;
    let (main, common) = main_and_common(&root)?;
    let r = root.as_path();
    let wsl = super::gitexec::place(r).is_some();
    let uses_lfs = std::fs::read(r.join(".gitattributes"))
        .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains("filter=lfs"));
    let (version, objects, config, branches, lfs, locks) = std::thread::scope(|scope| {
        let version = scope.spawn(|| git(r, &["--version"]));
        let objects = scope.spawn(|| git(r, &["count-objects", "-v"]));
        let config = scope.spawn(|| {
            git(
                r,
                &["config", "--list", "--show-scope", "--show-origin", "-z"],
            )
            .unwrap_or_default()
        });
        let branches = scope.spawn(|| {
            git(
                r,
                &[
                    "for-each-ref",
                    "--format=%(HEAD)%00%(refname:short)%00%(upstream:track)",
                    "refs/heads",
                ],
            )
            .unwrap_or_default()
        });
        let lfs = scope.spawn(move || uses_lfs.then(|| git(r, &["lfs", "version"]).is_ok()));
        let locks = scope.spawn(|| locks(&git_dir, &common));
        (
            joined(version),
            joined(objects),
            joined(config),
            joined(branches),
            joined(lfs),
            joined(locks),
        )
    });
    let version = version??;
    let locks = locks??;
    let objects = objects??;
    let entries = parse_config(&config?);
    let gone_branches = gone_branches(&branches?);
    let lfs = lfs?;
    let global = global_config(r, &entries);
    let background = [r, main.as_path()].iter().any(|place| {
        let own = normalized(&super::gitexec::path_arg(r, place).to_string_lossy());
        entries
            .iter()
            .filter(|e| e.scope == "global" && e.key == "maintenance.repo")
            .any(|e| normalized(&e.value) == own)
    });
    let settings = effective(&entries);
    let (https_remotes, ssh_remotes) = remote_kinds(&entries);
    let home = (!wsl).then(home).flatten();
    let ssh_folder = home.as_ref().map(|home| home.join(".ssh"));
    let ssh_key = (ssh_remotes
        && !settings.contains_key("core.sshcommand")
        && std::env::var_os("GIT_SSH_COMMAND").is_none()
        && std::env::var_os("GIT_SSH").is_none())
    .then(|| ssh_folder.as_deref().map(ssh_key))
    .flatten();
    let hooks_missing = settings.get("core.hookspath").and_then(|hooks| {
        let value = hooks.value.as_str();
        let folder = if let Some(rest) = value.strip_prefix("~/") {
            home.as_ref()?.join(rest)
        } else if wsl {
            if value.starts_with('/') {
                super::gitexec::host_path(r, value)
            } else {
                r.join(value)
            }
        } else {
            r.join(value)
        };
        (!folder.is_dir()).then(|| value.to_owned())
    });
    let git_processes = if locks.is_empty() || super::gitexec::place(r).is_some() {
        None
    } else {
        git_processes()
    };
    let gc_log = std::fs::read(common.join("gc.log")).ok().and_then(|bytes| {
        let text = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)])
            .trim()
            .to_owned();
        (!text.is_empty()).then_some(text)
    });
    let info = common.join("objects").join("info");
    let commit_graph = info.join("commit-graph").is_file()
        || info
            .join("commit-graphs")
            .join("commit-graph-chain")
            .is_file();
    Ok(Overview {
        repository: main.to_string_lossy().into_owned(),
        git_dir: common.to_string_lossy().into_owned(),
        config: common.join("config").to_string_lossy().into_owned(),
        exclude: common
            .join("info")
            .join("exclude")
            .to_string_lossy()
            .into_owned(),
        global_config: global.map(|p| p.to_string_lossy().into_owned()),
        git: installed(r, &version),
        objects: parse_objects(&objects),
        locks,
        git_processes,
        gc_log,
        commit_graph,
        background,
        settings,
        https_remotes,
        ssh_remotes,
        ssh_key,
        ssh_folder: ssh_folder.map(|p| p.to_string_lossy().into_owned()),
        gone_branches,
        shallow: common.join("shallow").is_file(),
        lfs,
        hooks_missing,
        index_bytes: std::fs::metadata(git_dir.join("index")).map_or(0, |m| m.len()),
        stashes: std::fs::read(common.join("logs").join("refs").join("stash")).map_or(0, |bytes| {
            bytes
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
                .count()
        }),
    })
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::home_dir)
}

fn normalized(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let path = path.trim_end_matches('/');
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

fn parse_objects(text: &str) -> Objects {
    let mut objects = Objects::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let Ok(value) = value.trim().parse::<u64>() else {
            continue;
        };
        match key.trim() {
            "count" => objects.loose = value,
            "size" => objects.loose_bytes = value * 1024,
            "in-pack" => objects.in_pack = value,
            "packs" => objects.packs = value,
            "size-pack" => objects.pack_bytes = value * 1024,
            "prune-packable" => objects.prune_packable = value,
            "garbage" => objects.garbage = value,
            "size-garbage" => objects.garbage_bytes = value * 1024,
            _ => {}
        }
    }
    objects
}

/// The global configuration file Git reads, so it can be edited. Native Git looks in the home
/// folder; in WSL the home folder is the distribution's, named by the listed settings.
fn global_config(root: &Path, entries: &[ConfigEntry]) -> Option<PathBuf> {
    if super::gitexec::place(root).is_some() {
        return entries
            .iter()
            .find(|e| e.scope == "global")
            .and_then(|e| e.origin.strip_prefix("file:"))
            .map(|file| super::gitexec::host_path(root, file));
    }
    if let Some(file) = std::env::var_os("GIT_CONFIG_GLOBAL").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(file));
    }
    let home = home()?;
    let classic = home.join(".gitconfig");
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("git")
        .join("config");
    Some(if !classic.is_file() && xdg.is_file() {
        xdg
    } else {
        classic
    })
}

/// Lock files in the Git directories: Git's own ones at the top, those of the linked worktrees,
/// of references and of the commit graph. Bounded so a huge `refs` folder cannot stall the view.
fn locks(git_dir: &Path, common: &Path) -> Result<Vec<LockFile>> {
    let now = SystemTime::now();
    let mut found = Vec::new();
    let mut budget = 20_000usize;
    let mut folders: Vec<(PathBuf, bool)> = vec![
        (common.to_path_buf(), false),
        (common.join("refs"), true),
        (common.join("objects").join("info"), false),
        (
            common.join("objects").join("info").join("commit-graphs"),
            false,
        ),
    ];
    if let Ok(entries) = std::fs::read_dir(common.join("worktrees")) {
        folders.extend(
            entries
                .flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| (e.path(), false)),
        );
    }
    let listed = |place: &Path| folders.iter().any(|(folder, _)| folder == place);
    if !listed(git_dir) {
        folders.push((git_dir.to_path_buf(), false));
    }
    while let Some((folder, deep)) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if budget == 0 {
                break;
            }
            budget -= 1;
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                if deep {
                    folders.push((path, true));
                }
                continue;
            }
            if !entry.file_name().to_string_lossy().ends_with(".lock") {
                continue;
            }
            let meta = entry.metadata().ok();
            let age = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|time| now.duration_since(time).ok())
                .unwrap_or_default();
            let base = if path.starts_with(common) {
                common
            } else {
                git_dir
            };
            let name = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            found.push(LockFile {
                path: path.to_string_lossy().into_owned(),
                name,
                age_seconds: age.as_secs(),
                bytes: meta.map(|m| m.len()).unwrap_or(0),
            });
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

/// Git processes running on this computer that Gall itself did not start.
fn git_processes() -> Option<usize> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    let mut system = System::new().ok()?;
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, ProcessRefreshKind::nothing());
    let own = sysinfo::get_current_pid().ok();
    let count = system
        .processes()
        .values()
        .filter(|process| {
            let name = process.name().to_string_lossy().to_ascii_lowercase();
            (name == "git" || name == "git.exe") && (own.is_none() || process.parent() != own)
        })
        .count();
    Some(count)
}

/// `git version 2.47.1.windows.2` → `[2, 47, 1, 2]`; `2.39.5 (Apple Git-154)` → `[2, 39, 5]`.
fn version_parts(text: &str) -> Vec<u32> {
    let text = text.trim();
    let word = text
        .strip_prefix("git version")
        .unwrap_or(text)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_start_matches('v');
    let mut parts = Vec::new();
    for piece in word.split('.') {
        if piece == "windows" {
            continue;
        }
        match piece.parse() {
            Ok(number) => parts.push(number),
            Err(_) => break,
        }
    }
    parts
}

fn compare(a: &[u32], b: &[u32]) -> Ordering {
    (0..a.len().max(b.len()))
        .map(|i| a.get(i).unwrap_or(&0).cmp(b.get(i).unwrap_or(&0)))
        .find(|order| order.is_ne())
        .unwrap_or(Ordering::Equal)
}

/// The newest release tag in `git ls-remote --tags` output: Git for Windows tags
/// (`v2.47.1.windows.2`) or Git's (`v2.47.1`); release candidates do not count.
fn newest_tag(listing: &str, windows: bool) -> Option<String> {
    listing
        .lines()
        .filter_map(|line| line.split('\t').nth(1)?.strip_prefix("refs/tags/"))
        .filter(|tag| {
            tag.starts_with('v') && !tag.contains("-rc") && tag.contains(".windows.") == windows
        })
        .filter(|tag| windows || tag[1..].split('.').all(|part| part.parse::<u32>().is_ok()))
        .map(|tag| (tag, version_parts(tag)))
        .filter(|(_, parts)| parts.len() >= 3)
        .max_by(|a, b| compare(&a.1, &b.1))
        .map(|(tag, _)| tag.to_owned())
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Latest {
    pub version: String,
    pub newer: bool,
    /// Where the release is described.
    pub notes: String,
}

/// Release tags per source, so the tab does not ask the network every time it opens.
static LATEST: Mutex<Vec<(&'static str, Instant, String)>> = Mutex::new(Vec::new());
const LATEST_FOR: Duration = Duration::from_secs(6 * 60 * 60);

/// The newest Git release for the installed kind, asked from GitHub with Git itself
/// (`ls-remote`, bounded and without credentials).
pub fn latest(path: &Path, force: bool, cancel: &AtomicBool) -> Result<Latest> {
    let root = root(path)?;
    let version = git(&root, &["--version"])?;
    let windows = version.contains(".windows.") && super::gitexec::place(&root).is_none();
    let source = if windows {
        "https://github.com/git-for-windows/git"
    } else {
        "https://github.com/git/git"
    };
    let cached = LATEST
        .locked()
        .iter()
        .find(|(from, at, _)| *from == source && (!force && at.elapsed() < LATEST_FOR))
        .map(|(_, _, tag)| tag.clone());
    let tag = match cached {
        Some(tag) => tag,
        None => {
            let listing = super::gitnetwork::ls_remote(
                &root,
                &["ls-remote", "--tags", "--refs", "--", source, "v2.*"],
                cancel,
            )?;
            let tag = newest_tag(&String::from_utf8_lossy(&listing), windows)
                .ok_or_else(|| fail("No Git release was found"))?;
            let mut known = LATEST.locked();
            known.retain(|(from, _, _)| *from != source);
            known.push((source, Instant::now(), tag.clone()));
            tag
        }
    };
    let mut local = version_parts(&version);
    if !windows {
        local.truncate(3);
    }
    Ok(Latest {
        version: tag.trim_start_matches('v').to_owned(),
        newer: compare(&version_parts(&tag), &local).is_gt(),
        notes: if windows {
            format!("{source}/releases/tag/{tag}")
        } else {
            "https://git-scm.com/downloads".to_owned()
        },
    })
}

/// How the distribution described by `os_release` updates Git.
fn package_command(os_release: &str) -> Option<&'static str> {
    let field = |key: &str| {
        os_release
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map(|value| value.trim().trim_matches('"').to_ascii_lowercase())
            .unwrap_or_default()
    };
    let words = format!("{} {}", field("ID"), field("ID_LIKE"));
    words.split_whitespace().find_map(|word| match word {
        "debian" | "ubuntu" => {
            Some("sudo apt-get update && sudo apt-get install --only-upgrade git")
        }
        "fedora" | "rhel" | "centos" => Some("sudo dnf upgrade git"),
        "arch" => Some("sudo pacman -Syu git"),
        "alpine" => Some("sudo apk upgrade git"),
        word if word.contains("suse") => Some("sudo zypper update git"),
        _ => None,
    })
}

const PAUSE: &str = "; printf '\\nPress Enter to close '; read _";
const DOWNLOAD: &str = "Download the newest Git from https://git-scm.com/downloads.";

/// What Git is installed and the command line (shown, and run in a terminal) that updates it.
fn plan(root: &Path, version: &str) -> (GitKind, Option<(String, Vec<String>)>, String) {
    let version = version.trim();
    #[cfg(windows)]
    if let Some(place) = super::gitexec::place(root) {
        let release = std::fs::read_to_string(super::wsl::to_unc(
            &place.distro,
            "/etc/os-release",
            place.host,
        ))
        .unwrap_or_default();
        let hint = format!(
            "Git in {} comes from its package manager, which may offer a release only some time after it was published.",
            place.distro
        );
        return match package_command(&release) {
            Some(line) => (
                GitKind::Wsl,
                Some((
                    line.to_owned(),
                    [
                        "wsl.exe",
                        "-d",
                        &place.distro,
                        "--",
                        "sh",
                        "-c",
                        &format!("{line}{PAUSE}"),
                    ]
                    .map(String::from)
                    .to_vec(),
                )),
                hint,
            ),
            None => (
                GitKind::Wsl,
                None,
                format!(
                    "{hint} Update it with the package manager of {}.",
                    place.distro
                ),
            ),
        };
    }
    let program = super::gitstatus::program().to_string_lossy().to_lowercase();
    let _ = root;
    if cfg!(windows) {
        if !version.contains(".windows.") {
            return (GitKind::Other, None, DOWNLOAD.to_owned());
        }
        let (shown, argv): (&str, &[&str]) = if program.contains("\\scoop\\") {
            (
                "scoop update git",
                &["cmd.exe", "/k", "scoop", "update", "git"],
            )
        } else {
            (
                "git update-git-for-windows",
                &["cmd.exe", "/k", "git", "update-git-for-windows"],
            )
        };
        return (
            GitKind::GitForWindows,
            Some((shown.to_owned(), argv.iter().map(|s| s.to_string()).collect())),
            "Git for Windows downloads and starts its installer; close programs that use Git first.".to_owned(),
        );
    }
    let shell = |line: &str, pause: bool| {
        let line = if pause {
            format!("{line}{PAUSE}")
        } else {
            line.to_owned()
        };
        Some((line.clone(), vec!["sh".to_owned(), "-c".to_owned(), line]))
    };
    let shown = |found: Option<(String, Vec<String>)>, line: &str| {
        found.map(|(_, argv)| (line.to_owned(), argv))
    };
    if cfg!(target_os = "macos") {
        if program.contains("/cellar/") || program.contains("homebrew") {
            return (
                GitKind::Homebrew,
                shown(shell("brew upgrade git", false), "brew upgrade git"),
                String::new(),
            );
        }
        if program.starts_with("/opt/local/") {
            let line = "sudo port selfupdate && sudo port upgrade git";
            return (
                GitKind::MacPorts,
                shown(shell(line, false), line),
                String::new(),
            );
        }
        if version.contains("Apple Git") {
            let brew = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
                .iter()
                .any(|p| Path::new(p).is_file());
            return if brew {
                (
                    GitKind::Apple,
                    shown(shell("brew install git", false), "brew install git"),
                    "Apple's Git follows the Xcode Command Line Tools and lags behind; Homebrew installs the newest Git beside it.".to_owned(),
                )
            } else {
                (
                    GitKind::Apple,
                    None,
                    "Apple's Git is updated with the Xcode Command Line Tools in Software Update. Homebrew offers the newest Git.".to_owned(),
                )
            };
        }
        return (GitKind::Other, None, DOWNLOAD.to_owned());
    }
    if cfg!(target_os = "linux") {
        if crate::util::hostspawn::in_flatpak() {
            return (
                GitKind::Linux,
                None,
                "Gall uses the Git of the host system; update it with the host's package manager."
                    .to_owned(),
            );
        }
        let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let hint = "The distribution's package manager may offer a release only some time after it was published.".to_owned();
        return match package_command(&release) {
            Some(line) => (GitKind::Linux, shown(shell(line, true), line), hint),
            None => (
                GitKind::Linux,
                None,
                format!("{hint} Update Git with your package manager."),
            ),
        };
    }
    (GitKind::Other, None, DOWNLOAD.to_owned())
}

fn installed(root: &Path, version: &str) -> InstalledGit {
    let (kind, update, hint) = plan(root, version);
    let text = version.trim();
    InstalledGit {
        version: text
            .strip_prefix("git version")
            .unwrap_or(text)
            .trim()
            .to_owned(),
        kind,
        update: update.map(|(shown, _)| shown),
        hint,
    }
}

/// Starts the update of the installed Git in a terminal window, where installers and `sudo` can
/// ask. Returns the command line.
pub fn run_update(path: &Path, terminal: &str) -> Result<String> {
    let root = root(path)?;
    let version = git(&root, &["--version"])?;
    let (_, update, hint) = plan(&root, &version);
    let (shown, argv) = update.ok_or_else(|| fail(hint))?;
    crate::util::terminal::run_command_in_terminal(&argv, Some(&root), terminal)?;
    Ok(shown)
}

pub(super) fn handles(request: &Request) -> bool {
    matches!(
        request,
        Request::CompressDatabase { .. }
            | Request::RecoverLostObjects
            | Request::RecoverCommit { .. }
            | Request::DeleteLocks { .. }
            | Request::ClearGcLog
            | Request::VerifyRepository
            | Request::WriteCommitGraph
            | Request::SetBackgroundMaintenance { .. }
            | Request::SetConfig { .. }
            | Request::DeleteGoneBranches { .. }
    )
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LostCommit {
    pub id: String,
    pub subject: String,
    pub author: String,
    pub time: i64,
    /// Shaped like a stash (a merge with a `WIP on`/`On` message): most likely a dropped stash.
    pub stash: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LostObjects {
    /// `lost-found`, where Git wrote the commits (`commit/`) and file contents (`other/`).
    pub folder: String,
    pub commits: Vec<LostCommit>,
    /// Dangling commits not listed in `commits`.
    pub more: usize,
    pub blobs: usize,
    pub trees: usize,
}

const MAX_LOST: usize = 300;

fn database_bytes(root: &Path) -> Option<u64> {
    let objects = parse_objects(&git(root, &["count-objects", "-v"]).ok()?);
    Some(objects.loose_bytes + objects.pack_bytes + objects.garbage_bytes)
}

fn human(bytes: u64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < units.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} bytes")
    } else {
        format!("{value:.1} {}", units[unit])
    }
}

fn lost_commits(text: &str) -> Vec<LostCommit> {
    let mut commits: Vec<LostCommit> = text
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\u{1f}');
            let id = fields.next()?.to_owned();
            let parents = fields.next()?.split_whitespace().count();
            let author = fields.next()?.to_owned();
            let time = fields.next()?.parse().unwrap_or(0);
            let subject = fields.next().unwrap_or("").to_owned();
            let stash =
                parents >= 2 && (subject.starts_with("WIP on ") || subject.starts_with("On "));
            Some(LostCommit {
                id,
                subject,
                author,
                time,
                stash,
            })
        })
        .collect();
    commits.sort_by_key(|commit| std::cmp::Reverse(commit.time));
    commits
}

pub(super) fn execute(
    path: &Path,
    request: Request,
    cancel: &AtomicBool,
    progress: &impl Fn(String),
) -> Result<String> {
    let root = root(path)?;
    let r = root.as_path();
    // `gc` and `fsck` stay silent for long stretches on a large repository.
    let invoke = |args: &[&str], max: usize| -> Result<String> {
        let bytes = run_idle(r, args, cancel, progress, max, Duration::from_secs(60 * 60))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    match request {
        Request::CompressDatabase { aggressive } => {
            let before = database_bytes(r);
            let mut args = vec!["gc"];
            if aggressive {
                args.push("--aggressive");
            }
            let output = invoke(&args, 1 << 20)?;
            let summary = match (before, database_bytes(r)) {
                (Some(before), Some(after)) => format!(
                    "Object database: {} → {} (saved {}).",
                    human(before),
                    human(after),
                    human(before.saturating_sub(after))
                ),
                _ => "Object database compressed.".to_owned(),
            };
            Ok(format!("{output}{summary}").trim().to_owned())
        }
        Request::RecoverLostObjects => {
            let output = invoke(&["fsck", "--lost-found", "--no-progress"], 64 << 20)?;
            let (mut ids, mut blobs, mut trees) = (Vec::new(), 0, 0);
            for line in output.lines() {
                let mut words = line.split_whitespace();
                if words.next() != Some("dangling") {
                    continue;
                }
                match (words.next(), words.next()) {
                    (Some("commit"), Some(id)) => ids.push(id.to_owned()),
                    (Some("blob"), _) => blobs += 1,
                    (Some("tree"), _) => trees += 1,
                    _ => {}
                }
            }
            let more = ids.len().saturating_sub(MAX_LOST);
            ids.truncate(MAX_LOST);
            let commits = if ids.is_empty() {
                Vec::new()
            } else {
                let mut args = vec!["log", "--no-walk", "--format=%H%x1f%P%x1f%an%x1f%ct%x1f%s"];
                args.extend(ids.iter().map(String::as_str));
                lost_commits(&git(r, &args)?)
            };
            let folder = git(r, &["rev-parse", "--git-path", "lost-found"])?;
            let folder = r.join(super::gitexec::host_path(r, folder.trim()));
            serde_json::to_string(&LostObjects {
                folder: folder.to_string_lossy().into_owned(),
                commits,
                more,
                blobs,
                trees,
            })
            .map_err(|e| fail(e.to_string()))
        }
        Request::RecoverCommit { commit, branch } => {
            let id = concrete_commit(r, &commit)?;
            branch_name(r, &branch)?;
            invoke(&["branch", "--no-track", &branch, &id], 1 << 20)?;
            Ok(format!("Created branch {branch} at {}.", &id[..12]))
        }
        Request::DeleteLocks { files } => {
            let git_dir =
                worktree_git_dir(r).ok_or_else(|| fail("The Git directory is not readable"))?;
            let (_, common) = main_and_common(r)?;
            let found = locks(&git_dir, &common)?;
            let mut deleted = Vec::new();
            for file in &files {
                let lock = found
                    .iter()
                    .find(|lock| &lock.path == file)
                    .ok_or_else(|| fail(format!("{file} is no longer a lock file of this repository. Refresh to review again")))?;
                // A lock that appeared just now belongs to a Git command that is still running.
                if lock.age_seconds < 2 {
                    return Err(fail(format!(
                        "{} was taken a moment ago: Git is working. Wait and refresh",
                        lock.name
                    )));
                }
                std::fs::remove_file(file).map_err(|e| fail(format!("{}: {e}", lock.name)))?;
                deleted.push(lock.name.clone());
            }
            Ok(format!("Deleted {}.", deleted.join(", ")))
        }
        Request::ClearGcLog => {
            let (_, common) = main_and_common(r)?;
            match std::fs::remove_file(common.join("gc.log")) {
                Ok(()) => Ok("Removed gc.log; Git cleans up automatically again.".to_owned()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    Ok("gc.log was already gone.".to_owned())
                }
                Err(e) => Err(fail(e.to_string())),
            }
        }
        Request::VerifyRepository => {
            let output = invoke(
                &["fsck", "--full", "--no-dangling", "--no-progress"],
                16 << 20,
            )?;
            Ok(if output.trim().is_empty() {
                "No problems found.".to_owned()
            } else {
                output
            })
        }
        Request::WriteCommitGraph => {
            invoke(
                &[
                    "commit-graph",
                    "write",
                    "--reachable",
                    "--changed-paths",
                    "--progress",
                ],
                1 << 20,
            )?;
            Ok("Commit graph written: history, file history and blame read faster.".to_owned())
        }
        Request::SetBackgroundMaintenance { enabled } => {
            let output = if enabled {
                invoke(&["maintenance", "start"], 1 << 20)?
            } else {
                invoke(&["maintenance", "unregister"], 1 << 20)?
            };
            let done = if enabled {
                "Git now maintains this repository in the background (hourly prefetch and commit graph, daily loose objects, weekly packs)."
            } else {
                "This repository is no longer maintained in the background."
            };
            Ok(format!("{output}{done}").trim().to_owned())
        }
        Request::SetConfig { changes } => {
            if changes.is_empty() {
                return Err(fail("Nothing to change"));
            }
            for change in &changes {
                check_change(change)?;
            }
            let mut done = Vec::new();
            for change in changes {
                let mut args = vec!["config"];
                if change.global {
                    args.push("--global");
                }
                args.extend(["--replace-all", change.key.as_str(), change.value.as_str()]);
                invoke(&args, 1 << 16)?;
                let scope = if change.global {
                    "global"
                } else {
                    "repository"
                };
                done.push(format!("{} = {} ({scope})", change.key, change.value));
            }
            Ok(format!("Set {}.", done.join(", ")))
        }
        Request::DeleteGoneBranches { branches } => {
            let gone = gone_branches(&git(
                r,
                &[
                    "for-each-ref",
                    "--format=%(HEAD)%00%(refname:short)%00%(upstream:track)",
                    "refs/heads",
                ],
            )?);
            let (mut deleted, mut kept) = (Vec::new(), Vec::new());
            for branch in &branches {
                if !gone.contains(branch) {
                    return Err(fail(format!(
                        "{branch} no longer has a deleted upstream. Refresh to review again"
                    )));
                }
                branch_name(r, branch)?;
            }
            for branch in branches {
                match invoke(&["branch", "-d", &branch], 1 << 16) {
                    Ok(_) => deleted.push(branch),
                    Err(_) => kept.push(branch),
                }
            }
            let mut text = String::new();
            if !deleted.is_empty() {
                text.push_str(&format!("Deleted {}.", deleted.join(", ")));
            }
            if !kept.is_empty() {
                text.push_str(&format!(
                    "\nKept {}: they have commits that no other branch contains. Delete them from the Branches tab if they are no longer needed.",
                    kept.join(", ")
                ));
            }
            Ok(text.trim().to_owned())
        }
        _ => Err(fail("Not a maintenance operation")),
    }
}

fn check_change(change: &ConfigChange) -> Result<()> {
    let key = WRITABLE
        .iter()
        .find(|key| key.eq_ignore_ascii_case(&change.key))
        .ok_or_else(|| fail(format!("{} cannot be changed here", change.key)))?;
    let value = change.value.as_str();
    let fits = match *key {
        "user.name" | "user.email" => {
            !value.trim().is_empty() && value.len() <= 256 && !value.contains(['\n', '\r', '\0'])
        }
        "credential.helper" => HELPERS.contains(&value),
        _ => matches!(value, "true" | "false"),
    };
    if fits {
        Ok(())
    } else {
        Err(fail(format!("{value} is not a valid value for {key}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_with_their_windows_build() {
        assert_eq!(
            version_parts("git version 2.47.1.windows.2\n"),
            [2, 47, 1, 2]
        );
        assert_eq!(
            version_parts("git version 2.39.5 (Apple Git-154)"),
            [2, 39, 5]
        );
        assert_eq!(version_parts("v2.48.0"), [2, 48, 0]);
        assert!(compare(&[2, 47, 1, 2], &[2, 47, 1, 1]).is_gt());
        assert!(compare(&[2, 47, 1], &[2, 47, 1, 0]).is_eq());
        assert!(compare(&[2, 9, 0], &[2, 10, 0]).is_lt());
    }

    #[test]
    fn newest_tag_skips_release_candidates_and_other_builds() {
        let listing = "a\trefs/tags/v2.9.5\nb\trefs/tags/v2.48.0-rc2\nc\trefs/tags/v2.47.1\nd\trefs/tags/v2.10.0\n\
                       e\trefs/tags/v2.47.1.windows.2\nf\trefs/tags/v2.48.0-rc1.windows.1\ng\trefs/tags/v2.47.1.windows.1\n";
        assert_eq!(newest_tag(listing, false).as_deref(), Some("v2.47.1"));
        assert_eq!(
            newest_tag(listing, true).as_deref(),
            Some("v2.47.1.windows.2")
        );
    }

    #[test]
    fn package_manager_follows_the_distribution_family() {
        assert_eq!(
            package_command("NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n"),
            Some("sudo apt-get update && sudo apt-get install --only-upgrade git")
        );
        assert_eq!(
            package_command("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\""),
            Some("sudo dnf upgrade git")
        );
        assert_eq!(
            package_command("ID=endeavouros\nID_LIKE=arch"),
            Some("sudo pacman -Syu git")
        );
        assert_eq!(
            package_command("ID=\"opensuse-tumbleweed\""),
            Some("sudo zypper update git")
        );
        assert_eq!(package_command("ID=nixos"), None);
    }

    #[test]
    fn object_counts_are_read_in_bytes() {
        let objects = parse_objects("count: 12\nsize: 48\nin-pack: 900\npacks: 2\nsize-pack: 1024\nprune-packable: 1\ngarbage: 0\nsize-garbage: 0\n");
        assert_eq!(objects.loose, 12);
        assert_eq!(objects.loose_bytes, 48 * 1024);
        assert_eq!(objects.pack_bytes, 1024 * 1024);
        assert_eq!(objects.packs, 2);
    }

    #[test]
    fn dropped_stashes_are_recognized_among_lost_commits() {
        let text = "a\u{1f}p1 p2\u{1f}Ann\u{1f}20\u{1f}WIP on main: 123 fix\nb\u{1f}p1\u{1f}Bob\u{1f}30\u{1f}On main is not a stash\n";
        let commits = lost_commits(text);
        assert_eq!(commits[0].id, "b");
        assert!(!commits[0].stash);
        assert!(commits[1].stash);
    }

    fn repository() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        run(&["add", "a.txt"]);
        run(&[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@e",
            "commit",
            "-q",
            "-m",
            "first",
        ]);
        dir
    }

    #[test]
    fn stale_locks_are_listed_and_only_those_are_deleted() {
        let dir = repository();
        let root = crate::nav::path::canonicalize(dir.path()).unwrap();
        let lock = root.join(".git").join("index.lock");
        std::fs::write(&lock, "").unwrap();
        std::fs::create_dir_all(root.join(".git/refs/heads/feature")).unwrap();
        std::fs::write(root.join(".git/refs/heads/feature/x.lock"), "").unwrap();
        let view = overview(&root).unwrap();
        let names: Vec<_> = view.locks.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["index.lock", "refs/heads/feature/x.lock"]);
        assert!(view.git.version.starts_with('2'));
        let cancel = AtomicBool::new(false);
        // Taken a moment ago: refused.
        let fresh = view.locks[0].path.clone();
        assert!(execute(
            &root,
            Request::DeleteLocks { files: vec![fresh] },
            &cancel,
            &|_| {}
        )
        .is_err());
        assert!(lock.exists());
        let outside = root.join("a.txt").to_string_lossy().into_owned();
        assert!(execute(
            &root,
            Request::DeleteLocks {
                files: vec![outside]
            },
            &cancel,
            &|_| {}
        )
        .is_err());
        assert!(root.join("a.txt").exists());
        std::thread::sleep(Duration::from_millis(2100));
        let files = view.locks.iter().map(|l| l.path.clone()).collect();
        execute(&root, Request::DeleteLocks { files }, &cancel, &|_| {}).unwrap();
        assert!(!lock.exists());
        assert!(overview(&root).unwrap().locks.is_empty());
    }

    #[test]
    fn a_dropped_stash_is_recovered_as_a_branch() {
        let dir = repository();
        let root = crate::nav::path::canonicalize(dir.path()).unwrap();
        let git = |args: &[&str]| super::git(&root, args).unwrap();
        std::fs::write(root.join("a.txt"), "changed").unwrap();
        git(&[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@e",
            "stash",
            "push",
            "-q",
        ]);
        git(&["stash", "drop", "-q"]);
        let cancel = AtomicBool::new(false);
        let found: serde_json::Value = serde_json::from_str(
            &execute(&root, Request::RecoverLostObjects, &cancel, &|_| {}).unwrap(),
        )
        .unwrap();
        let stash = &found["commits"][0];
        assert_eq!(stash["stash"], true);
        assert!(Path::new(found["folder"].as_str().unwrap())
            .join("commit")
            .is_dir());
        let id = stash["id"].as_str().unwrap().to_owned();
        execute(
            &root,
            Request::RecoverCommit {
                commit: id.clone(),
                branch: "recovered".into(),
            },
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert_eq!(git(&["rev-parse", "recovered"]).trim(), id);
    }

    #[test]
    fn settings_follow_git_precedence_without_gall_own_options() {
        let text = "system\0file:/etc/gitconfig\0credential.helper\nmanager\0\
            global\0file:/home/u/.gitconfig\0user.name\nAnn\0\
            global\0file:/home/u/.gitconfig\0credential.helper\n\0\
            local\0file:.git/config\0user.name\nBob\0\
            local\0file:.git/config\0rerere.enabled\0\
            local\0file:.git/config\0remote.origin.url\ngit@github.com:o/r.git\0\
            local\0file:.git/config\0remote.up.url\nhttps://host/r\0\
            local\0file:.git/config\0remote.disk.url\nC:/repos/r\0\
            command\0command line:\0core.longpaths\ntrue\0";
        let entries = parse_config(text);
        let settings = effective(&entries);
        assert_eq!(
            settings["user.name"],
            Setting {
                value: "Bob".into(),
                scope: "local".into()
            }
        );
        assert_eq!(settings["rerere.enabled"].value, "true");
        assert!(
            !settings.contains_key("credential.helper"),
            "an empty helper resets the list"
        );
        assert!(
            !settings.contains_key("core.longpaths"),
            "Gall's own -c options are not the user's"
        );
        assert_eq!(remote_kinds(&entries), (true, true));
    }

    #[test]
    fn only_branches_with_a_deleted_upstream_are_gone() {
        let text = "*\0main\0[gone]\n \0old\0[gone]\n \0ahead\0[ahead 1]\n \0local\0\n";
        assert_eq!(gone_branches(text), ["old"]);
    }

    #[test]
    fn only_listed_settings_and_helpers_can_be_written() {
        let change = |key: &str, value: &str| ConfigChange {
            key: key.into(),
            value: value.into(),
            global: true,
        };
        assert!(check_change(&change("core.untrackedCache", "true")).is_ok());
        assert!(check_change(&change("credential.helper", "manager")).is_ok());
        assert!(check_change(&change("credential.helper", "!rm -rf ~")).is_err());
        assert!(check_change(&change("core.sshCommand", "evil")).is_err());
        assert!(check_change(&change("fetch.prune", "maybe")).is_err());
        assert!(check_change(&change("user.name", "a\nb")).is_err());
    }

    #[test]
    fn recommended_settings_are_written_and_read_back() {
        let dir = repository();
        let root = crate::nav::path::canonicalize(dir.path()).unwrap();
        let cancel = AtomicBool::new(false);
        let changes = vec![ConfigChange {
            key: "rerere.enabled".into(),
            value: "true".into(),
            global: false,
        }];
        execute(&root, Request::SetConfig { changes }, &cancel, &|_| {}).unwrap();
        let view = overview(&root).unwrap();
        assert_eq!(
            view.settings["rerere.enabled"],
            Setting {
                value: "true".into(),
                scope: "local".into()
            }
        );
        assert!(view.gone_branches.is_empty() && !view.shallow && view.lfs.is_none());
        assert!(view.index_bytes > 0);
    }
}
