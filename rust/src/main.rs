mod auth;
mod codec;
mod config;
mod request;
mod response;
mod tokens;
mod usage;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderValue, Method, Response, StatusCode, Uri};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use crate::auth::TokenSource;
use crate::codec::now_iso;
use crate::config::Config;
use crate::request::translate_request;
use crate::response::{collect_message, sse_frame, SseParser, Translator};

struct App {
    cfg: Config,
    tokens: TokenSource,
    http: reqwest::Client,
}

fn debug(app: &App, mut record: Value) {
    if let Some(path) = &app.cfg.debug_log {
        record["t"] = json!(now_iso());
        usage::append_jsonl(path, &record);
    }
}

fn json_response(status: StatusCode, body: &Value, extra: &[(&str, String)]) -> Response<Body> {
    let mut b = Response::builder().status(status).header("content-type", "application/json");
    for (k, v) in extra {
        if let Ok(v) = HeaderValue::from_str(v) {
            b = b.header(*k, v);
        }
    }
    b.body(Body::from(body.to_string())).unwrap()
}

fn error_response(status: u16, message: &str, extra: &[(&str, String)]) -> Response<Body> {
    let kind = match status {
        400 => "invalid_request_error",
        401 => "authentication_error",
        403 => "permission_error",
        404 => "not_found_error",
        413 => "request_too_large",
        429 => "rate_limit_error",
        529 => "overloaded_error",
        _ => "api_error",
    };
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    json_response(code, &json!({ "type": "error", "error": { "type": kind, "message": message } }), extra)
}

/// Upstream context overflow -> Anthropic's wording, so Claude Code compacts and retries.
fn context_overflow(text: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let hit = ["context_length_exceeded", "maximum context length", "context window", "too many tokens", "prompt is too long"]
        .iter()
        .any(|p| lower.contains(p));
    if !hit {
        return None;
    }
    let mut nums: Vec<u64> = vec![];
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == ',') {
                i += 1;
            }
            let run: String = chars[start..i].iter().collect();
            if run.len() >= 4 {
                if let Ok(n) = run.replace(',', "").parse() {
                    nums.push(n);
                }
            }
        } else {
            i += 1;
        }
    }
    if nums.len() >= 2 {
        let (max, min) = (*nums.iter().max().unwrap(), *nums.iter().min().unwrap());
        return Some(format!("prompt is too long: {max} tokens > {min} maximum"));
    }
    Some("prompt is too long".into())
}

fn zero_usage() -> Value {
    json!({ "input_tokens": 0, "output_tokens": 0, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0 })
}

async fn call_upstream(app: &App, body: &Value) -> Result<reqwest::Response, String> {
    let mut refreshed = false;
    let mut attempt = 0u32;
    loop {
        let token = app.tokens.get(&app.cfg, false).await?;
        let res = app
            .http
            .post(format!("{}/responses", app.cfg.upstream))
            .bearer_auth(token)
            .header("Copilot-Integration-Id", &app.cfg.integration_id)
            .header("content-type", "application/json")
            .header("accept", "text/event-stream")
            .body(body.to_string())
            .send()
            .await;
        let wait = match res {
            Ok(r) if r.status().is_success() => return Ok(r),
            Ok(r) if r.status().as_u16() == 401 && !refreshed && app.cfg.static_token.is_empty() => {
                refreshed = true;
                app.tokens.get(&app.cfg, true).await?;
                continue;
            }
            Ok(r) => {
                let st = r.status().as_u16();
                if !(st == 429 || st >= 500) || attempt >= app.cfg.retries {
                    return Ok(r);
                }
                let ra = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<f64>().ok());
                match ra {
                    Some(s) if s > 0.0 => Duration::from_millis((s * 1000.0) as u64),
                    _ => Duration::from_millis(1000 << attempt),
                }
            }
            Err(e) => {
                if attempt >= app.cfg.retries {
                    return Err(e.to_string());
                }
                Duration::from_millis(1000 << attempt)
            }
        };
        let wait = wait.min(Duration::from_secs(20));
        debug(app, json!({ "kind": "retry", "attempt": attempt, "waitMs": wait.as_millis() as u64 }));
        tokio::time::sleep(wait).await;
        attempt += 1;
    }
}

struct Booking {
    app: Arc<App>,
    client_model: String,
    started: Instant,
}

