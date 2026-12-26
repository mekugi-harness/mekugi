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

#[tokio::test]
async fn prewarm_requires_start_and_keeps_the_same_handshake() {
    for start_first in [false, true] {
        let admission: Admission =
            serde_json::from_value(json!({"prewarm":{"thread":"t"}})).unwrap();
        let (client, mut socket) = futures::channel::mpsc::unbounded();
        let (provider, opened) = tokio::sync::oneshot::channel();
        let connection = admission.connect(&mut socket, |target| async {
            assert!(matches!(target, Target::Thread { thread } if thread == "t"));
            Ok(opened.await.unwrap())
        });
        tokio::pin!(connection);
        let start = || {
            client
                .unbounded_send(Ok(Message::Text(r#"{"start":true}"#.into())))
                .unwrap()
        };
        assert!(futures::poll!(&mut connection).is_pending());
        if start_first {
            start();
            assert!(futures::poll!(&mut connection).is_pending());
            provider.send(42).unwrap();
        } else {
            provider.send(42).unwrap();
            assert!(futures::poll!(&mut connection).is_pending());
            start();
        }
        assert_eq!(connection.await, Ok(Some(42)));
    }
}

#[tokio::test]
async fn prewarm_rejects_audio_and_drops_unused_connections() {
    for (message, expected) in [
        (Message::Close(None), Ok(None)),
        (Message::Text(r#"{"audio":"AAE="}"#.into()), Err(INVALID)),
    ] {
        let admission: Admission = serde_json::from_value(json!({"prewarm":{}})).unwrap();
        let (client, mut socket) = futures::channel::mpsc::unbounded();
        let connection = admission.connect(&mut socket, |_| async { Ok(()) });
        tokio::pin!(connection);
        assert!(futures::poll!(&mut connection).is_pending());
        client.unbounded_send(Ok(message)).unwrap();
        assert_eq!(connection.await, expected);
    }
    let immediate: Admission = serde_json::from_value(json!({})).unwrap();
    assert_eq!(
        immediate
            .connect(&mut futures::stream::pending(), |_| async { Ok(()) })
            .await,
        Ok(Some(()))
    );
    assert!(serde_json::from_value::<Admission>(json!({"prewarm":{},"thread":"t"})).is_err());
}
