use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::codec::encode_signature;

#[derive(Debug, Clone, Default)]
pub struct Usage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub cache_creation_input_tokens: u64,
}

impl Usage {
    pub fn to_json(&self) -> Value {
        json!({
            "input_tokens": self.input_tokens, "output_tokens": self.output_tokens,
            "cache_read_input_tokens": self.cache_read_input_tokens, "cache_creation_input_tokens": self.cache_creation_input_tokens,
        })
    }
}

/// Splits an SSE byte stream into the JSON payloads of its `data:` lines.
///
/// Buffers raw bytes and decodes only complete frames: network chunks may split a multi-byte
/// UTF-8 character (CJK text, emoji), which per-chunk decoding would turn into U+FFFD.
#[derive(Default)]
pub struct SseParser {
    buf: Vec<u8>,
}

impl SseParser {
    /// Ok(payload) per complete event; Err(text) for a data payload that is not valid JSON.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<Result<Value, String>> {
        // '\r' (0x0D) never occurs inside a UTF-8 multi-byte sequence, so dropping it is safe.
        self.buf.extend(chunk.iter().copied().filter(|b| *b != b'\r'));
        let mut out = vec![];
        while let Some(i) = self.buf.windows(2).position(|w| w == b"\n\n") {
            let frame: Vec<u8> = self.buf.drain(..i + 2).collect();
            let frame = String::from_utf8_lossy(&frame);
            let data = frame
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(|l| l.strip_prefix(' ').unwrap_or(l))
                .collect::<Vec<_>>()
                .join("\n");
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            out.push(serde_json::from_str(&data).map_err(|_| data.chars().take(200).collect()));
        }
        out
    }

}

