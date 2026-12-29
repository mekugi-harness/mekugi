use super::*;
use pretty_assertions::assert_eq;

#[tokio::test]
async fn calls_and_replies_are_scoped_to_exactly_one_open_turn() -> io::Result<()> {
    let first = TurnSocket::bind()?;
    let second = TurnSocket::bind()?;
    let call = |text: &str| Call::Exec { input: text.into() };
    let reply = |text: &str| Reply {
        text: text.into(),
        success: true,
        yielded: None,
    };
    let ticket = first.ticket();
    timeout(Duration::from_secs(5), async {
        let (a, b, ()) = tokio::join!(
            call("a").invoke(ticket),
            call("b").invoke(second.ticket()),
            async {
                let (request, responder) = second.accept().await.unwrap();
                assert_eq!(request, call("b"));
                responder.respond(reply("second")).await.unwrap();
                let (request, responder) = first.accept().await.unwrap();
                assert_eq!(request, call("a"));
                drop(responder);
            }
        );
        assert_eq!(b.unwrap(), reply("second"));
        assert!(a.is_err());
    })
    .await?;
    drop(first);
    assert!(call("stale").invoke(ticket).await.is_err());
    Ok(())
}
