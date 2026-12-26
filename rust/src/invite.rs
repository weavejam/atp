//! Invitation credentials are terminal-only. Never follow or open a pasted URL.
use super::{
    active, client, login_for, logout, now, saved_for, send, Scope, Session, DEFAULT_SERVER,
    INVALID, INVITE_LOGIN, LOGIN,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use reqwest::{RequestBuilder, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::{self, IsTerminal};

const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
const BAD: &str = "Invalid invitation format, checksum or Hub origin";
const TERMINAL: &str = "Use a private interactive terminal without redirection";

#[derive(clap::Subcommand)]
pub enum Action {
    /// Authorize invitation management separately (invites:manage)
    Login {
        #[arg(long, default_value = DEFAULT_SERVER)]
        server: String,
        #[arg(long)]
        no_browser: bool,
    },
    /// Sign out of invitation management only
    Logout,
    /// Issue one-time invitations; shown once in a private terminal
    Create(Create),
    /// Show metadata only, never credentials
    List,
    /// Cancel a pending invitation by ID
    Revoke { id: String },
}

#[derive(clap::Args, Serialize)]
pub struct Create {
    #[arg(long)]
    name: String,
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=20))]
    count: u8,
    /// Redemption window, not the duration of access
    #[arg(long, default_value_t = 7, value_parser = clap::value_parser!(u8).range(1..=30))]
    days: u8,
    #[arg(long)]
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<String>,
    #[arg(long, value_delimiter = ',')]
    #[serde(skip_serializing_if = "Vec::is_empty")]
    models: Vec<String>,
    /// Daily limit per model (default: unchanged)
    #[arg(long, value_name = "N", value_parser = clap::value_parser!(u64).range(1..))]
    #[serde(skip_serializing_if = "Option::is_none")]
    daily_limit: Option<u64>,
}

fn credential(server: &str, raw: &str) -> Result<String, &'static str> {
    if raw.len() > 4096 {
        return Err(BAD);
    }
    let raw = raw.trim();
    if let Some(fragment) = raw.strip_prefix(&format!("{server}/invite#")) {
        let mut parts = fragment.split('.');
        let (Some("v1"), Some(payload), Some(sig), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return Err(BAD);
        };
        // Only validate encoding here. The trusted Hub authenticates both segments.
        if payload.is_empty()
            || URL_SAFE_NO_PAD.decode(payload).is_err()
            || sig.len() != 86
            || URL_SAFE_NO_PAD.decode(sig).map_err(|_| BAD)?.len() != 64
        {
            return Err(BAD);
        }
        return Ok(fragment.into());
    }
    if raw.len() > 128 {
        return Err(BAD);
    }
    let compact: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    // A prefixless body may itself start with ATP.
    let value = if compact.len() == 21 {
        compact.strip_prefix("ATP").ok_or(BAD)?
    } else {
        &compact
    };
    if value.len() != 18 || !value.bytes().all(|c| ALPHABET.contains(&c)) {
        return Err(BAD);
    }
    let (body, check) = value.split_at(16);
    let hash = Sha256::digest(format!("ATP:{body}"));
    let bits = u16::from_be_bytes([hash[0], hash[1]]) as usize;
    if check.as_bytes() != [ALPHABET[bits >> 11], ALPHABET[(bits >> 6) & 31]] {
        return Err(BAD);
    }
    Ok(format!(
        "ATP-{}-{}-{}-{}-{check}",
        &body[..4],
        &body[4..8],
        &body[8..12],
        &body[12..]
    ))
}

fn terminal() -> Result<(), String> {
    if io::stdin().is_terminal() && io::stdout().is_terminal() && io::stderr().is_terminal() {
        Ok(())
    } else {
        Err(TERMINAL.into())
    }
}

async fn execute(request: RequestBuilder, scope: Scope, expected: u16) -> Result<Response, String> {
    let response = send(request).await?;
    let status = response.status().as_u16();
    if status == expected || (expected == 201 && status == 200) {
        return Ok(response);
    }
    // Error bodies are untrusted and may echo the credential or bearer.
    Err(match (scope, status) {
        (Scope::Ordinary, 400) => "Invitation could not be redeemed",
        (Scope::Ordinary, 401) => LOGIN,
        (Scope::Ordinary, 403) => "Activation disabled for this account",
        (Scope::Invitations, 401 | 403) => INVITE_LOGIN,
        (_, 429) => "Rate limited; try again later",
        _ => {
            return Err(format!(
                "ATP Hub: invitation request failed (HTTP {status})"
            ))
        }
    }
    .into())
}

