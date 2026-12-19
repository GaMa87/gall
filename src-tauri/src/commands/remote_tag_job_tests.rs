use super::*;

#[test]
fn release_removes_an_unstarted_remote_tag_job() {
    let id = "remote-tag-test-unstarted";
    git_remote_tags_register(id.into()).unwrap();
    assert!(git_remote_tags_register(id.into()).is_err());
    git_remote_tags_release(id.into());
    assert!(!REMOTE_TAG_RESERVATIONS.locked().contains_key(id));
    assert!(!GIT_NETWORK_JOBS.locked().contains_key(id));
}

#[test]
fn release_cancels_a_started_remote_tag_job() {
    let id = "remote-tag-test-started";
    git_remote_tags_register(id.into()).unwrap();
    let (guard, cancel) = REMOTE_TAG_RESERVATIONS.locked().remove(id).unwrap();
    git_remote_tags_release(id.into());
    assert!(cancel.load(Ordering::Relaxed));
    drop(guard);
    assert!(!GIT_NETWORK_JOBS.locked().contains_key(id));
}
