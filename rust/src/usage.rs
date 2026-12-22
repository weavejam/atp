use std::fs::{self, OpenOptions};
use std::io::Write;

use serde_json::{json, Map, Value};

use crate::codec::iso_from_epoch;
use crate::config::Config;

pub fn append_jsonl(path: &std::path::Path, record: &Value) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    // One write of the whole line, so concurrent appenders do not interleave partial records.
    let line = format!("{record}\n");
    match OpenOptions::new().create(true).append(true).open(path) {
        Ok(mut f) => {
            if let Err(e) = f.write_all(line.as_bytes()) {
                eprintln!("atp: cannot write {}: {e}", path.display());
            }
        }
        Err(e) => eprintln!("atp: cannot open {}: {e}", path.display()),
    }
}

pub fn record(cfg: &Config, record: &Value) {
    if let Some(p) = &cfg.usage_log {
        append_jsonl(p, record);
    }
}

/// Per day and upstream model totals over the last `days` days, for GET /usage.
pub fn summarize(cfg: &Config, days: u64) -> Value {
    let Some(path) = &cfg.usage_log else { return json!({}) };
    let Ok(text) = fs::read_to_string(path) else { return json!({}) };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    let since = iso_from_epoch(now.saturating_sub(days * 86_400), 0);
    let mut out: Map<String, Value> = Map::new();
    for line in text.lines() {
        let Ok(r) = serde_json::from_str::<Value>(line) else { continue };
        let t = r["t"].as_str().unwrap_or("");
        if t < since.as_str() || t.len() < 10 {
            continue;
        }
        let day = out.entry(t[..10].to_string()).or_insert_with(|| json!({}));
        let model = r["upstreamModel"].as_str().unwrap_or("?").to_string();
        let m = day.as_object_mut().unwrap().entry(model).or_insert_with(|| json!({ "requests": 0, "errors": 0, "input": 0, "cached": 0, "cacheWrite": 0, "output": 0 }));
        let add = |m: &mut Value, k: &str, n: u64| m[k] = json!(m[k].as_u64().unwrap_or(0) + n);
        let u = &r["usage"];
        add(m, "requests", 1);
        if r.get("error").map_or(false, |e| !e.is_null()) {
            add(m, "errors", 1);
        }
        add(m, "input", u["input_tokens"].as_u64().unwrap_or(0));
        add(m, "cached", u["cache_read_input_tokens"].as_u64().unwrap_or(0));
        add(m, "cacheWrite", u["cache_creation_input_tokens"].as_u64().unwrap_or(0));
        add(m, "output", u["output_tokens"].as_u64().unwrap_or(0));
    }
    Value::Object(out)
}
