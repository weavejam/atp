//! Copilot accounts at runtime: credentials, supported models, health, and session-sticky selection.
//!
//! Selection keeps each (session, upstream model) on one account so Copilot's prompt cache stays
//! warm: the first request picks, among healthy accounts that serve the model, the one with the
//! highest rendezvous hash of (key, account) — stable across restarts and when accounts are
//! added — and remembers it. A session only moves when its account fails (rate limit, quota,
//! auth, model not available), and then it stays on the new account.
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::codec::sha256_hex;
use crate::config::Config;
use crate::github;

pub const DEFAULT_COPILOT_API: &str = "https://api.githubcopilot.com";
const STICKY_TTL: Duration = Duration::from_secs(12 * 3600);
const STICKY_MAX: usize = 50_000;
const MODELS_TTL: Duration = Duration::from_secs(3600);
const MODELS_RETRY: Duration = Duration::from_secs(60);
const UNSUPPORTED_TTL: Duration = Duration::from_secs(3600);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// COPILOT_TOKEN: used as is (tests, scripts).
    Static,
    /// `gh auth token [--user]` of the GitHub CLI, refreshed every 10 minutes.
    GhCli(String),
    /// A stored GitHub OAuth token, exchanged for a Copilot token.
    Stored,
    /// Opaque login generation, never a bearer.
    Cloud(String),
}

#[derive(Clone)]
pub struct Cred {
    pub bearer: String,
    pub base: String,
    /// Exchanged Copilot tokens want editor headers.
    pub editor_headers: bool,
    refresh_at: Instant,
}

#[derive(Default)]
struct Health {
    cooldown_until: Option<Instant>,
    last_error: Option<String>,
    in_flight: u32,
    requests: u64,
    failures: u64,
    models: Option<HashSet<String>>,
    models_at: Option<Instant>,
    models_refreshing: bool,
    models_next_attempt: Option<Instant>,
    /// model -> when it was found unavailable on this account (expires after UNSUPPORTED_TTL)
    unsupported: HashMap<String, Instant>,
}

pub struct Account {
    pub name: String,
    login: Mutex<String>,
    kind: Kind,
    github_token: String,
    cred: tokio::sync::Mutex<Option<Cred>>,
    health: Mutex<Health>,
}

pub struct Lease {
    pub account: Arc<Account>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut h = self.account.health.lock().unwrap();
        h.in_flight = h.in_flight.saturating_sub(1);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FailureKind {
    RateLimited,
    Quota,
    Auth,
    ModelUnavailable,
    Unreachable,
}

pub enum Failure {
    RateLimited(Option<Duration>),
    Quota,
    Auth,
    ModelUnavailable,
    Unreachable,
}

impl Failure {
    pub fn kind(&self) -> FailureKind {
        match self {
            Failure::RateLimited(_) => FailureKind::RateLimited,
            Failure::Quota => FailureKind::Quota,
            Failure::Auth => FailureKind::Auth,
            Failure::ModelUnavailable => FailureKind::ModelUnavailable,
            Failure::Unreachable => FailureKind::Unreachable,
        }
    }
}

impl Account {
    pub fn new(name: &str, login: &str, kind: Kind, github_token: &str) -> Arc<Account> {
        Arc::new(Account {
            name: name.into(),
            login: Mutex::new(login.into()),
            kind,
            github_token: github_token.into(),
            cred: tokio::sync::Mutex::new(None),
            health: Mutex::new(Health::default()),
        })
    }

    pub fn same_credentials(&self, other: &Account) -> bool {
        self.name == other.name && self.github_token == other.github_token && self.kind == other.kind
    }

