//! The first load of a repository that still has the references of earlier versions of Gall.
//!
//! Not a unit test: those switch off the background work a Git view starts, and the move of the
//! old references used to be part of it. It changed the references while the history was read, so
//! the first look at a repository (often a submodule) failed with "The repository changed while
//! loading".
use gall_core::fs::{gitadvanced, gitrepository};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn git(dir: &Path, args: &[&str], input: &str) -> String {
    let mut child = Command::new("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8(out.stdout).unwrap()
}

/// A repository with `count` commits that only references of earlier versions lead to.
fn old_repository(count: usize, packed: bool) -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    git(p, &["init", "-q", "-b", "main"], "");
    git(p, &["commit", "-q", "--allow-empty", "-m", "one"], "");
    let mut updates = String::new();
    for i in 0..count {
        let subject = format!("replaced {i}");
        let id = git(p, &["commit-tree", "HEAD^{tree}", "-m", &subject], "");
        let (id, kind) = (id.trim(), ["recovery", "journal"][i % 2]);
        updates.push_str(&format!("create refs/gall/{kind}/{id} {id}\n"));
    }
    git(p, &["update-ref", "--stdin"], &updates);
    if packed {
        git(p, &["pack-refs", "--all", "--prune"], "");
    }
    d
}

fn old_references(p: &Path) -> String {
    let old = ["for-each-ref", "refs/gall/recovery/", "refs/gall/journal/"];
    git(p, &old, "")
}

#[test]
fn the_first_load_succeeds_and_finds_old_references_already_moved() {
    for round in 0..6 {
        let d = old_repository(12, round % 2 == 1);
        let p = d.path();
        assert!(!old_references(p).is_empty());
        let view = gitrepository::graph_view(p, false, false, 200, None)
            .unwrap_or_else(|e| panic!("round {round}: {e}"));
        assert!(view.graph.history.contains("one"));
        assert!(!view.graph.history.contains("replaced"));
        assert_eq!(old_references(p), "", "round {round}");
        // What was moved is still there for the Reflog view.
        let reflog = gitrepository::graph_view(p, false, true, 200, None).unwrap();
        assert_eq!(reflog.graph.history.matches("replaced").count(), 12);
    }
}

/// The window asks for the graph, the repository and its tools side by side.
#[test]
fn loads_that_start_together_all_succeed() {
    for round in 0..4 {
        let d = old_repository(12, false);
        let p = d.path();
        std::thread::scope(|scope| {
            let graph = scope.spawn(|| gitrepository::graph_view(p, false, false, 200, None));
            let state = scope.spawn(|| gitrepository::snapshot(p));
            let tools = scope.spawn(|| gitadvanced::snapshot(p, None));
            for error in [
                graph.join().unwrap().err(),
                state.join().unwrap().err(),
                tools.join().unwrap().err(),
            ] {
                assert!(error.is_none(), "round {round}: {error:?}");
            }
        });
        assert_eq!(old_references(p), "", "round {round}");
    }
}
