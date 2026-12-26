//! ATP Hub. Neither GitHub accounts nor the local proxy configuration participate here.
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use keyring::Entry;
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::{Deserialize, Serialize};
use tokio::time::{sleep, timeout_at, Instant};

use crate::pool::{Account, Kind};

#[path = "invite.rs"]
pub mod invite;

const MANAGE: &str = "invites:manage";
const INVITE_LOGIN: &str = "ATP Hub: run atp invite login for separate invitation authorization";

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
enum Scope {
    #[default]
    Ordinary,
    Invitations,
}

impl Scope {
    fn key(self) -> &'static str {
        match self {
            Self::Ordinary => "session-v1",
            Self::Invitations => "invitations-v1",
        }
    }
}

const CLIENT: &str = "atp-cli";
const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
const STORE_ERROR: &str =
    "ATP Hub: OS credential store unavailable or locked (no plaintext fallback)";
const INVALID: &str = "ATP Hub: invalid response";
const EXPIRED: &str = "ATP Hub: device code expired; retry login";
const DEFAULT_SERVER: &str = "https://atp.weavejam.com";
const LOGIN: &str = "ATP Hub: run atp login (or atp login --server https://your-hub.example)";
const CONTROL: Duration = Duration::from_secs(20);

#[derive(clap::Subcommand)]
pub enum Action {
    /// Sign in to ATP Hub (default) or launch the official Copilot CLI login
    Login {
        #[arg(long, conflicts_with_all = ["cloud", "server"])]
        local: bool,
        #[arg(long)]
        cloud: bool,
        /// Use a self-hosted ATP Hub instead of the official service
        #[arg(long, default_value = DEFAULT_SERVER)]
        server: String,
        #[arg(long)]
        no_browser: bool,
    },
    /// Revoke the Hub session (default) or remove an ATP-local account
    Logout {
        #[arg(long, conflicts_with = "cloud")]
        local: bool,
        #[arg(long)]
        cloud: bool,
        /// Select a named account to forget; never signs other tools out
        #[arg(long, requires = "local")]
        account: Option<String>,
    },
    /// Show the Hub identity and allowed models, or ATP-local account names
    Whoami {
        #[arg(long, conflicts_with = "cloud")]
        local: bool,
        #[arg(long)]
        cloud: bool,
    },
}

#[derive(Serialize, Deserialize)]
struct Session {
    #[serde(default)] // pre-invitation sessions are always ordinary
    scope: Scope,
    origin: String,
    token: String,
    expires: u64,
    generation: String,
}

#[derive(Deserialize)]
struct Device {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: Option<u64>,
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
    token_type: String,
    scope: Option<String>,
    expires_in: u64,
}

#[derive(Deserialize)]
struct Me {
    id: String,
    models: Vec<String>,
}

fn now() -> Result<u64, String> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| "invalid system clock".into())
}

fn origin(raw: &str) -> Result<String, String> {
    let bad = "expected an HTTPS origin or http://127.0.0.1:port / http://[::1]:port";
    let url = Url::parse(raw).map_err(|_| bad)?;
    let loopback = url.host_str().is_some_and(|h| {
        h.trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
    });
    if !(url.scheme() == "https" || (url.scheme() == "http" && loopback))
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
        || raw.contains(['@', '\\'])
        || raw.chars().any(char::is_whitespace)
    {
        return Err(bad.into());
    }
    Ok(url.origin().ascii_serialization())
}

fn verification(server: &str, raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|_| INVALID)?;
    if url.origin().ascii_serialization() != server
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !matches!(url.scheme(), "https" | "http")
    {
        return Err("ATP Hub: expected a same-origin manual verification URL".into());
    }
    Ok(url)
}

pub fn client() -> Result<Client, String> {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(CONTROL)
        .build()
        .map_err(|_| "cannot initialize ATP Hub client".into())
}

fn entry(name: &str) -> Result<Entry, String> {
    // On unsupported platforms keyring can default to an in-memory mock. Fail closed.
    if !cfg!(any(
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    )) {
        return Err(STORE_ERROR.into());
    }
    Entry::new("atp-cli.hub", name).map_err(|_| STORE_ERROR.into())
}

