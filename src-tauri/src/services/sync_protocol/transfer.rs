//! Shared HTTP transfer rules. Each transport builds its own authenticated
//! request and supplies its own HTTP status diagnostics.

use std::time::Duration;

use futures::StreamExt;
use reqwest::header::{HeaderMap, CONTENT_LENGTH, ETAG};
use reqwest::{RequestBuilder, Response, StatusCode};

use crate::error::AppError;
use crate::network_error::describe_reqwest_error;

/// Floor of the overall timeout for large transfers (db.sql, skills.zip).
const TRANSFER_BASE_TIMEOUT_SECS: u64 = 300;
/// Slowest throughput the overall timeout still accommodates (16 KiB/s).
const TRANSFER_MIN_BYTES_PER_SEC: u64 = 16 * 1024;
/// A transfer that makes no progress for this long (waiting for response
/// headers, or between two body chunks) is treated as stalled.
const TRANSFER_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// Overall timeout for transferring up to `len` bytes.
///
/// reqwest's request timeout covers the whole body, so a fixed 300 s cut off
/// healthy-but-slow downloads of large skills.zip archives mid-stream (#8428).
/// The budget now grows with the payload size; stalls are caught separately by
/// [`TRANSFER_IDLE_TIMEOUT`] where the transport can observe progress.
pub(crate) fn transfer_timeout(len: u64) -> Duration {
    Duration::from_secs(TRANSFER_BASE_TIMEOUT_SECS.saturating_add(len / TRANSFER_MIN_BYTES_PER_SEC))
}

/// Describe a WebDAV/S3 transport failure as `(zh, en)`: a short category plus
/// the reqwest cause chain (URL stripped).
///
/// `is_request()` means the request was built but failed while being sent
/// (connection reset or closed mid-body, TLS / HTTP-2 errors…); only
/// `is_builder()` is a request build failure. Labelling the former "request
/// build failed" and dropping the cause left users with nothing to act on (#9559).
fn transport_failure_reason(err: reqwest::Error) -> (String, String) {
    let (zh, en) = if err.is_timeout() {
        ("请求超时", "request timed out")
    } else if err.is_connect() {
        ("连接失败", "connection failed")
    } else if err.is_builder() {
        ("请求构造失败", "request build failed")
    } else if err.is_request() {
        ("发送失败", "failed to send")
    } else {
        ("网络请求失败", "network request failed")
    };
    let detail = describe_reqwest_error(err);
    (format!("{zh}: {detail}"), format!("{en}: {detail}"))
}

/// Each transport owns the service name and localization keys used for downloads.
pub(crate) struct HttpTransfer {
    pub service: &'static str,
    pub get_failed: &'static str,
    pub read_failed: &'static str,
    pub too_large: &'static str,
}

pub(crate) fn etag(headers: &HeaderMap) -> Option<String> {
    headers.get(ETAG)?.to_str().ok().map(str::to_owned)
}

impl HttpTransfer {
    pub(crate) fn request_error(
        &self,
        key: &'static str,
        op_zh: &str,
        op_en: &str,
        error: reqwest::Error,
    ) -> AppError {
        let (zh, en) = transport_failure_reason(error);
        AppError::localized(
            key,
            format!("{} {op_zh}失败（{zh}）", self.service),
            format!("{} {op_en} failed ({en})", self.service),
        )
    }

    fn stalled(&self, key: &'static str, op_zh: &str, op_en: &str) -> AppError {
        let secs = TRANSFER_IDLE_TIMEOUT.as_secs();
        AppError::localized(
            key,
            format!("{} {op_zh}失败（{secs} 秒未收到数据）", self.service),
            format!(
                "{} {op_en} failed (no data received for {secs}s)",
                self.service
            ),
        )
    }

    fn too_large_error(&self, max_bytes: usize) -> AppError {
        let limit = super::size_label(max_bytes as u64);
        AppError::localized(
            self.too_large,
            format!("{} 响应体超过上限（{limit}）", self.service),
            format!("{} response body exceeds limit ({limit})", self.service),
        )
    }

    fn read_error(&self, error: reqwest::Error) -> AppError {
        let detail = describe_reqwest_error(error);
        AppError::localized(
            self.read_failed,
            format!("读取 {} 响应失败: {detail}", self.service),
            format!("Failed to read {} response: {detail}", self.service),
        )
    }

