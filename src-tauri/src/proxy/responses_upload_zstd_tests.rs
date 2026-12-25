//! Local V2 gateway for measuring request bodies, including the manifest and final ticket.
use super::*;
use axum::{
    extract::{DefaultBodyLimit, State},
    http::{Method, Uri},
    response::{IntoResponse, Response},
    Json, Router,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use bytes::Bytes;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
};

const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

#[derive(Default, Deserialize)]
struct V2Manifest {
    blocks: Vec<String>,
    lengths: Vec<usize>,
}

#[derive(Default)]
struct Meter {
    manifest: usize,
    put: usize,
    post: usize,
    actions: Vec<String>,
}

impl Meter {
    fn total(&self) -> usize {
        self.manifest + self.put + self.post
    }
}

#[derive(Default)]
struct Gateway {
    cache: HashMap<String, Bytes>,
    plan: V2Manifest,
    missing: Vec<usize>,
    meter: Meter,
}

type Lab = Arc<Mutex<Gateway>>;

async fn receive(
    State(lab): State<Lab>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    wire: Bytes,
) -> Response {
    let mut guard = lab.lock().unwrap();
    let Gateway {
        cache,
        plan,
        missing,
        meter,
    } = &mut *guard;
    let path = uri.path();
    if path == "/v1/sub2api/upload" {
        assert_eq!(method, Method::POST);
        meter.manifest += wire.len();
        *plan = serde_json::from_slice(&wire).unwrap();
        let mut seen = HashSet::new();
        *missing = plan
            .blocks
            .iter()
            .enumerate()
            .filter_map(|(i, id)| (!cache.contains_key(id) && seen.insert(id)).then_some(i))
            .collect();
        return Json(json!({"version":2,"whole":true,"ticket":TOKEN,"missing":missing}))
            .into_response();
    }

    let received = wire.len();
    let decoded = match headers.get("content-encoding") {
        Some(enc) => {
            assert_eq!(enc, "zstd");
            Bytes::from(zstd::bulk::decompress(&wire, 8 * BLOCK).unwrap())
        }
        None => wire,
    };
    if method == Method::PUT {
        let action = path
            .strip_prefix(&format!("/v1/sub2api/upload/{TOKEN}/"))
            .unwrap();
        meter.put += received;
        meter.actions.push(action.to_owned());
        let indices: Vec<usize> = match action {
            "all" => (0..plan.blocks.len()).collect(),
            "missing" => missing.clone(),
            index => vec![index.parse().unwrap()],
        };
        let mut start = 0;
        for index in indices {
            let end = start + plan.lengths[index];
            let block = decoded.slice(start..end);
            let id = hex::encode(Sha256::digest(&block));
            assert_eq!(id, plan.blocks[index]);
            cache.insert(id, block);
            start = end;
        }
        assert_eq!(start, decoded.len());
        return StatusCode::NO_CONTENT.into_response();
    }

    assert_eq!(path, "/v1/responses");
    assert_eq!(method, Method::POST);
    meter.post += received;
    let mut digest = Sha256::new();
    if headers["content-type"] == TICKET_TYPE {
        assert!(!headers.contains_key("content-encoding"));
        assert_eq!(&decoded[..], TOKEN.as_bytes());
        for id in &plan.blocks {
            digest.update(&cache[id]);
        }
    } else {
        digest.update(decoded);
    }
    hex::encode(digest.finalize()).into_response()
}

fn noise_png(mut seed: u64) -> String {
    // Leave some margin above the 2 MiB threshold after encoding two images.
    let mut pixels = vec![0; 512 * 544 * 3];
    for byte in &mut pixels {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *byte = seed as u8;
    }
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 512, 544);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(&pixels)
            .unwrap();
    }
    format!("data:image/png;base64,{}", STANDARD.encode(png))
}

async fn measure(
    client: &Client,
    url: &url::Url,
    lab: &Lab,
    case: &str,
    body: &serde_json::Value,
    content_blocks: bool,
) -> Meter {
    let raw = Arc::new(serde_json::to_vec(body).unwrap());
    assert!((2 * BLOCK..8 * BLOCK).contains(&raw.len()));
    let zstd = Bytes::from(
        crate::proxy::forwarder::codex_zstd(raw.clone())
            .await
            .unwrap(),
    );
    assert!(zstd.len() < raw.len());
    let layout = supported_layout(
        raw.len(),
        Support {
            seen: Instant::now(),
            content_blocks,
        },
    );
    let auth = HeaderValue::from_static("Bearer local-fixture");
    let post = client.post(url.clone()).header(AUTHORIZATION, auth.clone());
    let (reason, post) = match layout {
        Some(layout) if !skip_staging(Some(&zstd)) => {
            let ticket = stage(client, url, &auth, raw.clone(), layout, Some(zstd.clone()))
                .await
                .unwrap();
            (
                "v2 staged",
                post.header("content-type", TICKET_TYPE).body(ticket),
            )
        }
        other => {
            let reason = if other.is_none() {
                "v1 skip raw<8MiB"
            } else {
                "v2 skip zstd<256KiB"
            };
            (
                reason,
                post.header("content-type", "application/json")
                    .header("content-encoding", "zstd")
                    .body(zstd.clone()),
            )
        }
    };
    let digest = post
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .text()
        .await
        .unwrap();
    assert_eq!(digest, hex::encode(Sha256::digest(raw.as_slice())));
    let mut gateway = lab.lock().unwrap();
    let meter = std::mem::take(&mut gateway.meter);
    let blocks = std::mem::take(&mut gateway.plan).blocks.len();
    let missing = std::mem::take(&mut gateway.missing).len();
    println!(
        "{case} [{reason}] raw={} zstd={} upload_bytes={} saved_vs_raw={:.2}% saved_vs_zstd={:.2}% manifest={} put={} responses_post={} blocks={blocks} missing={missing} puts={} actions={:?}",
        raw.len(), zstd.len(), meter.total(),
        100.0 * (1.0 - meter.total() as f64 / raw.len() as f64),
        100.0 * (1.0 - meter.total() as f64 / zstd.len() as f64),
        meter.manifest, meter.put, meter.post, meter.actions.len(), meter.actions
    );
    if blocks == 0 {
        assert_eq!(meter.total(), zstd.len());
    } else {
        assert_eq!(meter.post, TOKEN.len());
    }
    meter
}

