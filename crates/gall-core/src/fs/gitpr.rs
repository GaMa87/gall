//! Pull requests through the provider's own command line tool (WN-50).
//!
//! Gall stores no credentials and talks to no hosting service itself: when the remote of the
//! current branch is on GitHub and `gh` is installed, or on GitLab and `glab` is installed, it
//! runs that tool in the repository. Without one of them the commands say what to install and
//! nothing else changes. Nothing here runs while the Git workspace paints: every call is made
//! for a command the user chose, and the list of a branch is kept briefly per repository state.
use super::gitgraph::{git, root};
use crate::{CoreError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How long listing the pull requests of a branch may take.
const LIST_TIMEOUT: Duration = Duration::from_secs(60);
/// How long a listed answer is reused for the same repository state.
const LIST_KEPT: Duration = Duration::from_secs(60);
/// Commits read for the proposed description.
const MAX_COMMITS: usize = 50;

fn fail(message: impl Into<String>) -> CoreError {
    CoreError::Other(message.into())
}

/// The hosting services Gall knows a command line tool for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

/// What a new pull request for the current branch would be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    /// None when no remote of the repository is on a known service.
    pub provider: Option<Provider>,
    /// The tool to install or use, when there is a provider.
    pub program: Option<String>,
    /// The tool is installed.
    pub available: bool,
    pub remote: Option<String>,
    pub branch: Option<String>,
    /// The branch the request goes into (the remote's default branch when known).
    pub base: Option<String>,
    pub title: String,
    pub body: String,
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

/// One pull (GitHub) or merge (GitLab) request of the branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    /// `open`, `closed`, `merged` or `draft`, in lower case.
    pub state: String,
    pub url: String,
}

