//! Single-range and conditional GETs for immutable, published files. Always
//! authenticate and verify the file before handling either precondition.
use std::{io::SeekFrom, ops::Range};

use dropshot::{Body, HttpError};
use futures_util::TryStreamExt;
use http::{HeaderMap, Response, StatusCode, header};
use http_body::Frame;
use http_body_util::StreamBody;
use tokio::{
    fs::File,
    io::{AsyncReadExt, AsyncSeekExt},
};
use tokio_util::io::ReaderStream;

use crate::{assets::Blob, error::Error};

fn matches(headers: &HeaderMap, tag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .any(|s| s == "*" || s.strip_prefix("W/").unwrap_or(s) == tag)
}

// Ignore unsupported units, multipart and malformed ranges. An empty range is
// syntactically valid but unsatisfiable, so it gets a 416 rather than a 200.
fn requested(headers: &HeaderMap, tag: &str, size: u64) -> Option<Range<u64>> {
    if headers.get_all(header::IF_RANGE).iter().any(|h| h != tag) {
        return None;
    }
    let mut values = headers.get_all(header::RANGE).iter();
    let (unit, spec) = values.next()?.to_str().ok()?.trim().split_once('=')?;
    if values.next().is_some() || !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (first, last) = spec.split_once('-')?;
    let decimal = |s: &str| {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<u64>().unwrap_or(u64::MAX))
    };
    if first.is_empty() {
        return Some(size.saturating_sub(decimal(last)?)..size);
    }
    let start = decimal(first)?;
    let end = if last.is_empty() {
        size
    } else {
        let last = decimal(last)?;
        if last < start {
            return None;
        }
        last.saturating_add(1).min(size)
    };
    Some(start..end)
}

pub(super) async fn serve(
    headers: &HeaderMap,
    blob: &Blob,
    mut file: File,
) -> Result<Response<Body>, HttpError> {
    let tag = format!("\"{}\"", blob.sha256);
    let mut response = Response::builder()
        .header(header::ETAG, &tag)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .header("content-security-policy", "default-src 'none'; sandbox");
    if matches(headers, &tag) {
        return Ok(response
            .status(StatusCode::NOT_MODIFIED)
            .body(Body::empty())?);
    }
    let size = blob.bytes;
    let length = if let Some(range) = requested(headers, &tag, size) {
        if range.is_empty() {
            return Ok(response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())?);
        }
        file.seek(SeekFrom::Start(range.start))
            .await
            .map_err(Error::from)?;
        response = response.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{size}", range.start, range.end - 1),
        );
        range.end - range.start
    } else {
        response = response.header("x-shop-file-size", size);
        size
    };
    let stream = ReaderStream::with_capacity(file.take(length), 64 * 1024).map_ok(Frame::data);
    Ok(response
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, length)
        .header(
            header::CONTENT_DISPOSITION,
            format!(
                "attachment; filename=\"{}.{}\"",
                blob.sha256,
                blob.format.extension()
            ),
        )
        .body(Body::wrap(StreamBody::new(stream)))?)
}