    /// Credentials for the upstream API, refreshed when due (or when `force`). Bounded in time,
    /// so a stalled GitHub call cannot hold the credential lock indefinitely.
    pub async fn credentials(&self, cfg: &Config, http: &reqwest::Client, force: bool) -> Result<Cred, String> {
        if cfg.cloud != matches!(self.kind, Kind::Cloud(_)) {
            return Err("account and proxy modes do not match".into());
        }
        let mut slot = self.cred.lock().await;
        if let Some(c) = slot.as_ref() {
            if !force && Instant::now() < c.refresh_at {
                return Ok(c.clone());
            }
        }
        let default_base = cfg.upstream_override.clone().unwrap_or_else(|| DEFAULT_COPILOT_API.into());
        let cred = match &self.kind {
            Kind::Cloud(generation) => {
                let (base, bearer) = crate::cloud::credentials(generation).await?;
                return Ok(Cred { bearer, base, editor_headers: false, refresh_at: Instant::now() });
            }
            Kind::Static => Cred { bearer: self.github_token.clone(), base: default_base, editor_headers: false, refresh_at: Instant::now() + Duration::from_secs(86_400 * 365) },
            Kind::GhCli(user) => {
                let mut cmd = tokio::process::Command::new("gh");
                cmd.args(["auth", "token"]);
                if !user.is_empty() {
                    cmd.args(["--user", user]);
                }
                let out = tokio::time::timeout(Duration::from_secs(15), cmd.output()).await.map_err(|_| "gh auth token timed out".to_string())?.map_err(|e| format!("gh: {e}"))?;
                let tok = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if tok.is_empty() {
                    return Err(format!("gh auth token failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
                }
                Cred { bearer: tok, base: default_base, editor_headers: false, refresh_at: Instant::now() + Duration::from_secs(600) }
            }
            Kind::Stored => match tokio::time::timeout(CONTROL_TIMEOUT, github::exchange(http, &self.github_token)).await {
                Ok(Ok(t)) => Cred {
                    bearer: t.token,
                    base: cfg.upstream_override.clone().or(t.api).unwrap_or(default_base),
                    editor_headers: true,
                    refresh_at: Instant::now() + Duration::from_secs(t.refresh_in.saturating_sub(120).max(60)),
                },
                // Exchange refused (e.g. a gh CLI token, which the exchange endpoint rejects): the
                // GitHub token itself works as a bearer; a bad token fails at the API instead.
                Ok(Err(_)) => Cred { bearer: self.github_token.clone(), base: default_base, editor_headers: true, refresh_at: Instant::now() + Duration::from_secs(600) },
                Err(_) => return Err("Copilot token exchange timed out".into()),
            },
        };
        *slot = Some(cred.clone());
        Ok(cred)
    }

    fn healthy(&self, now: Instant) -> bool {
        self.health.lock().unwrap().cooldown_until.map_or(true, |t| t <= now)
    }

    /// Some(false) only when we know this account cannot serve `model`.
    fn serves(&self, model: &str) -> Option<bool> {
        let h = self.health.lock().unwrap();
        if h.unsupported.get(model).map_or(false, |t| t.elapsed() < UNSUPPORTED_TTL) {
            return Some(false);
        }
        h.models.as_ref().map(|m| m.contains(model))
    }

    pub async fn refresh_models(&self, cfg: &Config, http: &reqwest::Client) -> Result<usize, String> {
        let result = tokio::time::timeout(CONTROL_TIMEOUT, self.fetch_models(cfg, http)).await.unwrap_or_else(|_| Err("models: timed out".into()));
        let mut h = self.health.lock().unwrap();
        h.models_refreshing = false;
        match result {
            Ok(ids) => {
                let n = ids.len();
                // Fresh evidence overrides earlier "not available" verdicts for listed models.
                h.unsupported.retain(|m, _| !ids.contains(m));
                h.models = Some(ids);
                h.models_at = Some(Instant::now());
                h.models_next_attempt = None;
                Ok(n)
            }
            Err(e) => {
                h.models_next_attempt = Some(Instant::now() + MODELS_RETRY);
                Err(e)
            }
        }
    }

    async fn fetch_models(&self, cfg: &Config, http: &reqwest::Client) -> Result<HashSet<String>, String> {
        let cred = self.credentials(cfg, http, false).await?;
        let mut rb = http.get(format!("{}/models", cred.base)).bearer_auth(&cred.bearer);
        if !cfg.cloud {
            rb = rb.header("copilot-integration-id", &cfg.integration_id);
        }
        if cred.editor_headers {
            rb = rb.header("editor-version", github::EDITOR_VERSION).header("editor-plugin-version", github::PLUGIN_VERSION);
        }
        let res = rb.send().await.map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("models: HTTP {}", res.status()));
        }
        let v: Value = res.json().await.map_err(|e| e.to_string())?;
        Ok(v["data"]
            .as_array()
            .map(|a| a.iter().filter(|m| m["supported_endpoints"].as_array().map_or(true, |e| e.iter().any(|x| x == "/responses"))).filter_map(|m| m["id"].as_str().map(String::from)).collect())
            .unwrap_or_default())
    }