impl Booking {
    fn book(&self, t: &Translator, error: Option<String>) {
        let ms = self.started.elapsed().as_millis() as u64;
        let model = t.seen_model.clone().unwrap_or_else(|| t.upstream_model.clone());
        debug(&self.app, json!({ "kind": "done", "upstreamModel": model, "stop": t.stop_reason, "reasoningItems": t.reasoning_items, "usage": t.usage.to_json(), "ms": ms, "error": error }));
        let mut rec = json!({ "t": now_iso(), "clientModel": self.client_model, "upstreamModel": model, "usage": t.usage.to_json(), "stop": t.stop_reason, "ms": ms });
        if let Some(e) = error {
            rec["error"] = json!(e);
        }
        usage::record(&self.app.cfg, &rec);
    }
}

async fn messages(app: Arc<App>, body: Bytes) -> Response<Body> {
    let started = Instant::now();
    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return error_response(400, &format!("invalid JSON: {e}"), &[]),
    };
    let t = translate_request(&app.cfg, &payload);
    let client_model = payload["model"].as_str().unwrap_or("").to_string();
    let stream = payload["stream"].as_bool().unwrap_or(false);
    let deferred = payload["tools"].as_array().map_or(0, |a| a.iter().filter(|x| x["defer_loading"].as_bool().unwrap_or(false)).count());
    debug(&app, json!({
        "kind": "req", "clientModel": client_model, "upstreamModel": t.upstream_model, "stream": stream,
        "items": t.body["input"].as_array().map_or(0, Vec::len),
        "reasoningReplayed": t.body["input"].as_array().map_or(0, |a| a.iter().filter(|i| i["type"] == "reasoning").count()),
        "tools": t.body["tools"].as_array().map_or(0, Vec::len), "deferredOffered": deferred,
        "effort": t.body["reasoning"]["effort"], "webSearch": t.web_search,
    }));

    let upstream = match call_upstream(&app, &t.body).await {
        Ok(r) => r,
        Err(e) => return error_response(502, &format!("upstream unreachable: {e}"), &[]),
    };
    if !upstream.status().is_success() {
        let status = upstream.status().as_u16();
        let retry_after = upstream.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(String::from);
        let text = upstream.text().await.unwrap_or_default();
        debug(&app, json!({ "kind": "http_error", "status": status, "text": text.chars().take(800).collect::<String>() }));
        usage::record(&app.cfg, &json!({ "t": now_iso(), "clientModel": client_model, "upstreamModel": t.upstream_model, "usage": zero_usage(), "stop": "error", "ms": started.elapsed().as_millis() as u64, "error": status.to_string() }));
        if let Some(msg) = context_overflow(&text) {
            return error_response(400, &msg, &[]);
        }
        let extra: Vec<(&str, String)> = retry_after.map(|r| vec![("retry-after", r)]).unwrap_or_default();
        let msg: String = if text.is_empty() { format!("upstream status {status}") } else { text.chars().take(2000).collect() };
        return error_response(status, &msg, &extra);
    }

    let mut tr = Translator::new(&client_model, &t.upstream_model, t.tool_names, t.web_search);
    let booking = Booking { app: app.clone(), client_model, started };

    if !stream {
        let mut events = vec![tr.start()];
        let mut parser = SseParser::default();
        let mut bytes = upstream.bytes_stream();
        while let Some(chunk) = bytes.next().await {
            match chunk {
                Ok(b) => {
                    for ev in parser.push(&b) {
                        tr.on_event(&ev, &mut events);
                    }
                }
                Err(e) => {
                    booking.book(&tr, Some(e.to_string()));
                    return error_response(502, &format!("stream interrupted: {e}"), &[]);
                }
            }
        }
        tr.finish(&mut events);
        let err = tr.error.clone();
        booking.book(&tr, err);
        return match collect_message(&events) {
            Ok(m) => json_response(StatusCode::OK, &m, &[]),
            Err(e) => json_response(StatusCode::BAD_GATEWAY, &e, &[]),
        };
    }

    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    tokio::spawn(pump(app, upstream, tr, booking, tx));
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .unwrap()
}

