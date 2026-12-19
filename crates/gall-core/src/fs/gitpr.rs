//! Pull requests (GitHub) and merge requests (GitLab) through the provider's own command line
//! tool (WN-50).
//!
//! Gall stores no credentials and talks to no hosting service itself: when the remote of the
//! repository is on GitHub and `gh` is installed, or on GitLab and `glab` is installed, it runs
//! that tool in the repository. Without one of them the commands say what to install and
//! nothing else changes. Nothing here runs while the Git workspace paints: every call is made
//! for a command the user chose, and a listed answer is kept briefly per repository.
//!
//! Every call names its repository with `--repo`, so a clone with several remotes never stops
//! at the tool's "which repository?" question. The repository is the remote named `upstream`
//! when it is on the same service (the usual fork setup), else the remote the branch pushes to.
use super::gitgraph::{git, root};
use super::gitrepository::{Reference, Remote};
use crate::util::sync::LockExt;
use crate::{CoreError, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long listing or reading requests may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a listed answer is reused for the same repository and filter.
const LIST_KEPT: Duration = Duration::from_secs(30);
/// Commits read for the proposed description.
const MAX_COMMITS: usize = 50;
/// Longest text passed to the tool as one argument (`gitcustom::MAX_ARG` with room for the flag).
const MAX_TEXT: usize = 8000;
/// Requests listed per filter.
const LIST_LIMIT: u32 = 50;
/// Where `fetch` keeps the head of a request, hidden from the graph like Gall's other references.
pub const HIDDEN_PREFIX: &str = "refs/gall/pull/";

fn fail(message: impl Into<String>) -> CoreError {
    CoreError::Other(message.into())
}

/// The hosting services Gall knows a command line tool for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    Github,
    Gitlab,
}

impl Provider {
    /// The tool that speaks for the service.
    pub fn program(self) -> &'static str {
        match self {
            Provider::Github => "gh",
            Provider::Gitlab => "glab",
        }
    }
}

/// The service a remote URL points at, from its host name: `github` or `gitlab` in it
/// (which covers GitHub Enterprise and self-hosted GitLab named that way).
pub fn provider_of(url: &str) -> Option<Provider> {
    let host = host_of(url)?.to_ascii_lowercase();
    if host.contains("github") {
        Some(Provider::Github)
    } else if host.contains("gitlab") {
        Some(Provider::Gitlab)
    } else {
        None
    }
}

fn remote_provider(remote: &Remote) -> Option<Provider> {
    provider_of(&remote.push_url).or_else(|| provider_of(&remote.fetch_url))
}

/// The host of `https://host/…`, `ssh://user@host:port/…` or scp-like `user@host:path`.
fn host_of(url: &str) -> Option<&str> {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest,
        // scp-like syntax: something before a colon and no slash before that colon.
        None => {
            let (before, _) = url.split_once(':')?;
            if before.contains('/') {
                return None;
            }
            before
        }
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = if let Some(stripped) = host.strip_prefix('[') {
        stripped.split(']').next()?
    } else {
        host.split(':').next()?
    };
    (!host.is_empty()).then_some(host)
}

/// `owner/repo` (or `group/sub/project`) of a remote URL, without `.git`.
pub fn repo_path(url: &str) -> Option<String> {
    let url = url.trim();
    host_of(url)?;
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?.1,
        None => url.split_once(':')?.1,
    };
    let path = rest.split(['?', '#']).next()?.trim_matches('/');
    let path = path
        .strip_suffix(".git")
        .unwrap_or(path)
        .trim_end_matches('/');
    path.contains('/').then(|| path.to_owned())
}

/// The value of `--repo` for a remote URL: `HOST/OWNER/REPO` for `gh`; for `glab` the web
/// address of an http(s) remote (without credentials) or the SSH remote as it is, which keeps
/// an SSH host alias working.
pub fn repo_arg(provider: Provider, url: &str) -> Option<String> {
    let host = host_of(url)?;
    let path = repo_path(url)?;
    Some(match provider {
        Provider::Github => {
            // `github.com-work` is the usual SSH alias of a second account.
            let host = if host.starts_with("github.com") {
                "github.com"
            } else {
                host
            };
            format!("{host}/{path}")
        }
        Provider::Gitlab => match url.trim().split_once("://") {
            Some((scheme, _)) if scheme.eq_ignore_ascii_case("https") => {
                format!("https://{host}/{path}")
            }
            Some((scheme, _)) if scheme.eq_ignore_ascii_case("http") => {
                format!("http://{host}/{path}")
            }
            _ => url.trim().to_owned(),
        },
    })
}

/// What a new pull request of a branch would be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    /// None when no remote of the repository is on a known service.
    pub provider: Option<Provider>,
    /// The tool to install or use, when there is a provider.
    pub program: Option<String>,
    /// The tool is installed.
    pub available: bool,
    /// The remote whose repository receives the request.
    pub remote: Option<String>,
    /// `owner/repo` of that remote.
    pub repository: Option<String>,
    pub branch: Option<String>,
    /// The branch the request goes into (the remote's default branch when known).
    pub base: Option<String>,
    /// The branches of the receiving remote, for choosing another base.
    pub bases: Vec<String>,
    pub title: String,
    pub body: String,
    /// The repository's request template that the body includes, relative to the root.
    pub template: Option<String>,
    /// The issue the branch name refers to; the body closes it.
    pub issue: Option<u64>,
    /// Why the request cannot be made now, if so.
    pub blocked: Option<Blocked>,
    /// Local commits of the branch that the remote does not have.
    pub ahead: u32,
}

/// What keeps a pull request of the current branch from being created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Blocked {
    /// HEAD is detached.
    Detached,
    /// The branch is the one requests go into.
    DefaultBranch,
    /// The remote does not have the branch.
    NotPushed,
    /// The branch has local commits the remote lacks.
    UnpushedCommits,
}

impl Blocked {
    /// The message for the user (the UI translates the same wording).
    pub fn message(self, branch: &str, ahead: u32) -> String {
        match self {
            Blocked::Detached => {
                "Switch to a branch first: a detached HEAD has no pull request.".into()
            }
            Blocked::DefaultBranch => format!(
                "{branch} is the default branch. Create a pull request from another branch."
            ),
            Blocked::NotPushed => "Push the branch first: the remote does not have it yet.".into(),
            Blocked::UnpushedCommits => {
                format!("Push the branch first: {ahead} local commit(s) are not on the remote.")
            }
        }
    }
}

/// The remote the branch pushes to: its upstream's remote, else `origin`, else the only remote.
fn chosen_remote(remotes: &[Remote], upstream: Option<&str>) -> Option<Remote> {
    let by_name = |name: &str| remotes.iter().find(|r| r.name == name).cloned();
    upstream
        .and_then(|u| {
            remotes
                .iter()
                .filter(|r| u.starts_with(&format!("{}/", r.name)))
                .max_by_key(|r| r.name.len())
                .cloned()
        })
        .or_else(|| by_name("origin"))
        .or_else(|| (remotes.len() == 1).then(|| remotes[0].clone()))
}

/// The remote whose repository holds the requests: `upstream` on the same service as the
/// pushed remote (a fork's parent), else the pushed remote.
fn target_remote(remotes: &[Remote], upstream: Option<&str>) -> Option<Remote> {
    let pushed = chosen_remote(remotes, upstream);
    let service = pushed.as_ref().and_then(remote_provider);
    remotes
        .iter()
        .find(|r| {
            r.name == "upstream"
                && remote_provider(r).is_some()
                && (service.is_none() || remote_provider(r) == service)
        })
        .cloned()
        .or(pushed)
}

/// The installed tool as a path to start, or None. The path keeps a program that only the
/// login shell's `PATH` knows startable from the app.
fn installed(program: &str) -> Option<String> {
    #[cfg(target_os = "linux")]
    if crate::util::hostspawn::in_flatpak() {
        return crate::util::hostspawn::host_has(program).then(|| program.to_owned());
    }
    crate::util::cmdline::resolve(program).map(|p| p.to_string_lossy().into_owned())
}