async fn redeem(session: &Session, value: &str) -> Result<(), String> {
    if session.scope != Scope::Ordinary {
        return Err(LOGIN.into());
    }
    let request = client()?
        .post(format!("{}/api/invitations/redeem", session.origin))
        .bearer_auth(&session.token)
        .header("X-ATP-Action", "redeem")
        .json(&json!({"credential":value}));
    let result: serde_json::Value = execute(request, session.scope, 200)
        .await?
        .json()
        .await
        .map_err(|_| INVALID)?;
    if result["ok"] != true {
        return Err(INVALID.into());
    }
    Ok(())
}

pub async fn activate() -> Result<(), String> {
    terminal()?;
    let session = active()?;
    eprintln!("Activate the current account on {}.", session.origin);
    let raw =
        rpassword::prompt_password("Invitation code or link (hidden): ").map_err(|_| TERMINAL)?;
    let value = credential(&session.origin, &raw)?;
    let answer = rpassword::prompt_password(format!(
        "Redeem once on {}? Type yes to confirm (hidden): ",
        session.origin
    ))
    .map_err(|_| TERMINAL)?;
    if answer != "yes" {
        return Err("Activation cancelled".into());
    }
    redeem(&session, &value).await?;
    println!("Activated. Run atp whoami to check access.");
    Ok(())
}

#[derive(Deserialize)]
struct Batch<T> {
    invitations: Vec<T>,
}

#[derive(Deserialize)]
struct Issued {
    id: String,
    code: String,
    link: String,
    expires_at: u64,
}

// Explicit allowlist: never dump raw server JSON, even if new fields are added.
#[derive(Deserialize, Serialize)]
struct Metadata {
    id: String,
    name: String,
    created_at: u64,
    expires_at: u64,
    status: String,
    redeemed_by: Option<String>,
    redeemed_at: Option<u64>,
    email_bound: bool,
    models: Vec<String>,
    daily_limit: Option<u64>,
}

