use std::time::{Duration, Instant};
use tokio::sync::Mutex;

use crate::config::Config;

const TTL: Duration = Duration::from_secs(600);

/// GitHub OAuth token from `gh auth token` (or COPILOT_TOKEN), cached for 10 minutes.
pub struct TokenSource {
    cached: Mutex<Option<(String, Instant)>>,
}

impl TokenSource {
    pub fn new() -> Self {
        TokenSource { cached: Mutex::new(None) }
    }

    pub async fn get(&self, cfg: &Config, force: bool) -> Result<String, String> {
        if !cfg.static_token.is_empty() {
            return Ok(cfg.static_token.clone());
        }
        let mut guard = self.cached.lock().await;
        if let Some((tok, at)) = guard.as_ref() {
            if !force && at.elapsed() < TTL {
                return Ok(tok.clone());
            }
        }
        let mut cmd = tokio::process::Command::new("gh");
        cmd.args(["auth", "token"]);
        if !cfg.gh_user.is_empty() {
            cmd.args(["--user", &cfg.gh_user]);
        }
        let out = tokio::time::timeout(Duration::from_secs(15), cmd.output())
            .await
            .map_err(|_| "gh auth token timed out".to_string())?
            .map_err(|e| format!("gh auth token failed: {e}"))?;
        let tok = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !out.status.success() || tok.is_empty() {
            return Err(format!("gh auth token failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        *guard = Some((tok.clone(), Instant::now()));
        Ok(tok)
    }
}