    /// Claims the right to refresh the model list now (single flight, backoff after failures).
    fn claim_models_refresh(&self) -> bool {
        let mut h = self.health.lock().unwrap();
        let stale = h.models_at.map_or(true, |t| t.elapsed() > MODELS_TTL);
        let allowed = h.models_next_attempt.map_or(true, |t| Instant::now() >= t);
        if !stale || !allowed || h.models_refreshing {
            return false;
        }
        h.models_refreshing = true;
        true
    }

    pub fn model_ids(&self) -> Vec<String> {
        let mut v: Vec<String> = self.health.lock().unwrap().models.clone().unwrap_or_default().into_iter().collect();
        v.sort();
        v
    }

    /// Records a failure; cooldowns only ever extend (a short one never cuts a longer one short).
    pub fn note_failure(&self, f: &Failure, model: &str, detail: &str) {
        let mut h = self.health.lock().unwrap();
        h.failures += 1;
        h.last_error = Some(detail.chars().take(200).collect());
        let cool = match f {
            Failure::RateLimited(ra) => Some(ra.unwrap_or(Duration::from_secs(60)).min(Duration::from_secs(86_400))),
            Failure::Quota => Some(Duration::from_secs(3600)),
            Failure::Auth => Some(Duration::from_secs(600)),
            Failure::Unreachable => Some(Duration::from_secs(30)),
            Failure::ModelUnavailable => {
                h.unsupported.insert(model.to_string(), Instant::now());
                None
            }
        };
        if let Some(d) = cool {
            let until = Instant::now() + d;
            h.cooldown_until = Some(h.cooldown_until.map_or(until, |cur| cur.max(until)));
        }
    }

    /// A successful request: clears the cooldown and counts as evidence the model is served.
    pub fn note_success(&self, model: &str) {
        let mut h = self.health.lock().unwrap();
        h.requests += 1;
        h.last_error = None;
        h.cooldown_until = None;
        h.unsupported.remove(model);
        if let Some(m) = h.models.as_mut() {
            m.insert(model.to_string());
        }
    }

    pub fn login(&self) -> String {
        self.login.lock().unwrap().clone()
    }

    /// Fills in the GitHub login of accounts given only as a token (--github-token).
    async fn resolve_login(&self, http: &reqwest::Client) {
        if !self.login().is_empty() || self.kind != Kind::Stored {
            return;
        }
        if let Ok(Ok(info)) = tokio::time::timeout(CONTROL_TIMEOUT, github::account_info(http, &self.github_token)).await {
            *self.login.lock().unwrap() = info.login;
        }
    }

