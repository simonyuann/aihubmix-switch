//! Opportunistic ranges for immutable artifacts. Callers still validate the whole package.
use futures::future::try_join_all;
use reqwest::{header, Client, StatusCode};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const SIZES: std::ops::RangeInclusive<u64> = 8 * 1024 * 1024..=128 * 1024 * 1024;

pub(super) async fn segmented(
    url: &str,
    known_size: Option<u64>,
    progress: impl Fn(u64, u64) + Sync,
) -> Option<Vec<u8>> {
    if known_size.is_some_and(|size| !SIZES.contains(&size)) {
        return None;
    }
    let client = crate::proxy::http_client::range_client().ok()?;
    let mut response = client
        .get(url)
        .header(header::ACCEPT_ENCODING, "identity")
        .send()
        .await
        .ok()?;
    let size = response.content_length()?;
    if response.status() != StatusCode::OK
        || !SIZES.contains(&size)
        || known_size.is_some_and(|known| known != size)
    {
        return None;
    }
    let supports_ranges = response
        .headers()
        .get(header::ACCEPT_RANGES)
        .is_some_and(|v| v == "bytes");
    let mut data = Vec::new();
    data.try_reserve_exact(size as usize).ok()?;
    let start = Instant::now();
    let mut last = start;
    while let Some(chunk) = response.chunk().await.ok()? {
        if data.len() + chunk.len() > size as usize {
            return None;
        }
        data.extend_from_slice(&chunk);
        let count = data.len() as u64;
        if last.elapsed() >= Duration::from_millis(150) || count == size {
            progress(count, size);
            last = Instant::now();
        }
        if supports_ranges && should_split(start.elapsed(), count, size) {
            let validator = response
                .headers()
                .get(header::ETAG)
                .filter(|v| {
                    let bytes = v.as_bytes();
                    bytes.len() >= 2 && bytes.starts_with(b"\"") && bytes.ends_with(b"\"")
                })
                .cloned();
            drop(response);
            log::debug!("Switching to four ranges after {count} of {size} bytes");
            return ranges(
                &client,
                url,
                size as usize,
                data,
                validator.as_ref(),
                progress,
            )
            .await;
        }
    }
    (data.len() == size as usize).then_some(data)
}

fn should_split(elapsed: Duration, count: u64, size: u64) -> bool {
    // Avoid extra handshakes on fast links or near the end of a transfer.
    elapsed >= Duration::from_millis(1500)
        && size - count >= 8 * 1024 * 1024
        && count as f64 / elapsed.as_secs_f64() < 1.5 * 1024.0 * 1024.0
}

