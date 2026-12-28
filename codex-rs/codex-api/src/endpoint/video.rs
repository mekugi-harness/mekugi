//! Hosted video input for Responses providers using the public Files API.

use super::session::EndpointSession;
use crate::ApiError;
use crate::Provider;
use crate::SharedAuthProvider;
use codex_client::HttpTransport;
use codex_client::RequestBody;
use http::HeaderMap;
use http::HeaderValue;
use http::Method;
use http::header::CONTENT_TYPE;
use serde::Deserialize;
use uuid::Uuid;

#[derive(Deserialize)]
struct Uploaded {
    id: String,
}

/// Use the same route and credentials as inference. No local filename or path
/// goes into multipart headers.
#[tracing::instrument(skip_all)]
pub async fn upload_video(
    transport: impl HttpTransport,
    provider: Provider,
    auth: SharedAuthProvider,
    extension: &str,
    bytes: &[u8],
) -> Result<String, ApiError> {
    let mime = match extension {
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mp4" | "m4v" => "video/mp4",
        _ => {
            return Err(ApiError::InvalidRequest {
                message: "unsupported video format".into(),
            });
        }
    };
    let boundary = Uuid::new_v4();
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"purpose\"\r\n\r\nuser_data\r\n\
         --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"video.{extension}\"\r\n\
         Content-Type: {mime}\r\n\r\n"
    ).into_bytes();
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let body = bytes::Bytes::from(body);
    let mut headers = HeaderMap::new();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_str(&format!("multipart/form-data; boundary={boundary}")).map_err(
            |err| ApiError::InvalidRequest {
                message: err.to_string(),
            },
        )?,
    );
    let response = EndpointSession::new(transport, provider, auth)
        .execute_with(Method::POST, "files", headers, None, |request| {
            request.body = Some(RequestBody::Raw(body.clone()));
        })
        .await?;
    serde_json::from_slice::<Uploaded>(&response.body)
        .ok()
        .filter(|file| !file.id.is_empty())
        .map(|file| file.id)
        .ok_or_else(|| ApiError::Stream("missing video file ID".into()))
}
