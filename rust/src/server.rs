use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, Response, StatusCode, Uri};
use futures_util::StreamExt;
use serde_json::{json, Value};
use tokio::sync::{mpsc, Notify};
use tokio_stream::wrappers::ReceiverStream;

use crate::codec::now_iso;
use crate::config::Config;
use crate::github;
use crate::pool::{ceil_secs, classify, Failure, FailureKind, Lease, Pool};
use crate::request::translate_request;
use crate::response::{collect_message, sse_frame, SseParser, Translator};
use crate::{tokens, usage};

pub struct App {
    /// The local key clients must present (None when ATP_AUTH=off).
    pub local_key: Option<String>,
    pub cfg: Config,
    pub pool: Arc<Pool>,
    pub http: reqwest::Client,
    pub shutdown: Notify,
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
    if !["context_length_exceeded", "maximum context length", "context window", "too many tokens", "prompt is too long"].iter().any(|p| lower.contains(p)) {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let (mut nums, mut i) = (Vec::<u64>::new(), 0);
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
        return Some(format!("prompt is too long: {} tokens > {} maximum", nums.iter().max().unwrap(), nums.iter().min().unwrap()));
    }
    Some("prompt is too long".into())
}

/// Largest accepted request body (base64 images/PDFs plus up to ~1M tokens of history).
const MAX_BODY_BYTES: usize = 256 * 1024 * 1024;

fn zero_usage() -> Value {
    json!({ "input_tokens": 0, "output_tokens": 0, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0 })
}

fn retry_after(res: &reqwest::Response) -> Option<Duration> {
    res.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<f64>().ok()).filter(|s| *s > 0.0).map(|s| Duration::from_millis((s * 1000.0) as u64))
}

struct UpstreamError {
    status: u16,
    text: String,
    retry_after: Option<String>,
}

