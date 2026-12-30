use super::*;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn calls_and_replies_are_scoped_to_exactly_one_open_turn() -> io::Result<()> {
    let first = TurnSocket::bind()?;
    let second = TurnSocket::bind()?;
    let call = |request, text: &str| Call::Exec {
        request,
        input: text.into(),
    };
    let deadline = SystemTime::now() + Duration::from_secs(5);
    let a = Request::new(Uuid::new_v4(), b"a", deadline);
    let b = Request::new(Uuid::new_v4(), b"b", deadline);
    let reply = |text: &str| Reply {
        text: text.into(),
        success: true,
        yielded: None,
    };
    let ticket = first.ticket();
    timeout(Duration::from_secs(5), async {
        let (a, b, ()) = tokio::join!(
            call(a, "a").invoke(ticket),
            call(b, "b").invoke(second.ticket()),
            async {
                let (request, responder) = second.accept().await.unwrap();
                assert_eq!(request, call(b, "b"));
                responder.respond(reply("second")).await.unwrap();
                let (request, responder) = first.accept().await.unwrap();
                assert_eq!(request, call(a, "a"));
                drop(responder);
            }
        );
        assert_eq!(b.unwrap(), reply("second"));
        assert!(a.is_err());
    })
    .await?;
    drop(first);
    assert!(call(a, "stale").invoke(ticket).await.is_err());
    Ok(())
}

#[tokio::test]
async fn spent_and_queued_expired_requests_cannot_run_again() -> io::Result<()> {
    let turn = TurnSocket::bind()?;
    let ticket = turn.ticket();
    let id = Uuid::new_v4();
    let call = |request| {
        Call::Exec {
            request,
            input: "text(1)".to_string(),
        }
        .invoke(ticket)
    };
    let deadline = SystemTime::now() + Duration::from_secs(5);
    let first = Request::new(id, b"1", deadline);
    let expired = Request {
        expires: SystemTime::UNIX_EPOCH,
        ..first
    };
    let last = Request::new(Uuid::new_v4(), b"2", deadline);
    let ok = |text: &str| Reply {
        text: text.to_owned(),
        success: true,
        yielded: None,
    };
    timeout(Duration::from_secs(5), async {
        tokio::select! {
            result = async {
                assert!(!call(expired).await?.success);
                assert_eq!(call(first).await?,ok("one"));
                assert_eq!(call(Request::new(id,b"1", deadline)).await?,ok("one"));
                assert!(!call(Request::new(id,b"changed", deadline)).await?.success);
                assert_eq!(call(last).await?,ok("two"));
                assert!(!call(first).await?.success);
                Ok::<_,io::Error>(())
            } => result,
            served = async {
                for text in ["one", "two"] {
                    let (_, responder) = turn.accept().await?;
                    responder.respond(ok(text)).await?;
                }
                // A stale retry should be rejected instead of reaching accept.
                turn.accept().await
            } => {
                served?;
                panic!("a replay was admitted")
            }
        }
    })
    .await?
}
