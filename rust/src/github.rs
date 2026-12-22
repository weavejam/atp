//! GitHub endpoints: OAuth device flow, user / Copilot plan info and the Copilot token exchange.
use std::time::Duration;

use serde_json::Value;

/// The OAuth app GitHub Copilot editor integrations use for the device flow.
pub const COPILOT_CLIENT_ID: &str = "Iv1.b507a08c87ecfe98";
pub const EDITOR_VERSION: &str = "vscode/1.107.0";
pub const PLUGIN_VERSION: &str = "copilot-chat/0.35.0";
pub const USER_AGENT: &str = "GitHubCopilotChat/0.35.0";

pub fn github_web() -> String {
    std::env::var("ATP_GITHUB_WEB").unwrap_or_else(|_| "https://github.com".into()).trim_end_matches('/').to_string()
}

pub fn github_api() -> String {
    std::env::var("ATP_GITHUB_API").unwrap_or_else(|_| "https://api.github.com".into()).trim_end_matches('/').to_string()
}

fn gh_headers(rb: reqwest::RequestBuilder, token: &str) -> reqwest::RequestBuilder {
    rb.header("authorization", format!("token {token}"))
        .header("accept", "application/json")
        .header("user-agent", USER_AGENT)
        .header("editor-version", EDITOR_VERSION)
        .header("editor-plugin-version", PLUGIN_VERSION)
}

async fn get_json(http: &reqwest::Client, url: &str, token: &str) -> Result<Value, (u16, String)> {
    let res = gh_headers(http.get(url), token).send().await.map_err(|e| (0, e.to_string()))?;
    let status = res.status().as_u16();
    let text = res.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err((status, text.chars().take(300).collect()));
    }
    serde_json::from_str(&text).map_err(|e| (status, e.to_string()))
}

pub struct CopilotToken {
    pub token: String,
    pub api: Option<String>,
    pub refresh_in: u64,
}

/// Exchanges a GitHub OAuth token for a short-lived Copilot token (also yields the account's API base).
pub async fn exchange(http: &reqwest::Client, github_token: &str) -> Result<CopilotToken, (u16, String)> {
    let v = get_json(http, &format!("{}/copilot_internal/v2/token", github_api()), github_token).await?;
    Ok(CopilotToken {
        token: v["token"].as_str().ok_or((200, "no token in response".to_string()))?.to_string(),
        api: v["endpoints"]["api"].as_str().map(|s| s.trim_end_matches('/').to_string()),
        refresh_in: v["refresh_in"].as_u64().unwrap_or(1500),
    })
}

pub struct AccountInfo {
    pub login: String,
    pub plan: String,
    pub premium_remaining: Option<f64>,
    pub api: Option<String>,
}

pub async fn account_info(http: &reqwest::Client, github_token: &str) -> Result<AccountInfo, String> {
    let user = get_json(http, &format!("{}/user", github_api()), github_token).await.map_err(|(s, e)| format!("GitHub /user: HTTP {s} {e}"))?;
    let cop = get_json(http, &format!("{}/copilot_internal/user", github_api()), github_token)
        .await
        .map_err(|(s, e)| format!("no Copilot access (HTTP {s}): {e}"))?;
    Ok(AccountInfo {
        login: user["login"].as_str().unwrap_or("").to_string(),
        plan: format!("{}/{}", cop["copilot_plan"].as_str().unwrap_or("?"), cop["access_type_sku"].as_str().unwrap_or("?")),
        premium_remaining: cop["quota_snapshots"]["premium_interactions"]["remaining"].as_f64(),
        api: cop["endpoints"]["api"].as_str().map(String::from),
    })
}

/// OAuth device flow: prints the code and URL, then polls until the user authorizes.
pub async fn device_flow(http: &reqwest::Client) -> Result<String, String> {
    let res = http
        .post(format!("{}/login/device/code", github_web()))
        .header("accept", "application/json")
        .form(&[("client_id", COPILOT_CLIENT_ID), ("scope", "read:user")])
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let v: Value = res.json().await.map_err(|e| e.to_string())?;
    let device_code = v["device_code"].as_str().ok_or("no device_code")?.to_string();
    let user_code = v["user_code"].as_str().unwrap_or("?");
    let uri = v["verification_uri"].as_str().unwrap_or("https://github.com/login/device");
    let mut interval = v["interval"].as_u64().unwrap_or(5);
    let expires = v["expires_in"].as_u64().unwrap_or(900);
    eprintln!("\nOpen {uri} and enter the code:  {user_code}\n(sign in with the GitHub account whose Copilot plan you want to add)\n");
    let started = std::time::Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        if started.elapsed().as_secs() > expires {
            return Err("device code expired".into());
        }
        let res = http
            .post(format!("{}/login/oauth/access_token", github_web()))
            .header("accept", "application/json")
            .form(&[("client_id", COPILOT_CLIENT_ID), ("device_code", device_code.as_str()), ("grant_type", "urn:ietf:params:oauth:grant-type:device_code")])
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let v: Value = res.json().await.map_err(|e| e.to_string())?;
        if let Some(tok) = v["access_token"].as_str() {
            return Ok(tok.to_string());
        }
        match v["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => interval += 5,
            Some(e) => return Err(format!("device flow failed: {e}")),
            None => {}
        }
    }
}