/// Sends the request on the session's account, failing over to other accounts when an account
/// is rate limited, out of quota, unauthorized or lacks the model.
async fn call_upstream(app: &App, session: &str, model: &str, body: &str) -> Result<(reqwest::Response, Lease), UpstreamError> {
    let key = format!("{session}|{model}");
    let mut exclude: HashSet<String> = HashSet::new();
    let mut last_err: Option<(FailureKind, UpstreamError)> = None;
    app.pool.refresh_stale_models(&app.cfg, &app.http);
    loop {
        let lease = match app.pool.pick(&key, model, &exclude) {
            Ok(l) => l,
            Err(soonest) => {
                // Nothing left to try. If this request itself just failed with an upstream
                // outage (5xx / network) or an auth problem, report that, not a made-up rate limit.
                if let Some((kind, err)) = last_err {
                    if !matches!(kind, FailureKind::RateLimited | FailureKind::Quota) {
                        return Err(err);
                    }
                }
                return Err(match soonest {
                    // Every account that serves the model is cooling down: tell the client when to retry.
                    Some(d) => UpstreamError {
                        status: 429,
                        text: "all Copilot accounts that serve this model are rate limited or cooling down".into(),
                        retry_after: Some(ceil_secs(d).max(1).to_string()),
                    },
                    None => UpstreamError { status: 503, text: format!("no Copilot account serves model {}", model), retry_after: None },
                });
            }
        };
        let acct = lease.account.clone();
        let mut refreshed = false;
        let mut attempt = 0u32;
        let outcome: Result<reqwest::Response, (Failure, UpstreamError)> = loop {
            let cred = match acct.credentials(&app.cfg, &app.http, false).await {
                Ok(c) => c,
                Err(e) => break Err((Failure::Auth, UpstreamError { status: 401, text: e, retry_after: None })),
            };
            let mut rb = app
                .http
                .post(format!("{}/responses", cred.base))
                .bearer_auth(&cred.bearer)
                .header("content-type", "application/json")
                .header("accept", if app.cfg.cloud { "text/event-stream, application/json" } else { "text/event-stream" });
            if !app.cfg.cloud {
                rb = rb.header("copilot-integration-id", &app.cfg.integration_id);
            }
            if cred.editor_headers {
                rb = rb.header("editor-version", github::EDITOR_VERSION).header("editor-plugin-version", github::PLUGIN_VERSION).header("openai-intent", "conversation-agent");
            }
            match rb.body(body.to_owned()).send().await {
                Ok(r) if r.status().is_success() => break Ok(r),
                Ok(r) => {
                    let st = r.status().as_u16();
                    // Never echo Hub error bodies (which may contain request headers) to logs or clients.
                    if app.cfg.cloud {
                        let status = if r.status().is_redirection() { 502 } else { st };
                        let retry = retry_after(&r).map(|d| ceil_secs(d).to_string());
                        return Err(UpstreamError { status, text: format!("ATP Hub: HTTP {st}"), retry_after: retry });
                    }
                    let ra = retry_after(&r);
                    let ra_hdr = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(String::from);
                    let text_needed = st == 403 || st == 400 || st == 404 || st == 429;
                    let (text, r) = if text_needed { (r.text().await.unwrap_or_default(), None) } else { (String::new(), Some(r)) };
                    let classified = classify(st, &text, ra, model);
                    // Auth trouble (401, non-quota 403): refresh the credentials once and retry.
                    if (st == 401 || matches!(classified, Some(Failure::Auth))) && !refreshed {
                        refreshed = true;
                        if let Err(e) = acct.credentials(&app.cfg, &app.http, true).await {
                            debug(app, json!({ "kind": "refresh_failed", "account": acct.name, "error": e }));
                        }
                        continue;
                    }
                    let alternatives = {
                        let mut ex = exclude.clone();
                        ex.insert(acct.name.clone());
                        app.pool.has_candidate(model, &ex)
                    };
                    // Transient trouble with no other account to go to: wait briefly and retry here.
                    // Longer waits go back to the client as 429 + retry-after (Claude Code backs off).
                    let wait = ra.unwrap_or(Duration::from_millis(1000 << attempt));
                    let transient = matches!(classified, Some(Failure::RateLimited(_))) || st >= 500;
                    if transient && !alternatives && attempt < app.cfg.retries && wait <= Duration::from_secs(5) {
                        if st == 429 {
                            // Publish the cooldown now so concurrent requests see it; a success clears it.
                            acct.note_failure(&Failure::RateLimited(Some(wait)), model, &format!("HTTP 429 {text}"));
                        }
                        debug(app, json!({ "kind": "retry", "account": acct.name, "status": st, "attempt": attempt, "waitMs": wait.as_millis() as u64 }));
                        drop(r);
                        tokio::time::sleep(wait).await;
                        attempt += 1;
                        continue;
                    }
                    let text = match r { Some(r) => r.text().await.unwrap_or_default(), None => text };
                    let err = UpstreamError { status: st, text: text.clone(), retry_after: ra_hdr };
                    match classified.or_else(|| classify(st, &text, ra, model)) {
                        Some(f) => break Err((f, err)),
                        None if st >= 500 => break Err((Failure::Unreachable, err)),
                        None => return Err(err), // the request itself is at fault: no failover
                    }
                }
                Err(e) => {
                    if attempt < app.cfg.retries {
                        tokio::time::sleep(Duration::from_millis(1000 << attempt)).await;
                        attempt += 1;
                        continue;
                    }
                    break Err((Failure::Unreachable, UpstreamError { status: 502, text: format!("upstream unreachable: {e}"), retry_after: None }));
                }
            }
        };
        match outcome {
            Ok(res) => {
                acct.note_success(model);
                return Ok((res, lease));
            }
            Err((failure, err)) => {
                acct.note_failure(&failure, model, &format!("HTTP {} {}", err.status, err.text));
                debug(app, json!({ "kind": "failover", "account": acct.name, "status": err.status, "text": err.text.chars().take(300).collect::<String>() }));
                exclude.insert(acct.name.clone());
                last_err = Some((failure.kind(), err));
            }
        }
    }
}

