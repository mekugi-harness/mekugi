use super::*;
use pretty_assertions::assert_eq;

#[test]
fn segment_revisions_preserve_speech_order_and_finality() {
    let mut draft = Draft::default();
    let first = json!({"utterance_id":"first","text":"one","revision":2});
    let second = json!({"utterance_id":"second","text":"two","revision":1});
    draft.update("speech.started", &first).unwrap();
    draft.update("transcript.segment", &second).unwrap();
    draft.update("transcript.segment", &first).unwrap();
    let obsolete = json!({"utterance_id":"first","text":"wrong","revision":1});
    draft.update("transcript.segment", &obsolete).unwrap();
    assert_eq!(draft.text(false).unwrap(), "one two");
    draft.update("transcript.final", &first).unwrap();
    draft.update("transcript.segment", &obsolete).unwrap();
    assert_eq!(draft.text(true).unwrap(), "one");
    draft.update("transcript.final", &second).unwrap();
    assert_eq!(draft.text(true).unwrap(), "one two");
}

#[test]
fn reject_invalid_or_excess_audio_before_forwarding() {
    for data in ["", "not base64", "AQ=="] {
        assert_eq!(audio_bytes(data, 0), Err(INVALID));
    }
    assert_eq!(audio_bytes("AQI=", MAX_AUDIO - 2), Ok(MAX_AUDIO));
    assert_eq!(audio_bytes("AQI=", MAX_AUDIO), Err(INVALID));
}

#[test]
fn reject_conflicting_targets_and_unexpected_credentials() {
    assert!(serde_json::from_value::<Target>(json!({"thread":"t","profile":"p"})).is_err());
    assert!(serde_json::from_value::<Target>(json!({"token":"secret"})).is_err());
    assert!(serde_json::from_value::<Target>(json!({})).is_ok());
}
