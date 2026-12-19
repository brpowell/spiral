//! Sends a customization file from the handle it was hashed through.
//!
//! The file route hashes a file before it sends it. Opening it again by
//! path to send it would leave a gap in which it could be replaced, and the
//! device would get bytes other than the ones it asked for by hash. So the
//! route opens it once, hashes that handle, rewinds it and streams the same
//! handle. A whole-file response also hashes what it sends and holds back
//! its last piece until the hash matches, so a file rewritten in place while
//! it streams ends short rather than whole and wrong.
//!
//! Ranges are handled here (one range per request; others get the whole
//! file), since `tower-http`'s `ServeFile` only takes a path.

use axum::body::{Body, Bytes};
use axum::http::header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, IF_RANGE, RANGE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use http_body::Frame;
use std::io;
use std::pin::Pin;
use std::task::{ready, Context, Poll};
use tokio::io::{AsyncRead, ReadBuf};

/// How much one read takes from the file.
const CHUNK_BYTES: usize = 64 * 1024;

/// The part of a file a request wants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wanted {
    Whole,
    /// The bytes from `start` to `end`, both included.
    Part {
        start: u64,
        end: u64,
    },
    Unsatisfiable,
}

/// What `headers` ask of a file of `len` bytes whose strong ETag is `etag`.
/// A range this can't read, more than one range, or an `If-Range` that
/// isn't `etag` gets the whole file, as RFC 9110 allows.
pub(crate) fn wanted(headers: &HeaderMap, len: u64, etag: &HeaderValue) -> Wanted {
    let Some(range) = headers.get(RANGE).and_then(|v| v.to_str().ok()) else {
        return Wanted::Whole;
    };
    if headers.get(IF_RANGE).is_some_and(|v| v != etag) {
        return Wanted::Whole;
    }
    let Some(spec) = range.trim().strip_prefix("bytes=") else {
        return Wanted::Whole;
    };
    if spec.contains(',') {
        return Wanted::Whole;
    }
    let Some((first, last)) = spec.trim().split_once('-') else {
        return Wanted::Whole;
    };
    let number = |s: &str| -> Option<u64> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse().ok())
            .flatten()
    };
    let (first, last) = (first.trim(), last.trim());
    if first.is_empty() {
        // `-n`: the last n bytes.
        return match number(last) {
            Some(0) => Wanted::Unsatisfiable,
            Some(_) if len == 0 => Wanted::Unsatisfiable,
            Some(suffix) => Wanted::Part {
                start: len.saturating_sub(suffix),
                end: len - 1,
            },
            None => Wanted::Whole,
        };
    }
    let Some(start) = number(first) else {
        return Wanted::Whole;
    };
    let end = if last.is_empty() {
        None
    } else {
        match number(last) {
            Some(end) => Some(end),
            None => return Wanted::Whole,
        }
    };
    if end.is_some_and(|end| end < start) {
        // `a-b` with b < a is invalid, so it is ignored.
        return Wanted::Whole;
    }
    if start >= len {
        return Wanted::Unsatisfiable;
    }
    Wanted::Part {
        start,
        end: end.map_or(len - 1, |end| end.min(len - 1)),
    }
}

/// The response for a file already hashed through `file`, rewound to its
/// start: the part `headers` want, streamed from `file`. `verify` is the
/// hash a whole-file response must end with.
pub(crate) fn file_response(
    file: std::fs::File,
    len: u64,
    headers: &HeaderMap,
    etag: &HeaderValue,
    verify: spiral_sync::FileHash,
) -> io::Result<Response> {
    use std::io::Seek;
    let mut file = file;
    match wanted(headers, len, etag) {
        Wanted::Whole => {
            let body = FileBody::new(file, len, Some(verify));
            let mut response = Response::new(Body::new(body));
            let headers = response.headers_mut();
            headers.insert(CONTENT_LENGTH, HeaderValue::from(len));
            headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            Ok(response)
        }
        Wanted::Part { start, end } => {
            file.seek(io::SeekFrom::Start(start))?;
            let count = end - start + 1;
            let body = FileBody::new(file, count, None);
            let mut response = Response::new(Body::new(body));
            *response.status_mut() = StatusCode::PARTIAL_CONTENT;
            let headers = response.headers_mut();
            headers.insert(CONTENT_LENGTH, HeaderValue::from(count));
            headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            headers.insert(
                CONTENT_RANGE,
                HeaderValue::try_from(format!("bytes {start}-{end}/{len}"))
                    .expect("digits make a valid header"),
            );
            Ok(response)
        }
        Wanted::Unsatisfiable => {
            let mut response =
                (StatusCode::RANGE_NOT_SATISFIABLE, "range not satisfiable").into_response();
            response.headers_mut().insert(
                CONTENT_RANGE,
                HeaderValue::try_from(format!("bytes */{len}"))
                    .expect("digits make a valid header"),
            );
            Ok(response)
        }
    }
}