struct Booking {
    app: Arc<App>,
    client_model: String,
    account: String,
    session: String,
    started: Instant,
}

impl Booking {
    fn book(&self, t: &Translator, error: Option<String>) {
        let ms = self.started.elapsed().as_millis() as u64;
        let model = t.seen_model.clone().unwrap_or_else(|| t.upstream_model.clone());
        // An outcome with an error never carries a success stop reason.
        let stop = match &error {
            Some(e) if e == "client aborted" => "aborted".to_string(),
            Some(_) => "error".to_string(),
            None => t.stop_reason.clone(),
        };
        debug(&self.app, json!({ "kind": "done", "account": self.account, "session": self.session, "upstreamModel": model, "stop": stop, "reasoningItems": t.reasoning_items, "usage": t.usage.to_json(), "ms": ms, "error": error }));
        let mut rec = json!({ "t": now_iso(), "clientModel": self.client_model, "upstreamModel": model, "account": self.account, "session": self.session, "usage": t.usage.to_json(), "stop": stop, "ms": ms });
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
        "session": crate::codec::short_hash(&t.session, 12),
        "items": t.body["input"].as_array().map_or(0, Vec::len),
        "reasoningReplayed": t.body["input"].as_array().map_or(0, |a| a.iter().filter(|i| i["type"] == "reasoning").count()),
        "tools": t.body["tools"].as_array().map_or(0, Vec::len), "deferredOffered": deferred,
        "effort": t.body["reasoning"]["effort"], "webSearch": t.web_search,
    }));

    let (upstream, lease) = match call_upstream(&app, &t.session, &t.upstream_model, &t.body.to_string()).await {
        Ok(x) => x,
        Err(e) => {
            debug(&app, json!({ "kind": "http_error", "status": e.status, "text": e.text.chars().take(800).collect::<String>() }));
            usage::record(&app.cfg, &json!({ "t": now_iso(), "clientModel": client_model, "upstreamModel": t.upstream_model, "session": crate::codec::short_hash(&t.session, 12), "usage": zero_usage(), "stop": "error", "ms": started.elapsed().as_millis() as u64, "error": e.status.to_string() }));
            if let Some(msg) = context_overflow(&e.text) {
                return error_response(400, &msg, &[]);
            }
            let extra: Vec<(&str, String)> = e.retry_after.map(|r| vec![("retry-after", r)]).unwrap_or_default();
            let msg: String = if e.text.is_empty() { format!("upstream status {}", e.status) } else { e.text.chars().take(2000).collect() };
            return error_response(e.status, &msg, &extra);
        }
    };

    let mut tr = Translator::new(&client_model, &t.upstream_model, t.tool_names, t.web_search);
    let booking = Booking { app: app.clone(), client_model, account: lease.account.name.clone(), session: crate::codec::short_hash(&t.session, 12), started };

    if !stream {
        let mut events = vec![tr.start()];
        let mut parser = SseParser::default();
        let mut bytes = upstream.bytes_stream();
        // Stop reading at the terminal event: the body may stay open after response.completed.
        while !tr.ended && !tr.terminal {
            match bytes.next().await {
                Some(Ok(b)) => {
                    for ev in parser.push(&b) {
                        match ev {
                            Ok(ev) => tr.on_event(&ev, &mut events),
                            Err(raw) => tr.malformed(&raw, &mut events),
                        }
                    }
                }
                Some(Err(e)) => {
                    booking.book(&tr, Some(e.to_string()));
                    return error_response(502, &format!("stream interrupted: {e}"), &[]);
                }
                None => break,
            }
        }
        drop(bytes);
        tr.finish(&mut events);
        let err = tr.error.clone();
        booking.book(&tr, err);
        drop(lease);
        return match collect_message(&events) {
            Ok(m) => json_response(StatusCode::OK, &m, &[]),
            Err(e) => json_response(StatusCode::BAD_GATEWAY, &e, &[]),
        };
    }

    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    tokio::spawn(pump(app, upstream, tr, booking, lease, tx));
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .header("cache-control", "no-cache")
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .unwrap()
}