/// A title and description from the branch's commits: one commit gives its subject and body,
/// several give the branch name as the title and their subjects as a list.
pub fn compose(branch: &str, commits: &[(String, String)]) -> (String, String) {
    match commits {
        [] => (title_from_branch(branch), String::new()),
        [(subject, body)] => (subject.trim().to_owned(), body.trim().to_owned()),
        many => (
            title_from_branch(branch),
            many.iter()
                .rev()
                .map(|(subject, _)| format!("- {}", subject.trim()))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
    }
}

/// `feature/git-pull_requests` → `Git pull requests`; a leading issue number is left out.
fn title_from_branch(branch: &str) -> String {
    let last = branch.rsplit('/').next().unwrap_or(branch);
    let mut words: Vec<&str> = last.split(['-', '_']).filter(|w| !w.is_empty()).collect();
    if words.len() > 1 && issue_of(branch).is_some() {
        if let Some(at) = words
            .iter()
            .position(|w| w.bytes().all(|b| b.is_ascii_digit()))
        {
            words.remove(at);
            if at > 0 && ISSUE_WORDS.contains(&words[at - 1].to_ascii_lowercase().as_str()) {
                words.remove(at - 1);
            }
        }
    }
    let words = words.join(" ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => branch.to_owned(),
    }
}

const ISSUE_WORDS: [&str; 3] = ["issue", "issues", "gh"];

/// The issue a branch name refers to: `123-add-x`, `issue-45-crash` or `gh-7` in its last part.
pub fn issue_of(branch: &str) -> Option<u64> {
    let last = branch.rsplit('/').next()?;
    let words: Vec<&str> = last.split(['-', '_']).filter(|w| !w.is_empty()).collect();
    let number = |w: &str| {
        (w.len() <= 9 && !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()))
            .then(|| w.parse().ok())
            .flatten()
            .filter(|n| *n > 0)
    };
    if words.len() > 1 {
        if let Some(n) = number(words[0]) {
            return Some(n);
        }
    }
    words.windows(2).find_map(|pair| {
        ISSUE_WORDS
            .contains(&pair[0].to_ascii_lowercase().as_str())
            .then(|| number(pair[1]))
            .flatten()
    })
}

/// The description: the commits, a line that closes the issue, then the repository's template.
pub fn full_body(generated: &str, issue: Option<u64>, template: Option<&str>) -> String {
    let mut parts = Vec::new();
    if !generated.trim().is_empty() {
        parts.push(generated.trim().to_owned());
    }
    if let Some(n) = issue {
        let mentioned = generated.contains(&format!("#{n}"))
            || template.is_some_and(|t| t.contains(&format!("#{n}")));
        if !mentioned {
            parts.push(format!("Closes #{n}"));
        }
    }
    if let Some(text) = template.map(str::trim).filter(|t| !t.is_empty()) {
        parts.push(text.to_owned());
    }
    parts.join("\n\n")
}

/// The file in `dir` whose name is `name` in any case.
fn file_named(dir: &Path, name: &str) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
        .filter(|p| p.is_file())
}

/// The first Markdown file in `dir`, `preferred` (any case) before the others.
fn first_markdown(dir: &Path, preferred: &str) -> Option<PathBuf> {
    if let Some(found) = file_named(dir, preferred) {
        return Some(found);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md")))
        .collect();
    files.sort();
    files.into_iter().next()
}

/// The request template of the repository, as (path relative to the root, text). A template too
/// long to pass as one argument is skipped.
pub fn template(root: &Path, provider: Provider) -> Option<(String, String)> {
    let candidates: Vec<PathBuf> = match provider {
        Provider::Github => [".github", "", "docs"]
            .iter()
            .filter_map(|dir| file_named(&root.join(dir), "pull_request_template.md"))
            .chain(first_markdown(
                &root.join(".github/PULL_REQUEST_TEMPLATE"),
                "",
            ))
            .collect(),
        Provider::Gitlab => {
            first_markdown(&root.join(".gitlab/merge_request_templates"), "default.md")
                .into_iter()
                .collect()
        }
    };
    let (found, text) = candidates.into_iter().find_map(|found| {
        let text = std::fs::read_to_string(&found).ok()?.replace("\r\n", "\n");
        (!text.trim().is_empty() && text.len() <= MAX_TEXT / 2).then_some((found, text))
    })?;
    let relative = found
        .strip_prefix(root)
        .unwrap_or(&found)
        .to_string_lossy()
        .replace('\\', "/");
    Some((relative, text))
}

/// Subject and body of each commit, newest first, from `%s%x1f%b%x1e` records.
fn parse_commits(text: &str) -> Vec<(String, String)> {
    text.split('\u{1e}')
        .filter_map(|record| {
            let record = record.trim_start_matches(['\n', '\r']);
            let (subject, body) = record.split_once('\u{1f}')?;
            (!subject.trim().is_empty()).then(|| (subject.to_owned(), body.to_owned()))
        })
        .collect()
}

/// What a new pull request of the current branch would be.
pub fn draft(path: &Path) -> Result<Draft> {
    draft_for(path, None)
}

/// What a new pull request of `branch` (the current branch when None) would be. Starts only
/// Git, never the provider's tool; works without a network.
pub fn draft_for(path: &Path, branch: Option<&str>) -> Result<Draft> {
    let root = root(path)?;
    let state = super::gitrepository::checked(&root, true)?;
    let branch = match branch.map(str::trim).filter(|b| !b.is_empty()) {
        Some(name) => {
            if !state
                .refs
                .iter()
                .any(|r| r.kind == "branch" && r.name == name)
            {
                return Err(fail(format!("There is no local branch {name}.")));
            }
            Some(name.to_owned())
        }
        None => state.branch.clone(),
    };
    let reference = branch.as_deref().and_then(|name| {
        state
            .refs
            .iter()
            .find(|r| r.kind == "branch" && r.name == name)
    });
    let upstream = reference.and_then(|r| r.upstream.clone());
    let remote = target_remote(&state.remotes, upstream.as_deref());
    let provider = remote.as_ref().and_then(remote_provider);
    let program = provider.map(|p| p.program().to_owned());
    let available = program.as_deref().and_then(installed).is_some();
    let base = remote
        .as_ref()
        .and_then(|r| default_branch(&root, &r.name, &state.refs));
    let bases = remote
        .as_ref()
        .map(|r| remote_branches(&r.name, &state.refs))
        .unwrap_or_default();
    let commits = match (&branch, &remote, &base) {
        (Some(name), Some(r), Some(b)) if name != b => {
            let range = format!("refs/remotes/{}/{}..refs/heads/{}", r.name, b, name);
            let limit = format!("--max-count={MAX_COMMITS}");
            git(
                &root,
                &[
                    "log",
                    "--no-merges",
                    &limit,
                    "--format=%s%x1f%b%x1e",
                    &range,
                    "--",
                ],
            )
            .map(|text| parse_commits(&text))
            .unwrap_or_default()
        }
        _ => Vec::new(),
    };
    let name = branch.as_deref().unwrap_or("");
    let (title, generated) = compose(name, &commits);
    let issue = issue_of(name);
    let found = provider.and_then(|p| template(&root, p));
    let body = full_body(&generated, issue, found.as_ref().map(|(_, t)| t.as_str()));
    let ahead = reference.map_or(0, |r| r.ahead);
    let blocked = blocked_of(branch.as_deref(), reference, base.as_deref());
    Ok(Draft {
        provider,
        program,
        available,
        repository: remote.as_ref().and_then(|r| repo_path(&r.fetch_url)),
        remote: remote.map(|r| r.name),
        branch,
        base,
        bases,
        title,
        body,
        template: found.map(|(name, _)| name),
        issue,
        blocked,
        ahead,
    })
}

fn blocked_of(
    branch: Option<&str>,
    reference: Option<&Reference>,
    base: Option<&str>,
) -> Option<Blocked> {
    match (branch, reference) {
        (None, _) => Some(Blocked::Detached),
        (Some(name), _) if base == Some(name) => Some(Blocked::DefaultBranch),
        (Some(_), Some(r)) if r.upstream.is_none() || r.upstream_gone => Some(Blocked::NotPushed),
        (Some(_), Some(r)) if r.ahead > 0 => Some(Blocked::UnpushedCommits),
        _ => None,
    }
}

/// The branches Git knows of `remote`, by name.
fn remote_branches(remote: &str, refs: &[Reference]) -> Vec<String> {
    let prefix = format!("refs/remotes/{remote}/");
    let mut names: Vec<String> = refs
        .iter()
        .filter(|r| r.kind == "remote")
        .filter_map(|r| r.full_name.strip_prefix(&prefix))
        .filter(|name| *name != "HEAD")
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The remote's default branch: the target of `refs/remotes/<remote>/HEAD` (a symbolic
/// reference, which Git keeps only as a loose file), else `main` or `master` when the
/// remote has one of them. `refs` are the references Gall already read; no process starts.
fn default_branch(root: &Path, remote: &str, refs: &[Reference]) -> Option<String> {
    let prefix = format!("refs/remotes/{remote}/");
    let pointed = super::gitfacts::common_dir(root)
        .and_then(|dir| std::fs::read_to_string(dir.join(format!("{prefix}HEAD"))).ok())
        .and_then(|text| {
            text.trim()
                .strip_prefix("ref: ")
                .and_then(|target| target.strip_prefix(&prefix))
                .map(str::to_owned)
        })
        .filter(|name| !name.is_empty());
    pointed.or_else(|| {
        ["main", "master"]
            .into_iter()
            .find(|name| {
                refs.iter()
                    .any(|r| r.kind == "remote" && r.full_name == format!("{prefix}{name}"))
            })
            .map(str::to_owned)
    })
}

/// The service, tool and repository that requests of this repository go through.
#[derive(Clone)]
struct Target {
    provider: Provider,
    program: String,
    remote: Remote,
    repo: String,
}

fn missing_tool(provider: Provider) -> CoreError {
    fail(match provider {
        Provider::Github => {
            "Install the GitHub CLI (gh) and sign in with `gh auth login` to use pull requests."
        }
        Provider::Gitlab => {
            "Install the GitLab CLI (glab) and sign in with `glab auth login` to use merge requests."
        }
    })
}

/// The target of the repository at `root`, or a message saying what is missing.
fn target(root: &Path) -> Result<Target> {
    let state = super::gitrepository::checked(root, false)?;
    let upstream = state.branch.as_deref().and_then(|name| {
        state
            .refs
            .iter()
            .find(|r| r.kind == "branch" && r.name == name)
            .and_then(|r| r.upstream.clone())
    });
    let remote = target_remote(&state.remotes, upstream.as_deref());
    let provider = remote.as_ref().and_then(remote_provider).ok_or_else(|| {
        fail("The remote of this branch is not on GitHub or GitLab, so Gall has no tool for its pull requests.")
    })?;
    let remote = remote.expect("a provider comes from a remote");
    let program = installed(provider.program()).ok_or_else(|| missing_tool(provider))?;
    let url = if provider_of(&remote.fetch_url).is_some() {
        &remote.fetch_url
    } else {
        &remote.push_url
    };
    let repo = repo_arg(provider, url)
        .ok_or_else(|| fail(format!("Gall cannot tell the repository of {url}.")))?;
    Ok(Target {
        provider,
        program,
        remote,
        repo,
    })
}

/// Which requests to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Filter {
    /// Every open request.
    Open,
    /// Open requests the user opened.
    Mine,
    /// Open requests waiting for the user's review.
    Review,
    /// Closed and merged requests.
    Closed,
}

/// The JSON fields `gh` lists.
const GH_FIELDS: &str = "number,title,state,url,isDraft,author,headRefName,baseRefName,headRefOid,updatedAt,reviewDecision,statusCheckRollup,mergeable,additions,deletions,labels";

/// The arguments that list requests. Values are passed as `--flag=value`, so none can be
/// read as another option. `me` is the GitLab user name (`glab` has no `@me` for authors).
pub fn requests_argv(
    provider: Provider,
    program: &str,
    repo: &str,
    filter: Filter,
    me: Option<&str>,
) -> Vec<String> {
    let mut argv: Vec<String> = vec![program.into()];
    let push =
        |argv: &mut Vec<String>, items: &[&str]| argv.extend(items.iter().map(|s| (*s).to_owned()));
    match provider {
        Provider::Github => {
            push(&mut argv, &["pr", "list"]);
            argv.push(format!("--repo={repo}"));
            argv.push(format!("--limit={LIST_LIMIT}"));
            argv.push(format!("--json={GH_FIELDS}"));
            match filter {
                Filter::Open => push(&mut argv, &["--state=open"]),
                Filter::Mine => push(&mut argv, &["--state=open", "--author=@me"]),
                Filter::Review => push(
                    &mut argv,
                    &["--state=open", "--search=review-requested:@me"],
                ),
                Filter::Closed => push(&mut argv, &["--state=closed"]),
            }
        }
        Provider::Gitlab => {
            push(&mut argv, &["mr", "list"]);
            argv.push(format!("--repo={repo}"));
            argv.push("--output=json".into());
            match filter {
                Filter::Open => argv.push(format!("--per-page={LIST_LIMIT}")),
                Filter::Mine => {
                    argv.push(format!("--per-page={LIST_LIMIT}"));
                    argv.push(format!("--author={}", me.unwrap_or_default()));
                }
                Filter::Review => {
                    argv.push(format!("--per-page={LIST_LIMIT}"));
                    argv.push("--reviewer=@me".into());
                }
                // `--closed` leaves out merged requests: list all and keep the finished ones.
                Filter::Closed => push(
                    &mut argv,
                    &["--all", "--per-page=100", "--order=updated_at"],
                ),
            }
        }
    }
    argv
}

/// One request as a list shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub number: u64,
    pub title: String,
    /// `open`, `draft`, `closed` or `merged`.
    pub state: String,
    pub url: String,
    pub author: String,
    /// The branch the changes come from.
    pub head: String,
    /// The branch they go into.
    pub base: String,
    /// The commit the request is at now.
    pub head_sha: String,
    /// When it last changed (ISO 8601).
    pub updated: String,
    /// The checks together: `pass`, `fail` or `pending`; None without checks.
    pub checks: Option<String>,
    /// `approved`, `changesRequested` or `required`; None when the service does not say.
    pub review: Option<String>,
    pub conflicts: bool,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub labels: Vec<String>,
}

