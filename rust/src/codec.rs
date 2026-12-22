use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

pub fn sha256_hex(s: &str) -> String {
    let digest = Sha256::digest(s.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn short_hash(s: &str, n: usize) -> String {
    sha256_hex(s)[..n].to_string()
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// OpenAI function names must match ^[a-zA-Z0-9_-]{1,64}$; others get a deterministic alias.
pub fn tool_alias(name: &str) -> String {
    if valid_name(name) {
        return name.to_string();
    }
    let stem: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect::<Vec<_>>()
        .into_iter()
        .take(52)
        .collect();
    format!("{stem}_{}", &sha256_hex(name)[..8])
}

const SIG_PREFIX: &str = "cpb1.";

pub struct ReasoningCarrier {
    pub model: String,
    pub id: Value,
    pub enc: String,
}

/// Upstream encrypted reasoning, carried through Claude Code in a thinking block's signature.
pub fn encode_signature(model: &str, id: &Value, enc: &str) -> String {
    let payload = json!({ "model": model, "id": id, "enc": enc }).to_string();
    format!("{SIG_PREFIX}{}", URL_SAFE_NO_PAD.encode(payload))
}

pub fn decode_signature(sig: Option<&Value>) -> Option<ReasoningCarrier> {
    let s = sig?.as_str()?.strip_prefix(SIG_PREFIX)?;
    let bytes = URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    Some(ReasoningCarrier {
        model: v.get("model")?.as_str()?.to_string(),
        id: v.get("id").cloned().unwrap_or(Value::Null),
        enc: v.get("enc")?.as_str()?.to_string(),
    })
}

/// ISO-8601 UTC timestamp with milliseconds, without a date-time dependency.
pub fn now_iso() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    iso_from_epoch(now.as_secs(), now.subsec_millis())
}

pub fn iso_from_epoch(secs: u64, millis: u32) -> String {
    let secs = secs as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // civil-from-days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        millis
    )
}
