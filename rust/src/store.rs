//! On-disk state under the atp home directory (ATP_HOME, default ~/.atp):
//! accounts.json (GitHub tokens), config.json (optional settings), logs and Claude settings.
use std::fs;
use std::path::PathBuf;

use serde_json::{json, Value};

use crate::codec::now_iso;

pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("ATP_HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    let user = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into());
    PathBuf::from(user).join(".atp")
}

pub fn path(name: &str) -> PathBuf {
    home_dir().join(name)
}

#[derive(Debug, Clone)]
pub struct StoredAccount {
    pub name: String,
    pub login: String,
    pub github_token: String,
    pub added_at: String,
    pub source: String,
}

pub fn load_accounts() -> Vec<StoredAccount> {
    let Ok(text) = fs::read_to_string(path("accounts.json")) else { return vec![] };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return vec![] };
    v["accounts"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    Some(StoredAccount {
                        name: x["name"].as_str()?.to_string(),
                        login: x["login"].as_str().unwrap_or("").to_string(),
                        github_token: x["github_token"].as_str()?.to_string(),
                        added_at: x["added_at"].as_str().unwrap_or("").to_string(),
                        source: x["source"].as_str().unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_accounts(accounts: &[StoredAccount]) -> std::io::Result<()> {
    fs::create_dir_all(home_dir())?;
    let list: Vec<Value> = accounts
        .iter()
        .map(|a| json!({ "name": a.name, "login": a.login, "github_token": a.github_token, "added_at": a.added_at, "source": a.source }))
        .collect();
    let tmp = path("accounts.json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(&json!({ "accounts": list }))? + "\n")?;
    fs::rename(&tmp, path("accounts.json"))
}

/// Adds or replaces (by name) an account; returns true if it replaced one.
pub fn upsert_account(name: &str, login: &str, token: &str, source: &str) -> std::io::Result<bool> {
    let mut all = load_accounts();
    let replaced = all.iter().any(|a| a.name == name);
    all.retain(|a| a.name != name);
    all.push(StoredAccount { name: name.into(), login: login.into(), github_token: token.into(), added_at: now_iso(), source: source.into() });
    save_accounts(&all)?;
    Ok(replaced)
}

pub fn remove_account(name: &str) -> std::io::Result<bool> {
    let mut all = load_accounts();
    let before = all.len();
    all.retain(|a| a.name != name);
    if all.len() == before {
        return Ok(false);
    }
    save_accounts(&all)?;
    Ok(true)
}

/// Optional ~/.atp/config.json, e.g. {"port": 4142, "models": {"opus": "gpt-6.3-astra"}}.
pub fn load_config_file() -> Value {
    fs::read_to_string(path("config.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}))
}
