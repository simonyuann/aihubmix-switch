//! Response representation rules shared by transport checks, conversions and delivery.
//! The caller owns wire reads, timeouts, the output limit and the choice of fallback.

use super::{
    content_encoding::{decompress_body_with_limit, get_content_encoding, DecompressError},
    error::ProxyError,
};
use axum::http::{HeaderMap, HeaderName};
use axum::response::Response;
use bytes::Bytes;

/// RFC 2616 / RFC 7230 中定义的不应被代理继续转发的响应头。
const HOP_BY_HOP_RESPONSE_HEADERS: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "trailers",
    "transfer-encoding",
    "upgrade",
];

/// 移除响应侧 hop-by-hop 头，以及 `Connection` 中点名的扩展头。
pub(crate) fn strip_hop_by_hop_response_headers(headers: &mut HeaderMap) {
    let connection_listed_headers: Vec<HeaderName> = headers
        .get_all(axum::http::header::CONNECTION)
        .iter()
        // Split before validating so a malformed member cannot hide adjacent hop names.
        .flat_map(|value| value.as_bytes().split(|&byte| byte == b','))
        .filter_map(|name| HeaderName::from_bytes(name.trim_ascii()).ok())
        .collect();

    for name in HOP_BY_HOP_RESPONSE_HEADERS {
        headers.remove(*name);
    }

    for name in connection_listed_headers {
        headers.remove(name);
    }
}

/// 移除在重建响应体后会失真的实体头。
pub(crate) fn strip_entity_headers_for_rebuilt_body(headers: &mut HeaderMap) {
    headers.remove(axum::http::header::CONTENT_ENCODING);
    headers.remove(axum::http::header::CONTENT_LENGTH);
    headers.remove(axum::http::header::TRANSFER_ENCODING);
}

/// 透传时只过滤逐跳头。解码或改写过响应体的调用方先移除已失效的实体头。
pub(super) fn passthrough_response_builder(
    status: axum::http::StatusCode,
    mut headers: HeaderMap,
) -> axum::http::response::Builder {
    strip_hop_by_hop_response_headers(&mut headers);

    // Builder::header 追加同名值，保留 Set-Cookie 等多值头的顺序。
    let mut builder = Response::builder().status(status);
    for (name, value) in &headers {
        builder = builder.header(name, value);
    }
    builder
}

/// 重建 JSON 时只发送一个本地 Content-Type，即使上游的 Connection 点名了它。
/// 改写 SSE 时保留过滤后的上游类型，不能使用此构造器。
pub(super) fn rewritten_json_response_builder(
    status: axum::http::StatusCode,
    mut headers: HeaderMap,
) -> axum::http::response::Builder {
    strip_entity_headers_for_rebuilt_body(&mut headers);
    headers.remove(axum::http::header::CONTENT_TYPE);
    passthrough_response_builder(status, headers).header(
        axum::http::header::CONTENT_TYPE,
        axum::http::HeaderValue::from_static("application/json"),
    )
}

/// Capture the entire upstream coding stack before consuming the response
/// or filtering hop headers. A malformed field must not be silently skipped.
pub(super) enum ResponseEncoding {
    Identity,
    Encoded(String),
    Malformed,
}

pub(super) fn response_encoding(headers: &HeaderMap) -> ResponseEncoding {
    if !headers.contains_key(http::header::CONTENT_ENCODING) {
        return ResponseEncoding::Identity;
    }
    if headers
        .get_all(http::header::CONTENT_ENCODING)
        .iter()
        .any(|field| field.to_str().is_err())
    {
        return ResponseEncoding::Malformed;
    }
    match get_content_encoding(headers) {
        Some(coding) => ResponseEncoding::Encoded(coding),
        None => ResponseEncoding::Identity,
    }
}

impl ResponseEncoding {
    /// A live stream can only be inspected as text with identity coding.
    pub(super) fn is_encoded(&self) -> bool {
        !matches!(self, Self::Identity)
    }

    pub(super) fn decode(self, raw: Bytes, max_bytes: usize) -> Result<ResponseBody, ProxyError> {
        let encoding = match self {
            Self::Identity => return Ok(ResponseBody::Plain(raw)),
            Self::Encoded(encoding) => encoding,
            Self::Malformed => return Ok(ResponseBody::Opaque(raw)),
        };
        match decompress_body_with_limit(&encoding, &raw, max_bytes) {
            Ok(Some(decoded)) => Ok(ResponseBody::Decoded(Bytes::from(decoded))),
            Ok(None) => Ok(ResponseBody::Opaque(raw)),
            Err(DecompressError::Io(error)) => {
                log::warn!("Cannot decode upstream response ({encoding}): {error}");
                Ok(ResponseBody::Opaque(raw))
            }
            Err(DecompressError::TooLarge { limit }) => {
                Err(ProxyError::ResponseBodyTooLarge(limit))
            }
        }
    }
}

/// Only a successful decode invalidates the original entity headers. Opaque bytes
/// can be returned unchanged, but cannot be used to infer success or usage.
#[derive(Debug)]
pub(super) enum ResponseBody {
    Plain(Bytes),
    Decoded(Bytes),
    Opaque(Bytes),
}