/// The remote the branch pushes to: its upstream's remote, else `origin`, else the only remote.
fn chosen_remote(
    remotes: &[super::gitrepository::Remote],
    upstream: Option<&str>,
) -> Option<super::gitrepository::Remote> {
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

/// `feature/git-pull_requests` → `Git pull requests`.
fn title_from_branch(branch: &str) -> String {
    let last = branch.rsplit('/').next().unwrap_or(branch);
    let words = last.replace(['-', '_'], " ");
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = words.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => branch.to_owned(),
    }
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

/// What a new pull request of the current branch would be. Starts only Git, never the
/// provider's tool; works without a network.
pub fn draft(path: &Path) -> Result<Draft> {
    let root = root(path)?;
    let state = super::gitrepository::checked(&root, true)?;
    let branch = state.branch.clone();
    let reference = branch.as_deref().and_then(|name| {
        state
            .refs
            .iter()
            .find(|r| r.kind == "branch" && r.name == name)
    });
    let upstream = reference.and_then(|r| r.upstream.clone());
    let remote = chosen_remote(&state.remotes, upstream.as_deref());
    let provider = remote
        .as_ref()
        .and_then(|r| provider_of(&r.push_url).or_else(|| provider_of(&r.fetch_url)));
    let program = provider.map(|p| p.program().to_owned());
    let available = program.as_deref().and_then(installed).is_some();
    let base = remote
        .as_ref()
        .and_then(|r| default_branch(&root, &r.name, &state.refs));
    let commits = match (&branch, &remote, &base) {
        (Some(name), Some(r), Some(b)) if name != b => {
            let range = format!("refs/remotes/{}/{}..HEAD", r.name, b);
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
    let (title, body) = compose(branch.as_deref().unwrap_or(""), &commits);
    let ahead = reference.map_or(0, |r| r.ahead);
    let blocked = match (&branch, reference) {
        (None, _) => Some(Blocked::Detached),
        (Some(name), _) if base.as_deref() == Some(name.as_str()) => Some(Blocked::DefaultBranch),
        (Some(_), Some(r)) if r.upstream.is_none() || r.upstream_gone => Some(Blocked::NotPushed),
        (Some(_), Some(r)) if r.ahead > 0 => Some(Blocked::UnpushedCommits),
        _ => None,
    };
    Ok(Draft {
        provider,
        program,
        available,
        remote: remote.map(|r| r.name),
        branch,
        base,
        title,
        body,
        blocked,
        ahead,
    })
}

/// The remote's default branch: the target of `refs/remotes/<remote>/HEAD` (a symbolic
/// reference, which Git keeps only as a loose file), else `main` or `master` when the
/// remote has one of them. `refs` are the references Gall already read; no process starts.
fn default_branch(
    root: &Path,
    remote: &str,
    refs: &[super::gitrepository::Reference],
) -> Option<String> {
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

/// The provider and installed tool of `draft`, or a message saying what is missing.
fn tool_of(draft: &Draft) -> Result<(Provider, String)> {
    let provider = draft.provider.ok_or_else(|| {
        fail("The remote of this branch is not on GitHub or GitLab, so Gall has no tool for its pull requests.")
    })?;
    let program = installed(provider.program()).ok_or_else(|| {
        fail(match provider {
            Provider::Github => "Install the GitHub CLI (gh) and sign in with `gh auth login` to use pull requests.",
            Provider::Gitlab => "Install the GitLab CLI (glab) and sign in with `glab auth login` to use merge requests.",
        })
    })?;
    Ok((provider, program))
}

/// The arguments that list the requests of `branch`. Values are passed as `--flag=value`,
/// so none can be read as another option.
pub fn list_argv(provider: Provider, program: &str, branch: &str) -> Vec<String> {
    let mut argv = vec![program.to_owned()];
    match provider {
        Provider::Github => argv.extend(
            [
                "pr",
                "list",
                &format!("--head={branch}"),
                "--state=all",
                "--limit=20",
                "--json=number,title,state,url,isDraft",
            ]
            .map(str::to_owned),
        ),
        Provider::Gitlab => argv.extend(
            [
                "mr",
                "list",
                &format!("--source-branch={branch}"),
                "--all",
                "--per-page=20",
                "--output=json",
            ]
            .map(str::to_owned),
        ),
    }
    argv
}

/// The arguments that create a request of `branch` into `base`.
pub fn create_argv(
    provider: Provider,
    program: &str,
    branch: &str,
    base: Option<&str>,
    title: &str,
    body: &str,
) -> Vec<String> {
    let mut argv = vec![program.to_owned()];
    match provider {
        Provider::Github => {
            argv.extend(["pr".into(), "create".into(), format!("--head={branch}")]);
            if let Some(base) = base {
                argv.push(format!("--base={base}"));
            }
            argv.extend([format!("--title={title}"), format!("--body={body}")]);
        }
        Provider::Gitlab => {
            argv.extend([
                "mr".into(),
                "create".into(),
                format!("--source-branch={branch}"),
            ]);
            if let Some(base) = base {
                argv.push(format!("--target-branch={base}"));
            }
            argv.extend([
                format!("--title={title}"),
                format!("--description={body}"),
                "--yes".into(),
            ]);
        }
    }
    argv
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GithubItem {
    number: u64,
    title: String,
    state: String,
    url: String,
    #[serde(default)]
    is_draft: bool,
}

#[derive(Deserialize)]
struct GitlabItem {
    iid: u64,
    title: String,
    state: String,
    web_url: String,
    #[serde(default)]
    draft: bool,
}

/// The requests in the JSON the tool printed.
pub fn parse_list(provider: Provider, text: &str) -> Result<Vec<PullRequest>> {
    let text = text.trim();
    let text = if text.is_empty() { "[]" } else { text };
    let bad = |e: serde_json::Error| {
        fail(format!(
            "{} answered in an unexpected way: {e}",
            provider.program()
        ))
    };
    let state = |state: &str, draft: bool| {
        let state = state.to_ascii_lowercase();
        if draft && (state == "open" || state == "opened") {
            "draft".to_owned()
        } else if state == "opened" {
            "open".to_owned()
        } else {
            state
        }
    };
    Ok(match provider {
        Provider::Github => serde_json::from_str::<Vec<GithubItem>>(text)
            .map_err(bad)?
            .into_iter()
            .map(|i| PullRequest {
                number: i.number,
                state: state(&i.state, i.is_draft),
                title: i.title,
                url: i.url,
            })
            .collect(),
        Provider::Gitlab => serde_json::from_str::<Vec<GitlabItem>>(text)
            .map_err(bad)?
            .into_iter()
            .map(|i| PullRequest {
                number: i.iid,
                state: state(&i.state, i.draft),
                title: i.title,
                url: i.web_url,
            })
            .collect(),
    })
}

/// The web address of the new request in the tool's output: its last `http(s)://` word.
pub fn created_url(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .rfind(|word| word.starts_with("https://") || word.starts_with("http://"))
        .map(|word| word.trim_end_matches(['.', ',', ')']).to_owned())
}

/// Repository root, branch and repository token.
type ListKey = (PathBuf, String, String);
type Listed = HashMap<ListKey, (Instant, Vec<PullRequest>)>;
static LISTED: OnceLock<Mutex<Listed>> = OnceLock::new();
fn listed<T>(f: impl FnOnce(&mut Listed) -> T) -> T {
    let mut map = LISTED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(&mut map)
}

/// The pull requests of the current branch, through the provider's tool. An answer is reused
/// for a minute while the repository state (its token) stays the same.
pub fn list(path: &Path) -> Result<Vec<PullRequest>> {
    let root = root(path)?;
    let draft = draft(&root)?;
    let branch = draft
        .branch
        .clone()
        .ok_or_else(|| fail("Switch to a branch first: a detached HEAD has no pull request."))?;
    let (provider, program) = tool_of(&draft)?;
    let token = super::gitrepository::checked(&root, false)?.token;
    let key = (root.clone(), branch.clone(), token);
    if let Some(found) = listed(|map| {
        map.retain(|_, (at, _)| at.elapsed() < LIST_KEPT);
        map.get(&key).map(|(_, items)| items.clone())
    }) {
        return Ok(found);
    }
    let outcome = super::gitcustom::run_in(
        &root,
        &list_argv(provider, &program, &branch),
        LIST_TIMEOUT,
        &|| false,
    )?;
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
    let items = parse_list(provider, &outcome.output)?;
    listed(|map| map.insert(key, (Instant::now(), items.clone())));
    Ok(items)
}

/// Creates a pull request of the current branch with `title` and `body` and returns its web
/// address. Registered under `id`, so `gitcustom::cancel` stops it.
pub fn create(path: &Path, id: &str, title: &str, body: &str) -> Result<String> {
    let root = root(path)?;
    let title = title.trim();
    if title.is_empty() {
        return Err(fail("Give the pull request a title."));
    }
    let draft = draft(&root)?;
    if let Some(blocked) = draft.blocked {
        return Err(fail(
            blocked.message(draft.branch.as_deref().unwrap_or("HEAD"), draft.ahead),
        ));
    }
    let branch = draft.branch.clone().unwrap_or_default();
    let (provider, program) = tool_of(&draft)?;
    let argv = create_argv(
        provider,
        &program,
        &branch,
        draft.base.as_deref(),
        title,
        body.trim(),
    );
    let outcome = super::gitcustom::run(&root, id, &argv)?;
    if outcome.cancelled {
        return Err(fail("Creating the pull request was stopped."));
    }
    if outcome.timed_out {
        return Err(fail(format!(
            "{} took too long and was stopped.",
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
    listed(|map| map.retain(|(r, b, _), _| !(r == &root && b == &branch)));
    created_url(&outcome.output).ok_or_else(|| {
        fail(format!(
            "{} created the request but printed no address: {}",
            provider.program(),
            outcome.output.trim()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::super::gitrepository::Remote;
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

    fn remote(name: &str) -> Remote {
        Remote {
            name: name.into(),
            fetch_url: format!("https://github.com/{name}/x"),
            push_url: format!("https://github.com/{name}/x"),
        }
    }

    #[test]
    fn the_upstream_remote_wins_then_origin_then_the_only_remote() {
        let all = [remote("origin"), remote("fork"), remote("fork/deep")];
        assert_eq!(chosen_remote(&all, Some("fork/main")).unwrap().name, "fork");
        assert_eq!(
            chosen_remote(&all, Some("fork/deep/main")).unwrap().name,
            "fork/deep"
        );
        assert_eq!(chosen_remote(&all, None).unwrap().name, "origin");
        assert_eq!(chosen_remote(&[remote("up")], None).unwrap().name, "up");
        assert!(chosen_remote(&[remote("a"), remote("b")], None).is_none());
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
            "topic",
            Some("main"),
            "--draft",
            "-x",
        );
        assert_eq!(
            argv,
            [
                "gh",
                "pr",
                "create",
                "--head=topic",
                "--base=main",
                "--title=--draft",
                "--body=-x"
            ]
        );
        let argv = create_argv(Provider::Gitlab, "glab", "topic", None, "T", "B");
        assert_eq!(
            argv,
            [
                "glab",
                "mr",
                "create",
                "--source-branch=topic",
                "--title=T",
                "--description=B",
                "--yes"
            ]
        );
        assert_eq!(list_argv(Provider::Github, "gh", "t")[3], "--head=t");
        assert_eq!(
            list_argv(Provider::Gitlab, "glab", "t")[3],
            "--source-branch=t"
        );
    }

    #[test]
    fn listed_requests_parse_for_both_tools() {
        let gh = r#"[{"number":7,"title":"A","state":"OPEN","url":"https://github.com/o/r/pull/7","isDraft":true},
                     {"number":3,"title":"B","state":"MERGED","url":"https://github.com/o/r/pull/3","isDraft":false}]"#;
        let items = parse_list(Provider::Github, gh).unwrap();
        assert_eq!(items[0].state, "draft");
        assert_eq!(items[1].state, "merged");
        assert_eq!(items[1].number, 3);
        let glab = r#"[{"iid":12,"title":"C","state":"opened","web_url":"https://gitlab.com/g/p/-/merge_requests/12","draft":false}]"#;
        let items = parse_list(Provider::Gitlab, glab).unwrap();
        assert_eq!((items[0].number, items[0].state.as_str()), (12, "open"));
        assert!(parse_list(Provider::Github, "").unwrap().is_empty());
        assert!(parse_list(Provider::Github, "not json").is_err());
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
    fn a_draft_reads_the_branch_and_its_commits_without_a_network() {
        let tmp = tempfile::tempdir().unwrap();
        let bare = tmp.path().join("remote.git");
        let work = tmp.path().join("work");
        let run = |dir: &Path, args: &[&str]| {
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
        };
        std::fs::create_dir_all(&work).unwrap();
        run(tmp.path(), &["init", "-q", "--bare", "remote.git"]);
        run(&work, &["init", "-q", "-b", "main"]);
        run(&work, &["commit", "-q", "--allow-empty", "-m", "Start"]);
        run(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        run(&work, &["push", "-q", "-u", "origin", "main"]);
        run(&work, &["switch", "-q", "-c", "feature/add-things"]);
        run(&work, &["commit", "-q", "--allow-empty", "-m", "Add one"]);
        run(&work, &["commit", "-q", "--allow-empty", "-m", "Add two"]);

        let d = draft(&work).unwrap();
        // A local bare remote is on no known service.
        assert_eq!(d.provider, None);
        assert_eq!(d.remote.as_deref(), Some("origin"));
        assert_eq!(d.base.as_deref(), Some("main"));
        assert_eq!(d.title, "Add things");
        assert_eq!(d.body, "- Add one\n- Add two");
        assert_eq!(d.blocked, Some(Blocked::NotPushed));

        run(&work, &["push", "-q", "-u", "origin", "feature/add-things"]);
        assert_eq!(draft(&work).unwrap().blocked, None);
        run(&work, &["commit", "-q", "--allow-empty", "-m", "Add three"]);
        let d = draft(&work).unwrap();
        assert_eq!((d.blocked, d.ahead), (Some(Blocked::UnpushedCommits), 1));
        assert!(create(&work, "t", "T", "")
            .unwrap_err()
            .to_string()
            .contains("1 local commit(s)"));
        run(&work, &["switch", "-q", "main"]);
        assert_eq!(draft(&work).unwrap().blocked, Some(Blocked::DefaultBranch));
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
        assert!(list(&work)
            .unwrap_err()
            .to_string()
            .contains("not on GitHub or GitLab"));
    }
}