    pub fn status(&self, models: &[(String, String)]) -> Value {
        let h = self.health.lock().unwrap();
        let now = Instant::now();
        let cooldown = h.cooldown_until.filter(|t| *t > now).map(|t| ceil_secs(t - now));
        let serves: serde_json::Map<String, Value> = models
            .iter()
            .map(|(fam, m)| {
                let v = if h.unsupported.get(m).map_or(false, |t| t.elapsed() < UNSUPPORTED_TTL) { json!(false) } else { h.models.as_ref().map_or(Value::Null, |s| json!(s.contains(m))) };
                (fam.clone(), v)
            })
            .collect();
        json!({
            "name": self.name, "login": self.login(),
            "kind": match &self.kind { Kind::Static => "static", Kind::GhCli(_) => "gh-cli", Kind::Stored => "stored", Kind::Cloud(_) => "cloud" },
            "healthy": cooldown.is_none(), "cooldownSecs": cooldown, "inFlight": h.in_flight,
            "requests": h.requests, "failures": h.failures, "lastError": h.last_error,
            "modelsKnown": h.models.as_ref().map(HashSet::len), "serves": serves,
        })
    }
}

pub fn ceil_secs(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

struct Sticky {
    map: HashMap<String, (String, Instant)>,
    last_sweep: Instant,
}

pub struct Pool {
    accounts: std::sync::RwLock<Vec<Arc<Account>>>,
    sticky: Mutex<Sticky>,
}

fn score(key: &str, account: &str) -> u64 {
    u64::from_str_radix(&sha256_hex(&format!("{key}\u{1f}{account}"))[..16], 16).unwrap_or(0)
}

impl Pool {
    pub fn new(accounts: Vec<Arc<Account>>) -> Pool {
        Pool { accounts: std::sync::RwLock::new(accounts), sticky: Mutex::new(Sticky { map: HashMap::new(), last_sweep: Instant::now() }) }
    }

    pub fn accounts(&self) -> Vec<Arc<Account>> {
        self.accounts.read().unwrap().clone()
    }

    /// Replaces the account set, keeping the runtime state (credentials, health) of accounts that stay.
    pub fn set_accounts(&self, fresh: Vec<Arc<Account>>) {
        let mut cur = self.accounts.write().unwrap();
        let merged: Vec<Arc<Account>> = fresh.into_iter().map(|f| cur.iter().find(|c| c.same_credentials(&f)).cloned().unwrap_or(f)).collect();
        *cur = merged;
    }

    /// Whether some healthy account outside `exclude` could serve `model` (no side effects).
    pub fn has_candidate(&self, model: &str, exclude: &HashSet<String>) -> bool {
        let now = Instant::now();
        self.accounts.read().unwrap().iter().any(|a| !exclude.contains(&a.name) && a.serves(model) != Some(false) && a.healthy(now))
    }

    /// Prefetches every account's model list (bounded wait), so the first requests route correctly.
    pub async fn warm_up(self: &Arc<Self>, cfg: &Config, http: &reqwest::Client) {
        let tasks: Vec<_> = self
            .accounts()
            .into_iter()
            .map(|a| {
                let (cfg, http) = (cfg.clone(), http.clone());
                tokio::spawn(async move {
                    a.health.lock().unwrap().models_refreshing = true;
                    match a.refresh_models(&cfg, &http).await {
                        Ok(n) => {
                            a.resolve_login(&http).await;
                            eprintln!("  account {:<14} {:<22} {n} models", a.name, a.login());
                        }
                        Err(e) => eprintln!("  account {:<14} {:<22} not ready: {e}", a.name, a.login()),
                    }
                })
            })
            .collect();
        for t in tasks {
            let _ = t.await;
        }
    }

    /// Refreshes stale model lists in the background: at most one refresh per account at a time,
    /// and not again until MODELS_RETRY after a failure.
    pub fn refresh_stale_models(self: &Arc<Self>, cfg: &Config, http: &reqwest::Client) {
        for a in self.accounts() {
            if a.claim_models_refresh() {
                let (cfg, http) = (cfg.clone(), http.clone());
                tokio::spawn(async move {
                    let _ = a.refresh_models(&cfg, &http).await;
                });
            }
        }
    }

    /// Picks the account for `key` (session + model), skipping `exclude`. Err(Some(d)) when every
    /// account that serves the model is cooling down (d = soonest recovery); Err(None) when no
    /// account serves it at all.
    pub fn pick(&self, key: &str, model: &str, exclude: &HashSet<String>) -> Result<Lease, Option<Duration>> {
        let all = self.accounts();
        let mut sticky = self.sticky.lock().unwrap();
        let now = Instant::now();
        let usable = |a: &Arc<Account>| !exclude.contains(&a.name) && a.serves(model) != Some(false) && a.healthy(now);

        // 1. The session's current account, as long as it is usable (unknown model lists keep it).
        let current = sticky
            .map
            .get(key)
            .filter(|(_, t)| t.elapsed() < STICKY_TTL)
            .and_then(|(name, _)| all.iter().find(|a| &a.name == name))
            .filter(|a| usable(a))
            .cloned();
        let chosen = match current {
            Some(a) => a,
            None => {
                // 2. A new choice: prefer accounts known to serve the model over unknown ones.
                let healthy: Vec<&Arc<Account>> = all.iter().filter(|a| usable(a)).collect();
                if healthy.is_empty() {
                    let soonest = all
                        .iter()
                        .filter(|a| a.serves(model) != Some(false))
                        .filter_map(|a| a.health.lock().unwrap().cooldown_until)
                        .filter(|t| *t > now)
                        .min()
                        .map(|t| t.saturating_duration_since(now));
                    return Err(soonest);
                }
                let known: Vec<&Arc<Account>> = healthy.iter().copied().filter(|a| a.serves(model) == Some(true)).collect();
                let pool = if known.is_empty() { healthy } else { known };
                (*pool.iter().max_by_key(|a| score(key, &a.name)).unwrap()).clone()
            }
        };
        sticky.map.insert(key.to_string(), (chosen.name.clone(), now));
        if sticky.map.len() > STICKY_MAX || (sticky.map.len() > 1000 && sticky.last_sweep.elapsed() > Duration::from_secs(60)) {
            sticky.map.retain(|_, (_, t)| t.elapsed() < STICKY_TTL);
            if sticky.map.len() > STICKY_MAX {
                // Still too many live sessions: drop the least recently used half.
                let mut ages: Vec<Instant> = sticky.map.values().map(|(_, t)| *t).collect();
                ages.sort();
                let cutoff = ages[ages.len() / 2];
                sticky.map.retain(|_, (_, t)| *t >= cutoff);
            }
            sticky.last_sweep = Instant::now();
        }
        chosen.health.lock().unwrap().in_flight += 1;
        drop(sticky);
        Ok(Lease { account: chosen })
    }

    pub fn sticky_counts(&self) -> HashMap<String, usize> {
        let mut out = HashMap::new();
        for (name, t) in self.sticky.lock().unwrap().map.values() {
            if t.elapsed() < STICKY_TTL {
                *out.entry(name.clone()).or_insert(0) += 1;
            }
        }
        out
    }
}

/// Classifies an upstream error response as an account problem (fail over) or a request problem.
pub fn classify(status: u16, body: &str, retry_after: Option<Duration>, model: &str) -> Option<Failure> {
    let b = body.to_lowercase();
    let quota = b.contains("quota") || b.contains("insufficient_quota") || b.contains("usage limit");
    match status {
        429 if quota && !b.contains("rate") => Some(Failure::Quota),
        429 => Some(Failure::RateLimited(retry_after)),
        402 => Some(Failure::Quota),
        401 => Some(Failure::Auth),
        403 if quota => Some(Failure::Quota),
        403 => Some(Failure::Auth),
        // Only explicit model-availability signals: a generic "not supported" (e.g. an unsupported
        // parameter) is the request's fault and must not mark the model unavailable.
        400 | 404
            if b.contains("model_not_supported")
                || b.contains("no model endpoints")
                || b.contains("model_not_found")
                || (b.contains(&model.to_lowercase()) && (b.contains("not supported") || b.contains("not available") || b.contains("not found"))) =>
        {
            Some(Failure::ModelUnavailable)
        }
        _ => None,
    }
}