/// One check (CI job or status) of a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub name: String,
    /// `pass`, `fail`, `pending` or `skipped`.
    pub state: String,
    pub url: String,
}

/// A comment or review in the request's conversation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Note {
    pub author: String,
    /// `comment`, `approved`, `changesRequested` or `reviewed`.
    pub kind: String,
    pub body: String,
    pub at: String,
}

/// Everything the request view shows of one request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    #[serde(flatten)]
    pub summary: Summary,
    pub body: String,
    pub created: String,
    pub checks_list: Vec<Check>,
    pub notes: Vec<Note>,
    pub changed_files: Option<u64>,
    /// `clean`, `conflicts`, `blocked`, `behind`, `unstable`, `draft`, `checking` or None.
    pub merge_state: Option<String>,
    /// The service's own word for the merge state, for the cases Gall sums up as `blocked`.
    pub merge_detail: Option<String>,
    pub auto_merge: bool,
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn state_name(state: &str, draft: bool) -> String {
    let state = state.to_ascii_lowercase();
    let state = if state == "opened" {
        "open".to_owned()
    } else {
        state
    };
    if draft && state == "open" {
        "draft".into()
    } else {
        state
    }
}

fn gh_check(value: &Value) -> Check {
    if text(value, "__typename") == "StatusContext" {
        let state = match text(value, "state").as_str() {
            "SUCCESS" => "pass",
            "PENDING" | "EXPECTED" => "pending",
            _ => "fail",
        };
        return Check {
            name: text(value, "context"),
            state: state.into(),
            url: text(value, "targetUrl"),
        };
    }
    let state = if text(value, "status") != "COMPLETED" {
        "pending"
    } else {
        match text(value, "conclusion").as_str() {
            "SUCCESS" | "NEUTRAL" => "pass",
            "SKIPPED" => "skipped",
            _ => "fail",
        }
    };
    let name = text(value, "name");
    let workflow = text(value, "workflowName");
    Check {
        name: if workflow.is_empty() || workflow == name {
            name
        } else {
            format!("{workflow} / {name}")
        },
        state: state.into(),
        url: text(value, "detailsUrl"),
    }
}

fn gl_pipeline(status: &str) -> &'static str {
    match status {
        "success" => "pass",
        "failed" | "canceled" | "cancelled" => "fail",
        "skipped" => "skipped",
        _ => "pending",
    }
}

/// The checks together: any failure fails, else anything running is pending.
fn rollup(checks: &[Check]) -> Option<String> {
    if checks.is_empty() {
        None
    } else if checks.iter().any(|c| c.state == "fail") {
        Some("fail".into())
    } else if checks.iter().any(|c| c.state == "pending") {
        Some("pending".into())
    } else {
        Some("pass".into())
    }
}