async fn ranges(
    client: &Client,
    url: &str,
    size: usize,
    mut data: Vec<u8>,
    validator: Option<&header::HeaderValue>,
    progress: impl Fn(u64, u64) + Sync,
) -> Option<Vec<u8>> {
    let prefix = data.len();
    data.resize(size, 0);
    let width = (size - prefix).div_ceil(4);
    let state = Mutex::new((prefix, Instant::now()));
    let report = |len| {
        let mut state = state.lock().unwrap();
        state.0 += len;
        if state.1.elapsed() >= Duration::from_millis(150) || state.0 == size {
            progress(state.0 as u64, size as u64);
            state.1 = Instant::now();
        }
    };
    // Disjoint slices keep out-of-order replies in place without a second full-size buffer.
    let parts = data[prefix..]
        .chunks_mut(width)
        .enumerate()
        .map(|(i, part)| async move {
            let base = prefix + i * width;
            let end = base + part.len() - 1;
            let mut offset = 0;
            let attempts = if validator.is_some() { 3 } else { 1 };
            for attempt in 0..attempts {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(250 * attempt)).await;
                }
                let start = base + offset;
                let mut request = client
                    .get(url)
                    .header(header::ACCEPT_ENCODING, "identity")
                    .header(header::RANGE, format!("bytes={start}-{end}"));
                if let Some(tag) = validator {
                    request = request.header(header::IF_RANGE, tag);
                }
                let Ok(mut response) = request.send().await else {
                    continue;
                };
                if response.status().is_server_error()
                    || response.status() == StatusCode::REQUEST_TIMEOUT
                {
                    continue;
                }
                let expected = format!("bytes {start}-{end}/{size}");
                if response.status() != StatusCode::PARTIAL_CONTENT
                    || response
                        .headers()
                        .get(header::CONTENT_RANGE)
                        .is_none_or(|v| v != expected.as_str())
                    || response.content_length() != Some((part.len() - offset) as u64)
                    || validator
                        .zip(response.headers().get(header::ETAG))
                        .is_some_and(|(a, b)| a != b)
                {
                    return Err(());
                }
                while let Ok(Some(chunk)) = response.chunk().await {
                    let next = offset + chunk.len();
                    part.get_mut(offset..next)
                        .ok_or(())?
                        .copy_from_slice(&chunk);
                    offset = next;
                    report(chunk.len());
                }
                if offset == part.len() {
                    return Ok(());
                }
            }
            Err(())
        });
    try_join_all(parts).await.ok()?;
    Some(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::HeaderMap, routing::get, Router};

    #[tokio::test]
    async fn joins_uneven_ranges_and_rejects_invalid_replies() {
        let app = Router::new()
            .route(
                "/ok",
                get(|headers: HeaderMap| async move {
                    let (start, body) = match headers[header::RANGE].to_str().unwrap() {
                        "bytes=1-3" => {
                            tokio::time::sleep(Duration::from_millis(30)).await;
                            (1, "abc")
                        }
                        "bytes=4-6" => (4, "def"),
                        "bytes=7-9" => (7, "ghi"),
                        "bytes=10-10" => (10, "j"),
                        _ => panic!("unexpected range"),
                    };
                    let end = start + body.len() - 1;
                    (
                        StatusCode::PARTIAL_CONTENT,
                        [(header::CONTENT_RANGE, format!("bytes {start}-{end}/11"))],
                        body,
                    )
                }),
            )
            .route("/ignored", get(|| async { "abcdefghij" }))
            .route(
                "/bad",
                get(|| async {
                    (
                        StatusCode::PARTIAL_CONTENT,
                        [(header::CONTENT_RANGE, "bytes 0-2/9")],
                        "abc",
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        let progress = Mutex::new(Vec::new());
        let actual = ranges(
            &client,
            &format!("{base}/ok"),
            11,
            vec![b'!'],
            None,
            |n, total| {
                progress.lock().unwrap().push((n, total));
            },
        )
        .await;
        assert_eq!(actual.unwrap(), b"!abcdefghij");
        assert_eq!(progress.lock().unwrap().last(), Some(&(11, 11)));
        for path in ["ignored", "bad"] {
            assert!(ranges(
                &client,
                &format!("{base}/{path}"),
                10,
                Vec::new(),
                None,
                |_, _| {}
            )
            .await
            .is_none());
        }
        server.abort();
    }

    #[tokio::test]
    async fn resumes_only_interrupted_bytes_and_rejects_changed_etag() {
        use axum::{body::Body, response::Response};
        use std::sync::Arc;
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let app = Router::new().route(
            "/",
            get(move |headers: HeaderMap| {
                let log = log.clone();
                async move {
                    let range = headers[header::RANGE].to_str().unwrap();
                    log.lock().unwrap().push(range.to_owned());
                    let (content, body) = match range {
                        "bytes=0-1" => ("bytes 0-1/8", Body::from("ab")),
                        "bytes=2-3" => ("bytes 2-3/8", Body::from("cd")),
                        "bytes=4-5" => ("bytes 4-5/8", Body::from("ef")),
                        "bytes=6-7" => (
                            "bytes 6-7/8",
                            Body::from_stream(async_stream::stream! {
                                yield Ok::<_, std::io::Error>("g");
                                tokio::time::sleep(Duration::from_millis(50)).await;
                                yield Err(std::io::Error::other("interrupted"));
                            }),
                        ),
                        "bytes=7-7" => ("bytes 7-7/8", Body::from("h")),
                        _ => panic!("unexpected range"),
                    };
                    assert!(headers.contains_key(header::IF_RANGE));
                    Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(header::ETAG, "\"one\"")
                        .header(header::CONTENT_RANGE, content)
                        .header(
                            header::CONTENT_LENGTH,
                            if range == "bytes=7-7" { 1 } else { 2 },
                        )
                        .body(body)
                        .unwrap()
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::builder().no_proxy().build().unwrap();
        let tag = header::HeaderValue::from_static("\"one\"");
        let result = ranges(&client, &url, 8, vec![], Some(&tag), |n, size| {
            assert!(n <= size)
        })
        .await;
        assert_eq!(result.unwrap(), b"abcdefgh");
        let mut seen = requests.lock().unwrap().clone();
        seen.sort();
        assert_eq!(
            seen,
            [
                "bytes=0-1",
                "bytes=2-3",
                "bytes=4-5",
                "bytes=6-7",
                "bytes=7-7"
            ]
        );
        let changed = header::HeaderValue::from_static("\"other\"");
        assert!(ranges(&client, &url, 8, vec![], Some(&changed), |_, _| {})
            .await
            .is_none());
        server.abort();
    }

    #[tokio::test]
    #[ignore = "downloads two fixed public mirror artifacts without installing them"]
    async fn verify_live_downloads() {
        use sha2::{Digest, Sha256};
        for (path, size, sha) in [
            ("github-updates/gh-2dfe2a292f49bc85/v1.2.3/AIHubMix-Switch_1.2.3_windows-x64-setup.exe",
             None, "d400a9ccaf0cb449cd441ed161319698e25987d851a85ee0cb3de638b854020b"),
            ("files/manual/aihub-plugin-market/packages/1c13d7180da9717bb5b8b35fdb40261290bacd7d/questforge.tar.gz",
             Some(30409952), "fe1c28e6d6d62fd00dd60f29344d5fadec2707e4a562737fa27dc8b46f12946a")
        ] {
            let start = Instant::now();
            let bytes = segmented(&format!("https://dl.csmy.fun/{path}"), size, |_, _| {}).await.unwrap();
            eprintln!("{} bytes in {:?}", bytes.len(), start.elapsed());
            assert_eq!(hex::encode(Sha256::digest(&bytes)), sha);
        }
    }
}
#[test]
fn splits_only_slow_transfers_with_enough_left() {
    let mb = 1024 * 1024;
    assert!(!should_split(Duration::from_secs(1), mb, 20 * mb));
    assert!(!should_split(Duration::from_secs(2), 4 * mb, 20 * mb));
    assert!(!should_split(Duration::from_secs(2), 2 * mb, 9 * mb));
    assert!(should_split(Duration::from_secs(2), 2 * mb, 20 * mb));
}
