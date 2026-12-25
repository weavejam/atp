use std::env;
use std::path::PathBuf;

use crate::store;

#[derive(Debug, Clone)]
pub struct Config {
    pub cloud: bool,
    pub port: u16,
    pub host: String,
    /// COPILOT_HOST: forces one API base for every account (tests, special endpoints).
    pub upstream_override: Option<String>,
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
    /// (name, GitHub token) given with --github-token / ATP_GITHUB_TOKENS; replaces stored accounts.
    pub github_tokens: Vec<(String, String)>,
    /// --account: use only these stored accounts.
    pub account_filter: Vec<String>,
    /// Identifies a proxy configuration ("default", or a hash of its serve options).
    pub instance: String,
    pub models_overridden: bool,
    /// Require the local key (atp token) on API requests; ATP_AUTH=off disables (tests).
    pub auth_required: bool,
    /// Whether the port came from PORT / ATP_PORT / --port / config.json (else: instance default).
    pub port_explicit: bool,
}

/// An environment variable; set-but-empty counts as unset (except where noted).
fn var(name: &str) -> Option<String> {
    env::var(name).ok().filter(|v| !v.is_empty())
}

const DEFAULT_MODELS: [(&str, &str); 3] = [("opus", "gpt-6.3-astra"), ("sonnet", "gpt-6.2-sol"), ("haiku", "gpt-5.4-nano")];

impl Config {
    /// No local accounts, environment overrides, debug logging or upstream configuration.
    pub fn cloud() -> Config {
        Config {
            cloud: true,
            port: 4143,
            port_explicit: false,
            host: "127.0.0.1".into(),
            auth_required: true,
            upstream_override: None,
            gh_user: String::new(),
            static_token: String::new(),
            integration_id: String::new(),
            models: DEFAULT_MODELS.into_iter().map(|(k, v)| (k.into(), v.into())).collect(),
            models_overridden: false,
            extra_instructions: String::new(),
            max_output_tokens: 128_000,
            ping_ms: 10_000,
            retries: 3,
            usage_log: Some(store::path("usage.jsonl")),
            debug_log: None,
            github_tokens: vec![],
            account_filter: vec![],
            instance: "cloud".into(),
        }
    }