fn labels(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|l| {
                    l.as_str()
                        .map(str::to_owned)
                        .or_else(|| l.get("name")?.as_str().map(str::to_owned))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn gh_checks(value: &Value) -> Vec<Check> {
    value["statusCheckRollup"]
        .as_array()
        .map(|items| items.iter().map(gh_check).collect())
        .unwrap_or_default()
}

fn gh_summary(value: &Value) -> Summary {
    let draft = value["isDraft"].as_bool().unwrap_or(false);
    Summary {
        number: value["number"].as_u64().unwrap_or(0),
        title: text(value, "title"),
        state: state_name(&text(value, "state"), draft),
        url: text(value, "url"),
        author: text(&value["author"], "login"),
        head: text(value, "headRefName"),
        base: text(value, "baseRefName"),
        head_sha: text(value, "headRefOid"),
        updated: text(value, "updatedAt"),
        checks: rollup(&gh_checks(value)),
        review: match text(value, "reviewDecision").as_str() {
            "APPROVED" => Some("approved".into()),
            "CHANGES_REQUESTED" => Some("changesRequested".into()),
            "REVIEW_REQUIRED" => Some("required".into()),
            _ => None,
        },
        conflicts: text(value, "mergeable") == "CONFLICTING",
        additions: value["additions"].as_u64(),
        deletions: value["deletions"].as_u64(),
        labels: labels(&value["labels"]),
    }
}

fn gl_checks(value: &Value) -> Vec<Check> {
    let pipeline = if value["head_pipeline"].is_object() {
        &value["head_pipeline"]
    } else {
        &value["pipeline"]
    };
    let status = text(pipeline, "status");
    if status.is_empty() {
        return Vec::new();
    }
    vec![Check {
        name: "Pipeline".into(),
        state: gl_pipeline(&status).into(),
        url: text(pipeline, "web_url"),
    }]
}

fn gl_summary(value: &Value) -> Summary {
    let draft = value["draft"].as_bool().unwrap_or(false)
        || value["work_in_progress"].as_bool().unwrap_or(false);
    let status = text(value, "detailed_merge_status");
    let checks = gl_checks(value);
    Summary {
        number: value["iid"].as_u64().unwrap_or(0),
        title: text(value, "title"),
        state: state_name(&text(value, "state"), draft),
        url: text(value, "web_url"),
        author: text(&value["author"], "username"),
        head: text(value, "source_branch"),
        base: text(value, "target_branch"),
        head_sha: text(value, "sha"),
        updated: text(value, "updated_at"),
        checks: rollup(&checks)
            .or_else(|| (status == "ci_still_running").then(|| "pending".into())),
        review: match status.as_str() {
            "not_approved" => Some("required".into()),
            "requested_changes" => Some("changesRequested".into()),
            _ => None,
        },
        conflicts: value["has_conflicts"].as_bool().unwrap_or(false) || status == "conflict",
        additions: None,
        deletions: None,
        labels: labels(&value["labels"]),
    }
}

fn parse_json(provider: Provider, text: &str) -> Result<Value> {
    let text = text.trim();
    let text = if text.is_empty() { "[]" } else { text };
    serde_json::from_str(text).map_err(|e| {
        fail(format!(
            "{} answered in an unexpected way: {e}",
            provider.program()
        ))
    })
}

/// The requests in the JSON list the tool printed; `Closed` keeps only finished ones.
pub fn parse_requests(provider: Provider, filter: Filter, text: &str) -> Result<Vec<Summary>> {
    let value = parse_json(provider, text)?;
    let items = value
        .as_array()
        .ok_or_else(|| fail(format!("{} did not list requests.", provider.program())))?;
    let mut list: Vec<Summary> = items
        .iter()
        .map(|item| match provider {
            Provider::Github => gh_summary(item),
            Provider::Gitlab => gl_summary(item),
        })
        .filter(|s| s.number > 0)
        .filter(|s| filter != Filter::Closed || !matches!(s.state.as_str(), "open" | "draft"))
        .collect();
    list.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.number.cmp(&a.number)));
    Ok(list)
}

fn merge_state(provider: Provider, value: &Value) -> (Option<String>, Option<String>) {
    let (raw, state) = match provider {
        Provider::Github => {
            let raw = text(value, "mergeStateStatus");
            let state = match raw.as_str() {
                "CLEAN" | "HAS_HOOKS" => "clean",
                "DIRTY" => "conflicts",
                "BLOCKED" => "blocked",
                "BEHIND" => "behind",
                "UNSTABLE" => "unstable",
                "DRAFT" => "draft",
                "UNKNOWN" => "checking",
                _ => "",
            };
            (raw, state)
        }
        Provider::Gitlab => {
            let raw = text(value, "detailed_merge_status");
            let state = match raw.as_str() {
                "mergeable" => "clean",
                "conflict" => "conflicts",
                "need_rebase" => "behind",
                "ci_still_running" => "unstable",
                "draft_status" => "draft",
                "checking" | "unchecked" | "preparing" | "approvals_syncing" => "checking",
                "" => "",
                _ => "blocked",
            };
            (raw, state)
        }
    };
    (
        (!state.is_empty()).then(|| state.to_owned()),
        (!raw.is_empty()).then(|| raw.to_ascii_lowercase().replace('_', " ")),
    )
}

/// The request in the JSON the tool printed for `view`.
pub fn parse_detail(provider: Provider, output: &str) -> Result<Detail> {
    let value = parse_json(provider, output)?;
    if !value.is_object() {
        return Err(fail(format!(
            "{} did not describe the request.",
            provider.program()
        )));
    }
    let (merge_state, merge_detail) = merge_state(provider, &value);
    let mut notes: Vec<Note> = Vec::new();
    let detail = match provider {
        Provider::Github => {
            for review in value["reviews"].as_array().into_iter().flatten() {
                let kind = match text(review, "state").as_str() {
                    "APPROVED" => "approved",
                    "CHANGES_REQUESTED" => "changesRequested",
                    "PENDING" => continue,
                    _ => "reviewed",
                };
                let body = text(review, "body");
                if kind == "reviewed" && body.trim().is_empty() {
                    continue;
                }
                notes.push(Note {
                    author: text(&review["author"], "login"),
                    kind: kind.into(),
                    body,
                    at: text(review, "submittedAt"),
                });
            }
            for comment in value["comments"].as_array().into_iter().flatten() {
                notes.push(Note {
                    author: text(&comment["author"], "login"),
                    kind: "comment".into(),
                    body: text(comment, "body"),
                    at: text(comment, "createdAt"),
                });
            }
            Detail {
                summary: gh_summary(&value),
                body: text(&value, "body"),
                created: text(&value, "createdAt"),
                checks_list: gh_checks(&value),
                notes: Vec::new(),
                changed_files: value["changedFiles"].as_u64(),
                merge_state,
                merge_detail,
                auto_merge: value["autoMergeRequest"].is_object(),
            }
        }
        Provider::Gitlab => {
            let list = value
                .get("Notes")
                .or_else(|| value.get("notes"))
                .and_then(Value::as_array);
            for note in list.into_iter().flatten() {
                if note["system"].as_bool().unwrap_or(false) {
                    continue;
                }
                notes.push(Note {
                    author: text(&note["author"], "username"),
                    kind: "comment".into(),
                    body: text(note, "body"),
                    at: text(note, "created_at"),
                });
            }
            Detail {
                summary: gl_summary(&value),
                body: text(&value, "description"),
                created: text(&value, "created_at"),
                checks_list: gl_checks(&value),
                notes: Vec::new(),
                changed_files: text(&value, "changes_count")
                    .trim_end_matches('+')
                    .parse()
                    .ok(),
                merge_state,
                merge_detail,
                auto_merge: value["merge_when_pipeline_succeeds"]
                    .as_bool()
                    .unwrap_or(false)
                    || value["auto_merge_enabled"].as_bool().unwrap_or(false),
            }
        }
    };
    notes.sort_by(|a, b| a.at.cmp(&b.at));
    Ok(Detail { notes, ..detail })
}

/// The arguments that read one request.
pub fn detail_argv(provider: Provider, program: &str, repo: &str, number: u64) -> Vec<String> {
    match provider {
        Provider::Github => vec![
            program.into(),
            "pr".into(),
            "view".into(),
            number.to_string(),
            format!("--repo={repo}"),
            format!("--json={GH_FIELDS},body,createdAt,mergeStateStatus,reviews,comments,changedFiles,autoMergeRequest"),
        ],
        Provider::Gitlab => vec![
            program.into(),
            "mr".into(),
            "view".into(),
            number.to_string(),
            format!("--repo={repo}"),
            "--comments".into(),
            "--output=json".into(),
        ],
    }
}

/// How a request is merged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Method {
    Merge,
    Squash,
    Rebase,
}

/// What the request view does to a request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Action {
    #[serde(rename_all = "camelCase")]
    Merge {
        method: Method,
        /// Delete the branch on the remote afterwards.
        delete_branch: bool,
        /// Merge once the checks pass instead of now.
        auto: bool,
        /// The commit the user saw; the service refuses when the request moved since.
        head: Option<String>,
    },
    Close,
    Reopen,
    Ready,
    Draft,
    Approve,
    RequestChanges {
        body: String,
    },
    Comment {
        body: String,
    },
    Checkout,
}

fn checked_text(body: &str, what: &str) -> Result<String> {
    let body = body.trim();
    if body.is_empty() {
        return Err(fail(format!("Write the {what} first.")));
    }
    if body.len() > MAX_TEXT {
        return Err(fail(format!(
            "The {what} is too long: keep it under {MAX_TEXT} characters."
        )));
    }
    Ok(body.to_owned())
}

