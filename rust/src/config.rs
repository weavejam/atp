use std::env;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Config {
    pub port: u16,
    pub host: String,
    pub upstream: String,
    pub gh_user: String,
    pub static_token: String,
    pub integration_id: String,
    /// (family keyword, Copilot model), matched in order against the client's model id.
    pub models: Vec<(String, String)>,
    pub extra_instructions: String,
    pub max_output_tokens: u64,
    pub ping_ms: u64,
    pub retries: u32,
    pub usage_log: Option<PathBuf>,
    pub debug_log: Option<PathBuf>,
}

fn var(name: &str) -> Option<String> {
    env::var(name).ok()
}

fn home() -> PathBuf {
    var("USERPROFILE").or_else(|| var("HOME")).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

impl Config {
    pub fn from_env() -> Config {
        let models = match var("MODEL_MAP").and_then(|m| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&m).ok()) {
            Some(map) => map.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string()))).collect(),
            None => vec![
                ("opus".into(), var("MAP_OPUS").unwrap_or_else(|| "gpt-6.3-astra".into())),
                ("sonnet".into(), var("MAP_SONNET").unwrap_or_else(|| "gpt-6.2-sol".into())),
                ("haiku".into(), var("MAP_HAIKU").unwrap_or_else(|| "gpt-5.4-nano".into())),
            ],
        };
        let path_or_default = |name: &str, default: Option<PathBuf>| match var(name) {
            Some(s) if s.is_empty() => None,
            Some(s) => Some(PathBuf::from(s)),
            None => default,
        };
        Config {
            port: var("PORT").and_then(|p| p.parse().ok()).unwrap_or(4142),
            host: var("BIND").unwrap_or_else(|| "127.0.0.1".into()),
            upstream: var("COPILOT_HOST").unwrap_or_else(|| "https://api.githubcopilot.com".into()).trim_end_matches('/').to_string(),
            gh_user: var("GH_USER").unwrap_or_default(),
            static_token: var("COPILOT_TOKEN").unwrap_or_default(),
            integration_id: var("COPILOT_INTEGRATION_ID").unwrap_or_else(|| "vscode-chat".into()),
            models,
            extra_instructions: var("EXTRA_INSTRUCTIONS").unwrap_or_default(),
            max_output_tokens: var("MAX_OUTPUT_TOKENS").and_then(|v| v.parse().ok()).unwrap_or(128_000),
            ping_ms: var("PING_MS").and_then(|v| v.parse().ok()).unwrap_or(10_000),
            retries: var("UPSTREAM_RETRIES").and_then(|v| v.parse().ok()).unwrap_or(3),
            usage_log: path_or_default("USAGE_LOG", Some(home().join(".copilot-claude-bridge").join("usage.jsonl"))),
            debug_log: path_or_default("DEBUG_LOG", None),
        }
    }

    /// Strips a `[1m]`-style suffix and maps by family keyword; unknown ids pass through.
    pub fn map_model(&self, client_model: &str) -> String {
        let mut m = client_model.to_lowercase();
        if let Some(i) = m.rfind('[') {
            if m.ends_with("m]") {
                m.truncate(i);
            }
        }
        for (family, target) in &self.models {
            if m.contains(family.as_str()) {
                return target.clone();
            }
        }
        m
    }
}