    /// Precedence: environment, then ~/.atp/config.json, then defaults.
    pub fn load() -> Config {
        let file = store::load_config_file();
        let fstr = |k: &str| file.get(k).and_then(|v| v.as_str()).map(String::from);
        let fnum = |k: &str| file.get(k).and_then(|v| v.as_u64());
        let defaults = DEFAULT_MODELS;
        let file_models = file.get("models").and_then(|m| m.as_object());
        let models = match var("MODEL_MAP").and_then(|m| serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&m).ok()) {
            Some(map) => map.into_iter().filter_map(|(k, v)| v.as_str().map(|s| (k, s.to_string()))).collect(),
            None => defaults
                .iter()
                .map(|(fam, def)| {
                    let env_name = format!("MAP_{}", fam.to_uppercase());
                    let v = var(&env_name).or_else(|| file_models.and_then(|m| m.get(*fam)).and_then(|v| v.as_str()).map(String::from)).unwrap_or_else(|| def.to_string());
                    (fam.to_string(), v)
                })
                .collect(),
        };
        // Here set-but-empty means "disabled".
        let path_or = |name: &str, default: Option<PathBuf>| match env::var(name).ok() {
            Some(s) if s.is_empty() => None,
            Some(s) => Some(PathBuf::from(s)),
            None => default,
        };
        let explicit_port: Option<u16> = var("PORT").or_else(|| var("ATP_PORT")).and_then(|p| p.parse().ok()).or(fnum("port").map(|p| p as u16));
        Config {
            cloud: false,
            port: explicit_port.unwrap_or(4142),
            port_explicit: explicit_port.is_some(),
            models_overridden: var("MODEL_MAP").is_some(),
            auth_required: var("ATP_AUTH").map_or(true, |v| v != "off"),
            host: var("BIND").or_else(|| fstr("bind")).unwrap_or_else(|| "127.0.0.1".into()),
            upstream_override: var("COPILOT_HOST").or_else(|| fstr("upstream")).map(|s| s.trim_end_matches('/').to_string()),
            gh_user: var("GH_USER").unwrap_or_default(),
            static_token: var("COPILOT_TOKEN").unwrap_or_default(),
            integration_id: var("COPILOT_INTEGRATION_ID").unwrap_or_else(|| "vscode-chat".into()),
            models,
            extra_instructions: var("EXTRA_INSTRUCTIONS").or_else(|| fstr("extra_instructions")).unwrap_or_default(),
            // At least 16: requests clamp max_tokens into 16..=max_output_tokens.
            max_output_tokens: var("MAX_OUTPUT_TOKENS").and_then(|v| v.parse::<u64>().ok()).unwrap_or(128_000).max(16),
            ping_ms: var("PING_MS").and_then(|v| v.parse().ok()).unwrap_or(10_000),
            retries: var("UPSTREAM_RETRIES").and_then(|v| v.parse().ok()).unwrap_or(3),
            usage_log: path_or("USAGE_LOG", Some(store::path("usage.jsonl"))),
            debug_log: path_or("DEBUG_LOG", None),
            github_tokens: var("ATP_GITHUB_TOKENS").map(|v| parse_tokens(&v)).unwrap_or_default(),
            account_filter: vec![],
            instance: "default".into(),
        }
    }

    /// Fingerprint of everything that decides which accounts and models an instance uses, wherever
    /// it came from (flags, environment, config file). Credentials enter only as hashes.
    pub fn finalize_instance(&mut self) {
        let h = |s: &str| crate::codec::short_hash(s, 16);
        let mut parts: Vec<String> = self.github_tokens.iter().map(|(n, t)| format!("t:{n}:{}", h(t))).collect();
        parts.extend(self.account_filter.iter().map(|a| format!("a:{a}")));
        parts.extend(self.models.iter().map(|(k, v)| format!("m:{k}={v}")));
        parts.push(format!("gh:{}", self.gh_user));
        parts.push(format!("static:{}", if self.static_token.is_empty() { String::new() } else { h(&self.static_token) }));
        parts.push(format!("up:{}", self.upstream_override.clone().unwrap_or_default()));
        if self.cloud { parts.push("mode:cloud".into()); }
        parts.sort();
        self.instance = crate::codec::short_hash(&parts.join("|"), 10);
    }

    /// Whether this instance was customized per run (--github-token / --account / --map /
    /// ATP_GITHUB_TOKENS); such instances get their own derived port.
    pub fn customized(&self) -> bool {
        !self.github_tokens.is_empty() || !self.account_filter.is_empty() || self.models_overridden
    }

    /// Applies `--map family=model` overrides.
    pub fn override_models(&mut self, maps: &[String]) -> Result<(), String> {
        for m in maps {
            let (fam, model) = m.split_once('=').ok_or_else(|| format!("--map wants family=model, got {m}"))?;
            match self.models.iter_mut().find(|(f, _)| f == fam) {
                Some(slot) => slot.1 = model.to_string(),
                None => self.models.push((fam.to_string(), model.to_string())),
            }
            self.models_overridden = true;
        }
        Ok(())
    }

    /// Default port: 4142 for the uncustomized instance, else derived from the fingerprint.
    pub fn instance_port(&self) -> u16 {
        if !self.customized() {
            return self.instance_port_default();
        }
        (if self.cloud { 4800 } else { 4200 }) + (u64::from_str_radix(&self.instance[..6], 16).unwrap_or(0) % 600) as u16
    }

    pub fn upstream_label(&self) -> String {
        if self.cloud { return "ATP Hub".into(); }
        self.upstream_override.clone().unwrap_or_else(|| "per-account Copilot API".into())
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

/// "name:token,token2" -> [(name, token), ("token-2", token2)]; names default to token-<n>.
pub fn parse_tokens(spec: &str) -> Vec<(String, String)> {
    spec.split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .enumerate()
        .map(|(i, s)| match s.split_once(':') {
            Some((n, t)) if !n.is_empty() && !t.is_empty() => (n.to_string(), t.to_string()),
            _ => (format!("token-{}", i + 1), s.to_string()),
        })
        .collect()
}

impl Config {
    /// The port of the uncustomized (default) instance: the configured port, else 4142.
    pub fn instance_port_default(&self) -> u16 {
        if self.port_explicit { self.port } else if self.cloud { 4143 } else { 4142 }
    }
}