/// `left` bytes of an open file, read as they are sent.
struct FileBody {
    file: tokio::fs::File,
    left: u64,
    buf: Box<[u8]>,
    /// For a whole file: the hash of what was sent so far, the hash it must
    /// end with, and the last piece read, held back until it does.
    verify: Option<Verify>,
}

struct Verify {
    digest: ring::digest::Context,
    expected: spiral_sync::FileHash,
    held: Option<Bytes>,
}

impl FileBody {
    fn new(file: std::fs::File, left: u64, verify: Option<spiral_sync::FileHash>) -> Self {
        FileBody {
            file: tokio::fs::File::from_std(file),
            left,
            buf: vec![0; CHUNK_BYTES].into_boxed_slice(),
            verify: verify.map(|expected| Verify {
                digest: ring::digest::Context::new(&ring::digest::SHA256),
                expected,
                held: None,
            }),
        }
    }
}

fn hex(digest: ring::digest::Digest) -> String {
    digest.as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

impl http_body::Body for FileBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let this = &mut *self;
        loop {
            if this.left == 0 {
                let Some(verify) = this.verify.as_mut() else {
                    return Poll::Ready(None);
                };
                let Some(last) = verify.held.take() else {
                    return Poll::Ready(None);
                };
                let digest = std::mem::replace(
                    &mut verify.digest,
                    ring::digest::Context::new(&ring::digest::SHA256),
                );
                if hex(digest.finish()) != verify.expected.as_str() {
                    tracing::warn!(hash = %verify.expected, "a customization file changed while it was sent");
                    return Poll::Ready(Some(Err(axum::Error::new(io::Error::other(
                        "the file changed while it was sent",
                    )))));
                }
                return Poll::Ready(Some(Ok(Frame::data(last))));
            }
            let want = usize::try_from(this.left)
                .unwrap_or(usize::MAX)
                .min(this.buf.len());
            let mut read = ReadBuf::new(&mut this.buf[..want]);
            if let Err(e) = ready!(Pin::new(&mut this.file).poll_read(cx, &mut read)) {
                return Poll::Ready(Some(Err(axum::Error::new(e))));
            }
            let n = read.filled().len();
            if n == 0 {
                return Poll::Ready(Some(Err(axum::Error::new(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the file got shorter while it was sent",
                )))));
            }
            this.left -= n as u64;
            let chunk = Bytes::copy_from_slice(read.filled());
            match this.verify.as_mut() {
                None => return Poll::Ready(Some(Ok(Frame::data(chunk)))),
                Some(verify) => {
                    verify.digest.update(&chunk);
                    if let Some(previous) = verify.held.replace(chunk) {
                        return Poll::Ready(Some(Ok(Frame::data(previous))));
                    }
                }
            }
        }
    }

    fn is_end_stream(&self) -> bool {
        self.left == 0
            && self
                .verify
                .as_ref()
                .is_none_or(|verify| verify.held.is_none())
    }

    fn size_hint(&self) -> http_body::SizeHint {
        let held = self
            .verify
            .as_ref()
            .and_then(|verify| verify.held.as_ref())
            .map_or(0, |held| held.len() as u64);
        http_body::SizeHint::with_exact(self.left + held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wants(range: &str, len: u64) -> Wanted {
        let mut headers = HeaderMap::new();
        headers.insert(RANGE, HeaderValue::from_str(range).unwrap());
        wanted(&headers, len, &HeaderValue::from_static("\"abc\""))
    }

    use http_body_util::BodyExt;
    use spiral_sync::FileHash;
    use std::io::{Seek, SeekFrom, Write};

    /// A file of `len` bytes over several reads, and its hash.
    fn several_chunks(len: usize) -> (tempfile::NamedTempFile, FileHash) {
        let bytes: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        (file, FileHash::of(&bytes))
    }

    /// The body's data until it ends or fails, and whether it failed.
    async fn drain(response: Response) -> (usize, bool) {
        let mut body = response.into_body();
        let mut sent = 0;
        while let Some(frame) = body.frame().await {
            match frame {
                Ok(frame) => sent += frame.into_data().map_or(0, |data| data.len()),
                Err(_) => return (sent, true),
            }
        }
        (sent, false)
    }

    #[tokio::test]
    async fn a_file_over_several_reads_is_sent_whole_when_it_matches() {
        let len = 3 * CHUNK_BYTES + 1000;
        let (file, hash) = several_chunks(len);
        let opened = std::fs::File::open(file.path()).unwrap();
        let etag = HeaderValue::from_static("\"e\"");
        let response = file_response(opened, len as u64, &HeaderMap::new(), &etag, hash).unwrap();
        assert_eq!(drain(response).await, (len, false));
    }

    #[tokio::test]
    async fn a_change_in_a_later_read_fails_the_body_before_its_last_piece() {
        let len = 3 * CHUNK_BYTES + 1000;
        let (mut file, hash) = several_chunks(len);
        let opened = std::fs::File::open(file.path()).unwrap();
        let etag = HeaderValue::from_static("\"e\"");
        let response = file_response(opened, len as u64, &HeaderMap::new(), &etag, hash).unwrap();
        // Hashed and answered; now one byte in the third read changes.
        file.as_file_mut()
            .seek(SeekFrom::Start((2 * CHUNK_BYTES + 10) as u64))
            .unwrap();
        file.as_file_mut().write_all(&[0xff]).unwrap();
        let (sent, failed) = drain(response).await;
        assert!(failed, "the body must fail, not end");
        assert!(sent >= 2 * CHUNK_BYTES, "earlier reads still flow: {sent}");
        assert!(sent < len, "the last piece is held back: {sent}");
    }

    #[test]
    fn ranges_are_read_as_rfc_9110_says() {
        assert_eq!(wants("bytes=0-5", 10), Wanted::Part { start: 0, end: 5 });
        assert_eq!(wants("bytes=4-", 10), Wanted::Part { start: 4, end: 9 });
        assert_eq!(wants("bytes=-3", 10), Wanted::Part { start: 7, end: 9 });
        assert_eq!(wants("bytes=-30", 10), Wanted::Part { start: 0, end: 9 });
        assert_eq!(wants("bytes=5-500", 10), Wanted::Part { start: 5, end: 9 });
        assert_eq!(wants("bytes=10-", 10), Wanted::Unsatisfiable);
        assert_eq!(wants("bytes=-0", 10), Wanted::Unsatisfiable);
        for ignored in [
            "bytes=5-2",
            "bytes=0-1,4-5",
            "items=0-5",
            "bytes=a-b",
            "bytes=0",
            "bytes=+1-2",
            "bytes=",
        ] {
            assert_eq!(wants(ignored, 10), Wanted::Whole, "{ignored}");
        }
    }

    #[test]
    fn a_stale_if_range_gets_the_whole_file() {
        let etag = HeaderValue::from_static("\"abc\"");
        let mut headers = HeaderMap::new();
        headers.insert(RANGE, HeaderValue::from_static("bytes=0-1"));
        headers.insert(IF_RANGE, HeaderValue::from_static("\"other\""));
        assert_eq!(wanted(&headers, 10, &etag), Wanted::Whole);
        headers.insert(IF_RANGE, etag.clone());
        assert_eq!(
            wanted(&headers, 10, &etag),
            Wanted::Part { start: 0, end: 1 }
        );
    }
}