/// Streams translated events to the client. If the client goes away (receiver dropped), the
/// loop ends and dropping `upstream` closes the Copilot connection, so no more tokens are spent.
async fn pump(app: Arc<App>, upstream: reqwest::Response, mut tr: Translator, booking: Booking, tx: mpsc::Sender<Result<Bytes, std::io::Error>>) {
    let ping_every = Duration::from_millis(app.cfg.ping_ms.max(100));
    // hyper only notices a vanished client when it writes, so during silent upstream reasoning
    // write an SSE comment (ignored by clients) every second; the write failing ends the stream.
    let probe_every = Duration::from_millis(1000.min(app.cfg.ping_ms.max(100)));
    let send = |ev: &Value| Ok(Bytes::from(sse_frame(ev)));
    let mut aborted = tx.send(send(&tr.start())).await.is_err();
    let mut last = tokio::time::Instant::now();
    let mut last_write = last;
    let mut parser = SseParser::default();
    let mut bytes = upstream.bytes_stream();
    let mut out: Vec<Value> = vec![];
    while !aborted && !tr.ended {
        tokio::select! {
            _ = tx.closed() => { aborted = true; }
            _ = tokio::time::sleep_until(last + ping_every) => {
                if tx.send(send(&json!({ "type": "ping" }))).await.is_err() { aborted = true; }
                last = tokio::time::Instant::now();
                last_write = last;
            }
            _ = tokio::time::sleep_until(last_write + probe_every) => {
                if tx.send(Ok(Bytes::from_static(b": \n\n"))).await.is_err() { aborted = true; }
                last_write = tokio::time::Instant::now();
            }
            chunk = bytes.next() => match chunk {
                Some(Ok(b)) => {
                    for ev in parser.push(&b) { tr.on_event(&ev, &mut out); }
                    // Idle time counts from the last write to the client: upstream bytes that
                    // produce no events (SSE comments, silent reasoning) must not suppress pings.
                    if !out.is_empty() { last = tokio::time::Instant::now(); last_write = last; }
                    for ev in out.drain(..) {
                        if tx.send(send(&ev)).await.is_err() { aborted = true; break; }
                    }
                }
                Some(Err(e)) => {
                    let msg = format!("stream interrupted: {e}");
                    let _ = tx.send(send(&json!({ "type": "error", "error": { "type": "api_error", "message": msg } }))).await;
                    tr.error = Some(msg);
                    tr.ended = true;
                }
                None => break,
            }
        }
    }
    drop(bytes); // closes the upstream connection when aborted
    if aborted {
        debug(&app, json!({ "kind": "client_abort" }));
        booking.book(&tr, Some("client aborted".into()));
        return;
    }
    tr.finish(&mut out);
    for ev in out.drain(..) {
        let _ = tx.send(send(&ev)).await;
    }
    let err = tr.error.clone();
    booking.book(&tr, err);
}

async fn dispatch(State(app): State<Arc<App>>, method: Method, uri: Uri, body: Bytes) -> Response<Body> {
    let path = uri.path();
    if method == Method::POST && path.ends_with("/v1/messages") {
        return messages(app, body).await;
    }
    if method == Method::POST && path.ends_with("/v1/messages/count_tokens") {
        return match serde_json::from_slice::<Value>(&body) {
            Ok(v) => json_response(StatusCode::OK, &json!({ "input_tokens": tokens::count_tokens(&v) }), &[]),
            Err(e) => error_response(400, &format!("invalid JSON: {e}"), &[]),
        };
    }
    if path == "/health" {
        let models: serde_json::Map<String, Value> = app.cfg.models.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
        return json_response(StatusCode::OK, &json!({ "ok": true, "upstream": app.cfg.upstream, "models": models }), &[]);
    }
    if path == "/usage" {
        let days = uri.query().and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("days="))).and_then(|d| d.parse().ok()).unwrap_or(7);
        return json_response(StatusCode::OK, &usage::summarize(&app.cfg, days), &[]);
    }
    if method == Method::HEAD || path == "/" {
        return Response::new(Body::from("copilot-claude-bridge"));
    }
    error_response(404, &format!("no route for {method} {path}"), &[])
}

// Two workers are plenty for a local proxy (default would be one per CPU core).
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let cfg = Config::from_env();
    let http = reqwest::Client::builder().connect_timeout(Duration::from_secs(30)).build().expect("http client");
    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {addr}: {e}");
            std::process::exit(1);
        }
    };
    let models: Vec<String> = cfg.models.iter().map(|(k, v)| format!("{k}={v}")).collect();
    println!(
        "copilot-claude-bridge (rust) on http://{addr} -> {} ({}) map={}",
        cfg.upstream,
        if cfg.static_token.is_empty() { format!("gh {}", if cfg.gh_user.is_empty() { "active account" } else { &cfg.gh_user }) } else { "static token".into() },
        models.join(",")
    );
    let app = Arc::new(App { cfg, tokens: TokenSource::new(), http });
    let router = axum::Router::new().fallback(dispatch).with_state(app);
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .expect("server");
}
