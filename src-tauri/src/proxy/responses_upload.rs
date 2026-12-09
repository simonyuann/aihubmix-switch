//! Stage large Responses bodies at a gateway that advertised support. Staging cannot run a model.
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
pub(super) const TICKET_TYPE: &str = "application/vnd.aihub.upload-ticket";
const CAPABILITY: &str = "x-aihub-responses-upload";
// Only the canonical and legacy ports of the owned service can reach this code.
static SUPPORT: Mutex<[Option<Instant>; 2]> = Mutex::new([None, None]);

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
                .map(|_| Instant::now());
        }
    }
}

pub(super) fn eligible(url: &str, len: usize) -> bool {
    if !(8 * BLOCK..=256 * BLOCK).contains(&len) {
        return false;
    }
    let Some(index) = origin_slot(url) else {
        return false;
    };
    if !url::Url::parse(url).is_ok_and(|u| u.path() == "/v1/responses" && u.query().is_none()) {
        return false;
    }
    SUPPORT
        .lock()
        .is_ok_and(|s| s[index].is_some_and(|t| t.elapsed() < Duration::from_secs(600)))
}

// Keep warm staging connections across turns. Rebuild when the configured proxy changes.
pub(super) fn client_for(url: &str) -> Option<Client> {
    static POOL: Mutex<Option<(Option<String>, Client)>> = Mutex::new(None);
    let proxy = super::http_client::proxy_url_for(url);
    let mut pool = POOL.lock().ok()?;
    if let Some((existing, client)) = pool.as_ref() {
        if existing == &proxy {
            return Some(client.clone());
        }
    }
    let client =
        super::http_client::platform_client(proxy.as_deref(), Duration::from_secs(30)).ok()?;
    *pool = Some((proxy, client.clone()));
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
}
#[derive(Deserialize)]
struct Plan {
    version: u8,
    ticket: String,
    missing: Vec<usize>,
    #[serde(default)]
    whole: bool,
}

pub(super) async fn stage(
    client: &Client,
    url: &url::Url,
    auth: &HeaderValue,
    body: Arc<Vec<u8>>,
) -> Option<String> {
    let input = body.clone();
    let manifest = tokio::task::spawn_blocking(move || {
        let whole_end = input.len() / BLOCK * BLOCK;
        let fine_tail = input.len() <= 64 * BLOCK;
        let tail_step = if fine_tail { 16 * 1024 } else { BLOCK };
        Manifest {
            fine_tail,
            size: input.len(),
            hash: hex::encode(Sha256::digest(input.as_slice())),
            blocks: input[..whole_end]
                .chunks(BLOCK)
                .chain(input[whole_end..].chunks(tail_step))
                .map(|b| hex::encode(Sha256::digest(b)))
                .collect(),
        }
    })
    .await
    .ok()?;
    let endpoint = url.join("/v1/sub2api/upload").ok()?;
    let mut plan = plan_upload(client, &endpoint, auth, &manifest).await?;
    if plan.whole
        && manifest.size <= 64 * BLOCK
        && plan.missing.len() >= 4
        && plan.missing.len() == manifest.blocks.len()
    {
        let input = body.clone();
        let compressed =
            tokio::task::spawn_blocking(move || zstd::bulk::compress(input.as_slice(), 3))
                .await
                .ok()?
                .ok()?;
        let target = format!("{endpoint}/{}/all", plan.ticket);
        let request = client
            .put(target)
            .header(AUTHORIZATION, auth.clone())
            .timeout(Duration::from_secs(120));
        let request = if compressed.len() < body.len() {
            request.header("content-encoding", "zstd").body(compressed)
        } else {
            request.body(bytes::Bytes::from_owner(UploadBytes(body.clone())))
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
    let tail_step = if manifest.fine_tail { 16 * 1024 } else { BLOCK };
    stream::iter(plan.missing)
        .map(|index| {
            let body = body.clone();
            let target = format!("{prefix}/{index}");
            async move {
                let (data, encoded) = tokio::task::spawn_blocking(move || {
                    let full = body.len() / BLOCK;
                    let (start, step) = if index < full {
                        (index * BLOCK, BLOCK)
                    } else {
                        (full * BLOCK + (index - full) * tail_step, tail_step)
                    };
                    let slice = &body[start..body.len().min(start + step)];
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
                        Ok(res)
                            if !(res.status().is_server_error()
                                || matches!(res.status().as_u16(), 408 | 429)) =>
                        {
                            return Err(())
                        }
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
    if plan.version != 1
        || plan.ticket.len() != 48
        || !plan.ticket.bytes().all(|c| c.is_ascii_hexdigit())
        || plan.missing.len() > manifest.blocks.len()
        || plan.missing.iter().any(|i| *i >= manifest.blocks.len())
    {
        return None;
    }
    Some(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn acceleration_requires_advertised_owned_origin() {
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
                let ticket = stage(&client, &url, &auth, Arc::new(body))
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