/// A commit ID the user saw, or None for anything that is not one.
fn commit_id(head: &Option<String>) -> Option<&str> {
    head.as_deref()
        .filter(|h| matches!(h.len(), 40 | 64) && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The arguments that do `action` to request `number`.
pub fn action_argv(
    provider: Provider,
    program: &str,
    repo: &str,
    number: u64,
    action: &Action,
) -> Result<Vec<String>> {
    let (kind, verb_of): (&str, fn(&Action) -> &'static str) = match provider {
        Provider::Github => ("pr", |a| match a {
            Action::Merge { .. } => "merge",
            Action::Close => "close",
            Action::Reopen => "reopen",
            Action::Ready | Action::Draft => "ready",
            Action::Approve | Action::RequestChanges { .. } => "review",
            Action::Comment { .. } => "comment",
            Action::Checkout => "checkout",
        }),
        Provider::Gitlab => ("mr", |a| match a {
            Action::Merge { .. } => "merge",
            Action::Close => "close",
            Action::Reopen => "reopen",
            Action::Ready | Action::Draft => "update",
            Action::Approve => "approve",
            Action::RequestChanges { .. } => "",
            Action::Comment { .. } => "note",
            Action::Checkout => "checkout",
        }),
    };
    let verb = verb_of(action);
    if verb.is_empty() {
        return Err(fail(
            "GitLab's command line tool cannot request changes. Leave a comment instead.",
        ));
    }
    let mut argv: Vec<String> = vec![
        program.into(),
        kind.into(),
        verb.into(),
        number.to_string(),
        format!("--repo={repo}"),
    ];
    match (provider, action) {
        (
            Provider::Github,
            Action::Merge {
                method,
                delete_branch,
                auto,
                head,
            },
        ) => {
            argv.push(
                match method {
                    Method::Merge => "--merge",
                    Method::Squash => "--squash",
                    Method::Rebase => "--rebase",
                }
                .into(),
            );
            if *delete_branch {
                argv.push("--delete-branch".into());
            }
            if *auto {
                argv.push("--auto".into());
            }
            if let Some(head) = commit_id(head) {
                argv.push(format!("--match-head-commit={head}"));
            }
        }
        (
            Provider::Gitlab,
            Action::Merge {
                method,
                delete_branch,
                auto,
                head,
            },
        ) => {
            argv.push("--yes".into());
            argv.push(format!("--auto-merge={auto}"));
            match method {
                Method::Merge => {}
                Method::Squash => argv.push("--squash".into()),
                Method::Rebase => argv.push("--rebase".into()),
            }
            if *delete_branch {
                argv.push("--remove-source-branch".into());
            }
            if let Some(head) = commit_id(head) {
                argv.push(format!("--sha={head}"));
            }
        }
        (Provider::Github, Action::Draft) => argv.push("--undo".into()),
        (Provider::Gitlab, Action::Ready) => argv.push("--ready".into()),
        (Provider::Gitlab, Action::Draft) => argv.push("--draft".into()),
        (Provider::Github, Action::Approve) => argv.push("--approve".into()),
        (Provider::Github, Action::RequestChanges { body }) => {
            argv.push("--request-changes".into());
            argv.push(format!("--body={}", checked_text(body, "review")?));
        }
        (Provider::Github, Action::Comment { body }) => {
            argv.push(format!("--body={}", checked_text(body, "comment")?));
        }
        (Provider::Gitlab, Action::Comment { body }) => {
            argv.push(format!("--message={}", checked_text(body, "comment")?));
        }
        _ => {}
    }
    Ok(argv)
}

/// Repository root and filter.
type ListKey = (PathBuf, Filter);
type Listed = HashMap<ListKey, (Instant, Vec<Summary>)>;
static LISTED: OnceLock<Mutex<Listed>> = OnceLock::new();
fn listed<T>(f: impl FnOnce(&mut Listed) -> T) -> T {
    let mut map = LISTED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut map)
}
fn forget(root: &Path) {
    listed(|map| map.retain(|(r, _), _| r != root));
}

/// GitLab user names by tool path, asked once per run of the app.
static USERS: OnceLock<Mutex<HashMap<PathBuf, String>>> = OnceLock::new();

/// Runs a reading command and returns what it printed, or says why it failed.
fn read(root: &Path, provider: Provider, argv: &[String]) -> Result<String> {
    let outcome = super::gitcustom::run_in(root, argv, LIST_TIMEOUT, &|| false)?;
    if outcome.timed_out {
        return Err(fail(format!(
            "{} did not answer within a minute.",
            provider.program()
        )));
    }
    if outcome.code != Some(0) {
        return Err(fail(format!(
            "{} failed: {}",
            provider.program(),
            outcome.output.trim()
        )));
    }
    Ok(outcome.output)
}

/// The GitLab user signed in to `glab` for this repository.
fn gitlab_user(root: &Path, target: &Target) -> Result<String> {
    let users = USERS.get_or_init(Default::default);
    if let Some(name) = users.locked().get(root).cloned() {
        return Ok(name);
    }
    let argv = vec![target.program.clone(), "api".into(), "user".into()];
    let output = read(root, target.provider, &argv)?;
    let start = output.find('{').unwrap_or(0);
    let name = parse_json(target.provider, &output[start..])
        .map(|v| text(&v, "username"))
        .unwrap_or_default();
    if name.is_empty() {
        return Err(fail(
            "glab did not say which user is signed in. Sign in with `glab auth login`.",
        ));
    }
    {
        let mut map = users.locked();
        map.insert(root.to_owned(), name.clone());
    }
    Ok(name)
}

/// The requests of the repository that match `filter`. An answer is reused for half a minute
/// unless `fresh` asks the service again.
pub fn requests(path: &Path, filter: Filter, fresh: bool) -> Result<Vec<Summary>> {
    let root = root(path)?;
    let key = (root.clone(), filter);
    if !fresh {
        if let Some(found) = listed(|map| {
            map.retain(|_, (at, _)| at.elapsed() < LIST_KEPT);
            map.get(&key).map(|(_, items)| items.clone())
        }) {
            return Ok(found);
        }
    }
    let target = target(&root)?;
    let me = match (target.provider, filter) {
        (Provider::Gitlab, Filter::Mine) => Some(gitlab_user(&root, &target)?),
        _ => None,
    };
    let argv = requests_argv(
        target.provider,
        &target.program,
        &target.repo,
        filter,
        me.as_deref(),
    );
    let items = parse_requests(
        target.provider,
        filter,
        &read(&root, target.provider, &argv)?,
    )?;
    listed(|map| map.insert(key, (Instant::now(), items.clone())));
    Ok(items)
}

/// Everything about request `number`: description, checks, reviews and comments.
pub fn detail(path: &Path, number: u64) -> Result<Detail> {
    let root = root(path)?;
    let target = target(&root)?;
    let argv = detail_argv(target.provider, &target.program, &target.repo, number);
    parse_detail(target.provider, &read(&root, target.provider, &argv)?)
}

/// Does `action` to request `number` and returns what the tool printed. Registered under `id`,
/// so `gitcustom::cancel` stops it.
pub fn act(path: &Path, id: &str, number: u64, action: &Action) -> Result<String> {
    let root = root(path)?;
    let target = target(&root)?;
    let argv = action_argv(
        target.provider,
        &target.program,
        &target.repo,
        number,
        action,
    )?;
    let outcome = super::gitcustom::run(&root, id, &argv)?;
    forget(&root);
    if outcome.cancelled {
        return Err(fail("The command was stopped."));
    }
    if outcome.timed_out {
        return Err(fail(format!(
            "{} took too long and was stopped.",
            target.provider.program()
        )));
    }
    if outcome.code != Some(0) {
        return Err(fail(format!(
            "{} failed: {}",
            target.provider.program(),
            outcome.output.trim()
        )));
    }
    if matches!(action, Action::Merge { auto: false, .. } | Action::Close) {
        let _ = git(
            &root,
            &["update-ref", "-d", &format!("{HIDDEN_PREFIX}{number}")],
        );
    }
    Ok(outcome.output.trim().to_owned())
}

/// What a new request is made of.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NewRequest {
    /// The branch with the changes; the current branch when None.
    pub branch: Option<String>,
    /// The branch they go into; the remote's default branch when None.
    pub base: Option<String>,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

/// The arguments that create a request of `branch` into `base`. `head_repo` is the repository
/// the branch was pushed to when it is not the receiving one (a fork).
#[allow(clippy::too_many_arguments)]
pub fn create_argv(
    provider: Provider,
    program: &str,
    repo: &str,
    head_repo: Option<&str>,
    branch: &str,
    base: Option<&str>,
    title: &str,
    body: &str,
    draft: bool,
) -> Vec<String> {
    let mut argv = vec![program.to_owned()];
    match provider {
        Provider::Github => {
            let owner = head_repo.and_then(|r| r.split('/').next());
            let head = match owner {
                Some(owner) => format!("{owner}:{branch}"),
                None => branch.to_owned(),
            };
            argv.extend([
                "pr".into(),
                "create".into(),
                format!("--repo={repo}"),
                format!("--head={head}"),
            ]);
            if let Some(base) = base {
                argv.push(format!("--base={base}"));
            }
            argv.extend([format!("--title={title}"), format!("--body={body}")]);
            if draft {
                argv.push("--draft".into());
            }
        }
        Provider::Gitlab => {
            argv.extend([
                "mr".into(),
                "create".into(),
                format!("--repo={repo}"),
                format!("--source-branch={branch}"),
            ]);
            if let Some(head) = head_repo {
                argv.push(format!("--head={head}"));
            }
            if let Some(base) = base {
                argv.push(format!("--target-branch={base}"));
            }
            argv.extend([format!("--title={title}"), format!("--description={body}")]);
            if draft {
                argv.push("--draft".into());
            }
            argv.push("--yes".into());
        }
    }
    argv
}

/// The web address of the new request in the tool's output: its last `http(s)://` word.
pub fn created_url(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .rfind(|word| word.starts_with("https://") || word.starts_with("http://"))
        .map(|word| word.trim_end_matches(['.', ',', ')']).to_owned())
}

/// A branch name that is safe inside a refspec and as an option value.
fn plain_branch(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty()
        || name.starts_with('-')
        || name.contains("..")
        || name
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || ":^~?*[\\".contains(c))
    {
        return Err(fail(format!("{name} is not a branch name Gall can use.")));
    }
    Ok(name)
}