/// Independent key for the loopback listener, never the Hub bearer. Survives logout for `stop`.
pub fn local_key() -> Result<String, String> {
    let key = entry("loopback-v1")?;
    match key.get_password() {
        Ok(value) if value.starts_with("atp-cloud-") && value.len() >= 42 => Ok(value),
        Err(keyring::Error::NoEntry) => {
            let value = format!(
                "atp-cloud-{}{}",
                uuid::Uuid::new_v4().simple(),
                uuid::Uuid::new_v4().simple()
            );
            key.set_password(&value).map_err(|_| STORE_ERROR)?;
            Ok(value)
        }
        _ => Err(STORE_ERROR.into()),
    }
}

fn saved() -> Result<Option<Session>, String> {
    saved_for(Scope::Ordinary)
}

fn saved_for(scope: Scope) -> Result<Option<Session>, String> {
    match entry(scope.key())?.get_password() {
        Ok(raw) => {
            let s: Session =
                serde_json::from_str(&raw).map_err(|_| "invalid saved ATP Hub session")?;
            if s.scope != scope
                || origin(&s.origin)? != s.origin
                || s.token.is_empty()
                || s.generation.is_empty()
            {
                return Err("invalid saved ATP Hub session".into());
            }
            Ok(Some(s))
        }
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err(STORE_ERROR.into()),
    }
}

fn active() -> Result<Session, String> {
    let s = saved()?.ok_or(LOGIN)?;
    if s.expires <= now()? {
        return Err(LOGIN.into());
    }
    Ok(s)
}

pub fn accounts() -> Result<Vec<Arc<Account>>, String> {
    let s = active()?;
    Ok(vec![Account::new(
        "cloud",
        "",
        Kind::Cloud(s.generation),
        "",
    )])
}

/// Recheck on every request: an old daemon must neither keep using a logged-out bearer
/// nor silently switch a running client's prompts to a different Hub after a new login.
pub async fn credentials(generation: &str) -> Result<(String, String), String> {
    let s = tokio::task::spawn_blocking(active)
        .await
        .map_err(|_| STORE_ERROR)??;
    if s.generation != generation {
        return Err("ATP Hub login changed; stop and restart the --cloud instance".into());
    }
    Ok((format!("{}/v1", s.origin), s.token))
}

async fn send(request: RequestBuilder) -> Result<reqwest::Response, String> {
    request
        .timeout(CONTROL)
        .send()
        .await
        .map_err(|_| "ATP Hub request failed".into())
}

fn checked(r: reqwest::Response) -> Result<reqwest::Response, String> {
    if !r.status().is_success() {
        return Err(format!("ATP Hub: HTTP {}", r.status().as_u16()));
    }
    Ok(r)
}

async fn revoke(http: &Client, s: &Session) -> Result<(), String> {
    let r = send(
        http.post(format!("{}/oauth/revoke", s.origin))
            .bearer_auth(&s.token),
    )
    .await?;
    if r.status() != StatusCode::UNAUTHORIZED {
        checked(r)?;
    }
    Ok(())
}

async fn poll(http: &Client, server: &str, d: &Device, scope: Scope) -> Result<Session, String> {
    let mut delay = d.interval.unwrap_or(5).max(1);
    loop {
        sleep(Duration::from_secs(delay.min(d.expires_in))).await;
        let r = http
            .post(format!("{server}/oauth/token"))
            .form(&[
                ("grant_type", GRANT),
                ("client_id", CLIENT),
                ("device_code", d.device_code.as_str()),
            ])
            .timeout(CONTROL)
            .send()
            .await;
        let r = match r {
            Err(e) if e.is_timeout() => {
                delay = delay.saturating_mul(2);
                continue;
            }
            Err(_) => return Err("ATP Hub token request failed".into()),
            Ok(r) => r,
        };
        if matches!(
            r.status(),
            StatusCode::BAD_REQUEST | StatusCode::TOO_MANY_REQUESTS
        ) {
            let error = r.json::<serde_json::Value>().await.map_err(|_| INVALID)?;
            match error["error"].as_str() {
                Some("authorization_pending") => continue,
                Some("slow_down") => {
                    delay = delay.saturating_add(5);
                    continue;
                }
                Some("access_denied") => return Err("ATP Hub: access denied".into()),
                Some("expired_token") => return Err(EXPIRED.into()),
                _ => return Err("ATP Hub: device authorization failed".into()),
            }
        }
        let token: Token = checked(r)?.json().await.map_err(|_| INVALID)?;
        if token.scope.as_deref() != (scope == Scope::Invitations).then_some(MANAGE)
            || !token.token_type.eq_ignore_ascii_case("bearer")
            || token.expires_in == 0
            || token.access_token.is_empty()
            || !token.access_token.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(INVALID.into());
        }
        return Ok(Session {
            scope,
            origin: server.into(),
            token: token.access_token,
            expires: now()?.checked_add(token.expires_in).ok_or(INVALID)?,
            generation: uuid::Uuid::new_v4().to_string(),
        });
    }
}