/// Streams translated events to the client. If the client goes away (receiver dropped), the
/// loop ends and dropping `upstream` closes the Copilot connection, so no more tokens are spent.
async fn pump(app: Arc<App>, upstream: reqwest::Response, mut tr: Translator, booking: Booking, lease: Lease, tx: mpsc::Sender<Result<Bytes, std::io::Error>>) {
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
    while !aborted && !tr.ended && !tr.terminal {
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
                    for ev in parser.push(&b) {
                        match ev {
                            Ok(ev) => tr.on_event(&ev, &mut out),
                            Err(raw) => tr.malformed(&raw, &mut out),
                        }
                    }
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
        debug(&app, json!({ "kind": "client_abort", "account": booking.account }));
        booking.book(&tr, Some("client aborted".into()));
        drop(lease);
        return;
    }
    tr.finish(&mut out);
    for ev in out.drain(..) {
        let _ = tx.send(send(&ev)).await;
    }
    let err = tr.error.clone();
    booking.book(&tr, err);
    drop(lease);
}

/// Codex (and any OpenAI Responses client): the request already speaks Copilot's protocol, so it
/// is forwarded as is — with the same account selection, stickiness and failover.
async fn responses_passthrough(app: Arc<App>, headers: &HeaderMap, body: Bytes) -> Response<Body> {
    let started = Instant::now();
    let mut payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return openai_error(400, &format!("invalid JSON: {e}")),
    };
    let model = payload["model"].as_str().unwrap_or("").to_string();
    if model.is_empty() {
        return openai_error(400, "missing model");
    }
    // Stickiness key: Codex sends prompt_cache_key (its conversation id); fall back to headers.
    let session = payload["prompt_cache_key"]
        .as_str()
        .map(String::from)
        .or_else(|| ["session_id", "conversation_id", "x-session-id"].iter().find_map(|h| headers.get(*h).and_then(|v| v.to_str().ok()).map(String::from)))
        .unwrap_or_else(|| crate::codec::short_hash(&payload["instructions"].to_string(), 32));
    let stream = payload["stream"].as_bool().unwrap_or(false);
    if payload.get("store").is_none() {
        payload["store"] = json!(false);
    }
    debug(&app, json!({ "kind": "req", "api": "responses", "model": model, "stream": stream, "session": crate::codec::short_hash(&session, 12) }));
    let (upstream, lease) = match call_upstream(&app, &session, &model, &payload.to_string()).await {
        Ok(x) => x,
        Err(e) => {
            usage::record(&app.cfg, &json!({ "t": now_iso(), "api": "responses", "clientModel": model, "upstreamModel": model, "session": crate::codec::short_hash(&session, 12), "usage": zero_usage(), "stop": "error", "ms": started.elapsed().as_millis() as u64, "error": e.status.to_string() }));
            return openai_error_with(e.status, &e.text, e.retry_after);
        }
    };
    let account = lease.account.name.clone();
    let content_type = upstream.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("application/json").to_string();
    let (tx, rx) = mpsc::channel::<Result<Bytes, std::io::Error>>(64);
    let app2 = app.clone();
    let content_type_is_json = !stream && content_type.starts_with("application/json");
    let sess = crate::codec::short_hash(&session, 12);
    tokio::spawn(async move {
        // Forward bytes unchanged; watch them for the final usage, stop when the client leaves.
        let _lease = lease;
        let mut parser = SseParser::default();
        let mut usage_v = zero_usage();
        let mut json_buf = content_type_is_json.then(Vec::new);
        let mut error: Option<String> = None;
        let mut bytes = upstream.bytes_stream();
        loop {
            tokio::select! {
                _ = tx.closed() => { error = Some("client aborted".into()); break; }
                chunk = bytes.next() => match chunk {
                    Some(Ok(b)) => {
                        if content_type_is_json {
                            if let Some(buf) = &mut json_buf {
                                if buf.len() + b.len() <= 16 * 1024 * 1024 { buf.extend_from_slice(&b); }
                                else { json_buf = None; }
                            }
                        } else {
                            for ev in parser.push(&b).into_iter().flatten() {
                                if matches!(ev["type"].as_str(), Some("response.completed" | "response.incomplete")) {
                                    usage_v = ev["response"]["usage"].clone();
                                }
                            }
                        }
                        if tx.send(Ok(b)).await.is_err() { error = Some("client aborted".into()); break; }
                    }
                    Some(Err(e)) => { error = Some(e.to_string()); break; }
                    None => break,
                }
            }
        }
        drop(bytes);
        if let Some(buf) = json_buf {
            if let Ok(mut obj) = serde_json::from_slice::<Value>(&buf) {
                if obj["usage"].is_object() { usage_v = obj["usage"].take(); }
            }
        }
        let mut rec = json!({ "t": now_iso(), "api": "responses", "clientModel": model, "upstreamModel": model, "account": account, "session": sess, "usage": usage_v, "stop": if error.is_some() { "error" } else { "end" }, "ms": started.elapsed().as_millis() as u64 });
        if let Some(e) = error {
            rec["error"] = json!(e);
        }
        usage::record(&app2.cfg, &rec);
    });
    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", if stream { "text/event-stream".to_string() } else { content_type })
        .header("cache-control", "no-cache")
        .body(Body::from_stream(ReceiverStream::new(rx)))
        .unwrap()
}