/// Creates a request and returns its web address. Registered under `id`, so
/// `gitcustom::cancel` stops it.
pub fn create(path: &Path, id: &str, request: &NewRequest) -> Result<String> {
    let root = root(path)?;
    let title = request.title.trim();
    if title.is_empty() {
        return Err(fail("Give the pull request a title."));
    }
    if title.len() + request.body.len() > MAX_TEXT {
        return Err(fail(format!(
            "The description is too long: keep it under {MAX_TEXT} characters."
        )));
    }
    let draft = draft_for(&root, request.branch.as_deref())?;
    let branch = draft.branch.clone().unwrap_or_default();
    let base = request
        .base
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty())
        .map(plain_branch)
        .transpose()?
        .map(str::to_owned)
        .or(draft.base.clone());
    let blocked = match draft.blocked {
        // Another base makes the default branch a valid source.
        Some(Blocked::DefaultBranch) if base.as_deref() != Some(branch.as_str()) => None,
        other => other,
    };
    if let Some(blocked) = blocked {
        return Err(fail(
            blocked.message(draft.branch.as_deref().unwrap_or("HEAD"), draft.ahead),
        ));
    }
    if base.as_deref() == Some(branch.as_str()) {
        return Err(fail(format!(
            "{branch} cannot go into itself. Choose another base branch."
        )));
    }
    let target = target(&root)?;
    // The repository the branch was pushed to, when it differs from the receiving one.
    let state = super::gitrepository::checked(&root, false)?;
    let pushed = state
        .refs
        .iter()
        .find(|r| r.kind == "branch" && r.name == branch)
        .and_then(|r| chosen_remote(&state.remotes, r.upstream.as_deref()))
        .and_then(|r| repo_path(&r.fetch_url));
    let receiving = repo_path(&target.remote.fetch_url);
    let head_repo = pushed.filter(|p| Some(p) != receiving.as_ref());
    let argv = create_argv(
        target.provider,
        &target.program,
        &target.repo,
        head_repo.as_deref(),
        &branch,
        base.as_deref(),
        title,
        request.body.trim(),
        request.draft,
    );
    let outcome = super::gitcustom::run(&root, id, &argv)?;
    forget(&root);
    if outcome.cancelled {
        return Err(fail("Creating the pull request was stopped."));
    }
    if outcome.timed_out {
        return Err(fail(format!(
            "{} took too long and was stopped.",
            target.provider.program()
        )));
    }
    if outcome.code != Some(0) {
        return Err(fail(format!(
            "{} failed: {}",
            target.provider.program(),
            outcome.output.trim()
        )));
    }
    created_url(&outcome.output).ok_or_else(|| {
        fail(format!(
            "{} created the request but printed no address: {}",
            target.provider.program(),
            outcome.output.trim()
        ))
    })
}

/// The two commits that show a request's changes: where its branch left the base, and its head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Fetched {
    pub base: String,
    pub head: String,
}

/// The reference a service keeps for the head of request `number`.
pub fn head_ref(provider: Provider, number: u64) -> String {
    match provider {
        Provider::Github => format!("refs/pull/{number}/head"),
        Provider::Gitlab => format!("refs/merge-requests/{number}/head"),
    }
}

