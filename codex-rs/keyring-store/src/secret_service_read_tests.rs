//! Exercise routing and lock errors without a session bus, keyring lookup, or global env mutation.

use super::*;
use keyring::Entry;
use keyring::mock::MockCredential;
use pretty_assertions::assert_eq;

#[test]
fn only_missing_or_empty_displays_select_the_headless_reader() {
    let entry = Entry::new_with_credential(Box::new(
        SsCredential::new_with_target(None, "fixture", "fixture").unwrap(),
    ));
    for (x11, wayland, expected) in [
        (None, None, true),
        (Some(""), None, true),
        (None, Some(""), true),
        (Some(""), Some(""), true),
        (Some(":0"), None, false),
        (Some(""), Some("wayland-0"), false),
        (Some(":0"), Some("wayland-0"), false),
    ] {
        let displays = [x11, wayland].map(|value| value.map(OsString::from));
        assert_eq!(headless_default(&entry, displays).is_some(), expected);
    }
}

#[test]
fn custom_targets_and_other_backends_keep_their_reader() {
    let custom = SsCredential::new_with_target(Some("custom"), "fixture", "fixture").unwrap();
    let legacy = SsCredential::new_with_no_target("fixture", "fixture").unwrap();
    for entry in [
        Entry::new_with_credential(Box::new(custom)),
        Entry::new_with_credential(Box::new(legacy)),
        Entry::new_with_credential(Box::new(MockCredential::default())),
    ] {
        assert!(headless_default(&entry, [None, None]).is_none());
    }
}

#[test]
fn locked_is_an_access_error_not_a_missing_entry_and_does_not_read() {
    let error = read_if_unlocked(Err(secret_service::Error::Locked), || {
        panic!("locked item must not be read")
    })
    .unwrap_err();
    assert!(matches!(&error, keyring::Error::NoStorageAccess(_)));
    let io = std::io::Error::from(crate::CredentialStoreError::new(error));
    assert_eq!(io.kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(
        read_if_unlocked(Ok(()), || Ok("fixture".to_string())).unwrap(),
        "fixture"
    );
}
