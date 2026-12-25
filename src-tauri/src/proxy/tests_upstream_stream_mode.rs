//! 上游流式模式（#10139、#8884）的端到端测试：真实 handler + 模拟上游，
//! 检查上游收到的 `stream` 和客户端拿到的形态。

use super::handlers::{handle_messages, handle_responses};
use super::server::ProxyState;
use super::sse::{strip_sse_field, SseBlocks};
use crate::app_config::AppType;
use crate::database::Database;
use crate::provider::{Provider, ProviderMeta};
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::IntoResponse;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

/// 模拟上游：记下每次请求体里的 `stream`，按它回 SSE 或 JSON。
struct Upstream {
    addr: std::net::SocketAddr,
    seen_stream: Arc<Mutex<Vec<Option<bool>>>>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Upstream {
    fn drop(&mut self) {
        self.server.abort();
    }
}

async fn spawn_upstream(path: &'static str, json_body: Value, sse_body: String) -> Upstream {
    spawn_upstream_with(path, move |request| {
        if request.get("stream").and_then(Value::as_bool) == Some(true) {
            (
                [(header::CONTENT_TYPE, "text/event-stream")],
                sse_body.clone(),
            )
                .into_response()
        } else {
            axum::Json(json_body.clone()).into_response()
        }
    })
    .await
}

async fn spawn_upstream_with(
    path: &'static str,
    reply: impl Fn(&Value) -> axum::response::Response + Clone + Send + Sync + 'static,
) -> Upstream {
    let seen_stream = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&seen_stream);
    let app = axum::Router::new().route(
        path,
        axum::routing::post(move |body: axum::body::Bytes| {
            let seen = Arc::clone(&seen);
            let reply = reply.clone();
            async move {
                let request: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
                let stream = request.get("stream").and_then(Value::as_bool);
                seen.lock().unwrap().push(stream);
                reply(&request)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    Upstream {
        addr,
        seen_stream,
        server,
    }
}

fn with_mode(mut provider: Provider, mode: Option<&str>) -> Provider {
    provider.meta = Some(ProviderMeta {
        upstream_stream_mode: mode.map(str::to_string),
        ..Default::default()
    });
    provider
}

fn state_with(app: AppType, provider: Provider) -> ProxyState {
    // 原生 Anthropic 路径走保留头大小写的 hyper 客户端，要先选好 rustls 后端。
    let _ = rustls::crypto::ring::default_provider().install_default();
    let state = ProxyState::for_test(Arc::new(Database::memory().unwrap()));
    state.db.save_provider(&app, &provider).unwrap();
    state.db.set_current_provider(&app, &provider.id).unwrap();
    state
}

fn claude_provider(addr: std::net::SocketAddr, api_format: &str, mode: Option<&str>) -> Provider {
    with_mode(
        Provider::with_id(
            "claude-stream-mode".to_string(),
            "Claude stream mode".to_string(),
            json!({
                "env": {
                    "ANTHROPIC_BASE_URL": format!("http://{addr}"),
                    "ANTHROPIC_AUTH_TOKEN": "sk-test"
                },
                "api_format": api_format
            }),
            None,
        ),
        mode,
    )
}

fn codex_provider(addr: std::net::SocketAddr, mode: Option<&str>) -> Provider {
    with_mode(
        Provider::with_id(
            "codex-stream-mode".to_string(),
            "Codex stream mode".to_string(),
            json!({
                "auth": { "OPENAI_API_KEY": "sk-test" },
                "config": format!(
                    "model_provider = \"third_party\"\n[model_providers.third_party]\nbase_url = \"http://{addr}/v1\"\nwire_api = \"responses\"\n"
                ),
            }),
            None,
        ),
        mode,
    )
}

fn post(uri: &str, body: Value) -> axum::extract::Request {
    axum::http::Request::builder()
        .method("POST")
        .uri(uri)
        .header("content-type", "application/json")
        .header("anthropic-version", "2023-06-01")
        .body(axum::body::Body::from(body.to_string()))
        .unwrap()
}

fn claude_request(stream: bool) -> Value {
    json!({
        "model": "claude-sonnet-4-6",
        "max_tokens": 64,
        "stream": stream,
        "messages": [{"role": "user", "content": "hi"}]
    })
}

async fn into_parts(response: axum::response::Response) -> (Option<String>, String) {
    assert_eq!(response.status(), StatusCode::OK);
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (content_type, String::from_utf8(body.to_vec()).unwrap())
}

fn sse_payloads(text: &str) -> Vec<Value> {
    SseBlocks::new(text)
        .filter_map(|block| {
            let data = block
                .lines()
                .filter_map(|line| strip_sse_field(line, "data"))
                .collect::<Vec<_>>()
                .join("\n");
            (!data.is_empty() && data.trim() != "[DONE]")
                .then(|| serde_json::from_str(&data).unwrap())
        })
        .collect()
}

fn chat_completion() -> Value {
    json!({
        "id": "chatcmpl-1",
        "object": "chat.completion",
        "model": "gpt-x",
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "hello from json",
                "tool_calls": [{
                    "id": "call_1",
                    "type": "function",
                    "function": {"name": "read", "arguments": "{\"path\":\"a\"}"}
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 4, "total_tokens": 9}
    })
}

fn chat_sse() -> String {
    [
        json!({"id":"chatcmpl-2","model":"gpt-x","choices":[{"index":0,"delta":{"role":"assistant","content":"hello "}}]}),
        json!({"id":"chatcmpl-2","model":"gpt-x","choices":[{"index":0,"delta":{"content":"from sse"}}]}),
        json!({"id":"chatcmpl-2","model":"gpt-x","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":3}}),
    ]
    .iter()
    .map(|chunk| format!("data: {chunk}\n\n"))
    .chain(std::iter::once("data: [DONE]\n\n".to_string()))
    .collect()
}

#[tokio::test]
async fn claude_streaming_client_with_non_stream_chat_upstream_gets_sse() {
    let upstream = spawn_upstream("/v1/chat/completions", chat_completion(), chat_sse()).await;
    let state = state_with(
        AppType::Claude,
        claude_provider(upstream.addr, "openai_chat", Some("nonStream")),
    );

    let response = handle_messages(State(state), post("/v1/messages", claude_request(true)))
        .await
        .unwrap();
    let (content_type, body) = into_parts(response).await;

    assert_eq!(*upstream.seen_stream.lock().unwrap(), vec![Some(false)]);
    assert!(content_type.unwrap().contains("text/event-stream"));
    let events = sse_payloads(&body);
    let text: String = events
        .iter()
        .filter(|event| event["delta"]["type"] == "text_delta")
        .filter_map(|event| event["delta"]["text"].as_str())
        .collect();
    assert_eq!(text, "hello from json");
    assert!(events
        .iter()
        .any(|event| event["type"] == "content_block_start"
            && event["content_block"]["type"] == "tool_use"
            && event["content_block"]["name"] == "read"));
    assert!(events
        .iter()
        .any(|event| event["delta"]["type"] == "input_json_delta"));
    assert_eq!(events.last().unwrap()["type"], "message_stop");
}

#[tokio::test]
async fn claude_streaming_client_with_non_stream_native_upstream_gets_sse() {
    let message = json!({
        "id": "msg_1",
        "type": "message",
        "role": "assistant",
        "model": "claude-sonnet-4-6",
        "content": [
            {"type": "thinking", "thinking": "hmm", "signature": "sig"},
            {"type": "text", "text": "native hello"}
        ],
        "stop_reason": "end_turn",
        "stop_sequence": null,
        "usage": {"input_tokens": 8, "output_tokens": 3}
    });
    let upstream = spawn_upstream("/v1/messages", message, String::new()).await;
    let state = state_with(
        AppType::Claude,
        claude_provider(upstream.addr, "anthropic", Some("nonStream")),
    );

    let response = handle_messages(State(state), post("/v1/messages", claude_request(true)))
        .await
        .unwrap();
    let (content_type, body) = into_parts(response).await;

    assert_eq!(*upstream.seen_stream.lock().unwrap(), vec![Some(false)]);
    assert!(content_type.unwrap().contains("text/event-stream"));
    let types: Vec<String> = sse_payloads(&body)
        .iter()
        .map(|event| event["type"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(types.first().map(String::as_str), Some("message_start"));
    assert_eq!(types.last().map(String::as_str), Some("message_stop"));
    assert!(body.contains("native hello"));
    assert!(body.contains("signature_delta"));
}

#[tokio::test]
async fn claude_non_streaming_client_with_stream_upstream_gets_json() {
    let upstream = spawn_upstream("/v1/chat/completions", chat_completion(), chat_sse()).await;
    let state = state_with(
        AppType::Claude,
        claude_provider(upstream.addr, "openai_chat", Some("stream")),
    );

    let response = handle_messages(State(state), post("/v1/messages", claude_request(false)))
        .await
        .unwrap();
    let (content_type, body) = into_parts(response).await;

    assert_eq!(*upstream.seen_stream.lock().unwrap(), vec![Some(true)]);
    assert!(content_type.unwrap().contains("application/json"));
    let message: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(message["type"], "message");
    assert_eq!(message["content"][0]["text"], "hello from sse");
    assert_eq!(message["stop_reason"], "end_turn");
}

#[tokio::test]
async fn default_mode_leaves_client_stream_flag_alone() {
    let upstream = spawn_upstream("/v1/chat/completions", chat_completion(), chat_sse()).await;
    let state = state_with(
        AppType::Claude,
        claude_provider(upstream.addr, "openai_chat", None),
    );

    let response = handle_messages(State(state), post("/v1/messages", claude_request(true)))
        .await
        .unwrap();
    let (_, body) = into_parts(response).await;

    assert_eq!(*upstream.seen_stream.lock().unwrap(), vec![Some(true)]);
    assert!(body.contains("from sse"));
}

#[tokio::test]
async fn encoded_rejection_only_retries_a_post_after_complete_decoding() {
    use super::content_encoding::gzip_bytes;

    let rejection = br#"{"error":{"param":"temperature","code":"unsupported_parameter","message":"Unsupported parameter: temperature"}}"#;
    let plain = axum::body::Bytes::from_static(rejection);
    let compressed = axum::body::Bytes::from(zstd::stream::encode_all(&rejection[..], 1).unwrap());
    let gzip = gzip_bytes(rejection);
    let truncated = axum::body::Bytes::from([gzip.as_ref(), &gzip[..gzip.len() - 1]].concat());
    for status in [StatusCode::BAD_REQUEST, StatusCode::UNPROCESSABLE_ENTITY] {
        for (coding, body, retry) in [
            ("gzip", plain.clone(), false),
            ("gzip", truncated.clone(), false),
            ("x-unknown", plain.clone(), false),
            ("identity", plain.clone(), true),
            ("zstd", compressed.clone(), true),
        ] {
            let parameters = Arc::new(Mutex::new(Vec::new()));
            let seen = parameters.clone();
            let upstream = spawn_upstream_with("/v1/responses", move |request| {
                seen.lock()
                    .unwrap()
                    .push(request.get("temperature").is_some());
                (
                    status,
                    [
                        (header::CONTENT_TYPE, "application/json"),
                        (header::CONTENT_ENCODING, coding),
                    ],
                    body.clone(),
                )
                    .into_response()
            })
            .await;
            let state = state_with(
                AppType::Claude,
                claude_provider(upstream.addr, "openai_responses", None),
            );
            let mut request = claude_request(false);
            request["temperature"] = json!(0.2);
            let response = handle_messages(State(state), post("/v1/messages", request))
                .await
                .unwrap_or_else(IntoResponse::into_response);
            assert_eq!(response.status(), status, "{coding}");
            let expected = if retry { vec![true, false] } else { vec![true] };
            assert_eq!(*parameters.lock().unwrap(), expected, "{status} {coding}");
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                String::from_utf8_lossy(&bytes).contains("temperature"),
                retry
            );
        }
    }
}

#[tokio::test]
async fn codex_only_turns_a_readable_context_error_into_a_failed_stream() {
    let error = br#"{"error":{"code":"context_length_exceeded","message":"context limit"}}"#;
    for (body, readable) in [
        (axum::body::Bytes::from_static(error), false),
        (
            axum::body::Bytes::from(zstd::stream::encode_all(&error[..], 1).unwrap()),
            true,
        ),
    ] {
        let upstream = spawn_upstream_with("/v1/responses", move |_| {
            (
                StatusCode::BAD_REQUEST,
                [
                    (header::CONTENT_TYPE, "application/json"),
                    (header::CONTENT_ENCODING, "zstd"),
                ],
                body.clone(),
            )
                .into_response()
        })
        .await;
        let state = state_with(AppType::Codex, codex_provider(upstream.addr, None));
        let response = handle_responses(
            State(state),
            post(
                "/v1/responses",
                json!({"model":"gpt-5","input":"hello","stream":true}),
            ),
        )
        .await
        .unwrap();
        assert_eq!(*upstream.seen_stream.lock().unwrap(), vec![Some(true)]);
        if readable {
            let (ty, body) = into_parts(response).await;
            assert_eq!(ty.as_deref(), Some("text/event-stream"));
            assert!(body.contains("response.failed"));
            assert!(body.contains("context_length_exceeded"));
        } else {
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            let value: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(value["error"]["upstream_status"], 400);
            assert_eq!(value["error"]["code"], "cc_switch_upstream_error");
            assert!(!value["error"]["message"]
                .as_str()
                .unwrap()
                .contains("context limit"));
        }
    }
}

#[tokio::test]
async fn forced_sse_over_decoded_limit_returns_502_without_replaying_the_post() {
    use super::hyper_client::MAX_RESPONSE_BODY_BYTES;
    use std::io::Read;

    // Generate a small wire body without allocating the expanded payload.
    let data = std::io::repeat(0).take(MAX_RESPONSE_BODY_BYTES as u64 + 1);
    let compressed = axum::body::Bytes::from(zstd::stream::encode_all(data, 1).unwrap());
    assert!(compressed.len() < MAX_RESPONSE_BODY_BYTES);
    let upstream = spawn_upstream_with("/v1/responses", move |_| {
        (
            [
                (header::CONTENT_TYPE, "text/event-stream"),
                (header::CONTENT_ENCODING, "zstd"),
            ],
            compressed.clone(),
        )
            .into_response()
    })
    .await;
    let state = state_with(
        AppType::Codex,
        codex_provider(upstream.addr, Some("stream")),
    );
    let response = handle_responses(
        State(state),
        post(
            "/v1/responses",
            json!({"model":"gpt-5","input":"hello","stream":false}),
        ),
    )
    .await
    .unwrap_or_else(IntoResponse::into_response);
    assert_eq!(*upstream.seen_stream.lock().unwrap(), vec![Some(true)]);
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
    assert!(!response.headers().contains_key(header::CONTENT_ENCODING));
}

#[tokio::test]
async fn codex_streaming_client_with_non_stream_responses_upstream_gets_sse() {
    let completed = json!({
        "id": "resp_1",
        "object": "response",
        "status": "completed",
        "model": "gpt-5",
        "output": [
            {"type": "message", "id": "msg_1", "role": "assistant", "status": "completed",
                "content": [{"type": "output_text", "text": "codex hello", "annotations": []}]}
        ],
        "usage": {"input_tokens": 4, "output_tokens": 2, "total_tokens": 6}
    });
    let upstream = spawn_upstream("/v1/responses", completed, String::new()).await;
    let state = state_with(
        AppType::Codex,
        codex_provider(upstream.addr, Some("nonStream")),
    );

    let response = handle_responses(
        State(state),
        post(
            "/v1/responses",
            json!({"model": "gpt-5", "input": "hello", "stream": true}),
        ),
    )
    .await
    .unwrap();
    let (content_type, body) = into_parts(response).await;

    assert_eq!(*upstream.seen_stream.lock().unwrap(), vec![Some(false)]);
    assert!(content_type.unwrap().contains("text/event-stream"));
    let events = sse_payloads(&body);
    assert_eq!(events[0]["type"], "response.created");
    assert!(events
        .iter()
        .any(|event| event["type"] == "response.output_text.delta"
            && event["delta"] == "codex hello"));
    let last = events.last().unwrap();
    assert_eq!(last["type"], "response.completed");
    assert_eq!(last["response"]["usage"]["output_tokens"], 2);
}