impl ResponseBody {
    /// Optional inspection must not confuse an opaque body with a decoding limit error.
    pub(super) fn into_readable(self) -> Option<Bytes> {
        match self {
            Self::Plain(bytes) | Self::Decoded(bytes) => Some(bytes),
            Self::Opaque(_) => None,
        }
    }

    /// Protocol conversion requires readable bytes.
    pub(super) fn into_plain(self) -> Result<Bytes, ProxyError> {
        self.into_readable().ok_or_else(unrepresentable_response)
    }
}

/// Raised only at the downstream boundary, after the upstream retry loop.
pub(super) fn unrepresentable_response() -> ProxyError {
    ProxyError::ForwardFailed("Cannot forward or transform the encoded upstream response".into())
}

/// Connection can nominate Content-Encoding itself. Never send coded bytes
/// without their coding or reinstate a field the proxy must remove.
pub(super) fn opaque_response(
    status: http::StatusCode,
    headers: HeaderMap,
    body: axum::body::Body,
) -> Result<Response, ProxyError> {
    let response = passthrough_response_builder(status, headers)
        .body(body)
        .map_err(|e| ProxyError::Internal(format!("Failed to build response: {e}")))?;
    if !response
        .headers()
        .contains_key(http::header::CONTENT_ENCODING)
    {
        return Err(unrepresentable_response());
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_strip_hop_by_hop_response_headers_removes_standard_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("keep-alive"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("keep-alive"),
            axum::http::HeaderValue::from_static("timeout=5"),
        );
        headers.insert(
            axum::http::header::TRANSFER_ENCODING,
            axum::http::HeaderValue::from_static("chunked"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("proxy-connection"),
            axum::http::HeaderValue::from_static("keep-alive"),
        );
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/json"),
        );
        headers.insert(
            axum::http::header::CONTENT_LENGTH,
            axum::http::HeaderValue::from_static("12"),
        );

        strip_hop_by_hop_response_headers(&mut headers);

        assert!(!headers.contains_key(axum::http::header::CONNECTION));
        assert!(!headers.contains_key("keep-alive"));
        assert!(!headers.contains_key(axum::http::header::TRANSFER_ENCODING));
        assert!(!headers.contains_key("proxy-connection"));
        assert_eq!(
            headers.get(axum::http::header::CONTENT_TYPE),
            Some(&axum::http::HeaderValue::from_static("application/json"))
        );
        assert_eq!(
            headers.get(axum::http::header::CONTENT_LENGTH),
            Some(&axum::http::HeaderValue::from_static("12"))
        );
    }

    #[test]
    fn connection_fields_are_filtered_per_token_with_non_ascii_neighbors() {
        use axum::http::HeaderValue;

        let mut headers = HeaderMap::new();
        headers.append(
            "connection",
            HeaderValue::from_bytes(b"\tX-First , \xff, , x-LaSt\t, x-keep\x80").unwrap(),
        );
        headers.append(
            "connection",
            HeaderValue::from_bytes(b"\x80bad, X-First, x-second, bad name").unwrap(),
        );
        headers.append("connection", HeaderValue::from_static("X-Third"));
        for name in ["x-first", "x-last", "x-second", "x-third", "x-keep"] {
            headers.append(name, HeaderValue::from_static("a"));
            headers.append(name, HeaderValue::from_static("b"));
        }
        headers.insert("content-encoding", HeaderValue::from_static("gzip"));

        strip_hop_by_hop_response_headers(&mut headers);

        for name in ["connection", "x-first", "x-last", "x-second", "x-third"] {
            assert!(!headers.contains_key(name), "{name}");
        }
        // A malformed name must not discard its valid prefix or unrelated fields.
        let kept = headers.get_all("x-keep");
        let values: Vec<_> = kept.iter().map(|v| v.to_str().unwrap()).collect();
        assert_eq!(values, ["a", "b"]);
        assert_eq!(headers["content-encoding"], "gzip");
    }

    #[test]
    fn test_strip_hop_by_hop_response_headers_removes_connection_listed_extensions() {
        let mut headers = HeaderMap::new();
        headers.append(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("x-trace-hop, x-debug-hop"),
        );
        headers.append(
            axum::http::header::CONNECTION,
            axum::http::HeaderValue::from_static("upgrade"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-trace-hop"),
            axum::http::HeaderValue::from_static("trace"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-debug-hop"),
            axum::http::HeaderValue::from_static("debug"),
        );
        headers.insert(
            axum::http::header::UPGRADE,
            axum::http::HeaderValue::from_static("websocket"),
        );
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("text/event-stream"),
        );

        strip_hop_by_hop_response_headers(&mut headers);

        assert!(!headers.contains_key(axum::http::header::CONNECTION));
        assert!(!headers.contains_key("x-trace-hop"));
        assert!(!headers.contains_key("x-debug-hop"));
        assert!(!headers.contains_key(axum::http::header::UPGRADE));
        assert_eq!(
            headers.get(axum::http::header::CONTENT_TYPE),
            Some(&axum::http::HeaderValue::from_static("text/event-stream"))
        );
    }
}