pub fn sse_frame(ev: &Value) -> String {
    format!("event: {}\ndata: {}\n\n", ev["type"].as_str().unwrap_or("message"), ev)
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

/// Upstream Responses stream events -> Anthropic Messages stream events (as JSON objects).
pub struct Translator {
    client_model: String,
    pub upstream_model: String,
    tool_names: HashMap<String, String>,
    web_search: bool,
    open: Vec<(String, usize)>,
    streamed_args: HashSet<String>,
    streamed_thinking: HashSet<String>,
    next: usize,
    saw_tool_use: bool,
    stop: String,
    citations: Vec<Value>,
    pending_searches: Vec<(String, Vec<Value>)>,
    pub usage: Usage,
    pub stop_reason: String,
    pub error: Option<String>,
    pub reasoning_items: u64,
    pub ended: bool,
    /// Upstream sent response.completed / response.incomplete (a clean end).
    pub terminal: bool,
    /// Model name reported by the upstream (e.g. a dated snapshot), for the usage log.
    pub seen_model: Option<String>,
}

impl Translator {
    pub fn new(client_model: &str, upstream_model: &str, tool_names: HashMap<String, String>, web_search: bool) -> Self {
        Translator {
            client_model: client_model.to_string(),
            upstream_model: upstream_model.to_string(),
            tool_names,
            web_search,
            open: vec![],
            streamed_args: HashSet::new(),
            streamed_thinking: HashSet::new(),
            next: 0,
            saw_tool_use: false,
            stop: "end_turn".into(),
            citations: vec![],
            pending_searches: vec![],
            usage: Usage::default(),
            stop_reason: "end_turn".into(),
            error: None,
            reasoning_items: 0,
            ended: false,
            terminal: false,
            seen_model: None,
        }
    }

    pub fn start(&self) -> Value {
        let id = format!("msg_{}", &uuid::Uuid::new_v4().simple().to_string()[..24]);
        json!({ "type": "message_start", "message": {
            "id": id, "type": "message", "role": "assistant", "model": self.client_model, "content": [],
            "stop_reason": null, "stop_sequence": null, "usage": { "input_tokens": 0, "output_tokens": 0 } } })
    }

    fn index_of(&self, key: &str) -> Option<usize> {
        self.open.iter().find(|(k, _)| k == key).map(|(_, i)| *i)
    }

    fn start_block(&mut self, key: String, block: Value, out: &mut Vec<Value>) {
        let index = self.next;
        self.next += 1;
        self.open.push((key, index));
        out.push(json!({ "type": "content_block_start", "index": index, "content_block": block }));
    }

    fn delta(&self, key: &str, d: Value, out: &mut Vec<Value>) {
        if let Some(index) = self.index_of(key) {
            out.push(json!({ "type": "content_block_delta", "index": index, "delta": d }));
        }
    }

    fn close(&mut self, prefix: &str, out: &mut Vec<Value>) {
        let pfx = format!("{prefix}:");
        let (closing, keep): (Vec<_>, Vec<_>) = self.open.drain(..).partition(|(k, _)| k == prefix || k.starts_with(&pfx));
        self.open = keep;
        for (_, index) in closing {
            out.push(json!({ "type": "content_block_stop", "index": index }));
        }
    }

    fn search_result(&mut self, tool_use_id: &str, sources: &[Value], out: &mut Vec<Value>) {
        let mut titles: HashMap<String, String> = HashMap::new();
        for c in &self.citations {
            if let (Some(u), Some(t)) = (s(c, "url"), s(c, "title")) {
                titles.insert(u.to_string(), t.to_string());
            }
        }
        let base: Vec<Value> = if sources.is_empty() { self.citations.clone() } else { sources.to_vec() };
        let mut seen = HashSet::new();
        let content: Vec<Value> = base
            .iter()
            .filter_map(|src| {
                let url = s(src, "url")?;
                if !seen.insert(url.to_string()) {
                    return None;
                }
                let title = s(src, "title").map(String::from).or_else(|| titles.get(url).cloned()).unwrap_or_else(|| url.to_string());
                Some(json!({ "type": "web_search_result", "url": url, "title": title, "encrypted_content": "", "page_age": null }))
            })
            .collect();
        let key = format!("wsr:{tool_use_id}");
        self.start_block(key.clone(), json!({ "type": "web_search_tool_result", "tool_use_id": tool_use_id, "content": content }), out);
        self.close(&key, out);
    }

    fn flush_searches(&mut self, out: &mut Vec<Value>) {
        let pending = std::mem::take(&mut self.pending_searches);
        for (id, sources) in pending {
            self.search_result(&id, &sources, out);
        }
    }

    /// Feeds one upstream event; returns the Anthropic events to emit.
    pub fn on_event(&mut self, ev: &Value, out: &mut Vec<Value>) {
        if self.ended {
            return;
        }
        let empty = json!({});
        match s(ev, "type").unwrap_or("") {
            "response.output_item.added" => {
                let item = ev.get("item").unwrap_or(&empty);
                let id = s(item, "id").unwrap_or("").to_string();
                match s(item, "type") {
                    Some("reasoning") => self.start_block(id, json!({ "type": "thinking", "thinking": "", "signature": "" }), out),
                    Some("function_call") => {
                        self.saw_tool_use = true;
                        let name = s(item, "name").unwrap_or("");
                        let original = self.tool_names.get(name).cloned().unwrap_or_else(|| name.to_string());
                        self.start_block(id, json!({ "type": "tool_use", "id": item["call_id"], "name": original, "input": {} }), out);
                    }
                    _ => {}
                }
            }
            "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                let id = s(ev, "item_id").unwrap_or("").to_string();
                if self.index_of(&id).is_some() {
                    self.streamed_thinking.insert(id.clone());
                    self.delta(&id, json!({ "type": "thinking_delta", "thinking": ev["delta"] }), out);
                }
            }
            "response.output_text.delta" => {
                let key = format!("{}:{}", s(ev, "item_id").unwrap_or(""), ev.get("content_index").and_then(Value::as_u64).unwrap_or(0));
                if self.index_of(&key).is_none() {
                    self.start_block(key.clone(), json!({ "type": "text", "text": "" }), out);
                }
                self.delta(&key, json!({ "type": "text_delta", "text": ev["delta"] }), out);
            }
            "response.function_call_arguments.delta" => {
                let id = s(ev, "item_id").unwrap_or("").to_string();
                if self.index_of(&id).is_some() && s(ev, "delta").map_or(false, |d| !d.is_empty()) {
                    self.streamed_args.insert(id.clone());
                    self.delta(&id, json!({ "type": "input_json_delta", "partial_json": ev["delta"] }), out);
                }
            }
            "response.output_item.done" => {
                let item = ev.get("item").unwrap_or(&empty).clone();
                let id = s(&item, "id").unwrap_or("").to_string();
                match s(&item, "type") {
                    Some("reasoning") if self.index_of(&id).is_some() => {
                        let summary = item.get("summary").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| s(x, "text")).collect::<Vec<_>>().join("\n\n")).unwrap_or_default();
                        if !summary.is_empty() && !self.streamed_thinking.contains(&id) {
                            self.delta(&id, json!({ "type": "thinking_delta", "thinking": summary }), out);
                        }
                        if let Some(enc) = s(&item, "encrypted_content") {
                            self.reasoning_items += 1;
                            let sig = encode_signature(&self.upstream_model, &item["id"], enc);
                            self.delta(&id, json!({ "type": "signature_delta", "signature": sig }), out);
                        }
                        self.close(&id, out);
                    }
                    Some("function_call") => {
                        if !self.streamed_args.contains(&id) {
                            if let Some(a) = s(&item, "arguments").filter(|a| !a.is_empty()) {
                                self.delta(&id, json!({ "type": "input_json_delta", "partial_json": a }), out);
                            }
                        }
                        self.close(&id, out);
                    }
                    Some("message") => {
                        for c in item.get("content").and_then(Value::as_array).cloned().unwrap_or_default() {
                            for a in c.get("annotations").and_then(Value::as_array).cloned().unwrap_or_default() {
                                if s(&a, "type") == Some("url_citation") {
                                    self.citations.push(a);
                                }
                            }
                        }
                        self.close(&id, out);
                        self.flush_searches(out);
                    }
                    Some("web_search_call") if self.web_search => {
                        let raw: String = id.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                        let tail = if raw.len() > 24 { &raw[raw.len() - 24..] } else { raw.as_str() };
                        let tid = format!("srvtoolu_{}", if tail.is_empty() { uuid::Uuid::new_v4().simple().to_string() } else { tail.to_string() });
                        let action = item.get("action").cloned().unwrap_or_else(|| json!({}));
                        let query = s(&action, "query").or_else(|| action.get("queries").and_then(|q| q.get(0)).and_then(Value::as_str)).unwrap_or("");
                        let key = format!("wsu:{tid}");
                        self.start_block(key.clone(), json!({ "type": "server_tool_use", "id": tid, "name": "web_search", "input": {} }), out);
                        self.delta(&key, json!({ "type": "input_json_delta", "partial_json": json!({ "query": query }).to_string() }), out);
                        self.close(&key, out);
                        let sources = action.get("sources").and_then(Value::as_array).cloned().unwrap_or_default();
                        self.pending_searches.push((tid, sources));
                    }
                    _ => {}
                }
            }
            t @ ("response.completed" | "response.incomplete") => {
                self.terminal = true;
                let r = ev.get("response").unwrap_or(&empty);
                if let Some(u) = r.get("usage") {
                    let num = |v: Option<&Value>| v.and_then(Value::as_u64).unwrap_or(0);
                    let details = u.get("input_tokens_details");
                    let cached = num(details.and_then(|d| d.get("cached_tokens")));
                    let written = num(details.and_then(|d| d.get("cache_write_tokens")));
                    self.usage = Usage {
                        input_tokens: num(u.get("input_tokens")).saturating_sub(cached + written),
                        output_tokens: num(u.get("output_tokens")),
                        cache_read_input_tokens: cached,
                        cache_creation_input_tokens: written,
                    };
                }
                if let Some(m) = s(r, "model") {
                    self.upstream_model_seen(m);
                }
                if t == "response.incomplete" {
                    self.stop = match r.get("incomplete_details").and_then(|d| s(d, "reason")) {
                        Some("max_output_tokens") => "max_tokens",
                        Some("content_filter") => "refusal",
                        _ => "end_turn",
                    }
                    .into();
                }
            }
            "response.failed" | "error" => {
                let err = ev.get("response").and_then(|r| r.get("error")).or_else(|| ev.get("error")).unwrap_or(ev);
                let msg = s(err, "message").map(String::from).unwrap_or_else(|| err.to_string().chars().take(500).collect());
                out.push(json!({ "type": "error", "error": { "type": "api_error", "message": msg } }));
                self.error = Some(msg);
                self.ended = true;
            }
            _ => {}
        }
    }

    /// An upstream data frame that is not JSON: a protocol error, not something to skip silently.
    pub fn malformed(&mut self, payload: &str, out: &mut Vec<Value>) {
        self.fail(format!("malformed upstream event: {payload}"), out);
    }

    /// Ends the response with an error event (no fabricated message_stop).
    pub fn fail(&mut self, msg: String, out: &mut Vec<Value>) {
        if self.ended {
            return;
        }
        out.push(json!({ "type": "error", "error": { "type": "api_error", "message": msg } }));
        self.stop_reason = "error".into();
        self.error = Some(msg);
        self.ended = true;
    }

    fn upstream_model_seen(&mut self, m: &str) {
        self.seen_model = Some(m.to_string());
    }

    /// Closes open blocks and emits message_delta + message_stop, but only after a terminal
    /// upstream event: a stream that just stops is reported as interrupted, never as end_turn.
    pub fn finish(&mut self, out: &mut Vec<Value>) {
        if self.ended {
            return;
        }
        if !self.terminal {
            self.fail("upstream stream ended before the response completed".into(), out);
            return;
        }
        self.flush_searches(out);
        for (_, index) in std::mem::take(&mut self.open) {
            out.push(json!({ "type": "content_block_stop", "index": index }));
        }
        if self.saw_tool_use && self.stop == "end_turn" {
            self.stop = "tool_use".into();
        }
        self.stop_reason = self.stop.clone();
        out.push(json!({ "type": "message_delta", "delta": { "stop_reason": self.stop, "stop_sequence": null }, "usage": self.usage.to_json() }));
        out.push(json!({ "type": "message_stop" }));
        self.ended = true;
    }
}

