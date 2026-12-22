use std::collections::{HashMap, HashSet};

use serde_json::{json, Map, Value};

use crate::codec::{decode_signature, short_hash, tool_alias};
use crate::config::Config;

pub struct Translated {
    pub body: Value,
    pub upstream_model: String,
    /// alias -> original tool name
    pub tool_names: HashMap<String, String>,
    pub web_search: bool,
    /// Identity of the client conversation (Claude Code session id when present); the account
    /// pool keeps one session on one account so the upstream prompt cache stays warm.
    pub session: String,
}

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn arr<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.get(key).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

fn system_text(system: Option<&Value>) -> String {
    match system {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter(|b| s(b, "type") == Some("text"))
            .filter_map(|b| s(b, "text"))
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
        _ => String::new(),
    }
}

fn image_part(src: Option<&Value>) -> Option<Value> {
    let src = src?;
    match s(src, "type")? {
        "base64" => Some(json!({ "type": "input_image", "image_url": format!("data:{};base64,{}", s(src, "media_type")?, s(src, "data")?) })),
        "url" => Some(json!({ "type": "input_image", "image_url": s(src, "url")? })),
        _ => None,
    }
}

fn document_parts(b: &Value) -> Vec<Value> {
    let empty = json!({});
    let src = b.get("source").unwrap_or(&empty);
    let title = s(b, "title");
    let prefix = title.map(|t| format!("[document: {t}]\n")).unwrap_or_default();
    match s(src, "type") {
        Some("base64") if s(src, "media_type") == Some("application/pdf") => {
            let name: String = title.unwrap_or("document").chars().map(|c| if c.is_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' }).collect();
            vec![json!({ "type": "input_file", "filename": format!("{name}.pdf"), "file_data": format!("data:application/pdf;base64,{}", s(src, "data").unwrap_or("")) })]
        }
        Some("text") => vec![json!({ "type": "input_text", "text": format!("{prefix}{}", s(src, "data").unwrap_or("")) })],
        Some("content") => arr(src, "content")
            .iter()
            .filter_map(|c| match s(c, "type") {
                Some("text") => Some(json!({ "type": "input_text", "text": s(c, "text").unwrap_or("") })),
                Some("image") => image_part(c.get("source")),
                _ => None,
            })
            .collect(),
        Some("url") => vec![json!({ "type": "input_text", "text": format!("{prefix}(document at {})", s(src, "url").unwrap_or("")) })],
        _ => vec![],
    }
}

/// Tools named by tool_reference / tool_addition (minus tool_removal) anywhere in the history.
fn collect_tool_changes(messages: &[Value]) -> (HashSet<String>, Vec<(String, Value)>) {
    let mut loaded = HashSet::new();
    let mut inline: Vec<(String, Value)> = vec![];
    fn visit(b: &Value, loaded: &mut HashSet<String>, inline: &mut Vec<(String, Value)>) {
        if !b.is_object() {
            return;
        }
        match s(b, "type") {
            Some("tool_reference") => {
                if let Some(n) = s(b, "tool_name") {
                    loaded.insert(n.to_string());
                }
            }
            Some("tool_addition") => {
                let tool = b.get("tool").cloned().unwrap_or(Value::Null);
                match s(&tool, "type") {
                    Some("tool_reference") => {
                        if let Some(n) = s(&tool, "name") {
                            loaded.insert(n.to_string());
                        }
                    }
                    Some("tool_definition") => {
                        if let Some(def) = tool.get("definition") {
                            if let Some(n) = s(def, "name") {
                                inline.retain(|(k, _)| k != n);
                                inline.push((n.to_string(), def.clone()));
                            }
                        }
                    }
                    _ => {}
                }
            }
            Some("tool_removal") => {
                if let Some(n) = b.get("tool").and_then(|t| s(t, "name")) {
                    loaded.remove(n);
                    inline.retain(|(k, _)| k != n);
                }
            }
            _ => {}
        }
        for c in arr(b, "content") {
            visit(c, loaded, inline);
        }
    }
    for m in messages {
        for b in arr(m, "content") {
            visit(b, &mut loaded, &mut inline);
        }
    }
    (loaded, inline)
}

fn tool_result_output(b: &Value) -> Value {
    let prefix = if b.get("is_error").and_then(Value::as_bool).unwrap_or(false) { "[tool error] " } else { "" };
    if let Some(t) = b.get("content").and_then(Value::as_str) {
        return Value::String(format!("{prefix}{t}"));
    }
    let mut parts: Vec<Value> = vec![];
    let mut rich = false;
    for c in arr(b, "content") {
        match s(c, "type") {
            Some("text") => parts.push(json!({ "type": "input_text", "text": s(c, "text").unwrap_or("") })),
            Some("image") => {
                if let Some(p) = image_part(c.get("source")) {
                    parts.push(p);
                    rich = true;
                }
            }
            Some("document") => {
                let d = document_parts(c);
                if d.iter().any(|x| s(x, "type") != Some("input_text")) {
                    rich = true;
                }
                parts.extend(d);
            }
            Some("tool_reference") => parts.push(json!({ "type": "input_text", "text": format!("Tool loaded and now callable: {}", s(c, "tool_name").unwrap_or("")) })),
            Some("search_result") => {
                let body = arr(c, "content").iter().map(|x| s(x, "text").unwrap_or("")).collect::<Vec<_>>().join("\n");
                parts.push(json!({ "type": "input_text", "text": format!("{} {}\n{}", s(c, "title").unwrap_or(""), s(c, "source").unwrap_or(""), body) }));
            }
            _ => {}
        }
    }
    if !rich {
        let text = parts.iter().map(|p| s(p, "text").unwrap_or("")).collect::<Vec<_>>().join("\n");
        return Value::String(format!("{prefix}{text}"));
    }
    if !prefix.is_empty() {
        parts.insert(0, json!({ "type": "input_text", "text": prefix.trim() }));
    }
    Value::Array(parts)
}

pub fn translate_request(cfg: &Config, req: &Value) -> Translated {
    let upstream_model = cfg.map_model(s(req, "model").unwrap_or(""));
    let messages = arr(req, "messages");
    let (loaded, inline_defs) = collect_tool_changes(messages);

    // ---- tools
    let mut tools: Vec<Value> = vec![];
    let mut tool_names: HashMap<String, String> = HashMap::new();
    let mut web_search = false;
    let mut blocked_domains: Vec<String> = vec![];
    let add_function = |t: &Value, tools: &mut Vec<Value>, tool_names: &mut HashMap<String, String>| {
        let name = s(t, "name").unwrap_or("");
        let alias = tool_alias(name);
        tool_names.insert(alias.clone(), name.to_string());
        tools.push(json!({
            "type": "function", "name": alias, "description": s(t, "description").unwrap_or(""),
            "parameters": t.get("input_schema").cloned().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
            "strict": false,
        }));
    };
    for t in arr(req, "tools") {
        if s(t, "type").map_or(false, |ty| ty.starts_with("web_search_")) {
            web_search = true;
            let mut ws = Map::new();
            ws.insert("type".into(), "web_search".into());
            if !arr(t, "allowed_domains").is_empty() {
                ws.insert("filters".into(), json!({ "allowed_domains": t["allowed_domains"] }));
            }
            blocked_domains = arr(t, "blocked_domains").iter().filter_map(Value::as_str).map(String::from).collect();
            if let Some(Value::Object(loc)) = t.get("user_location") {
                let mut loc = loc.clone();
                loc.insert("type".into(), "approximate".into());
                ws.insert("user_location".into(), Value::Object(loc));
            }
            tools.push(Value::Object(ws));
            continue;
        }
        if t.get("input_schema").is_none() {
            continue; // other server tools are not available upstream
        }
        if t.get("defer_loading").and_then(Value::as_bool).unwrap_or(false) && !loaded.contains(s(t, "name").unwrap_or("")) {
            continue;
        }
        add_function(t, &mut tools, &mut tool_names);
    }
    for (name, def) in &inline_defs {
        if !tool_names.contains_key(&tool_alias(name)) {
            add_function(def, &mut tools, &mut tool_names);
        }
    }

    // ---- messages -> input items
    let mut input: Vec<Value> = vec![];
    for msg in messages {
        let role = match s(msg, "role") {
            Some("system") => "developer",
            Some(r) => r,
            None => "user",
        };
        let blocks: Vec<Value> = match msg.get("content") {
            Some(Value::String(t)) => vec![json!({ "type": "text", "text": t })],
            Some(Value::Array(b)) => b.clone(),
            _ => vec![],
        };
        let mut parts: Vec<Value> = vec![];
        let flush = |parts: &mut Vec<Value>, input: &mut Vec<Value>| {
            if !parts.is_empty() {
                input.push(json!({ "role": role, "content": std::mem::take(parts) }));
            }
        };
        for b in &blocks {
            match s(b, "type") {
                Some("text") => {
                    let t = s(b, "text").unwrap_or("");
                    if !t.is_empty() {
                        parts.push(json!({ "type": if role == "assistant" { "output_text" } else { "input_text" }, "text": t }));
                    }
                }
                Some("image") if role != "assistant" => {
                    if let Some(p) = image_part(b.get("source")) {
                        parts.push(p);
                    }
                }
                Some("document") if role != "assistant" => parts.extend(document_parts(b)),
                Some("thinking") => {
                    if let Some(r) = decode_signature(b.get("signature")) {
                        if r.model == upstream_model {
                            flush(&mut parts, &mut input);
                            input.push(json!({ "type": "reasoning", "id": r.id, "summary": [], "encrypted_content": r.enc }));
                        }
                    }
                }
                Some("tool_use") => {
                    flush(&mut parts, &mut input);
                    let args = b.get("input").cloned().unwrap_or_else(|| json!({}));
                    input.push(json!({ "type": "function_call", "call_id": b["id"], "name": tool_alias(s(b, "name").unwrap_or("")), "arguments": args.to_string() }));
                }
                Some("tool_result") => {
                    flush(&mut parts, &mut input);
                    input.push(json!({ "type": "function_call_output", "call_id": b["tool_use_id"], "output": tool_result_output(b) }));
                }
                Some("server_tool_use") if s(b, "name") == Some("web_search") => {
                    let q = b.get("input").and_then(|i| s(i, "query")).unwrap_or("");
                    parts.push(json!({ "type": "output_text", "text": format!("[searched the web for: {q}]") }));
                }
                Some("web_search_tool_result") => {
                    if let Some(results) = b.get("content").and_then(Value::as_array) {
                        let text = results.iter().map(|r| format!("- {}: {}", s(r, "title").unwrap_or(""), s(r, "url").unwrap_or(""))).collect::<Vec<_>>().join("\n");
                        parts.push(json!({ "type": "output_text", "text": text }));
                    }
                }
                _ => {} // redacted_thinking, tool_addition/removal (applied above), unknown
            }
        }
        flush(&mut parts, &mut input);
    }

    // ---- instructions
    let mut instructions = system_text(req.get("system"));
    if !blocked_domains.is_empty() {
        instructions.push_str(&format!("\n\nDo not use or cite results from these domains: {}.", blocked_domains.join(", ")));
    }
    if !cfg.extra_instructions.is_empty() {
        instructions.push_str(&format!("\n\n{}", cfg.extra_instructions));
    }

    // ---- reasoning effort
    let requested = req.get("output_config").and_then(|o| s(o, "effort")).or_else(|| s(req, "effort")).unwrap_or("");
    let thinking_type = req.get("thinking").and_then(|t| s(t, "type"));
    let mut effort = match requested {
        "low" | "medium" | "high" | "xhigh" => requested.to_string(),
        "max" => "xhigh".to_string(),
        _ => if matches!(thinking_type, None | Some("disabled")) { "low".into() } else { "medium".into() },
    };
    if web_search {
        effort = "low".into();
    }

    // ---- tool choice
    let tc = req.get("tool_choice");
    let tc_type = tc.and_then(|t| s(t, "type"));
    let tool_choice: Option<Value> = if web_search {
        Some("required".into())
    } else {
        match tc_type {
            Some("any") => Some("required".into()),
            Some("tool") => Some(json!({ "type": "function", "name": tool_alias(tc.and_then(|t| s(t, "name")).unwrap_or("")) })),
            Some("none") => Some("none".into()),
            _ if !tools.is_empty() => Some("auto".into()),
            _ => None,
        }
    };

    // ---- prompt cache key: one per Claude Code session + model
    // Session id from metadata.user_id JSON; a user_id that is not JSON is used as is (as the
    // Bun bridge does); otherwise the instructions prefix (SPEC: prompt_cache_key).
    let user_id = req.get("metadata").and_then(|m| s(m, "user_id")).unwrap_or("");
    let mut seed = match serde_json::from_str::<Value>(user_id) {
        Ok(v) => s(&v, "session_id").unwrap_or("").to_string(),
        Err(_) => user_id.to_string(),
    };
    if seed.is_empty() {
        seed = instructions.chars().take(2000).collect();
    }

    let mut include = vec![json!("reasoning.encrypted_content")];
    if web_search {
        include.push(json!("web_search_call.action.sources"));
    }
    let max_tokens = req.get("max_tokens").and_then(Value::as_u64).unwrap_or(4096);
    let mut body = Map::new();
    body.insert("model".into(), json!(upstream_model));
    if !instructions.is_empty() {
        body.insert("instructions".into(), json!(instructions));
    }
    body.insert("input".into(), Value::Array(input));
    if !tools.is_empty() {
        body.insert("tools".into(), Value::Array(tools));
    }
    if let Some(tc) = tool_choice {
        body.insert("tool_choice".into(), tc);
    }
    if tc.and_then(|t| t.get("disable_parallel_tool_use")).and_then(Value::as_bool).unwrap_or(false) {
        body.insert("parallel_tool_calls".into(), json!(false));
    }
    body.insert("max_output_tokens".into(), json!(max_tokens.clamp(16, cfg.max_output_tokens)));
    body.insert("reasoning".into(), json!({ "effort": effort }));
    body.insert("include".into(), Value::Array(include));
    body.insert("prompt_cache_key".into(), json!(short_hash(&format!("{seed}|{upstream_model}"), 32)));
    body.insert("store".into(), json!(false));
    body.insert("stream".into(), json!(true));
    let fmt = req.get("output_config").and_then(|o| o.get("format")).or_else(|| req.get("output_format"));
    if let Some(f) = fmt {
        if s(f, "type") == Some("json_schema") {
            if let Some(schema) = f.get("schema") {
                body.insert("text".into(), json!({ "format": { "type": "json_schema", "name": "output", "schema": schema, "strict": false } }));
            }
        }
    }

    Translated { body: Value::Object(body), upstream_model, tool_names, web_search, session: seed }
}
