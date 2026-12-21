use super::*;
use base64::Engine;
use pretty_assertions::assert_eq;
use wiremock::Mock;
use wiremock::MockServer;
use wiremock::ResponseTemplate;
use wiremock::matchers::path;

#[tokio::test]
async fn download_validates_each_destination_and_retains_only_decodable_rasters()
-> anyhow::Result<()> {
    let server = MockServer::start().await;
    let png = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==")?;
    Mock::given(path("/original"))
        .respond_with(ResponseTemplate::new(302).insert_header("Location", "/image"))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/image"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(png.clone()))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(path("/invalid"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("<svg/>", "image/png"))
        .mount(&server)
        .await;
    Mock::given(path("/redirect"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("Location", "http://192.0.2.1/image"),
        )
        .mount(&server)
        .await;
    let url = Url::parse(&format!("{}/original?x=1&y=2", server.uri()))?;
    let source = sources(&format!("![Preview]({url})")).next().unwrap();
    assert_eq!(source, url.to_string());
    assert!(download(url.clone(), public).await.is_none());
    let loopback = |ip: IpAddr| ip.is_loopback();
    assert!(download(url.join("/redirect")?, loopback).await.is_none());
    let home = tempfile::tempdir()?;
    let store = RetainedImages::new(home.path(), ThreadId::new());
    let invalid = download(url.join("/invalid")?, loopback).await.unwrap();
    assert!(store.save(invalid, Some(source.clone())).await.is_none());
    assert_eq!(store.lookup(&source).await, None);
    let bytes = download(url, loopback).await.unwrap();
    store.save(bytes, Some(source.clone())).await.unwrap();
    assert_eq!(store.lookup(&source).await, Some(png));
    Ok(())
}
