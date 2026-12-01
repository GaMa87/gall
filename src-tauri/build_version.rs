// The version About shows for this build. Used by `build.rs`; the crate includes it only
// for tests. Update checks keep using the plain package version.

use std::path::Path;
use std::process::Command;

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// `version` for a clean build of its release tag, otherwise `version-N-hash[-dirty]`,
/// where N counts the commits since the tag `v<version>`. A checkout without that tag
/// counts from the commit that set the version in the root `Cargo.toml`, and a shallow
/// one omits N. Without a Git checkout rooted at `root` (a source archive, even one
/// unpacked inside another repository) the result is `version`.
pub fn display_version(root: &Path, version: &str) -> String {
    let own_checkout = git(root, &["rev-parse", "--show-toplevel"]).is_some_and(|top| {
        matches!(
            (Path::new(&top).canonicalize(), root.canonicalize()),
            (Ok(a), Ok(b)) if a == b
        )
    });
    if !own_checkout {
        return version.to_string();
    }
    let Some(hash) = git(root, &["rev-parse", "--short=8", "HEAD"]) else {
        return version.to_string();
    };
    let dirty = git(root, &["status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|changes| !changes.is_empty());

    let tag = format!("refs/tags/v{version}");
    let tagged = git(
        root,
        &["rev-parse", "--verify", "-q", &format!("{tag}^{{commit}}")],
    )
    .filter(|commit| git(root, &["merge-base", "--is-ancestor", commit, "HEAD"]).is_some());
    let base = tagged.clone().or_else(|| {
        if git(root, &["rev-parse", "--is-shallow-repository"]).as_deref() != Some("false") {
            return None;
        }
        let line = format!("-G^version = \"{}\"", version.replace('.', "\\."));
        git(
            root,
            &["log", "-1", "--format=%H", &line, "--", "Cargo.toml"],
        )
        .filter(|commit| !commit.is_empty())
    });
    let ahead = base.and_then(|base| git(root, &["rev-list", "--count", &format!("{base}..HEAD")]));

    if tagged.is_some() && !dirty && ahead.as_deref() == Some("0") {
        return version.to_string();
    }
    let mut shown = version.to_string();
    for part in ahead.iter().chain([&hash]) {
        shown.push('-');
        shown.push_str(part);
    }
    if dirty {
        shown.push_str("-dirty");
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(root: &Path, args: &[&str]) {
        let mut full = vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "tag.gpgsign=false",
        ];
        full.extend_from_slice(args);
        assert!(git(root, &full).is_some(), "git {args:?} failed");
    }

    #[test]
    fn shows_the_plain_version_only_for_a_clean_release_tag() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(display_version(root, "1.2.3"), "1.2.3");

        run(root, &["init", "-q"]);
        std::fs::write(root.join("Cargo.toml"), "version = \"1.2.3\"\n").unwrap();
        run(root, &["add", "Cargo.toml"]);
        run(root, &["commit", "-q", "-m", "bump"]);
        run(root, &["commit", "-q", "--allow-empty", "-m", "next"]);
        let hash = |root: &Path| git(root, &["rev-parse", "--short=8", "HEAD"]).unwrap();
        // No tag yet: count from the version bump.
        assert_eq!(
            display_version(root, "1.2.3"),
            format!("1.2.3-1-{}", hash(root))
        );

        run(root, &["tag", "-a", "v1.2.3", "-m", "release"]);
        assert_eq!(display_version(root, "1.2.3"), "1.2.3");

        std::fs::write(root.join("Cargo.toml"), "version = \"1.2.3\"\n# edit\n").unwrap();
        assert_eq!(
            display_version(root, "1.2.3"),
            format!("1.2.3-0-{}-dirty", hash(root))
        );

        run(root, &["commit", "-q", "-a", "-m", "after release"]);
        assert_eq!(
            display_version(root, "1.2.3"),
            format!("1.2.3-1-{}", hash(root))
        );

        // A source archive unpacked inside another repository.
        let nested = root.join("unpacked");
        std::fs::create_dir(&nested).unwrap();
        assert_eq!(display_version(&nested, "1.2.3"), "1.2.3");
    }
}