fn management() -> Result<Session, String> {
    let session = saved_for(Scope::Invitations)?.ok_or(INVITE_LOGIN)?;
    if session.expires <= now()? {
        return Err(INVITE_LOGIN.into());
    }
    Ok(session)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

async fn manage(session: &Session, action: Action) -> Result<String, String> {
    if session.scope != Scope::Invitations {
        return Err(INVITE_LOGIN.into());
    }
    let url = format!("{}/api/invitations", session.origin);
    let http = client()?;
    let write = |url: &str| {
        http.post(url)
            .bearer_auth(&session.token)
            .header("X-ATP-Action", "invite")
    };
    match action {
        Action::List => {
            let request = http.get(url).bearer_auth(&session.token);
            let batch: Batch<Metadata> = execute(request, session.scope, 200)
                .await?
                .json()
                .await
                .map_err(|_| INVALID)?;
            Ok(json!({"invitations": batch.invitations}).to_string())
        }
        Action::Revoke { id } => {
            if !valid_id(&id) {
                return Err("Invalid invitation ID".into());
            }
            execute(
                write(&format!("{url}/{id}/revoke")).json(&json!({})),
                session.scope,
                204,
            )
            .await?;
            Ok("Invitation revoked.".into())
        }
        Action::Create(opts) => {
            if opts.name.trim().is_empty()
                || opts.models.iter().any(|s| s.trim().is_empty())
                || opts.email.as_ref().is_some_and(|s| s.trim().is_empty())
            {
                return Err(
                    "Expected non-empty invitation name, model IDs and email when supplied".into(),
                );
            }
            let batch: Batch<Issued> = execute(write(&url).json(&opts), session.scope, 201)
                .await?
                .json()
                .await
                .map_err(|_| INVALID)?;
            if batch.invitations.len() != opts.count as usize {
                return Err(INVALID.into());
            }
            for item in &batch.invitations {
                let fragment = credential(&session.origin, &item.link).map_err(|_| INVALID)?;
                if !valid_id(&item.id)
                    || credential(&session.origin, &item.code).map_err(|_| INVALID)? != item.code
                    || item.link != format!("{}/invite#{fragment}", session.origin)
                {
                    return Err(INVALID.into());
                }
            }
            let hub = &session.origin;
            Ok(batch.invitations.into_iter().map(|item| format!(
                "ID {} (expires {}, Unix seconds). Copy the block privately; shown once:\n---\nATP invitation for {hub}\nRun atp login --server {hub} then atp activate. Paste either the code or the link:\n{}\n{}\n---",
                item.id, item.expires_at, item.code, item.link
            )).collect::<Vec<_>>().join("\n\n"))
        }
        _ => unreachable!(),
    }
}

pub async fn run(action: Action) -> Result<(), String> {
    match action {
        Action::Login { server, no_browser } => {
            terminal()?;
            login_for(&client()?, &server, no_browser, Scope::Invitations).await
        }
        Action::Logout => logout(&client()?, Scope::Invitations).await,
        action => {
            let session = management()?;
            if matches!(action, Action::Create(_)) {
                terminal()?;
            }
            println!("{}", manage(&session, action).await?);
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cli, Cmd};
    use axum::{
        http::{HeaderMap, StatusCode},
        routing::post,
        Json, Router,
    };
    use clap::Parser;
    const SERVER: &str = "https://hub.example";
    const CODE: &str = "ATP-0123-4567-89AB-CDEF-2A";

    #[test]
    fn checksum_and_aliases() {
        for raw in [CODE, "oI23-4567-89ab-cdef-2a", "atp oL23 4567 89ab cdef 2a"] {
            assert_eq!(credential(SERVER, raw), Ok(CODE.into()));
        }
        for raw in [
            "",
            "0123456789ABCDEF2B",
            "0123456789ABCDEF2",
            "ATP-0123-4567-89AB-CDEU-2A",
        ] {
            assert_eq!(credential(SERVER, raw), Err(BAD));
        }
    }

    #[test]
    fn link_is_canonical_and_never_supplies_a_destination() {
        let fragment = format!("v1.e30.{}", URL_SAFE_NO_PAD.encode([0; 64]));
        assert_eq!(
            credential(SERVER, &format!("{SERVER}/invite#{fragment}")),
            Ok(fragment.clone())
        );
        for base in [
            "https://else.example/invite",
            "https://hub.example@else.example/invite",
            "https://hub.example:444/invite",
            "http://hub.example/invite",
            "https://hub.example/invite?q",
            "https://hub.example/a/../invite",
        ] {
            assert_eq!(credential(SERVER, &format!("{base}#{fragment}")), Err(BAD));
        }
        for bad in [
            &fragment,
            "v1.e30.bad",
            &format!("{fragment}.extra"),
            &"a".repeat(4097),
        ] {
            assert_eq!(credential(SERVER, bad), Err(BAD));
        }
        assert_eq!(
            credential(SERVER, &format!("{SERVER}/invite#v1.e30.bad")),
            Err(BAD)
        );
    }

    #[test]
    fn no_activation_flags_and_bounded_create() {
        for arg in ["secret", "--stdin", "--yes", "--server", "--code"] {
            assert!(Cli::try_parse_from(["atp", "activate", arg]).is_err());
        }
        let create = ["atp", "invite", "create", "--name", "team"];
        let Cmd::Invite(Action::Create(opts)) = Cli::try_parse_from(create).unwrap().cmd else {
            panic!()
        };
        assert_eq!(json!(opts), json!({"name":"team","days":7,"count":1}));
        for args in [
            ["--days", "31"],
            ["--days", "0"],
            ["--count", "21"],
            ["--count", "0"],
        ] {
            assert!(Cli::try_parse_from(create.into_iter().chain(args)).is_err());
        }
        let Cmd::Invite(Action::Create(opts)) = Cli::try_parse_from(create.into_iter().chain([
            "--models",
            "a,b",
            "--count",
            "20",
            "--days",
            "30",
            "--daily-limit",
            "50",
            "--email",
            "a@example.org",
        ]))
        .unwrap()
        .cmd
        else {
            panic!()
        };
        assert_eq!(
            json!(opts),
            json!({"name":"team","days":30,"count":20,"models":["a","b"],"daily_limit":50,"email":"a@example.org"})
        );
    }

    #[test]
    fn separate_keys_and_device_scopes() {
        assert_ne!(Scope::Ordinary.key(), Scope::Invitations.key());
        for (scope, expected) in [
            (Scope::Ordinary, "client_id=atp-cli"),
            (
                Scope::Invitations,
                "client_id=atp-cli&scope=invites%3Amanage",
            ),
        ] {
            let req = super::super::device_request(&client().unwrap(), SERVER, scope)
                .build()
                .unwrap();
            assert_eq!(req.url().path(), "/oauth/device/code");
            assert_eq!(req.body().unwrap().as_bytes().unwrap(), expected.as_bytes());
        }
    }

    #[tokio::test]
    async fn creation_only_discloses_credentials_once() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let link = format!("{origin}/invite#v1.e30.{}", URL_SAFE_NO_PAD.encode([0; 64]));
        let reply = json!({"invitations":[{"id":"abc", "name":"team", "code":CODE,"link":link,"created_at":1,"expires_at":2,"status":"pending","email_bound":false,"models":[],"daily_limit":null}]});
        let list = reply.clone();
        let app = Router::new().route(
            "/api/invitations",
            post(
                move |headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
                    assert_eq!(headers["authorization"], "Bearer admin");
                    assert_eq!(headers["x-atp-action"], "invite");
                    assert_eq!(body, json!({"name":"team","count":1,"days":7}));
                    (StatusCode::CREATED, Json(reply))
                },
            )
            .get(move |headers: HeaderMap| async move {
                assert_eq!(headers["authorization"], "Bearer admin");
                assert!(!headers.contains_key("x-atp-action"));
                Json(list)
            }),
        );
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let session = Session {
            scope: Scope::Invitations,
            origin,
            token: "admin".into(),
            expires: u64::MAX,
            generation: "test".into(),
        };
        let Cmd::Invite(action) =
            Cli::try_parse_from(["atp", "invite", "create", "--name", "team"])
                .unwrap()
                .cmd
        else {
            panic!()
        };
        let issued = manage(&session, action).await.unwrap();
        assert!(issued.contains(CODE) && issued.contains(&link));
        let metadata = manage(&session, Action::List).await.unwrap();
        assert!(
            metadata.contains("pending") && !metadata.contains(CODE) && !metadata.contains(&link)
        );
        task.abort();
    }

    #[tokio::test]
    async fn isolated_bearers_actions_and_redacted_errors() {
        let app = Router::new()
            .route(
                "/api/invitations/redeem",
                post(
                    |headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
                        assert_eq!(headers["authorization"], "Bearer ordinary");
                        assert_eq!(headers["x-atp-action"], "redeem");
                        if body == json!({"credential":CODE}) {
                            (StatusCode::OK, Json(json!({"ok":true})))
                        } else {
                            (StatusCode::BAD_REQUEST, Json(body))
                        }
                    },
                ),
            )
            .route(
                "/api/invitations/abc/revoke",
                post(
                    |headers: HeaderMap, Json(body): Json<serde_json::Value>| async move {
                        assert_eq!(headers["authorization"], "Bearer admin");
                        assert_eq!(headers["x-atp-action"], "invite");
                        assert_eq!(body, json!({}));
                        StatusCode::NO_CONTENT
                    },
                ),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let mut session = Session {
            scope: Scope::Ordinary,
            origin,
            token: "ordinary".into(),
            expires: u64::MAX,
            generation: "test".into(),
        };
        redeem(&session, CODE).await.unwrap();
        assert_eq!(
            redeem(&session, "secret").await.unwrap_err(),
            "Invitation could not be redeemed"
        );
        assert_eq!(
            manage(&session, Action::List).await.unwrap_err(),
            INVITE_LOGIN
        );
        session.scope = Scope::Invitations;
        session.token = "admin".into();
        assert_eq!(redeem(&session, CODE).await.unwrap_err(), LOGIN);
        assert!(manage(
            &session,
            Action::Revoke {
                id: "../redeem".into()
            }
        )
        .await
        .is_err());
        manage(&session, Action::Revoke { id: "abc".into() })
            .await
            .unwrap();
        task.abort();
    }
}
