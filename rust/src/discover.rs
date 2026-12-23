//! Finds GitHub tokens that this machine is already signed in with, for use without any atp setup:
//! Copilot CLI (OS credential store), the VS Code Copilot extension (apps.json / hosts.json), the
//! GitHub CLI (every logged-in user) and environment variables. Every token is verified with
//! GitHub; one token per login is kept (sources in that priority order), and only logins with
//! Copilot access survive.
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use crate::github;

#[derive(Clone, Debug)]
pub struct Found {
    /// copilot-cli, vscode, gh, env:NAME
    pub source: String,
    pub token: String,
    pub login_hint: String,
}

fn dbg_line(msg: &str) {
    if std::env::var("ATP_DEBUG").map_or(false, |v| v == "1") {
        eprintln!("atp[discover] {msg}");
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into()))
}

/// Reads JSON, tolerating whole-line // comments (Copilot CLI writes JSONC).
fn read_json(p: &PathBuf) -> Option<Value> {
    let text = std::fs::read_to_string(p).ok()?;
    let stripped: String = text.lines().filter(|l| !l.trim_start().starts_with("//")).collect::<Vec<_>>().join("
");
    match serde_json::from_str(&stripped) {
        Ok(v) => Some(v),
        Err(e) => {
            dbg_line(&format!("{}: {e}", p.display()));
            None
        }
    }
}

async fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = tokio::time::timeout(Duration::from_secs(10), tokio::process::Command::new(cmd).args(args).output()).await.ok()?.ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

/// Copilot CLI: logins in ~/.copilot/config.json, tokens in the OS credential store under
/// service "copilot-cli", account "<host>:<login>".
async fn copilot_cli() -> Vec<Found> {
    let Some(cfg) = read_json(&home().join(".copilot").join("config.json")) else { return vec![] };
    let mut users: Vec<(String, String)> = cfg["loggedInUsers"]
        .as_array()
        .map(|a| a.iter().filter_map(|u| Some((u["host"].as_str()?.to_string(), u["login"].as_str()?.to_string()))).collect())
        .unwrap_or_default();
    if let (Some(h), Some(l)) = (cfg["lastLoggedInUser"]["host"].as_str(), cfg["lastLoggedInUser"]["login"].as_str()) {
        if !users.iter().any(|(_, x)| x == l) {
            users.push((h.into(), l.into()));
        }
    }
    let mut out = vec![];
    dbg_line(&format!("copilot-cli: logins {users:?}"));
    for (host, login) in users.into_iter().filter(|(h, _)| h.contains("github.com")) {
        let account = format!("{host}:{login}");
        match credential_store("copilot-cli", &account).await {
            Some(token) => out.push(Found { source: "copilot-cli".into(), token, login_hint: login }),
            None => dbg_line(&format!("copilot-cli: no stored credential for {account}")),
        }
    }
    out
}

#[cfg(windows)]
async fn credential_store(service: &str, account: &str) -> Option<String> {
    win_cred::read(&format!("{service}/{account}"))
}

#[cfg(target_os = "macos")]
async fn credential_store(service: &str, account: &str) -> Option<String> {
    run("security", &["find-generic-password", "-s", service, "-a", account, "-w"]).await
}

#[cfg(all(unix, not(target_os = "macos")))]
async fn credential_store(service: &str, account: &str) -> Option<String> {
    run("secret-tool", &["lookup", "service", service, "account", account]).await
}

/// VS Code Copilot extension: {config}/github-copilot/{apps,hosts}.json with oauth_token + user.
fn vscode() -> Vec<Found> {
    let dir = if cfg!(windows) {
        std::env::var("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|_| home().join("AppData").join("Local"))
    } else {
        std::env::var("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|_| home().join(".config"))
    }
    .join("github-copilot");
    let mut out = vec![];
    for f in ["apps.json", "hosts.json"] {
        let Some(Value::Object(map)) = read_json(&dir.join(f)) else { continue };
        for (key, v) in map {
            if !key.starts_with("github.com") {
                continue;
            }
            if let Some(tok) = v["oauth_token"].as_str() {
                out.push(Found { source: "vscode".into(), token: tok.into(), login_hint: v["user"].as_str().unwrap_or("").into() });
            }
        }
    }
    out
}

/// GitHub CLI: every account `gh auth status` lists for github.com.
async fn gh_cli() -> Vec<Found> {
    let Ok(out) = tokio::time::timeout(Duration::from_secs(10), tokio::process::Command::new("gh").args(["auth", "status", "--hostname", "github.com"]).output()).await else { return vec![] };
    let Ok(out) = out else { return vec![] };
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    let mut users: Vec<String> = text.lines().filter_map(|l| l.split(" account ").nth(1)).filter_map(|r| r.split_whitespace().next()).map(String::from).collect();
    users.dedup();
    let mut found = vec![];
    for u in users {
        if let Some(token) = run("gh", &["auth", "token", "--hostname", "github.com", "--user", &u]).await {
            found.push(Found { source: "gh".into(), token, login_hint: u });
        }
    }
    found
}

fn env_tokens() -> Vec<Found> {
    ["COPILOT_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"]
        .iter()
        .filter_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()).map(|t| Found { source: format!("env:{n}"), token: t, login_hint: String::new() }))
        .collect()
}

/// All local candidates, highest priority first (unverified, may contain duplicates).
pub async fn candidates() -> Vec<Found> {
    let mut all = copilot_cli().await;
    all.extend(vscode());
    all.extend(gh_cli().await);
    all.extend(env_tokens());
    let mut seen = std::collections::HashSet::new();
    all.retain(|f| seen.insert(f.token.clone()));
    all
}

pub struct Verified {
    pub found: Found,
    pub login: String,
    pub plan: String,
    pub premium_remaining: Option<f64>,
}

pub enum Outcome {
    Usable(Verified),
    /// Same login as a higher-priority token.
    Duplicate(Found, String),
    Rejected(Found, String),
}

/// Verifies candidates with GitHub (in parallel) and keeps one token per login.
pub async fn verify(http: &reqwest::Client, cands: Vec<Found>) -> Vec<Outcome> {
    let checks: Vec<_> = cands
        .into_iter()
        .map(|f| {
            let http = http.clone();
            tokio::spawn(async move {
                let r = tokio::time::timeout(Duration::from_secs(20), github::account_info(&http, &f.token)).await.unwrap_or_else(|_| Err("timed out".into()));
                (f, r)
            })
        })
        .collect();
    let mut by_login: HashMap<String, ()> = HashMap::new();
    let mut out = vec![];
    for c in checks {
        let Ok((f, r)) = c.await else { continue };
        match r {
            Ok(info) if by_login.contains_key(&info.login) => out.push(Outcome::Duplicate(f, info.login)),
            Ok(info) => {
                by_login.insert(info.login.clone(), ());
                out.push(Outcome::Usable(Verified { found: f, login: info.login, plan: info.plan, premium_remaining: info.premium_remaining }));
            }
            Err(e) => out.push(Outcome::Rejected(f, e)),
        }
    }
    out
}

#[cfg(windows)]
mod win_cred {
    use std::ffi::c_void;

    #[repr(C)]
    struct Credential {
        flags: u32,
        kind: u32,
        target_name: *mut u16,
        comment: *mut u16,
        last_written: [u32; 2],
        blob_size: u32,
        blob: *mut u8,
        persist: u32,
        attribute_count: u32,
        attributes: *mut c_void,
        target_alias: *mut u16,
        user_name: *mut u16,
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CredReadW(target: *const u16, kind: u32, flags: u32, out: *mut *mut Credential) -> i32;
        fn CredFree(buf: *mut c_void);
    }

    const CRED_TYPE_GENERIC: u32 = 1;

    /// The secret of a generic Windows credential (keytar stores UTF-8; accept UTF-16 too).
    pub fn read(target: &str) -> Option<String> {
        let wide: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
        let mut cred: *mut Credential = std::ptr::null_mut();
        unsafe {
            if CredReadW(wide.as_ptr(), CRED_TYPE_GENERIC, 0, &mut cred) == 0 || cred.is_null() {
                super::dbg_line(&format!("CredReadW({target}) failed: {}", std::io::Error::last_os_error()));
                return None;
            }
            let c = &*cred;
            let bytes = std::slice::from_raw_parts(c.blob, c.blob_size as usize).to_vec();
            CredFree(cred as *mut c_void);
            let utf8 = String::from_utf8(bytes.clone()).ok().filter(|s| s.is_ascii() && !s.is_empty());
            utf8.or_else(|| {
                let u16s: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                String::from_utf16(&u16s).ok()
            })
            .map(|s| s.trim_end_matches('\0').trim().to_string())
            .filter(|s| !s.is_empty())
        }
    }
}