/// Fetches request `number` (also from a fork) and its base branch without touching any branch
/// or the working folder, so its changes can be read in Gall before checking anything out.
/// The head is kept in the undo log of `gitkeep`, so no graph shows it.
pub fn fetch(path: &Path, number: u64, base: &str) -> Result<Fetched> {
    let root = root(path)?;
    let base = plain_branch(base)?;
    let state = super::gitrepository::checked(&root, false)?;
    let upstream = state.branch.as_deref().and_then(|name| {
        state
            .refs
            .iter()
            .find(|r| r.kind == "branch" && r.name == name)
            .and_then(|r| r.upstream.clone())
    });
    let remote = target_remote(&state.remotes, upstream.as_deref())
        .ok_or_else(|| fail("Add a remote first."))?;
    let provider = remote_provider(&remote).ok_or_else(|| {
        fail("The remote of this branch is not on GitHub or GitLab, so Gall has no tool for its pull requests.")
    })?;
    let hidden = format!("{HIDDEN_PREFIX}{number}");
    let tracking = format!("refs/remotes/{}/{base}", remote.name);
    let refspecs = [
        format!("+{}:{hidden}", head_ref(provider, number)),
        format!("+refs/heads/{base}:{tracking}"),
    ];
    let mut args = vec![
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--",
        remote.name.as_str(),
    ];
    args.extend(refspecs.iter().map(String::as_str));
    let cancel = std::sync::atomic::AtomicBool::new(false);
    super::gitadvanced::run(&root, &args, &cancel, &|_: String| {}, 64 * 1024)?;
    let head = git(
        &root,
        &["rev-parse", "--verify", &format!("{hidden}^{{commit}}")],
    )?
    .trim()
    .to_owned();
    // Fetching needs a reference; one that stays would show the request in every graph.
    super::gitjournal::keep_for_undo(&root, &head)?;
    git(&root, &["update-ref", "-d", &hidden, &head])?;
    let base = git(&root, &["merge-base", &tracking, &head])
        .map(|s| s.trim().to_owned())
        .ok()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            fail(format!(
                "The request and {tracking} have no commit in common."
            ))
        })?;
    Ok(Fetched { base, head })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn providers_come_from_the_host_of_every_url_form() {
        for (url, expected) in [
            ("https://github.com/GaMa87/gall.git", Some(Provider::Github)),
            ("git@github.com:GaMa87/gall.git", Some(Provider::Github)),
            (
                "ssh://git@github.example.com:2222/a/b",
                Some(Provider::Github),
            ),
            (
                "https://gitlab.com/group/sub/project",
                Some(Provider::Gitlab),
            ),
            ("git@gitlab.internal:team/app.git", Some(Provider::Gitlab)),
            ("https://user:pw@codeberg.org/a/b", None),
            ("/srv/git/github/project.git", None),
            ("../remote.git", None),
            ("https://example.com/github.com/x", None),
            ("https://[::1]:8080/repo", None),
        ] {
            assert_eq!(provider_of(url), expected, "{url}");
        }
    }

    #[test]
    fn the_repository_argument_names_host_and_path() {
        let gh = |url| repo_arg(Provider::Github, url);
        assert_eq!(
            gh("https://github.com/o/r.git").as_deref(),
            Some("github.com/o/r")
        );
        assert_eq!(
            gh("git@github.com-work:o/r.git").as_deref(),
            Some("github.com/o/r")
        );
        assert_eq!(
            gh("ssh://git@github.example.com:2222/o/r").as_deref(),
            Some("github.example.com/o/r")
        );
        let gl = |url| repo_arg(Provider::Gitlab, url);
        assert_eq!(
            gl("https://user:secret@gitlab.com/g/sub/p.git").as_deref(),
            Some("https://gitlab.com/g/sub/p")
        );
        assert_eq!(
            gl("git@gitlab-work:g/p.git").as_deref(),
            Some("git@gitlab-work:g/p.git")
        );
        assert_eq!(repo_path("https://github.com/only"), None);
    }

    fn remote(name: &str, host: &str) -> Remote {
        Remote {
            name: name.into(),
            fetch_url: format!("https://{host}/{name}/x"),
            push_url: format!("https://{host}/{name}/x"),
        }
    }

    #[test]
    fn the_upstream_remote_wins_then_origin_then_the_only_remote() {
        let all = [
            remote("origin", "github.com"),
            remote("fork", "github.com"),
            remote("fork/deep", "github.com"),
        ];
        assert_eq!(chosen_remote(&all, Some("fork/main")).unwrap().name, "fork");
        assert_eq!(
            chosen_remote(&all, Some("fork/deep/main")).unwrap().name,
            "fork/deep"
        );
        assert_eq!(chosen_remote(&all, None).unwrap().name, "origin");
        let up = [remote("up", "github.com")];
        assert_eq!(chosen_remote(&up, None).unwrap().name, "up");
        let two = [remote("a", "github.com"), remote("b", "github.com")];
        assert!(chosen_remote(&two, None).is_none());
    }

    #[test]
    fn requests_go_to_the_parent_of_a_fork_on_the_same_service() {
        let fork = [
            remote("origin", "github.com"),
            remote("upstream", "github.com"),
        ];
        assert_eq!(
            target_remote(&fork, Some("origin/topic")).unwrap().name,
            "upstream"
        );
        let mixed = [
            remote("origin", "github.com"),
            remote("upstream", "gitlab.com"),
        ];
        assert_eq!(target_remote(&mixed, None).unwrap().name, "origin");
        let local = [
            remote("origin", "github.com"),
            remote("upstream", "example.com"),
        ];
        assert_eq!(target_remote(&local, None).unwrap().name, "origin");
    }

    #[test]
    fn titles_and_descriptions_come_from_the_commits() {
        let one = vec![("Fix the thing".to_owned(), "Because.\n".to_owned())];
        assert_eq!(
            compose("bug/x", &one),
            ("Fix the thing".into(), "Because.".into())
        );
        let many = vec![
            ("Second".to_owned(), String::new()),
            ("First".to_owned(), String::new()),
        ];
        assert_eq!(
            compose("feature/git-pull_requests", &many),
            ("Git pull requests".into(), "- First\n- Second".into())
        );
        assert_eq!(compose("topic", &[]), ("Topic".into(), String::new()));
        assert_eq!(compose("feature/123-add-login", &[]).0, "Add login");
        assert_eq!(compose("bug/issue-45-crash", &[]).0, "Crash");
    }

    #[test]
    fn branch_names_link_their_issue() {
        for (branch, issue) in [
            ("feature/123-add-x", Some(123)),
            ("bug/issue-45-crash", Some(45)),
            ("GH-7_fix", Some(7)),
            ("feature/v2-api", None),
            ("release/2026", None),
            ("fix-2-bugs", None),
            ("feature/0-x", None),
        ] {
            assert_eq!(issue_of(branch), issue, "{branch}");
        }
        assert_eq!(full_body("- a", Some(5), None), "- a\n\nCloses #5");
        assert_eq!(full_body("Fixes #5", Some(5), None), "Fixes #5");
        assert_eq!(full_body("", None, Some("## Why\n")), "## Why");
        assert_eq!(full_body("- a", None, Some("  ")), "- a");
    }

    #[test]
    fn the_repository_template_is_found_in_any_usual_place() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        assert_eq!(template(root, Provider::Github), None);
        std::fs::create_dir_all(root.join(".github/PULL_REQUEST_TEMPLATE")).unwrap();
        std::fs::write(root.join(".github/PULL_REQUEST_TEMPLATE/b.md"), "B").unwrap();
        std::fs::write(root.join(".github/PULL_REQUEST_TEMPLATE/a.md"), "A").unwrap();
        assert_eq!(
            template(root, Provider::Github),
            Some((".github/PULL_REQUEST_TEMPLATE/a.md".into(), "A".into()))
        );
        std::fs::write(root.join("PULL_REQUEST_TEMPLATE.md"), "Root\r\n").unwrap();
        assert_eq!(template(root, Provider::Github).unwrap().1, "Root\n");
        std::fs::create_dir_all(root.join(".gitlab/merge_request_templates")).unwrap();
        std::fs::write(root.join(".gitlab/merge_request_templates/Bug.md"), "Bug").unwrap();
        std::fs::write(
            root.join(".gitlab/merge_request_templates/Default.md"),
            "Default",
        )
        .unwrap();
        assert_eq!(template(root, Provider::Gitlab).unwrap().1, "Default");
        std::fs::write(root.join("PULL_REQUEST_TEMPLATE.md"), "x".repeat(MAX_TEXT)).unwrap();
        assert_eq!(template(root, Provider::Github).unwrap().1, "A");
    }

    #[test]
    fn commit_records_split_on_the_separators() {
        let text = "Second\u{1f}\u{1e}\nFirst\u{1f}Body line\n\u{1e}\n";
        assert_eq!(
            parse_commits(text),
            vec![
                ("Second".to_owned(), String::new()),
                ("First".to_owned(), "Body line\n".to_owned())
            ]
        );
    }

    #[test]
    fn arguments_keep_every_value_inside_its_option() {
        let argv = create_argv(
            Provider::Github,
            "gh",
            "github.com/o/r",
            None,
            "topic",
            Some("main"),
            "--draft",
            "-x",
            false,
        );
        assert_eq!(
            argv,
            [
                "gh",
                "pr",
                "create",
                "--repo=github.com/o/r",
                "--head=topic",
                "--base=main",
                "--title=--draft",
                "--body=-x"
            ]
        );
        let argv = create_argv(
            Provider::Github,
            "gh",
            "github.com/up/r",
            Some("me/r"),
            "topic",
            None,
            "T",
            "B",
            true,
        );
        assert_eq!(argv[4], "--head=me:topic");
        assert_eq!(argv.last().unwrap(), "--draft");
        let argv = create_argv(
            Provider::Gitlab,
            "glab",
            "R",
            None,
            "topic",
            None,
            "T",
            "B",
            true,
        );
        assert_eq!(
            argv,
            [
                "glab",
                "mr",
                "create",
                "--repo=R",
                "--source-branch=topic",
                "--title=T",
                "--description=B",
                "--draft",
                "--yes"
            ]
        );
        let list = requests_argv(Provider::Github, "gh", "R", Filter::Review, None);
        assert!(list.contains(&"--search=review-requested:@me".to_owned()));
        let list = requests_argv(Provider::Gitlab, "glab", "R", Filter::Mine, Some("ana"));
        assert!(list.contains(&"--author=ana".to_owned()));
        assert!(
            requests_argv(Provider::Gitlab, "glab", "R", Filter::Closed, None)
                .contains(&"--all".to_owned())
        );
    }

    #[test]
    fn every_action_becomes_the_tools_own_command() {
        let head = Some("a".repeat(40));
        let merge = Action::Merge {
            method: Method::Squash,
            delete_branch: true,
            auto: false,
            head: head.clone(),
        };
        assert_eq!(
            action_argv(Provider::Github, "gh", "R", 7, &merge).unwrap(),
            [
                "gh",
                "pr",
                "merge",
                "7",
                "--repo=R",
                "--squash",
                "--delete-branch",
                &format!("--match-head-commit={}", "a".repeat(40))
            ]
        );
        assert_eq!(
            action_argv(Provider::Gitlab, "glab", "R", 7, &merge).unwrap(),
            [
                "glab",
                "mr",
                "merge",
                "7",
                "--repo=R",
                "--yes",
                "--auto-merge=false",
                "--squash",
                "--remove-source-branch",
                &format!("--sha={}", "a".repeat(40))
            ]
        );
        let bad_head = Action::Merge {
            method: Method::Merge,
            delete_branch: false,
            auto: true,
            head: Some("--x".into()),
        };
        assert_eq!(
            action_argv(Provider::Github, "gh", "R", 1, &bad_head).unwrap()[5..],
            ["--merge", "--auto"]
        );
        assert_eq!(
            action_argv(Provider::Github, "gh", "R", 1, &Action::Draft).unwrap()[2..],
            ["ready", "1", "--repo=R", "--undo"]
        );
        assert_eq!(
            action_argv(Provider::Gitlab, "glab", "R", 1, &Action::Ready).unwrap()[2..],
            ["update", "1", "--repo=R", "--ready"]
        );
        assert_eq!(
            action_argv(Provider::Gitlab, "glab", "R", 1, &Action::Approve).unwrap()[2],
            "approve"
        );
        let comment = Action::Comment {
            body: " -rf ".into(),
        };
        assert_eq!(
            action_argv(Provider::Gitlab, "glab", "R", 1, &comment).unwrap()[5],
            "--message=-rf"
        );
        assert!(action_argv(
            Provider::Github,
            "gh",
            "R",
            1,
            &Action::Comment { body: " ".into() }
        )
        .is_err());
        assert!(action_argv(
            Provider::Gitlab,
            "glab",
            "R",
            1,
            &Action::RequestChanges { body: "x".into() }
        )
        .is_err());
        let parsed: Action = serde_json::from_str(
            r#"{"action":"merge","method":"rebase","deleteBranch":false,"auto":true,"head":null}"#,
        )
        .unwrap();
        assert_eq!(
            parsed,
            Action::Merge {
                method: Method::Rebase,
                delete_branch: false,
                auto: true,
                head: None
            }
        );
    }

    #[test]
    fn listed_requests_parse_for_both_tools() {
        let gh = r#"[{"number":7,"title":"A","state":"OPEN","url":"https://github.com/o/r/pull/7","isDraft":true,"author":{"login":"ana"},"headRefName":"t","baseRefName":"main","updatedAt":"2026-01-02T00:00:00Z","reviewDecision":"APPROVED","mergeable":"CONFLICTING","statusCheckRollup":[{"__typename":"CheckRun","name":"build","status":"COMPLETED","conclusion":"SUCCESS"},{"__typename":"StatusContext","context":"ci","state":"PENDING"}],"labels":[{"name":"bug"}]},
                     {"number":3,"title":"B","state":"MERGED","url":"https://github.com/o/r/pull/3","isDraft":false,"updatedAt":"2026-01-03T00:00:00Z"}]"#;
        let items = parse_requests(Provider::Github, Filter::Open, gh).unwrap();
        assert_eq!(items[0].number, 3);
        assert_eq!(items[0].checks, None);
        let a = &items[1];
        assert_eq!((a.state.as_str(), a.author.as_str()), ("draft", "ana"));
        assert_eq!(a.checks.as_deref(), Some("pending"));
        assert_eq!(a.review.as_deref(), Some("approved"));
        assert!(a.conflicts);
        assert_eq!(a.labels, ["bug"]);
        assert_eq!(
            parse_requests(Provider::Github, Filter::Closed, gh)
                .unwrap()
                .len(),
            1
        );
        let glab = r#"[{"iid":12,"title":"C","state":"opened","web_url":"https://gitlab.com/g/p/-/merge_requests/12","draft":false,"author":{"username":"bo"},"source_branch":"s","target_branch":"main","detailed_merge_status":"not_approved","labels":["x"],"head_pipeline":{"status":"failed"}}]"#;
        let items = parse_requests(Provider::Gitlab, Filter::Open, glab).unwrap();
        assert_eq!((items[0].number, items[0].state.as_str()), (12, "open"));
        assert_eq!(items[0].review.as_deref(), Some("required"));
        assert_eq!(items[0].checks.as_deref(), Some("fail"));
        assert!(parse_requests(Provider::Github, Filter::Open, "")
            .unwrap()
            .is_empty());
        assert!(parse_requests(Provider::Github, Filter::Open, "not json").is_err());
    }

    #[test]
    fn a_request_reads_with_its_conversation() {
        let gh = r#"{"number":7,"title":"A","state":"OPEN","body":"Why","mergeStateStatus":"BEHIND","changedFiles":3,"autoMergeRequest":{"mergeMethod":"SQUASH"},
            "reviews":[{"author":{"login":"bo"},"state":"APPROVED","body":"","submittedAt":"2026-01-02T00:00:00Z"},{"author":{"login":"cy"},"state":"COMMENTED","body":"","submittedAt":"2026-01-01T00:00:00Z"}],
            "comments":[{"author":{"login":"ana"},"body":"Hi","createdAt":"2026-01-01T00:00:00Z"}]}"#;
        let d = parse_detail(Provider::Github, gh).unwrap();
        assert_eq!(d.merge_state.as_deref(), Some("behind"));
        assert_eq!((d.changed_files, d.auto_merge), (Some(3), true));
        assert_eq!(
            d.notes.iter().map(|n| n.kind.as_str()).collect::<Vec<_>>(),
            ["comment", "approved"]
        );
        let glab = r#"{"iid":4,"title":"B","state":"opened","description":"D","detailed_merge_status":"discussions_not_resolved","changes_count":"1000+","Notes":[{"author":{"username":"x"},"body":"added 1 commit","system":true},{"author":{"username":"y"},"body":"LGTM","created_at":"2026"}]}"#;
        let d = parse_detail(Provider::Gitlab, glab).unwrap();
        assert_eq!(d.merge_state.as_deref(), Some("blocked"));
        assert_eq!(d.merge_detail.as_deref(), Some("discussions not resolved"));
        assert_eq!(d.changed_files, Some(1000));
        assert_eq!(d.notes.len(), 1);
        assert!(parse_detail(Provider::Github, "[]").is_err());
    }

    #[test]
    fn the_created_address_is_the_last_web_address() {
        let gh =
            "Creating pull request for topic into main in o/r\n\nhttps://github.com/o/r/pull/9\n";
        assert_eq!(
            created_url(gh).as_deref(),
            Some("https://github.com/o/r/pull/9")
        );
        let glab = "!12 Title (topic)\n https://gitlab.com/g/p/-/merge_requests/12.\n";
        assert_eq!(
            created_url(glab).as_deref(),
            Some("https://gitlab.com/g/p/-/merge_requests/12")
        );
        assert_eq!(created_url("nothing"), None);
    }

    #[test]
    fn branch_names_in_refspecs_are_plain() {
        assert!(plain_branch("release/1.2").is_ok());
        for bad in ["", "-x", "a:b", "a b", "a..b", "a*", "a\\b"] {
            assert!(plain_branch(bad).is_err(), "{bad}");
        }
    }

    fn run(dir: &Path, args: &[&str]) {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn a_draft_reads_the_branch_and_its_commits_without_a_network() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("remote.git");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        run(tmp.path(), &["init", "-q", "--bare", "remote.git"]);
        run(&work, &["init", "-q", "-b", "main"]);
        run(&work, &["commit", "-q", "--allow-empty", "-m", "Start"]);
        run(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        run(&work, &["push", "-q", "-u", "origin", "main"]);
        run(&work, &["switch", "-q", "-c", "feature/12-add-things"]);
        run(&work, &["commit", "-q", "--allow-empty", "-m", "Add one"]);
        run(&work, &["commit", "-q", "--allow-empty", "-m", "Add two"]);

        let d = draft(&work).unwrap();
        // A local bare remote is on no known service.
        assert_eq!(d.provider, None);
        assert_eq!(d.remote.as_deref(), Some("origin"));
        assert_eq!(d.base.as_deref(), Some("main"));
        assert_eq!(d.bases, ["main"]);
        assert_eq!(d.title, "Add things");
        assert_eq!(d.body, "- Add one\n- Add two\n\nCloses #12");
        assert_eq!(d.issue, Some(12));
        assert_eq!(d.blocked, Some(Blocked::NotPushed));

        run(
            &work,
            &["push", "-q", "-u", "origin", "feature/12-add-things"],
        );
        assert_eq!(draft(&work).unwrap().blocked, None);
        run(&work, &["commit", "-q", "--allow-empty", "-m", "Add three"]);
        let d = draft(&work).unwrap();
        assert_eq!((d.blocked, d.ahead), (Some(Blocked::UnpushedCommits), 1));
        let request = NewRequest {
            title: "T".into(),
            ..Default::default()
        };
        assert!(create(&work, "t", &request)
            .unwrap_err()
            .to_string()
            .contains("1 local commit(s)"));
        run(&work, &["switch", "-q", "main"]);
        assert_eq!(draft(&work).unwrap().blocked, Some(Blocked::DefaultBranch));
        // Another branch than the current one has its own draft.
        let other = draft_for(&work, Some("feature/12-add-things")).unwrap();
        assert_eq!(
            (other.blocked, other.ahead),
            (Some(Blocked::UnpushedCommits), 1)
        );
        assert!(draft_for(&work, Some("missing")).is_err());
        // The remote's HEAD names its default branch when Git knows it.
        run(&work, &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
        run(
            &work,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/trunk",
            ],
        );
        assert_eq!(draft(&work).unwrap().base.as_deref(), Some("trunk"));
        assert!(requests(&work, Filter::Open, true)
            .unwrap_err()
            .to_string()
            .contains("not on GitHub or GitLab"));
    }
}