async fn loopback_server(router: Router) -> (Client, url::Url, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = url::Url::parse(&format!(
        "http://{}/v1/responses",
        listener.local_addr().unwrap()
    ))
    .unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .timeout(Duration::from_secs(5))
        .build()
        .unwrap();
    (client, url, server)
}

#[tokio::test]
async fn single_block_507_and_429_stop_but_408_retries_only_the_put() {
    let body = Arc::new(vec![b'x'; 2 * BLOCK]);
    let auth = HeaderValue::from_static("Bearer local-fixture");
    for status in [
        StatusCode::INSUFFICIENT_STORAGE,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::REQUEST_TIMEOUT,
    ] {
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = requests.clone();
        let router = Router::new().fallback(move |method: Method, uri: Uri, _: Bytes| {
            let mut log = log.lock().unwrap();
            log.push(format!("{method} {}", uri.path()));
            let attempt = log.len();
            async move {
                match attempt {
                    1 => Json(json!({"version":1,"ticket":TOKEN,"missing":[0]})).into_response(),
                    2 => status.into_response(),
                    _ => StatusCode::NO_CONTENT.into_response(),
                }
            }
        });
        let (client, url, server) = loopback_server(router).await;
        let ticket = stage(&client, &url, &auth, body.clone(), Layout::Fixed, None).await;
        server.abort();
        let put = format!("PUT /v1/sub2api/upload/{TOKEN}/0");
        let mut expected = vec!["POST /v1/sub2api/upload".to_owned(), put.clone()];
        if status == StatusCode::REQUEST_TIMEOUT {
            expected.push(put);
            assert_eq!(ticket.as_deref(), Some(TOKEN));
        } else {
            assert!(ticket.is_none());
        }
        assert_eq!(*requests.lock().unwrap(), expected, "status={status}");
    }
}

#[tokio::test]
async fn codex_zstd_upload_offline() {
    let lab = Lab::default();
    let router = Router::new()
        .fallback(receive)
        .layer(DefaultBodyLimit::max(8 * BLOCK))
        .with_state(lab.clone());
    let (client, url, server) = loopback_server(router).await;
    println!("upload_bytes = manifest + put + responses_post（票据或完整正文），不含 HTTP 头和 TLS 开销。");
    println!("样本为合成代码和两张高熵 PNG。2 MiB <= raw < 8 MiB 且压缩有效时，暂存要求 V2 和 zstd >= 256 KiB。");
    let mut code = String::with_capacity(3 * BLOCK);
    for i in 0..24_000 {
        writeln!(code, "pub fn prices_{i}(rows: &[Row]) -> Vec<u64> {{ rows.iter().filter(|r| r.id == {i}).map(|r| r.price).collect() }}").unwrap();
    }
    let text = json!({"model":"codex-lab","stream":true,"input":[
        {"role":"user","content":[{"type":"input_text","text":code}]}
    ]});
    let plain = measure(&client, &url, &lab, "long-text", &text, true).await;
    assert_eq!(plain.manifest, 0);
    assert!(plain.post < 256 * 1024);

    let mut images = json!({"model":"codex-lab","stream":true,"input":[{"role":"user","content":[
        {"type":"input_text","text":"Review pair A"},
        {"type":"input_image","image_url":noise_png(12345)},
        {"type":"input_image","image_url":noise_png(67890)},
        {"type":"input_text","text":"Describe change 1"}
    ]}]});
    let baseline = measure(&client, &url, &lab, "images-v1", &images, false).await;
    assert_eq!(baseline.manifest, 0);
    let cold = measure(&client, &url, &lab, "images-cold", &images, true).await;
    assert_eq!(cold.actions, ["all"]);
    assert_eq!(cold.put, baseline.post);
    assert_eq!(cold.total(), baseline.total() + cold.manifest + TOKEN.len());
    assert!(cold.manifest > 0);

    images["input"][0]["content"][0]["text"] = json!("Review pair B");
    images["input"][0]["content"][3]["text"] = json!("Describe change 2");
    let edited = measure(&client, &url, &lab, "images-edited", &images, true).await;
    assert_eq!(edited.actions, ["missing"]);
    assert!(edited.total() < baseline.total() / 2);
    images["input"][0]["content"][0]["text"] = json!("Review pair C");
    let single = measure(&client, &url, &lab, "images-prefix", &images, true).await;
    assert_eq!(single.actions, ["0"]);
    assert!(single.total() < baseline.total() / 2);
    let repeat = measure(&client, &url, &lab, "images-repeat", &images, true).await;
    assert!(repeat.manifest > 0 && repeat.put == 0 && repeat.actions.is_empty());
    assert!(repeat.total() < single.total());
    server.abort();
}