fn openai_error(status: u16, message: &str) -> Response<Body> {
    openai_error_with(status, message, None)
}

fn openai_error_with(status: u16, message: &str, retry_after: Option<String>) -> Response<Body> {
    let code = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    let kind = if status == 429 { "rate_limit_exceeded" } else if status < 500 { "invalid_request_error" } else { "server_error" };
    let extra: Vec<(&str, String)> = retry_after.map(|r| vec![("retry-after", r)]).unwrap_or_default();
    json_response(code, &json!({ "error": { "message": message.chars().take(2000).collect::<String>(), "type": kind, "code": status } }), &extra)
}

/// Codex asks for `/models?client_version=…` and expects its own catalog format
/// (`{"models": [ModelInfo…]}`), not the OpenAI list. An empty catalog is a valid answer: Codex
/// keeps its bundled model metadata (shell, apply_patch, truncation…) and uses the configured model.
fn is_codex_catalog_request(uri: &Uri) -> bool {
    uri.query().is_some_and(|q| q.split('&').any(|kv| kv.starts_with("client_version=")))
}

/// OpenAI-style model list: the union of what the accounts serve through /responses.
fn models_list(app: &App) -> Value {
    let mut ids: Vec<String> = app.pool.accounts().iter().flat_map(|a| a.model_ids()).collect();
    ids.sort();
    ids.dedup();
    json!({ "object": "list", "data": ids.into_iter().map(|id| json!({ "id": id, "object": "model", "owned_by": if app.cfg.cloud { "atp-hub" } else { "github-copilot" } })).collect::<Vec<_>>() })
}

/// Requests must carry the local key (`atp token`) as a bearer token or x-api-key.
fn authorized(app: &App, headers: &HeaderMap) -> bool {
    let Some(expected) = &app.local_key else { return true };
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ").or_else(|| v.strip_prefix("bearer ")));
    let api_key = headers.get("x-api-key").and_then(|v| v.to_str().ok());
    bearer == Some(expected.as_str()) || api_key == Some(expected.as_str())
}

fn accounts_status(app: &App) -> Value {
    let sticky = app.pool.sticky_counts();
    let list: Vec<Value> = app
        .pool
        .accounts()
        .iter()
        .map(|a| {
            let mut s = a.status(&app.cfg.models);
            s["stickySessions"] = json!(sticky.get(&a.name).copied().unwrap_or(0));
            s
        })
        .collect();
    json!({ "accounts": list })
}

