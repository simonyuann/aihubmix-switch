//! Stage large Responses bodies at a gateway that advertised support. Staging cannot run a model.
use super::http_client::{platform_client_for_route, route_for_url, OutboundRoute};
use futures::{stream, StreamExt, TryStreamExt};
use http::{header::AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const BLOCK: usize = 1 << 20;
const TAIL: usize = 16 << 10;
const BATCH_LIMIT: usize = 8 * BLOCK;
pub(super) const TICKET_TYPE: &str = "application/vnd.aihub.upload-ticket";
const CAPABILITY: &str = "x-aihub-responses-upload";
const CONTENT_BLOCKS: &str = "x-aihub-responses-content-blocks";
#[derive(Clone, Copy)]
struct Support {
    seen: Instant,
    content_blocks: bool,
}
// Only the canonical and legacy ports of the owned service can reach this code.
static SUPPORT: Mutex<[Option<Support>; 2]> = Mutex::new([None, None]);

fn origin_slot(url: &str) -> Option<usize> {
    if !crate::product_policy::own_url(url) {
        return None;
    }
    Some(usize::from(
        url::Url::parse(url).ok()?.port() == Some(23457),
    ))
}

pub(crate) fn observe(url: &str, headers: &HeaderMap) {
    if let Some(index) = origin_slot(url) {
        if let Ok(mut seen) = SUPPORT.lock() {
            seen[index] = headers
                .get(CAPABILITY)
                .filter(|v| v.as_bytes() == b"1")
                .map(|_| Support {
                    seen: Instant::now(),
                    content_blocks: headers.get(CONTENT_BLOCKS).is_some_and(|v| v == "1"),
                });
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    Fixed,
    Content,
}

pub(super) fn layout(url: &str, len: usize) -> Option<Layout> {
    if !(2 * BLOCK..=256 * BLOCK).contains(&len) {
        return None;
    }
    let index = origin_slot(url)?;
    if !url::Url::parse(url).is_ok_and(|u| u.path() == "/v1/responses" && u.query().is_none()) {
        return None;
    }
    let support = SUPPORT.lock().ok()?[index]?;
    supported_layout(len, support)
}

fn supported_layout(len: usize, support: Support) -> Option<Layout> {
    if support.seen.elapsed() >= Duration::from_secs(600) {
        return None;
    }
    if support.content_blocks && len <= 64 * BLOCK {
        Some(Layout::Content)
    } else {
        (len >= 8 * BLOCK).then_some(Layout::Fixed)
    }
}

// Only owned gateways use this pool. Loopback labs pass their own client to stage().
pub(super) fn client_for(url: &str) -> Option<Client> {
    static POOL: Mutex<Option<(OutboundRoute, Client)>> = Mutex::new(None);
    if !crate::product_policy::own_url(url) {
        return None;
    }
    let route = route_for_url(url);
    let mut pool = POOL.lock().ok()?;
    cached_client(&mut pool, route, |route| {
        let client = platform_client_for_route(route, Duration::from_secs(30)).ok()?;
        log::debug!("[Codex] 上传连接池已创建，出口为{}", route.label_zh());
        Some(client)
    })
}

// System proxy settings are resolved at client creation. Its generation is part of the key.
fn cached_client<C: Clone>(
    pool: &mut Option<(OutboundRoute, C)>,
    route: OutboundRoute,
    build: impl FnOnce(&OutboundRoute) -> Option<C>,
) -> Option<C> {
    if let Some((existing, client)) = pool.as_ref() {
        if existing == &route {
            return Some(client.clone());
        }
    }
    let client = build(&route)?;
    *pool = Some((route, client.clone()));
    Some(client)
}

struct UploadBytes(Arc<Vec<u8>>);
impl AsRef<[u8]> for UploadBytes {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

#[derive(Serialize)]
struct Manifest {
    fine_tail: bool,
    size: usize,
    hash: String,
    blocks: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lengths: Vec<usize>,
}

// Gear's high bits depend only on recent bytes. After an insertion the next
// content boundary can realign with the previous turn. SHA-256 verifies data.
const GEAR: [u64; 256] = {
    let mut table = [0; 256];
    let mut i = 0;
    while i < 256 {
        let mut x = (i as u64 + 1).wrapping_mul(0x9e3779b97f4a7c15);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        table[i] = x ^ (x >> 31);
        i += 1;
    }
    table
};

fn content_lengths(body: &[u8]) -> Vec<usize> {
    let mut lengths = Vec::new();
    let mut start = 0;
    while start < body.len() {
        // Keep the start and the growing tail fine-grained. Larger interior
        // blocks bound the manifest and the gateway's cache entry count.
        let (min, bits, max) = match start {
            0 => (TAIL, 15, BLOCK / 8),
            n if n < 8 * BLOCK => (2 * TAIL, 16, BLOCK / 4),
            _ => (8 * TAIL, 18, BLOCK),
        };
        let end = (start + max).min(body.len());
        let mut hash = 0u64;
        let mut boundary = None;
        for pos in start + min - 64..end {
            hash = (hash << 1).wrapping_add(GEAR[body[pos] as usize]);
            if pos + 1 >= start + min && hash >> (64 - bits) == 0 {
                boundary = Some(pos + 1);
                break;
            }
        }
        if boundary.is_none() && end == body.len() {
            lengths.extend(body[start..].chunks(TAIL).map(|chunk| chunk.len()));
            break;
        }
        let next = boundary.unwrap_or(end);
        lengths.push(next - start);
        start = next;
        if lengths.len() > 300 {
            return Vec::new();
        }
    }
    // A pathological input can exceed the 24 KiB manifest budget. V1 is
    // always supported by a gateway advertising content blocks.
    if lengths.len() > 300 {
        Vec::new()
    } else {
        lengths
    }
}

fn make_manifest(body: &[u8], layout: Layout) -> (Manifest, Vec<std::ops::Range<usize>>) {
    let lengths = if layout == Layout::Content {
        content_lengths(body)
    } else {
        Vec::new()
    };
    let fine_tail = lengths.is_empty() && body.len() <= 64 * BLOCK;
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < body.len() {
        let step = if !lengths.is_empty() {
            lengths[ranges.len()]
        } else if fine_tail && body.len() - start < BLOCK {
            TAIL
        } else {
            BLOCK
        };
        let end = (start + step).min(body.len());
        ranges.push(start..end);
        start = end;
    }
    let manifest = Manifest {
        fine_tail,
        size: body.len(),
        hash: hex::encode(Sha256::digest(body)),
        blocks: ranges
            .iter()
            .map(|r| hex::encode(Sha256::digest(&body[r.clone()])))
            .collect(),
        lengths,
    };
    (manifest, ranges)
}
#[derive(Deserialize)]
struct Plan {
    version: u8,
    ticket: String,
    missing: Vec<usize>,
    #[serde(default)]
    whole: bool,
}

// Do not add plan and PUT round trips when compression is already cheap.
fn skip_staging(prepared: Option<&bytes::Bytes>) -> bool {
    prepared.is_some_and(|b| b.len() < 256 * 1024)
}

pub(super) async fn try_stage(
    url: &str,
    auth: &HeaderValue,
    body: Arc<Vec<u8>>,
    layout: Layout,
    prepared: Option<bytes::Bytes>,
) -> Option<String> {
    if skip_staging(prepared.as_ref()) {
        return None;
    }
    let client = client_for(url)?;
    let target = url::Url::parse(url).ok()?;
    let budget = if body.len() < 8 * BLOCK { 30 } else { 240 };
    tokio::time::timeout(
        Duration::from_secs(budget),
        stage(&client, &target, auth, body, layout, prepared),
    )
    .await
    .ok()
    .flatten()
}

async fn stage(
    client: &Client,
    url: &url::Url,
    auth: &HeaderValue,
    body: Arc<Vec<u8>>,
    layout: Layout,
    prepared: Option<bytes::Bytes>,
) -> Option<String> {
    let started = Instant::now();
    let input = body.clone();
    let (manifest, ranges) = tokio::task::spawn_blocking(move || make_manifest(&input, layout))
        .await
        .ok()?;
    let endpoint = url.join("/v1/sub2api/upload").ok()?;
    let mut plan = plan_upload(client, &endpoint, auth, &manifest).await?;
    let whole = plan.whole
        && manifest.size <= 64 * BLOCK
        && plan.missing.len() >= 4
        && plan.missing.len() == manifest.blocks.len();
    let missing_bytes: usize = plan.missing.iter().map(|&i| ranges[i].len()).sum();
    let batch = plan.version == 2 && plan.missing.len() > 1 && missing_bytes <= BATCH_LIMIT;
    log::debug!(
        "[Codex] upload v{} plan_ms={} original_bytes={} missing_bytes={} blocks={}/{}",
        plan.version,
        started.elapsed().as_millis(),
        body.len(),
        missing_bytes,
        plan.missing.len(),
        ranges.len()
    );
    if whole || batch {
        let data = if whole {
            body.clone()
        } else {
            let mut packed = Vec::with_capacity(missing_bytes);
            for &i in &plan.missing {
                packed.extend_from_slice(&body[ranges[i].clone()]);
            }
            Arc::new(packed)
        };
        let compressed = if let Some(compressed) = prepared.filter(|_| whole) {
            compressed
        } else {
            let input = data.clone();
            tokio::task::spawn_blocking(move || zstd::bulk::compress(input.as_slice(), 3))
                .await
                .ok()?
                .ok()?
                .into()
        };
        let action = if whole { "all" } else { "missing" };
        let target = format!("{endpoint}/{}/{action}", plan.ticket);
        let request = client
            .put(target)
            .header(AUTHORIZATION, auth.clone())
            .timeout(Duration::from_secs(120));
        let request = if compressed.len() < data.len() {
            request.header("content-encoding", "zstd").body(compressed)
        } else {
            request.body(bytes::Bytes::from_owner(UploadBytes(data)))
        };
        match request.send().await {
            Ok(r) if r.status() == StatusCode::NO_CONTENT => return Some(plan.ticket),
            Ok(r) if matches!(r.status().as_u16(), 401 | 403 | 413 | 429 | 507) => return None,
            _ => {
                plan = plan_upload(client, &endpoint, auth, &manifest).await?;
            }
        }
    }
    let missing_count = plan.missing.len();
    let ticket = &plan.ticket;
    let prefix = format!("{endpoint}/{ticket}");
    stream::iter(plan.missing)
        .map(|index| {
            let body = body.clone();
            let range = ranges[index].clone();
            let target = format!("{prefix}/{index}");
            async move {
                let (data, encoded) = tokio::task::spawn_blocking(move || {
                    let slice = &body[range];
                    match zstd::bulk::compress(slice, 3) {
                        Ok(v) if v.len() < slice.len() => (bytes::Bytes::from(v), true),
                        _ => (bytes::Bytes::copy_from_slice(slice), false),
                    }
                })
                .await
                .map_err(|_| ())?;
                for attempt in 0..3 {
                    let mut request = client
                        .put(&target)
                        .header(AUTHORIZATION, auth.clone())
                        .timeout(Duration::from_secs(30))
                        .body(data.clone());
                    if encoded {
                        request = request.header("content-encoding", "zstd");
                    }
                    match request.send().await {
                        Ok(res) if res.status() == StatusCode::NO_CONTENT => {
                            return Ok::<(), ()>(())
                        }
                        // As with whole uploads, fall back immediately on capacity or rate limits.
                        Ok(res) if !retryable_block_status(res.status()) => return Err(()),
                        _ if attempt < 2 => {
                            tokio::time::sleep(Duration::from_millis(200 << attempt)).await
                        }
                        _ => return Err(()),
                    }
                }
                Err(())
            }
        })
        .buffer_unordered(3)
        .try_collect::<Vec<()>>()
        .await
        .ok()?;
    log::debug!(
        "[Codex] upload blocks requested={missing_count}, total={}, original_bytes={}",
        manifest.blocks.len(),
        manifest.size
    );
    Some(plan.ticket)
}

fn retryable_block_status(status: StatusCode) -> bool {
    status == StatusCode::REQUEST_TIMEOUT
        || (status.is_server_error() && status != StatusCode::INSUFFICIENT_STORAGE)
}

async fn plan_upload(
    client: &Client,
    endpoint: &url::Url,
    auth: &HeaderValue,
    manifest: &Manifest,
) -> Option<Plan> {
    let mut response = client
        .post(endpoint.clone())
        .header(AUTHORIZATION, auth.clone())
        .timeout(Duration::from_secs(8))
        .json(manifest)
        .send()
        .await
        .ok()?;
    if response.status() != StatusCode::OK {
        return None;
    }
    let mut raw = Vec::new();
    while let Some(bytes) = response.chunk().await.ok()? {
        if raw.len() + bytes.len() > 4096 {
            return None;
        }
        raw.extend_from_slice(&bytes);
    }
    let plan: Plan = serde_json::from_slice(&raw).ok()?;
    if plan.version != (if manifest.lengths.is_empty() { 1 } else { 2 })
        || plan.ticket.len() != 48
        || !plan.ticket.bytes().all(|c| c.is_ascii_hexdigit())
        || plan.missing.len() > manifest.blocks.len()
        || plan.missing.iter().any(|i| *i >= manifest.blocks.len())
        || plan.missing.windows(2).any(|w| w[0] >= w[1])
    {
        return None;
    }
    Some(plan)
}

#[cfg(test)]
#[path = "responses_upload_zstd_tests.rs"]
mod zstd_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_client_reuses_only_the_current_route() {
        use OutboundRoute::{Direct, Explicit, System};

        // Use a build sequence as the client identity, without touching global proxy settings.
        let mut pool = None;
        let mut builds = 0;
        let mut get = |route| {
            cached_client(&mut pool, route, |_| {
                builds += 1;
                Some(builds)
            })
        };
        assert_eq!(get(Direct), Some(1));
        assert_eq!(get(Direct), Some(1));
        assert_eq!(get(System(1)), Some(2));
        assert_eq!(get(System(1)), Some(2));
        assert_eq!(get(System(2)), Some(3));
        assert_eq!(get(Direct), Some(4));
        assert_eq!(get(Explicit("http://proxy.test:8080".into())), Some(5));
        assert_eq!(get(Explicit("http://proxy.test:8080".into())), Some(5));
        assert_eq!(get(Explicit("http://proxy.test:8081".into())), Some(6));
        assert_eq!(get(System(2)), Some(7));
    }

    #[test]
    fn upload_client_never_falls_back_to_a_different_route_on_build_failure() {
        let mut pool = Some((OutboundRoute::Direct, 1));
        let route = OutboundRoute::Explicit("http://proxy.test:8080".into());
        assert_eq!(cached_client(&mut pool, route.clone(), |_| None), None);
        assert_eq!(cached_client(&mut pool, route, |_| Some(2)), Some(2));
    }

    #[test]
    fn service_origin_upload_support_separates_the_two_owned_ports() {
        assert_eq!(origin_slot("https://csmy.fun/v1/responses"), Some(0));
        assert_eq!(origin_slot("https://csmy.fun:443/v1/responses"), Some(0));
        assert_eq!(origin_slot("https://csmy.fun:23457/v1/responses"), Some(1));
        assert_eq!(origin_slot("https://csmy.fun:8443/v1/responses"), None);
        assert_eq!(origin_slot("https://CSMY.fun:23457/v1/responses"), None);
    }

    #[test]
    fn upload_client_excludes_third_party_and_lab_urls() {
        for url in [
            "https://example.org/v1/responses",
            "https://csmy.fun.example.org/v1/responses",
            "https://csmy.fun:8443/v1/responses",
            "http://127.0.0.1:8090/v1/responses",
            "http://[::1]:8090/v1/responses",
            "http://localhost:8090/v1/responses",
        ] {
            assert!(client_for(url).is_none());
        }
    }

    fn synthetic_body(size: usize) -> Vec<u8> {
        let mut body = br#"{"input":""#.to_vec();
        let mut state = 123456789u64;
        let alphabet = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz+/";
        while body.len() < size - 2 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            body.push(alphabet[(state & 63) as usize]);
        }
        body.extend_from_slice(b"\"}");
        body
    }

    #[test]
    fn content_blocks_realign_and_fit_gateway_limits() {
        let mut body = synthetic_body(12 * BLOCK);
        let (initial, _) = make_manifest(&body, Layout::Content);
        body.insert(11, b'a');
        let (next, ranges) = make_manifest(&body, Layout::Content);
        let missing: usize = next
            .blocks
            .iter()
            .zip(&ranges)
            .filter(|(id, _)| !initial.blocks.contains(id))
            .map(|(_, range)| range.len())
            .sum();
        assert!(missing < BLOCK, "lost alignment: {missing} bytes");
        assert_eq!(ranges.iter().map(|r| r.len()).sum::<usize>(), body.len());
        assert_eq!(ranges.len(), next.lengths.len());
        assert!(serde_json::to_vec(&next).unwrap().len() <= 24 << 10);
        for size in [2 * BLOCK, 8 * BLOCK - 1, 8 * BLOCK, 64 * BLOCK] {
            let lengths = content_lengths(&vec![b'x'; size]);
            assert_eq!(lengths.iter().sum::<usize>(), size);
            assert!(lengths.len() <= 300);
            assert!(lengths.iter().all(|&n| n > 0 && n <= BLOCK));
        }
    }

    // Run against TestResponsesUploadLab with AIHUB_RESPONSES_UPLOAD_V2=1.
    #[tokio::test]
    #[ignore]
    async fn responses_upload_content_lab() {
        let port: u16 = std::env::var("AIHUB_UPLOAD_LAB_PORT")
            .unwrap()
            .parse()
            .unwrap();
        let url = url::Url::parse(&format!("http://127.0.0.1:{port}/v1/responses")).unwrap();
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap();
        for (size, auth) in [
            (3, "Bearer alpha"),
            (12, "Bearer beta"),
            (9, "Bearer fault"),
        ] {
            let auth = HeaderValue::from_static(auth);
            let mut body = synthetic_body(size * BLOCK);
            for mode in ["cold", "prefix", "append", "repeat"] {
                match mode {
                    "prefix" => body.insert(11, b'a'),
                    "append" => body.insert(body.len() - 2, b'b'),
                    _ => {}
                }
                let expected = hex::encode(Sha256::digest(&body));
                let compressed = bytes::Bytes::from(zstd::bulk::compress(&body, 3).unwrap());
                let ticket = stage(
                    &client,
                    &url,
                    &auth,
                    Arc::new(body.clone()),
                    Layout::Content,
                    (size < 8).then(|| compressed.clone()),
                )
                .await
                .unwrap();
                let response = client
                    .post(url.clone())
                    .header(AUTHORIZATION, auth.clone())
                    .header("content-type", TICKET_TYPE)
                    .body(ticket)
                    .send()
                    .await
                    .unwrap();
                assert_eq!(response.status(), 200);
                assert_eq!(response.headers()["x-lab-sha256"], expected.as_str());
                let wire = response.headers()["x-lab-upload-bytes"]
                    .to_str()
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                assert!(response.text().await.unwrap().contains("\"delta\":\"ok\""));
                println!(
                    "size={size}MiB mode={mode} zstd={} wire={wire}",
                    compressed.len()
                );
                if mode != "cold" {
                    assert!(wire < compressed.len() / 4);
                }
            }
        }
    }

    #[test]
    fn acceleration_requires_advertised_owned_origin() {
        let eligible = |url: &str, len| layout(url, len).is_some();
        let url = "https://csmy.fun:23457/v1/responses";
        let mut headers = HeaderMap::new();
        observe(url, &headers);
        assert!(!eligible(url, 8 * BLOCK));
        headers.insert(CAPABILITY, HeaderValue::from_static("1"));
        observe(url, &headers);
        assert!(eligible(url, 8 * BLOCK));
        assert!(!eligible(url, 8 * BLOCK - 1));
        assert!(!eligible(
            "https://csmy.fun:23457/v1/responses/compact",
            8 * BLOCK
        ));
        assert!(!eligible("https://example.org/v1/responses", 8 * BLOCK));
        headers.insert(CONTENT_BLOCKS, HeaderValue::from_static("1"));
        observe(url, &headers);
        assert_eq!(layout(url, 2 * BLOCK - 1), None);
        assert_eq!(layout(url, 2 * BLOCK), Some(Layout::Content));
        assert_eq!(layout(url, 64 * BLOCK), Some(Layout::Content));
        assert_eq!(layout(url, 64 * BLOCK + 1), Some(Layout::Fixed));
        assert_eq!(layout(url, 256 * BLOCK + 1), None);
        observe(url, &HeaderMap::new());
    }

    #[tokio::test]
    #[ignore]
    async fn responses_upload_wan_comparison() {
        let port = std::env::var("AIHUB_UPLOAD_LAB_PORT")
            .unwrap()
            .parse::<u16>()
            .unwrap();
        let url = url::Url::parse(&format!("http://127.0.0.1:{port}/v1/responses")).unwrap();
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(Duration::from_secs(210))
            .build()
            .unwrap();
        let mut base = br#"{"model":"lab","input":"#.to_vec();
        base.push(b'"');
        let mut state = 123456789u64;
        let alphabet = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz+/";
        for _ in 0..50_000_000 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            base.push(alphabet[(state & 63) as usize]);
        }
        for (i, mode) in [
            "small",
            "cold",
            "baseline",
            "warm",
            "warm",
            "baseline",
            "baseline",
            "warm",
            "fault_full",
            "fault_blocks",
        ]
        .iter()
        .enumerate()
        {
            let mut body = if *mode == "small" {
                base[..1000].to_vec()
            } else if mode.starts_with("fault") {
                base[..9_000_000].to_vec()
            } else {
                base.clone()
            };
            let pair = match i {
                2 | 3 => 1,
                4 | 5 => 2,
                6 | 7 => 3,
                8 | 9 => 4,
                _ => 0,
            };
            body.extend_from_slice(format!(" {pair}\"}}").as_bytes());
            let expected = hex::encode(Sha256::digest(&body));
            let auth = if mode.starts_with("fault") {
                "Bearer fault"
            } else {
                "Bearer alpha"
            };
            let auth = HeaderValue::from_static(auth);
            let begin = Instant::now();
            let mut post = client.post(url.clone()).header(AUTHORIZATION, auth.clone());
            let mut wire = body.len();
            if matches!(*mode, "cold" | "warm" | "fault_blocks") {
                let ticket = stage(&client, &url, &auth, Arc::new(body), Layout::Fixed, None)
                    .await
                    .expect("staging failed");
                post = post.header("content-type", TICKET_TYPE).body(ticket);
            } else if *mode == "small" {
                post = post.header("content-type", "application/json").body(body);
            } else {
                let zipped = zstd::bulk::compress(&body, 3).unwrap();
                wire = zipped.len();
                post = post
                    .header("content-type", "application/json")
                    .header("content-encoding", "zstd")
                    .header("X-Lab-Trial", pair.to_string())
                    .body(zipped);
            }
            let mut res = post.send().await.unwrap();
            if *mode == "fault_full" {
                assert_eq!(res.status(), 408);
                println!("WAN mode={mode} pair={pair} status=408");
                continue;
            }
            assert_eq!(res.status(), 200);
            assert_eq!(res.headers()["X-Lab-Sha256"], expected.as_str());
            let seen = res
                .headers()
                .get("x-lab-upload-bytes")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("unavailable")
                .to_owned();
            let head = begin.elapsed().as_millis();
            let mut received = String::new();
            while !received.contains("\"delta\":\"ok\"") {
                let bytes = res
                    .chunk()
                    .await
                    .unwrap()
                    .expect("stream ended before text");
                received.push_str(std::str::from_utf8(&bytes).unwrap());
            }
            println!("WAN mode={mode} pair={pair} status=200 headers_ms={head} first_text_ms={} server_body_bytes={seen} full_body_or_zstd_bytes={wire}",begin.elapsed().as_millis());
        }
    }
}
