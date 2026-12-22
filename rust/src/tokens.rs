use std::sync::OnceLock;

use serde_json::Value;
use tiktoken_rs::CoreBPE;

const IMAGE_TOKENS: usize = 1000;
const PDF_PAGE_TOKENS: usize = 1500;

fn encoder() -> &'static CoreBPE {
    static ENC: OnceLock<CoreBPE> = OnceLock::new();
    ENC.get_or_init(|| tiktoken_rs::o200k_base().expect("o200k_base tokenizer"))
}

/// Estimates input tokens of an Anthropic count_tokens request with the GPT (o200k) tokenizer.
pub fn count_tokens(req: &Value) -> usize {
    let mut texts: Vec<String> = vec![];
    let mut extra = 0usize;
    fn walk(v: &Value, texts: &mut Vec<String>, extra: &mut usize) {
        match v {
            Value::String(s) => texts.push(s.clone()),
            Value::Array(a) => a.iter().for_each(|x| walk(x, texts, extra)),
            Value::Object(o) => {
                match o.get("type").and_then(Value::as_str) {
                    Some("image") => {
                        *extra += IMAGE_TOKENS;
                        return;
                    }
                    Some("document") if o.get("source").and_then(|s| s.get("type")).and_then(Value::as_str) == Some("base64") => {
                        let len = o["source"]["data"].as_str().map_or(0, str::len) as f64;
                        *extra += ((len * 0.75 / 50_000.0).round() as usize).max(1) * PDF_PAGE_TOKENS;
                        return;
                    }
                    Some("thinking") => return,
                    _ => {}
                }
                for (k, x) in o {
                    if k != "signature" && k != "cache_control" {
                        walk(x, texts, extra);
                    }
                }
            }
            _ => {}
        }
    }
    if let Some(sys) = req.get("system") {
        walk(sys, &mut texts, &mut extra);
    }
    if let Some(m) = req.get("messages") {
        walk(m, &mut texts, &mut extra);
    }
    for t in req.get("tools").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
        if !t.get("defer_loading").and_then(Value::as_bool).unwrap_or(false) {
            texts.push(t.to_string());
        }
    }
    let enc = encoder();
    let n: usize = texts.iter().map(|t| enc.encode_ordinary(t).len()).sum();
    n + extra + 4 * req.get("messages").and_then(Value::as_array).map_or(0, Vec::len)
}
