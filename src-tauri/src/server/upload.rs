//! Taking a dropped video in, for the tools that work on one.

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::response::Response;
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;

use super::{App, header_text, refuse};
use crate::js::slice_utf16;
use crate::upload::{self, MAX_UPLOAD_BYTES, Upload};

const TOO_LARGE: &str = "That file is over the 4 GB limit.";

/// Percent-encoded by the page, because a header cannot carry a name with an
/// accent in it. A value that does not decode is used as it came.
fn decoded(raw: &str) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        if first == b'%' {
            let Some(byte) = after
                .get(..2)
                .and_then(|hex| std::str::from_utf8(hex).ok())
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            else {
                return raw.to_string();
            };
            bytes.push(byte);
            rest = &after[2..];
        } else {
            bytes.push(first);
            rest = after;
        }
    }
    String::from_utf8(bytes).unwrap_or_else(|_| raw.to_string())
}

/// The file arrives as the raw request body rather than a multipart field. It
/// goes to disk as it comes in and is counted on the way, so the size limit
/// holds on exactly the files it exists for.
///
/// Answers with the upload and its size. Dropping it takes the file away again.
pub async fn receive(
    app: &Arc<App>,
    request: Request,
    root: PathBuf,
) -> Result<(Upload, i64), Response> {
    let content_type = header_text(request.headers(), "content-type")
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .trim()
        .to_lowercase();
    if !content_type.starts_with("video/") {
        return Err(refuse(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "That is not a video file.",
        ));
    }

    // The declared length is a courtesy, not a guarantee, so it only saves the
    // pointless transfer.
    let declared = header_text(request.headers(), "content-length")
        .and_then(|value| value.parse::<u64>().ok());
    if declared.is_some_and(|length| length > MAX_UPLOAD_BYTES) {
        return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE));
    }

    let file_name = header_text(request.headers(), "x-pullbox-filename")
        .filter(|name| !name.is_empty())
        .map_or_else(|| "video".to_string(), decoded);
    let file_name = slice_utf16(&file_name, 200);

    let bad = |why: &str| refuse(StatusCode::BAD_REQUEST, why);
    let upload = app
        .blocking(move |_| upload::begin(&root, &file_name, &content_type))
        .await
        .map_err(|error| bad(&error.to_string()))?;

    let mut file = tokio::fs::File::create(&upload.input_path)
        .await
        .map_err(|error| bad(&error.to_string()))?;
    let mut chunks = request.into_body().into_data_stream();
    let mut bytes = 0u64;
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|_| bad("Could not read that file."))?;
        bytes += chunk.len() as u64;
        if bytes > MAX_UPLOAD_BYTES {
            return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE));
        }
        file.write_all(&chunk)
            .await
            .map_err(|error| bad(&error.to_string()))?;
    }
    // The last write is still in flight until this, and the probe reads next.
    file.flush()
        .await
        .map_err(|error| bad(&error.to_string()))?;
    drop(file);
    if bytes == 0 {
        return Err(bad("No file was sent."));
    }
    Ok((upload, bytes as i64))
}