async fn login(http: &Client, server: &str, no_browser: bool) -> Result<(), String> {
    login_for(http, server, no_browser, Scope::Ordinary).await
}

fn device_request(http: &Client, server: &str, scope: Scope) -> RequestBuilder {
    let mut form = vec![("client_id", CLIENT)];
    if scope == Scope::Invitations {
        form.push(("scope", MANAGE));
    }
    http.post(format!("{server}/oauth/device/code")).form(&form)
}

async fn login_for(
    http: &Client,
    server: &str,
    no_browser: bool,
    scope: Scope,
) -> Result<(), String> {
    let server = origin(server)?;
    if saved_for(scope)?.is_some_and(|s| s.expires > now().unwrap_or(0)) {
        return Err(match scope {
            Scope::Ordinary => "already signed in; stop --cloud instances and run atp logout first",
            Scope::Invitations => "already authorized; run atp invite logout first",
        }
        .into());
    }
    let r = send(device_request(http, &server, scope)).await?;
    let d: Device = checked(r)?.json().await.map_err(|_| INVALID)?;
    if d.device_code.is_empty()
        || d.user_code.is_empty()
        || d.user_code.len() > 128
        || !d.user_code.bytes().all(|b| b.is_ascii_graphic())
        || !(1..=86400).contains(&d.expires_in)
    {
        return Err(INVALID.into());
    }
    let deadline = Instant::now() + Duration::from_secs(d.expires_in);
    let url = verification(&server, &d.verification_uri)?;
    if scope == Scope::Invitations {
        if d.verification_uri != format!("{server}/device") {
            return Err(INVALID.into());
        }
        eprintln!("Authorize invitation management only ({MANAGE}) on {server}.");
    }
    eprintln!("Open {url} and type this code manually: {}", d.user_code);
    if !no_browser && webbrowser::open(url.as_str()).is_err() {
        eprintln!("Could not open the browser; open the address above manually.");
    }
    let session = timeout_at(deadline, poll(http, &server, &d, scope))
        .await
        .map_err(|_| EXPIRED)??;
    let raw = serde_json::to_string(&session).map_err(|_| STORE_ERROR)?;
    if entry(scope.key())
        .and_then(|e| e.set_password(&raw).map_err(|_| STORE_ERROR.into()))
        .is_err()
    {
        let _ = revoke(http, &session).await;
        return Err(STORE_ERROR.into());
    }
    match scope {
        Scope::Ordinary => println!(
            "Signed in to {server}. Run atp use cloud to set the default, or pass --cloud once."
        ),
        Scope::Invitations => println!("Authorized invitation management on {server}."),
    }
    Ok(())
}

async fn logout(http: &Client, scope: Scope) -> Result<(), String> {
    if let Some(s) = saved_for(scope)? {
        entry(scope.key())?
            .delete_credential()
            .map_err(|_| STORE_ERROR)?;
        revoke(http, &s)
            .await
            .map_err(|_| "signed out locally; remote revocation not confirmed")?;
    }
    match scope {
        Scope::Ordinary => println!("Signed out of ATP Hub."),
        Scope::Invitations => println!("Signed out of invitation management."),
    }
    Ok(())
}

pub async fn models() -> Result<Vec<String>, String> {
    let s = active()?;
    let http = client()?;
    let r = send(
        http.get(format!("{}/api/me", s.origin))
            .bearer_auth(&s.token),
    )
    .await?;
    let me: Me = checked(r)?.json().await.map_err(|_| INVALID)?;
    Ok(me.models)
}