/// Folds Anthropic stream events into one non-streaming Messages response.
pub fn collect_message(events: &[Value]) -> Result<Value, Value> {
    let mut msg = json!({});
    let mut blocks: Vec<Option<Value>> = vec![];
    let mut partial: HashMap<usize, String> = HashMap::new();
    for ev in events {
        match s(ev, "type").unwrap_or("") {
            "message_start" => msg = ev["message"].clone(),
            "content_block_start" => {
                let i = ev["index"].as_u64().unwrap_or(0) as usize;
                if blocks.len() <= i {
                    blocks.resize(i + 1, None);
                }
                blocks[i] = Some(ev["content_block"].clone());
            }
            "content_block_delta" => {
                let i = ev["index"].as_u64().unwrap_or(0) as usize;
                let d = &ev["delta"];
                if let Some(Some(b)) = blocks.get_mut(i) {
                    match s(d, "type") {
                        Some("text_delta") => append(b, "text", s(d, "text").unwrap_or("")),
                        Some("thinking_delta") => append(b, "thinking", s(d, "thinking").unwrap_or("")),
                        Some("signature_delta") => b["signature"] = d["signature"].clone(),
                        Some("input_json_delta") => partial.entry(i).or_default().push_str(s(d, "partial_json").unwrap_or("")),
                        _ => {}
                    }
                }
            }
            "message_delta" => {
                msg["stop_reason"] = ev["delta"]["stop_reason"].clone();
                msg["usage"] = ev["usage"].clone();
            }
            "error" => return Err(ev.clone()),
            _ => {}
        }
    }
    for (i, js) in partial {
        if let Some(Some(b)) = blocks.get_mut(i) {
            b["input"] = if js.trim().is_empty() {
                json!({})
            } else {
                match serde_json::from_str(&js) {
                    Ok(v) => v,
                    Err(_) => return Err(json!({ "type": "error", "error": { "type": "api_error", "message": format!("upstream sent invalid tool arguments: {}", js.chars().take(200).collect::<String>()) } })),
                }
            };
        }
    }
    msg["content"] = Value::Array(blocks.into_iter().flatten().collect());
    Ok(msg)
}

fn append(b: &mut Value, key: &str, text: &str) {
    let cur = b.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    b[key] = Value::String(cur + text);
}