async fn dispatch(State(app): State<Arc<App>>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response<Body> {
    let path = uri.path();
    let protected = (app.cfg.cloud && path != "/health") || path.starts_with("/v1/") || matches!(path, "/accounts" | "/reload" | "/shutdown" | "/usage");
    if protected && !authorized(&app, &headers) {
        return error_response(401, "missing or wrong local key: run `atp token` (clients started by atp get it automatically)", &[]);
    }
    if method == Method::POST && path.ends_with("/v1/responses") {
        return responses_passthrough(app, &headers, body).await;
    }
    if method == Method::GET && path.ends_with("/v1/models") {
        let list = if is_codex_catalog_request(&uri) { json!({ "models": [] }) } else { models_list(&app) };
        return json_response(StatusCode::OK, &list, &[]);
    }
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
        return json_response(StatusCode::OK, &json!({ "ok": true, "server": "atp", "version": env!("CARGO_PKG_VERSION"), "instance": app.cfg.instance, "upstream": app.cfg.upstream_label(), "models": models, "accounts": app.pool.accounts().len() }), &[]);
    }
    if path == "/accounts" {
        return json_response(StatusCode::OK, &accounts_status(&app), &[]);
    }
    if path == "/usage" {
        let days = uri.query().and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("days="))).and_then(|d| d.parse().ok()).unwrap_or(7);
        return json_response(StatusCode::OK, &usage::summarize(&app.cfg, days), &[]);
    }
    if method == Method::POST && path == "/reload" {
        if app.cfg.cloud {
            return error_response(409, "restart the cloud instance after changing logins", &[]);
        }
        // A store read error keeps the current accounts; a selection that now matches nothing
        // leaves this instance without accounts (never another account).
        let fresh = match crate::build_accounts(&app.cfg).await {
            Ok(f) => f,
            Err(e) => return error_response(500, &format!("reload failed, accounts unchanged: {e}"), &[]),
        };
        let n = fresh.len();
        app.pool.set_accounts(fresh);
        let warm = app.clone();
        tokio::spawn(async move { warm.pool.warm_up(&warm.cfg, &warm.http).await });
        return json_response(StatusCode::OK, &json!({ "ok": true, "accounts": n }), &[]);
    }
    if method == Method::POST && path == "/shutdown" {
        app.shutdown.notify_waiters();
        return json_response(StatusCode::OK, &json!({ "ok": true }), &[]);
    }
    if method == Method::HEAD || path == "/" {
        return Response::new(Body::from("atp"));
    }
    error_response(404, &format!("no route for {method} {path}"), &[])
}

pub async fn serve(cfg: Config, pool: Arc<Pool>) -> Result<(), String> {
    let http = if cfg.cloud {
        crate::cloud::client()?
    } else {
        reqwest::Client::builder().connect_timeout(Duration::from_secs(30)).build().map_err(|e| e.to_string())?
    };
    let addr = format!("{}:{}", cfg.host, cfg.port);
    let listener = tokio::net::TcpListener::bind(&addr).await.map_err(|e| format!("cannot listen on {addr}: {e}"))?;
    let models: Vec<String> = cfg.models.iter().map(|(k, v)| format!("{k}={v}")).collect();
    println!("atp {} on http://{addr} -> {}  accounts={}  map={}", env!("CARGO_PKG_VERSION"), cfg.upstream_label(), pool.accounts().len(), models.join(","));
    let local_key = if cfg.cloud { Some(crate::cloud::local_key()?) } else if cfg.auth_required { Some(crate::store::local_key()?) } else { None };
    let app = Arc::new(App { local_key, cfg, pool, http, shutdown: Notify::new() });
    let warm = app.clone();
    tokio::spawn(async move { warm.pool.warm_up(&warm.cfg, &warm.http).await });
    // Claude Code requests with long histories, images or PDFs easily exceed axum's 2 MB default.
    let router = axum::Router::new()
        .fallback(dispatch)
        .layer(axum::extract::DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(app.clone());
    let stop = app.clone();
    axum::serve(listener, router)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = stop.shutdown.notified() => {}
            }
        })
        .await
        .map_err(|e| e.to_string())
}