    pub(crate) async fn get(
        &self,
        request: RequestBuilder,
        max_bytes: usize,
        status_error: impl FnOnce(StatusCode) -> AppError,
    ) -> Result<Option<(Vec<u8>, Option<String>)>, AppError> {
        // The overall reqwest deadline spans both headers and body.
        let request = request.timeout(transfer_timeout(max_bytes as u64));
        let response = tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, request.send())
            .await
            .map_err(|_| self.stalled(self.get_failed, "GET 请求", "GET request"))?
            .map_err(|e| self.request_error(self.get_failed, "GET 请求", "GET request", e))?;
        self.read_response(response, max_bytes, status_error).await
    }

    async fn read_response(
        &self,
        response: Response,
        max_bytes: usize,
        status_error: impl FnOnce(StatusCode) -> AppError,
    ) -> Result<Option<(Vec<u8>, Option<String>)>, AppError> {
        if response.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !response.status().is_success() {
            return Err(status_error(response.status()));
        }
        // Content-Length only allows early rejection. Never reserve from it
        // or from the artifact limit, and enforce the cap on every chunk.
        let declared = response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        if declared.is_some_and(|size| size > max_bytes as u64) {
            return Err(self.too_large_error(max_bytes));
        }

        let tag = etag(response.headers());
        let mut bytes = Vec::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = tokio::time::timeout(TRANSFER_IDLE_TIMEOUT, stream.next())
            .await
            .map_err(|_| self.stalled(self.read_failed, "读取响应", "response read"))?
        {
            let chunk = chunk.map_err(|e| self.read_error(e))?;
            if bytes.len().saturating_add(chunk.len()) > max_bytes {
                return Err(self.too_large_error(max_bytes));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(Some((bytes, tag)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::MAX_SYNC_ARTIFACT_BYTES;
    use super::*;
    use bytes::Bytes;
    use futures::stream;
    use reqwest::Body;
    use std::io;

    #[tokio::test]
    async fn transport_failure_reason_reports_send_failure_with_cause() {
        // #9559: a server dropping the connection mid-PUT is a send failure, not a
        // request build failure, and the cause must survive into the message.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((socket, _)) = listener.accept().await {
                drop(socket);
            }
        });

        let err = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .put(format!(
                "http://127.0.0.1:{port}/dav/db.sql?token=secret-token"
            ))
            .body(vec![0u8; 64 * 1024])
            .send()
            .await
            .expect_err("connection is dropped before a response");
        assert!(err.is_request() && !err.is_connect() && !err.is_builder());

        let (zh, en) = transport_failure_reason(err);
        assert!(zh.starts_with("发送失败: error sending request"), "{zh}");
        assert!(
            en.starts_with("failed to send: error sending request: "),
            "{en}"
        );
        assert!(!en.contains("secret-token"), "{en}");
    }

    #[test]
    fn transfer_timeout_grows_with_payload_size() {
        assert_eq!(transfer_timeout(0), Duration::from_secs(300));
        assert_eq!(TRANSFER_IDLE_TIMEOUT, Duration::from_secs(120));
        // #8428: a ~90 MiB skills.zip took ~927 s at ~99 KiB/s; the budget must
        // cover it with room to spare instead of cutting off at 300 s.
        let skills_zip = transfer_timeout(94_218_061);
        assert!(skills_zip > Duration::from_secs(927 * 2), "{skills_zip:?}");
        assert!(transfer_timeout(MAX_SYNC_ARTIFACT_BYTES) > transfer_timeout(94_218_061));
    }

    const TRANSFER: HttpTransfer = HttpTransfer {
        service: "Test",
        get_failed: "test.get_failed",
        read_failed: "test.response_read_failed",
        too_large: "test.response_too_large",
    };

    fn status_error(status: StatusCode) -> AppError {
        AppError::localized("test.status", status.to_string(), status.to_string())
    }

    fn chunks() -> Body {
        Body::wrap_stream(stream::iter([
            Ok::<_, io::Error>(Bytes::from_static(b"ab")),
            Ok(Bytes::from_static(b"cd")),
        ]))
    }

    #[tokio::test]
    async fn manifest_wire_limit_bounds_unannounced_bytes_and_reports_small_limits() {
        let meta = super::super::ArtifactMeta {
            sha256: String::new(),
            size: 3,
        };
        let limit = meta.download_limit("db.sql").unwrap();
        let response = |length| {
            let stream = stream::iter([Ok::<_, io::Error>(Bytes::from(vec![0; length]))]);
            Response::from(http::Response::new(Body::wrap_stream(stream)))
        };
        let (data, _) = TRANSFER
            .read_response(response(limit), limit, status_error)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(data.len(), limit);
        let err = TRANSFER
            .read_response(response(limit + 1), limit, status_error)
            .await
            .unwrap_err();
        let AppError::Localized { key, zh, en } = err else {
            panic!("expected a localized size error")
        };
        assert_eq!(key, "test.response_too_large");
        let exact = format!("{limit} B");
        assert!(zh.contains(&exact) && en.contains(&exact));
    }

    #[tokio::test]
    async fn bounds_each_chunk_even_when_length_is_missing_invalid_or_understated() {
        for length in [
            None,
            Some("invalid"),
            Some("18446744073709551616"),
            Some("2"),
            Some("4"),
        ] {
            let response = || {
                let mut builder = http::Response::builder().header(ETAG, "W/\"v1\"");
                if let Some(raw) = length {
                    builder = builder.header(CONTENT_LENGTH, raw);
                }
                Response::from(builder.body(chunks()).unwrap())
            };
            let result = TRANSFER
                .read_response(response(), 4, status_error)
                .await
                .unwrap();
            assert_eq!(result, Some((b"abcd".to_vec(), Some("W/\"v1\"".into()))));
            let error = TRANSFER
                .read_response(response(), 3, status_error)
                .await
                .unwrap_err();
            assert!(matches!(
                error,
                AppError::Localized {
                    key: "test.response_too_large",
                    ..
                }
            ));
        }
    }

    #[tokio::test]
    async fn status_and_oversized_length_are_checked_before_polling_the_body() {
        let response = |status: StatusCode| {
            let body = Body::wrap_stream(stream::poll_fn(
                |_| -> std::task::Poll<Option<io::Result<Bytes>>> {
                    panic!("rejected response body was polled")
                },
            ));
            Response::from(
                http::Response::builder()
                    .status(status)
                    .header(CONTENT_LENGTH, "4294967296")
                    .body(body)
                    .unwrap(),
            )
        };
        assert!(TRANSFER
            .read_response(response(StatusCode::NOT_FOUND), 1, status_error)
            .await
            .unwrap()
            .is_none());
        let error = TRANSFER
            .read_response(response(StatusCode::FORBIDDEN), 1, status_error)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AppError::Localized {
                key: "test.status",
                ..
            }
        ));
        let error = TRANSFER
            .read_response(response(StatusCode::OK), 1, status_error)
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            AppError::Localized {
                key: "test.response_too_large",
                ..
            }
        ));
    }

    #[tokio::test]
    async fn empty_body_accepts_zero_limit_and_ignores_non_text_etag() {
        let response = http::Response::builder()
            .header(ETAG, &b"\xff"[..])
            .body(Vec::<u8>::new())
            .unwrap();
        let result = TRANSFER
            .read_response(response.into(), 0, status_error)
            .await
            .unwrap();
        assert_eq!(result, Some((Vec::new(), None)));
    }

    #[tokio::test]
    async fn small_download_does_not_reserve_the_limit_or_declared_size() {
        let limit = 1024 * 1024;
        for length in [None, Some("524288")] {
            let mut builder = http::Response::builder().header(ETAG, "\"strong\"");
            if let Some(raw) = length {
                builder = builder.header(CONTENT_LENGTH, raw);
            }
            let response = builder.body(chunks()).unwrap();
            let (body, tag) = TRANSFER
                .read_response(response.into(), limit, status_error)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(body.as_slice(), b"abcd");
            assert!(body.capacity() < limit / 2);
            assert_eq!(tag.as_deref(), Some("\"strong\""));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn idle_timeout_restarts_for_each_chunk_and_catches_mid_body_stalls() {
        let slow = stream::iter([b'a', b'b']).then(|byte| async move {
            tokio::time::sleep(TRANSFER_IDLE_TIMEOUT - Duration::from_secs(1)).await;
            Ok::<_, io::Error>(Bytes::from(vec![byte]))
        });
        let response = http::Response::new(Body::wrap_stream(slow));
        let result = TRANSFER
            .read_response(response.into(), 2, status_error)
            .await
            .unwrap();
        assert_eq!(result, Some((b"ab".to_vec(), None)));

        let stalled =
            stream::iter([Ok::<_, io::Error>(Bytes::from_static(b"a"))]).chain(stream::pending());
        let response = http::Response::new(Body::wrap_stream(stalled));
        let error = tokio::time::timeout(
            TRANSFER_IDLE_TIMEOUT + Duration::from_secs(1),
            TRANSFER.read_response(response.into(), 2, status_error),
        )
        .await
        .expect("the idle timer must fire")
        .unwrap_err();
        let AppError::Localized { key, zh, en } = error else {
            panic!("expected a localized stall")
        };
        assert_eq!(key, "test.response_read_failed");
        assert!(zh.contains("120 秒") && en.contains("120s"));
    }

    #[tokio::test]
    async fn body_failure_keeps_the_cause_and_discards_partial_results() {
        let body = Body::wrap_stream(stream::iter([
            Ok(Bytes::from_static(b"ab")),
            Err(io::Error::other("broken stream")),
        ]));
        let response = http::Response::new(body);
        let error = TRANSFER
            .read_response(response.into(), 4, status_error)
            .await
            .unwrap_err();
        let AppError::Localized { key, zh, en } = error else {
            panic!("expected a localized read failure")
        };
        assert_eq!(key, "test.response_read_failed");
        assert!(zh.contains("broken stream") && en.contains("broken stream"));
    }

    #[test]
    fn request_and_read_errors_strip_the_entire_request_url() {
        let error = || {
            let response = http::Response::builder()
                .status(StatusCode::BAD_GATEWAY)
                .body(Vec::<u8>::new())
                .unwrap();
            Response::from(response)
                .error_for_status()
                .unwrap_err()
                .with_url(
                    "https://private.example/private-path?token=private-query"
                        .parse()
                        .unwrap(),
                )
        };
        for failure in [
            TRANSFER.request_error(TRANSFER.get_failed, "GET 请求", "GET request", error()),
            TRANSFER.read_error(error()),
        ] {
            let message = failure.to_string();
            assert!(message.contains("502"));
            assert!(!message.contains("https://") && !message.contains("private"));
        }
    }
}