pub fn session_status() -> Result<Option<(String, bool)>, String> {
    let now = now()?;
    Ok(saved()?.map(|s| (s.origin, s.expires > now)))
}

pub async fn sign_in_default() -> Result<(), String> {
    login(&client()?, DEFAULT_SERVER, false).await
}

pub async fn run(action: Action) -> Result<(), String> {
    let http = client()?;
    match action {
        Action::Login {
            local: true,
            no_browser,
            ..
        } => crate::onboarding::local_login(no_browser),
        Action::Login {
            server, no_browser, ..
        } => login(&http, &server, no_browser).await,
        Action::Logout {
            local: true,
            account,
            ..
        } => crate::onboarding::local_logout(account).await,
        Action::Whoami { local: true, .. } => crate::onboarding::local_identity(),
        Action::Logout { .. } => logout(&http, Scope::Ordinary).await,
        Action::Whoami { .. } => {
            let s = active()?;
            let r = send(
                http.get(format!("{}/api/me", s.origin))
                    .bearer_auth(&s.token),
            )
            .await?;
            let me: Me = checked(r)?.json().await.map_err(|_| INVALID)?;
            println!(
                "{}",
                serde_json::json!({"server": s.origin, "id": me.id, "models": me.models})
            );
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_defaults_to_official_hub_and_accepts_self_hosted() {
        use clap::Parser;
        for (args, expected) in [
            (vec!["atp", "login"], "https://atp.weavejam.com"),
            (
                vec!["atp", "login", "--server", "https://hub.example.org"],
                "https://hub.example.org",
            ),
        ] {
            let crate::Cmd::Cloud(Action::Login { server, .. }) =
                crate::Cli::try_parse_from(args).unwrap().cmd
            else {
                panic!("expected login")
            };
            assert_eq!(server, expected);
        }
    }

    #[test]
    fn only_https_or_literal_loopback_origins() {
        assert_eq!(
            origin("https://HUB.example:443/").unwrap(),
            "https://hub.example"
        );
        for good in ["http://127.0.0.1:8000", "http://[::1]:3000"] {
            assert!(origin(good).is_ok());
        }
        for bad in [
            "http://hub.example",
            "http://127.0.0.1.example",
            "http://localhost",
            "https://me@hub.example",
            "https://hub.example/v1",
            "https://hub.example/?token=x",
            "https://hub.example/#x",
            "file:///tmp",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
    }

    #[tokio::test]
    async fn proxy_modes_cannot_mix_accounts() {
        let mut cfg = crate::config::Config::cloud();
        cfg.finalize_instance();
        let id = cfg.instance.clone();
        assert!(cfg.auth_required && cfg.github_tokens.is_empty() && cfg.static_token.is_empty());
        assert!(cfg.upstream_override.is_none() && cfg.debug_log.is_none());
        assert_eq!(cfg.instance_port(), 4143);
        let http = client().unwrap();
        let local = Account::new("local", "", Kind::Static, "dummy");
        assert!(local.credentials(&cfg, &http, false).await.is_err());
        cfg.cloud = false;
        cfg.finalize_instance();
        assert_ne!(cfg.instance, id);
        let hub = Account::new("cloud", "", Kind::Cloud("dummy".into()), "");
        assert!(hub.credentials(&cfg, &http, false).await.is_err());
    }

    #[tokio::test]
    async fn hub_client_does_not_follow_redirects() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = axum::Router::new().route(
            "/start",
            axum::routing::get(|| async { axum::response::Redirect::temporary("/other") }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let response = send(client().unwrap().get(format!("http://{addr}/start")))
            .await
            .unwrap();
        task.abort();
        assert_eq!(response.status(), StatusCode::TEMPORARY_REDIRECT);
        assert!(checked(response).is_err());
    }

    #[test]
    fn manual_verification_only() {
        let hub = "https://hub.example";
        assert!(verification(hub, "https://hub.example/device").is_ok());
        for bad in [
            "https://other.example/device",
            "https://hub.example/device?user_code=x",
            "http://hub.example/device",
            "javascript:alert(1)",
        ] {
            assert!(verification(hub, bad).is_err());
        }
    }
}
