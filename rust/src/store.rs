//! On-disk state under the atp home directory (ATP_HOME, default ~/.atp):
//! accounts.json (GitHub tokens), config.json (optional settings), logs and Claude settings.
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::time::{Duration, Instant};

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

/// The stored accounts. A missing file is an empty store; an unreadable or malformed file is an
/// error, so nothing ever rewrites (and loses) accounts it could not read.
pub fn load_accounts() -> Result<Vec<StoredAccount>, String> {
    let p = path("accounts.json");
    let text = match fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("cannot read {}: {e}", p.display())),
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| format!("{} is not valid JSON ({e}); fix or move it", p.display()))?;
    let list = v["accounts"].as_array().ok_or_else(|| format!("{} has no \"accounts\" list", p.display()))?;
    list.iter()
        .map(|x| {
            Ok(StoredAccount {
                name: x["name"].as_str().ok_or_else(|| format!("{}: an account without a name", p.display()))?.to_string(),
                login: x["login"].as_str().unwrap_or("").to_string(),
                github_token: x["github_token"].as_str().ok_or_else(|| format!("{}: an account without a token", p.display()))?.to_string(),
                added_at: x["added_at"].as_str().unwrap_or("").to_string(),
                source: x["source"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// Cross-process lock around read-modify-write of accounts.json (a lock file created exclusively).
struct StoreLock(PathBuf);

impl StoreLock {
    fn acquire() -> Result<StoreLock, String> {
        fs::create_dir_all(home_dir()).map_err(|e| e.to_string())?;
        let p = path("accounts.lock");
        let started = Instant::now();
        loop {
            match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
                Ok(_) => return Ok(StoreLock(p)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    // A lock older than a minute was left by a crashed process.
                    let stale = fs::metadata(&p).and_then(|m| m.modified()).map(|t| t.elapsed().unwrap_or_default() > Duration::from_secs(60)).unwrap_or(false);
                    if stale {
                        let _ = fs::remove_file(&p);
                        continue;
                    }
                    if started.elapsed() > Duration::from_secs(10) {
                        return Err(format!("{} is locked by another atp process", p.display()));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => return Err(format!("cannot lock {}: {e}", p.display())),
            }
        }
    }
}

impl Drop for StoreLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn save_accounts(accounts: &[StoredAccount]) -> Result<(), String> {
    let list: Vec<Value> = accounts
        .iter()
        .map(|a| json!({ "name": a.name, "login": a.login, "github_token": a.github_token, "added_at": a.added_at, "source": a.source }))
        .collect();
    // Unique temp file in the same directory, then an atomic rename over the store.
    let tmp = path(&format!("accounts.json.{}.tmp", std::process::id()));
    let text = serde_json::to_string_pretty(&json!({ "accounts": list })).map_err(|e| e.to_string())? + "\n";
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path("accounts.json")).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Adds or replaces (by name) an account; returns true if it replaced one.
pub fn upsert_account(name: &str, login: &str, token: &str, source: &str) -> Result<bool, String> {
    let _lock = StoreLock::acquire()?;
    let mut all = load_accounts()?;
    let replaced = all.iter().any(|a| a.name == name);
    all.retain(|a| a.name != name);
    all.push(StoredAccount { name: name.into(), login: login.into(), github_token: token.into(), added_at: now_iso(), source: source.into() });
    save_accounts(&all)?;
    Ok(replaced)
}

pub fn remove_account(name: &str) -> Result<bool, String> {
    let _lock = StoreLock::acquire()?;
    let mut all = load_accounts()?;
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

/// The local API key clients present to the proxy (`atp token` prints it). Created on first use,
/// readable only by the current user; GitHub tokens never leave atp.
pub fn local_key() -> Result<String, String> {
    let p = path("local-key");
    if let Ok(k) = fs::read_to_string(&p) {
        let k = k.trim().to_string();
        if k.len() >= 32 {
            return Ok(k);
        }
    }
    fs::create_dir_all(home_dir()).map_err(|e| e.to_string())?;
    let key = format!("atp-{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let tmp = path(&format!("local-key.{}.tmp", std::process::id()));
    fs::write(&tmp, &key).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    // Another process may have created it meanwhile: keep the first one.
    if p.exists() {
        let _ = fs::remove_file(&tmp);
        return fs::read_to_string(&p).map(|k| k.trim().to_string()).map_err(|e| e.to_string());
    }
    fs::rename(&tmp, &p).map_err(|e| e.to_string())?;
    Ok(key)
}
