//! atp — run Claude Code on GitHub Copilot models, with one or more Copilot accounts.
mod cli_install;
mod backend;
mod onboarding;
mod cloud;
mod report;
mod codec;
mod config;
mod discover;
mod github;
mod pool;
mod request;
mod response;
mod server;
mod skill;
mod store;
mod tokens;
mod usage;
mod update;

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use crate::config::Config;
use crate::pool::{Account, Kind, Pool};

#[derive(Parser)]
#[command(name = "atp", version, about = "Agent Token Proxy: run Claude Code and Codex with GitHub Copilot models")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

/// Options that select which accounts / models a proxy instance uses. A non-default combination
/// runs as its own instance (own port, derived from the options unless --port is given).
#[derive(clap::Args, Clone, Default, Debug)]
struct ServeOpts {
    /// Use only the signed-in ATP Hub for this invocation
    #[arg(long, conflicts_with = "local")]
    cloud: bool,
    /// Use local accounts for this invocation
    #[arg(long)]
    local: bool,
    /// Port (default 4142, or one derived from the options below)
    #[arg(long)]
    port: Option<u16>,
    /// GitHub token(s) with Copilot access, as `token` or `name:token`; repeatable or comma-separated.
    /// Replaces the stored accounts for this instance. Also: ATP_GITHUB_TOKENS
    #[arg(long = "github-token", value_name = "[NAME:]TOKEN")]
    github_tokens: Vec<String>,
    /// Use only these stored accounts; repeatable or comma-separated
    #[arg(long = "account", value_name = "NAME", value_delimiter = ',')]
    accounts: Vec<String>,
    /// Model mapping override, e.g. --map opus=gpt-6.3-astra; repeatable
    #[arg(long = "map", value_name = "FAMILY=MODEL")]
    maps: Vec<String>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Show or set the default credential source for new invocations
    Use { #[arg(value_enum)] backend: Option<backend::Backend> },
    #[command(flatten)]
    Cloud(cloud::Action),
    /// Redeem an invitation in a private terminal (ordinary Hub login)
    Activate,
    /// Manage invitations with separate device authorization
    #[command(subcommand)]
    Invite(cloud::invite::Action),
    /// Check installed tools, local configuration, Hub session and proxy without running a model
    Doctor,
    /// Daily tokens and estimated API cost. Use --html to open an offline report
    Usage(report::Options),
    /// Update ATP from the latest stable GitHub release
    Update {
        /// Check for a newer version without downloading an installer
        #[arg(long)]
        check: bool,
    },
    /// AI agents: run `atp skill` first for the topic index
    #[command(args_conflicts_with_subcommands = true, subcommand_precedence_over_arg = true)]
    Skill {
        #[arg(value_name = "TOPIC")]
        topic: Option<String>,
        #[command(subcommand)]
        action: Option<SkillAction>,
    },
    /// Run the proxy in the foreground
    Serve(ServeOpts),
    /// Start the matching proxy instance if needed and run `claude` through it.
    /// Leading --port/--github-token/--account/--map go to the proxy; everything else (or after --) to claude
    #[command(trailing_var_arg = true, disable_help_flag = true)]
    Claude {
        #[arg(allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Start the matching proxy instance if needed and run OpenAI's `codex` CLI through it.
    /// Same leading proxy options as `atp claude`; the model defaults to the opus mapping.
    #[command(trailing_var_arg = true, disable_help_flag = true)]
    Codex {
        #[arg(allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Print the local key clients use to talk to the proxy (a credential helper for Claude Code's
    /// apiKeyHelper and Codex's auth.command). Starts the default proxy if it is not running.
    Token {
        /// Do not start the proxy
        #[arg(long)]
        no_start: bool,
        #[arg(long, conflicts_with = "local")]
        cloud: bool,
        #[arg(long)]
        local: bool,
    },
    /// Configure a client once to use atp through the credential helper (no tokens in its settings)
    Setup {
        #[arg(value_enum)]
        target: SetupTarget,
        /// Undo a previous setup
        #[arg(long)]
        undo: bool,
    },
    /// Manage Copilot accounts
    #[command(subcommand)]
    Account(AccountCmd),
    /// Show a running proxy instance: accounts, health, sticky sessions, today's usage
    Status(ServeOpts),
    /// Stop a background proxy instance
    Stop(ServeOpts),
    /// List the models an account can use through /responses
    Models {
        #[arg(long)]
        account: Option<String>,
        #[arg(long, conflicts_with = "local")]
        cloud: bool,
        #[arg(long)]
        local: bool,
    },
}

#[derive(clap::ValueEnum, Clone, Debug)]
enum SetupTarget {
    /// ~/.codex/config.toml, read by Codex CLI and the ChatGPT/Codex desktop app
    Codex,
}

#[derive(Subcommand)]
enum SkillAction {
    /// Install the lightweight guide for detected clients or a named client
    Install(SkillTargets),
    /// Show installed guides without changing files
    Status,
    /// Remove only unmodified ATP guides
    Uninstall(SkillTargets),
}

#[derive(clap::Args)]
struct SkillTargets {
    #[arg(value_parser = ["claude", "codex", "copilot"])]
    client: Option<String>,
    /// Include all supported clients, even if not detected
    #[arg(long, conflicts_with = "client")]
    all: bool,
}

#[test]
fn skill_topics_and_actions_are_distinct() {
    let parse = |args: &[&str]| Cli::try_parse_from(args.iter().copied());
    assert!(matches!(parse(&["atp", "skill"]).unwrap().cmd,
        Cmd::Skill { topic: None, action: None }));
    assert!(matches!(parse(&["atp", "skill", "codex"]).unwrap().cmd,
        Cmd::Skill { topic: Some(t), action: None } if t == "codex"));
    assert!(matches!(parse(&["atp", "skill", "install", "--all"]).unwrap().cmd,
        Cmd::Skill { action: Some(SkillAction::Install(t)), .. } if t.all));
    assert!(parse(&["atp", "skill", "install", "codex", "--all"]).is_err());
}

#[derive(Subcommand)]
enum AccountCmd {
    /// Sign in a GitHub account with a Copilot plan (device flow), or add an existing token
    Add {
        /// Name for the account (default: its GitHub login)
        #[arg(long)]
        name: Option<String>,
        /// Read a GitHub token (ghu_/gho_) from stdin instead of signing in
        #[arg(long)]
        token_stdin: bool,
        /// Use the token of this GitHub CLI (`gh`) account
        #[arg(long, value_name = "GH_USER")]
        from_gh: Option<String>,
    },
    /// Import accounts from a JSON file: {"name": "ghu_..."} (Copilot token pool) or atp's accounts.json
    Import {
        file: PathBuf,
        /// Only these names
        #[arg(long)]
        only: Vec<String>,
    },
    /// List accounts (--check: verify each with GitHub and show plan and remaining premium requests)
    List {
        #[arg(long)]
        check: bool,
    },
    /// Remove an account
    Remove { name: String },
    /// Find GitHub logins already on this machine (Copilot CLI, VS Code Copilot, gh CLI, env)
    Discover {
        /// Store the usable ones as accounts
        #[arg(long)]
        import: bool,
    },
}

/// Accounts the proxy serves: COPILOT_TOKEN (single, static), else stored accounts, else the gh CLI.
/// The accounts an instance serves. An explicit --account selection is never widened: if it
/// matches nothing the result is empty (no silent fallback to another account). An unconfigured
/// setup (no tokens, no stored accounts, no filter) uses the logins already on this machine
/// (Copilot CLI, VS Code Copilot, gh CLI, env), unless ATP_AUTO_DISCOVER=0.
pub async fn build_accounts(cfg: &Config) -> Result<Vec<Arc<Account>>, String> {
    if cfg.cloud { return cloud::accounts(); }
    if !cfg.static_token.is_empty() {
        return Ok(vec![Account::new("static", "", Kind::Static, &cfg.static_token)]);
    }
    if !cfg.github_tokens.is_empty() {
        return Ok(cfg.github_tokens.iter().map(|(name, tok)| Account::new(name, "", Kind::Stored, tok)).collect());
    }
    let mut stored = store::load_accounts()?;
    if !cfg.account_filter.is_empty() {
        stored.retain(|a| cfg.account_filter.contains(&a.name));
        return Ok(stored.iter().map(|a| Account::new(&a.name, &a.login, Kind::Stored, &a.github_token)).collect());
    }
    if stored.is_empty() {
        if std::env::var("ATP_AUTO_DISCOVER").map_or(true, |v| v != "0") {
            return Ok(auto_discovered().await);
        }
        return Ok(vec![Account::new("gh", &cfg.gh_user, Kind::GhCli(cfg.gh_user.clone()), "")]);
    }
    Ok(stored.iter().map(|a| Account::new(&a.name, &a.login, Kind::Stored, &a.github_token)).collect())
}

/// Usable local logins as in-memory accounts (nothing is written to disk).
async fn auto_discovered() -> Vec<Arc<Account>> {
    let outcomes = discover::verify(&http(), discover::candidates().await).await;
    let mut accounts = vec![];
    for o in outcomes {
        if let discover::Outcome::Usable(v) = o {
            eprintln!("atp: using local login {} ({}, {})", v.login, v.found.source, v.plan);
            accounts.push(Account::new(&v.login, &v.login, Kind::Stored, &v.found.token));
        }
    }
    accounts
}

/// Accounts for starting a server: like build_accounts, but an empty result is an error.
async fn startup_accounts(cfg: &Config) -> Vec<Arc<Account>> {
    let accounts = build_accounts(cfg).await.unwrap_or_else(|e| fail(e));
    if accounts.is_empty() && cfg.account_filter.is_empty() {
        fail("no Copilot account: nothing stored and no usable local login found (Copilot CLI, VS Code Copilot, gh). Sign in with: atp account add");
    }
    if accounts.is_empty() {
        let known: Vec<String> = store::load_accounts().unwrap_or_default().into_iter().map(|a| a.name).collect();
        fail(format!("--account {} matches no stored account (stored: {})", cfg.account_filter.join(","), if known.is_empty() { "none".into() } else { known.join(", ") }));
    }
    accounts
}

enum Located {
    /// The matching instance answers on this port.
    Found(u16),
    /// Nothing listens here: start the instance on this port.
    Vacant(u16),
}

/// Finds the instance for cfg: on its port, or (for a derived port) on the next few ports.
/// An explicit port must hold the matching instance or be free.
async fn locate_instance(cfg: &Config) -> Result<Located, String> {
    let tries = if cfg.port_explicit { 1 } else { 10 };
    let mut vacant: Option<u16> = None;
    let mut probe = cfg.clone();
    for i in 0..tries {
        probe.port = cfg.port.wrapping_add(i);
        match instance_on_port(&probe).await {
            Some(id) if id == cfg.instance => return Ok(Located::Found(probe.port)),
            Some(id) if cfg.port_explicit => return Err(format!("port {} is used by atp instance {id}, not {}", probe.port, cfg.instance)),
            Some(_) => {}
            None => {
                if vacant.is_none() {
                    vacant = Some(probe.port);
                }
            }
        }
    }
    vacant.map(Located::Vacant).ok_or_else(|| format!("ports {}..{} are all used by other atp instances; pass --port", cfg.port, cfg.port as u32 + tries as u32 - 1))
}

/// Config for an instance: environment + config file + these serve options.
fn instance_config(opts: &ServeOpts) -> Config {
    let cloud = backend::is_cloud(opts.local, opts.cloud);
    if cloud && (!opts.github_tokens.is_empty() || !opts.accounts.is_empty()) {
        fail("cloud mode cannot use --github-token or --account; pass --local for a local account");
    }
    let mut cfg = if cloud { Config::cloud() } else { Config::load() };
    for spec in &opts.github_tokens {
        let parsed = config::parse_tokens(spec);
        let offset = cfg.github_tokens.len();
        cfg.github_tokens.extend(parsed.into_iter().enumerate().map(|(i, (n, t))| if n.starts_with("token-") { (format!("token-{}", offset + i + 1), t) } else { (n, t) }));
    }
    cfg.account_filter.extend(opts.accounts.iter().cloned());
    cfg.override_models(&opts.maps).unwrap_or_else(|e| fail(e));
    cfg.finalize_instance();
    match opts.port {
        Some(p) => {
            cfg.port = p;
            cfg.port_explicit = true;
        }
        None if !cfg.port_explicit => cfg.port = cfg.instance_port(),
        None => {}
    }
    cfg
}

/// Splits `atp claude` arguments: leading proxy options, then claude's own (after `--` or the first other arg).
fn split_claude_args(args: Vec<String>) -> (ServeOpts, Vec<String>) {
    let mut opts = ServeOpts::default();
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.peek().cloned() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        if matches!(flag.as_str(), "--cloud" | "--local") && inline.is_none() {
            opts.cloud |= flag == "--cloud";
            opts.local |= flag == "--local";
            it.next();
            continue;
        }
        if flag == "--" {
            it.next();
            break;
        }
        if !matches!(flag.as_str(), "--port" | "--github-token" | "--account" | "--map") {
            break;
        }
        it.next();
        let value = inline.or_else(|| it.next()).unwrap_or_else(|| fail(format!("{flag} needs a value")));
        match flag.as_str() {
            "--port" => opts.port = Some(value.parse().unwrap_or_else(|_| fail(format!("bad port {value}")))),
            "--github-token" => opts.github_tokens.push(value),
            "--account" => opts.accounts.extend(value.split(',').map(String::from)),
            _ => opts.maps.push(value),
        }
    }
    (opts, it.collect())
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).build().expect("http client")
}

/// Loopback client: never through an HTTP proxy.
fn local_http(cfg: &Config, auth: bool) -> reqwest::Client {
    let mut headers = reqwest::header::HeaderMap::new();
    if auth {
        let key = (if cfg.cloud { cloud::local_key() } else { store::local_key() }).unwrap_or_else(|e| fail(e));
        if let Ok(v) = reqwest::header::HeaderValue::from_str(&format!("Bearer {key}")) {
            headers.insert(reqwest::header::AUTHORIZATION, v);
        }
    }
    reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).default_headers(headers).timeout(Duration::from_secs(10)).build().expect("http client")
}

fn base_url(cfg: &Config) -> String {
    format!("http://127.0.0.1:{}", cfg.port)
}

async fn server_json(cfg: &Config, path: &str) -> Option<Value> {
    let res = local_http(cfg, path != "/health").get(format!("{}{path}", base_url(cfg))).send().await.ok()?;
    res.json().await.ok()
}

async fn running(cfg: &Config) -> bool {
    server_json(cfg, "/health").await.map_or(false, |v| v["ok"] == true)
}

async fn reload_if_running(cfg: &Config) {
    if running(cfg).await {
        if local_http(&cfg, true).post(format!("{}/reload", base_url(cfg))).send().await.is_ok() {
            eprintln!("running proxy reloaded its accounts");
        }
    }
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("atp: {msg}");
    std::process::exit(1)
}

async fn add_account(name: Option<String>, token_stdin: bool, from_gh: Option<String>) {
    let http = http();
    let (token, source) = if token_stdin {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).unwrap_or_else(|e| fail(e));
        (s.trim().to_string(), "stdin".to_string())
    } else if let Some(user) = from_gh {
        let mut cmd = std::process::Command::new("gh");
        cmd.args(["auth", "token"]);
        if !user.is_empty() {
            cmd.args(["--user", &user]);
        }
        let out = cmd.output().unwrap_or_else(|e| fail(format!("gh: {e}")));
        (String::from_utf8_lossy(&out.stdout).trim().to_string(), format!("gh:{user}"))
    } else {
        (github::device_flow(&http).await.unwrap_or_else(|e| fail(e)), "device-flow".to_string())
    };
    if token.is_empty() {
        fail("no token");
    }
    let info = github::account_info(&http, &token).await.unwrap_or_else(|e| fail(format!("not added: {e}")));
    let name = name.unwrap_or_else(|| info.login.clone());
    let replaced = store::upsert_account(&name, &info.login, &token, &source).unwrap_or_else(|e| fail(e));
    println!(
        "{} {name} ({}, {}{})",
        if replaced { "updated" } else { "added" },
        info.login,
        info.plan,
        info.premium_remaining.map(|r| format!(", {r:.0} premium requests left")).unwrap_or_default()
    );
    reload_if_running(&Config::load()).await;
}

async fn discover_accounts(import: bool) {
    let stored: Vec<String> = store::load_accounts().unwrap_or_else(|e| fail(e)).into_iter().map(|a| a.login).collect();
    let outcomes = discover::verify(&http(), discover::candidates().await).await;
    if outcomes.is_empty() {
        println!("no local GitHub logins found (Copilot CLI, VS Code Copilot, gh CLI, COPILOT_GITHUB_TOKEN/GH_TOKEN/GITHUB_TOKEN)");
        return;
    }
    println!("{:<14} {:<24} {:<44} {}", "SOURCE", "LOGIN", "PLAN / PREMIUM LEFT", "STATUS");
    let mut imported = 0;
    for o in outcomes {
        match o {
            discover::Outcome::Usable(v) => {
                let plan = format!("{} / {}", v.plan, v.premium_remaining.map(|r| format!("{r:.0}")).unwrap_or("-".into()));
                let status = if stored.contains(&v.login) {
                    "already stored".to_string()
                } else if import {
                    store::upsert_account(&v.login, &v.login, &v.found.token, &format!("discover:{}", v.found.source)).unwrap_or_else(|e| fail(e));
                    imported += 1;
                    "imported".to_string()
                } else {
                    "usable".to_string()
                };
                println!("{:<14} {:<24} {:<44} {}", v.found.source, v.login, plan, status);
            }
            discover::Outcome::Duplicate(f, login) => println!("{:<14} {:<24} {:<44} {}", f.source, login, "", "same login as above"),
            discover::Outcome::Rejected(f, e) => println!("{:<14} {:<24} {:<44} rejected: {}", f.source, f.login_hint, "", e.chars().take(80).collect::<String>()),
        }
    }
    if import {
        println!("imported {imported}");
        reload_if_running(&Config::load()).await;
    } else {
        println!("\nWith no stored accounts, atp uses these automatically. To store them: atp account discover --import");
    }
}

async fn import_accounts(file: PathBuf, only: Vec<String>) {
    let text = std::fs::read_to_string(&file).unwrap_or_else(|e| fail(format!("{}: {e}", file.display())));
    let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| fail(format!("{}: {e}", file.display())));
    let entries: Vec<(String, String)> = match v.get("accounts").and_then(Value::as_array) {
        Some(list) => list.iter().filter_map(|a| Some((a["name"].as_str()?.to_string(), a["github_token"].as_str()?.to_string()))).collect(),
        None => v.as_object().map(|o| o.iter().filter_map(|(k, t)| t.as_str().map(|t| (k.clone(), t.to_string()))).collect()).unwrap_or_default(),
    };
    let http = http();
    let (mut ok, mut bad) = (0, 0);
    for (name, token) in entries.into_iter().filter(|(n, _)| only.is_empty() || only.contains(n)) {
        match github::account_info(&http, &token).await {
            Ok(info) => {
                store::upsert_account(&name, &info.login, &token, &format!("import:{}", file.display())).unwrap_or_else(|e| fail(e));
                println!("  + {name:<14} {:<24} {}", info.login, info.plan);
                ok += 1;
            }
            Err(e) => {
                println!("  ! {name:<14} skipped: {e}");
                bad += 1;
            }
        }
    }
    println!("imported {ok}, skipped {bad}");
    reload_if_running(&Config::load()).await;
}

async fn list_accounts(check: bool) {
    let cfg = Config::load();
    let accounts = store::load_accounts().unwrap_or_else(|e| fail(e));
    if accounts.is_empty() {
        println!("no stored accounts (the proxy uses the GitHub CLI's token). Add one: atp account add");
        return;
    }
    let live = server_json(&cfg, "/accounts").await;
    let http = http();
    println!("{:<14} {:<24} {:<12} {}", "NAME", "LOGIN", "SOURCE", if check { "PLAN / PREMIUM LEFT" } else { "PROXY" });
    for a in accounts {
        let extra = if check {
            match github::account_info(&http, &a.github_token).await {
                Ok(i) => format!("{} / {}", i.plan, i.premium_remaining.map(|r| format!("{r:.0}")).unwrap_or("-".into())),
                Err(e) => format!("ERROR {e}"),
            }
        } else {
            live.as_ref()
                .and_then(|l| l["accounts"].as_array()?.iter().find(|x| x["name"] == a.name.as_str()).cloned())
                .map(|x| format!("{} req={} sticky={}", if x["healthy"] == true { "healthy" } else { "cooling" }, x["requests"], x["stickySessions"]))
                .unwrap_or_else(|| "-".into())
        };
        let source: String = a.source.chars().take(12).collect();
        println!("{:<14} {:<24} {:<12} {}", a.name, a.login, source, extra);
    }
}

async fn status(opts: ServeOpts) {
    let mut cfg = instance_config(&opts);
    match locate_instance(&cfg).await {
        Ok(Located::Found(p)) => cfg.port = p,
        _ => {
            println!("atp instance {} is not running (start: atp serve, or just atp claude)", cfg.instance);
            return;
        }
    }
    let Some(h) = server_json(&cfg, "/health").await else {
        println!("atp instance {} stopped responding on {}", cfg.instance, base_url(&cfg));
        return;
    };
    println!("atp {} instance {} on {}  upstream: {}  models: {}", h["version"].as_str().unwrap_or("?"), h["instance"].as_str().unwrap_or("?"), base_url(&cfg), h["upstream"].as_str().unwrap_or("?"), h["models"]);
    if let Some(a) = server_json(&cfg, "/accounts").await {
        println!("\n{:<14} {:<24} {:<8} {:>6} {:>6} {:>7} {:>8}  {}", "ACCOUNT", "LOGIN", "STATE", "REQS", "FAILS", "STICKY", "INFLIGHT", "SERVES / LAST ERROR");
        for x in a["accounts"].as_array().cloned().unwrap_or_default() {
            let state = if x["healthy"] == true { "ok".to_string() } else { format!("cool {}s", x["cooldownSecs"]) };
            let serves: Vec<String> = x["serves"].as_object().map(|o| o.iter().map(|(k, v)| format!("{k}:{}", if *v == true { "y" } else if *v == false { "n" } else { "?" })).collect()).unwrap_or_default();
            println!(
                "{:<14} {:<24} {:<8} {:>6} {:>6} {:>7} {:>8}  {} {}",
                x["name"].as_str().unwrap_or(""), x["login"].as_str().unwrap_or(""), state, x["requests"], x["failures"], x["stickySessions"], x["inFlight"],
                serves.join(" "), x["lastError"].as_str().unwrap_or("")
            );
        }
    }
    if let Some(u) = server_json(&cfg, "/usage?days=1").await {
        println!("\nusage today: {u}");
    }
}

async fn models(account: Option<String>) {
    let cfg = Config::load();
    let http = http();
    for a in build_accounts(&cfg).await.unwrap_or_else(|e| fail(e)).into_iter().filter(|a| account.as_ref().map_or(true, |n| &a.name == n)) {
        match a.refresh_models(&cfg, &http).await {
            Ok(_) => println!("{}: {}", a.name, a.model_ids().join(", ")),
            Err(e) => println!("{}: ERROR {e}", a.name),
        }
    }
}

fn spawn_background_server(cfg: &Config) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::fs::create_dir_all(store::home_dir()).map_err(|e| e.to_string())?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(store::path("server.log")).map_err(|e| e.to_string())?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["serve", "--port", &cfg.port.to_string()]);
    cmd.arg(if cfg.cloud { "--cloud" } else { "--local" });
    for a in &cfg.account_filter {
        cmd.args(["--account", a]);
    }
    if cfg.models_overridden {
        for (fam, model) in &cfg.models {
            cmd.arg("--map").arg(format!("{fam}={model}"));
        }
    }
    // Tokens travel in the environment, not on the command line (visible in process lists).
    if !cfg.github_tokens.is_empty() {
        cmd.env("ATP_GITHUB_TOKENS", cfg.github_tokens.iter().map(|(n, t)| format!("{n}:{t}")).collect::<Vec<_>>().join(","));
    }
    cmd
        .stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
        // CreateProcess passes every inheritable handle to the child, not just stdio. If atp's caller
        // handed it pipes (`atp claude -p ... | grep`, or Codex running `atp token` with its own output
        // pipe inheritable), the long-lived server would keep them open and the reader would never see
        // EOF. Make every handle non-inheritable for this spawn; std duplicates the log/NUL handles
        // it passes as stdio itself.
        let _guard = win::NoInheritHandles::new();
        return cmd.spawn().map(|_| ()).map_err(|e| e.to_string());
    }
    #[cfg(not(windows))]
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    extern "system" {
        fn GetHandleInformation(h: *mut c_void, flags: *mut u32) -> i32;
        fn SetHandleInformation(h: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    /// Kernel handle values are multiples of 4; a small CLI process stays far below this.
    const MAX_HANDLE: usize = 1 << 16;

    /// Clears HANDLE_FLAG_INHERIT on every handle of the process; restores it on drop.
    pub struct NoInheritHandles(Vec<*mut c_void>);

    impl NoInheritHandles {
        pub fn new() -> Self {
            let mut cleared = vec![];
            for v in (4..MAX_HANDLE).step_by(4) {
                let h = v as *mut c_void;
                let mut flags = 0u32;
                unsafe {
                    if GetHandleInformation(h, &mut flags) != 0 && flags & HANDLE_FLAG_INHERIT != 0 && SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0) != 0 {
                        cleared.push(h);
                    }
                }
            }
            NoInheritHandles(cleared)
        }
    }

    impl Drop for NoInheritHandles {
        fn drop(&mut self) {
            for h in &self.0 {
                unsafe {
                    SetHandleInformation(*h, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT);
                }
            }
        }
    }
}

/// `"<path to atp>" token --no-start`: the credential-helper command clients run.
fn token_command() -> String {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "atp".into());
    format!("\"{exe}\" token --no-start")
}

fn claude_settings(cfg: &Config, no_proxy: &str) -> Value {
    json!({ "apiKeyHelper": if cfg.cloud { format!("{} --cloud", token_command()) } else { format!("{} --local", token_command()) }, "env": {
        "ANTHROPIC_BASE_URL": base_url(cfg),
        // Empty: an ANTHROPIC_AUTH_TOKEN / API key from the user's own settings would win over
        // apiKeyHelper and be sent to atp instead of the local key.
        "ANTHROPIC_AUTH_TOKEN": "",
        "ANTHROPIC_API_KEY": "",
        "ANTHROPIC_MODEL": "claude-opus-5-5[1m]",
        "ANTHROPIC_DEFAULT_OPUS_MODEL": "claude-opus-5-5[1m]",
        "ANTHROPIC_DEFAULT_SONNET_MODEL": "claude-sonnet-5-5[1m]",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL": "claude-haiku-5-5",
        "ENABLE_TOOL_SEARCH": "true",
        "CLAUDE_CODE_ATTRIBUTION_HEADER": "0",
        "NO_PROXY": no_proxy,
    } })
}

/// Which instance answers on cfg.port: None = nothing, Some(id).
async fn instance_on_port(cfg: &Config) -> Option<String> {
    let h = server_json(cfg, "/health").await?;
    if h["ok"] != true {
        return None;
    }
    Some(h["instance"].as_str().unwrap_or("default").to_string())
}

/// Finds or starts the proxy instance for these options; returns its config (with the port).
async fn ensure_instance(opts: &ServeOpts) -> Config {
    let mut cfg = instance_config(opts);
    if cfg.cloud { cloud::accounts().unwrap_or_else(|e| fail(e)); }
    let located = locate_instance(&cfg).await.unwrap_or_else(|e| fail(e));
    if let Located::Vacant(p) = located {
        cfg.port = p;
        // An explicit --account selection that matches nothing fails here, not in the background.
        if !cfg.account_filter.is_empty() {
            startup_accounts(&cfg).await;
        }
        spawn_background_server(&cfg).unwrap_or_else(|e| fail(format!("cannot start the proxy: {e}")));
        let mut up = false;
        for _ in 0..75 {
            tokio::time::sleep(Duration::from_millis(200)).await;
            if instance_on_port(&cfg).await.as_deref() == Some(cfg.instance.as_str()) {
                up = true;
                break;
            }
        }
        if !up {
            fail(format!("the proxy did not start; see {}", store::path("server.log").display()));
        }
    } else if let Located::Found(p) = located {
        cfg.port = p;
    }
    cfg
}

/// NO_PROXY with loopback first: a proxy on loopback hides disconnects (Esc keeps costing tokens).
fn no_proxy_list() -> String {
    let mut no_proxy: Vec<String> = vec!["127.0.0.1".into(), "localhost".into()];
    for v in [std::env::var("NO_PROXY").ok(), std::env::var("no_proxy").ok()].into_iter().flatten() {
        no_proxy.extend(v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    }
    let mut seen = std::collections::HashSet::new();
    no_proxy.retain(|x| seen.insert(x.clone()));
    no_proxy.join(",")
}

async fn run_child(program: PathBuf, args: Vec<String>, no_proxy: &str) -> ! {
    // Ctrl+C belongs to the child; atp just waits for it.
    tokio::spawn(async {
        loop {
            let _ = tokio::signal::ctrl_c().await;
        }
    });
    let status = tokio::process::Command::new(&program)
        .args(&args)
        .env("NO_PROXY", no_proxy)
        .env("no_proxy", no_proxy)
        .status()
        .await
        .unwrap_or_else(|e| fail(format!("cannot run {}: {e}", program.display())));
    std::process::exit(status.code().unwrap_or(1));
}

async fn run_claude(raw: Vec<String>) {
    let (mut opts, args) = split_claude_args(raw);
    onboarding::prepare(&mut opts).await.unwrap_or_else(|e| fail(e));
    let program = cli_install::Client::Claude.ensure().unwrap_or_else(|e| fail(e));
    let cfg = ensure_instance(&opts).await;
    let no_proxy = no_proxy_list();
    let settings_path = store::path(&format!("claude-settings-{}.json", cfg.instance));
    eprintln!("atp: claude via {} (instance {}, {} account(s))", base_url(&cfg), cfg.instance, server_json(&cfg, "/health").await.map(|h| h["accounts"].to_string()).unwrap_or("?".into()));
    std::fs::write(&settings_path, serde_json::to_string_pretty(&claude_settings(&cfg, &no_proxy)).unwrap()).unwrap_or_else(|e| fail(e));
    let mut full = vec!["--settings".to_string(), settings_path.display().to_string()];
    full.extend(args);
    run_child(program, full, &no_proxy).await
}

/// Codex provider settings as `-c key=value` overrides (TOML values), for one run.
fn codex_overrides(cfg: &Config, model: Option<&str>) -> Vec<String> {
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "atp".into());
    let q = |v: &str| format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""));
    let mut kv = vec![
        ("model_provider".to_string(), q("atp")),
        ("model_providers.atp.name".into(), q("atp (GitHub Copilot)")),
        ("model_providers.atp.base_url".into(), q(&format!("{}/v1", base_url(cfg)))),
        ("model_providers.atp.wire_api".into(), q("responses")),
        ("model_providers.atp.auth.command".into(), q(&exe)),
        ("model_providers.atp.auth.args".into(), (if cfg.cloud { r#"["token", "--no-start", "--cloud"]"# } else { r#"["token", "--no-start", "--local"]"# }).into()),
        ("model_providers.atp.auth.timeout_ms".into(), "10000".into()),
        ("model_providers.atp.auth.refresh_interval_ms".into(), "3600000".into()),
    ];
    if let Some(m) = model {
        kv.push(("model".into(), q(m)));
    }
    kv.into_iter().flat_map(|(k, v)| ["-c".to_string(), format!("{k}={v}")]).collect()
}

async fn run_codex(raw: Vec<String>) {
    let (mut opts, args) = split_claude_args(raw);
    onboarding::prepare(&mut opts).await.unwrap_or_else(|e| fail(e));
    let program = cli_install::Client::Codex.ensure().unwrap_or_else(|e| fail(e));
    let cfg = ensure_instance(&opts).await;
    let no_proxy = no_proxy_list();
    let user_model = args.iter().any(|a| a == "-m" || a == "--model" || a.starts_with("--model=") || a.starts_with("model="));
    let default_model = cfg.models.iter().find(|(f, _)| f == "opus").map(|(_, m)| m.clone());
    eprintln!("atp: codex via {}/v1 (instance {})", base_url(&cfg), cfg.instance);
    let mut full = codex_overrides(&cfg, if user_model { None } else { default_model.as_deref() });
    full.extend(args);
    run_child(program, full, &no_proxy).await
}

/// `atp token`: the local key on stdout (nothing else), starting the default proxy if needed.
async fn print_token(no_start: bool, cloud: bool) {
    let key = (if cloud { cloud::local_key() } else { store::local_key() }).unwrap_or_else(|e| fail(e));
    if !no_start {
        let cfg = ensure_instance(&ServeOpts { cloud, local: !cloud, ..Default::default() }).await;
        let _ = cfg;
    }
    println!("{key}");
}

fn codex_home() -> PathBuf {
    std::env::var("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|_| {
        PathBuf::from(std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_else(|_| ".".into())).join(".codex")
    })
}

/// Writes the atp provider into ~/.codex/config.toml (read by Codex CLI and the ChatGPT / Codex
/// desktop app) and makes it the default, with the credential helper as its auth command.
fn setup_codex(undo: bool) {
    use toml_edit::{value, Array, DocumentMut, Item, Table};
    let dir = codex_home();
    let path = dir.join("config.toml");
    let state_path = store::path("codex-setup.json");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut doc: DocumentMut = text.parse().unwrap_or_else(|e| fail(format!("{}: {e}", path.display())));
    if undo {
        let state: Value = std::fs::read_to_string(&state_path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| json!({}));
        for key in ["model_provider", "model"] {
            match state[key].as_str() {
                Some(prev) => doc[key] = value(prev),
                None => {
                    doc.remove(key);
                }
            }
        }
        if let Some(Item::Table(providers)) = doc.get_mut("model_providers") {
            providers.remove("atp");
        }
        std::fs::write(&path, doc.to_string()).unwrap_or_else(|e| fail(e));
        let _ = std::fs::remove_file(&state_path);
        println!("removed the atp provider from {} and restored the previous default", path.display());
        return;
    }
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| fail(e));
    if !text.is_empty() {
        let backup = dir.join(format!("config.toml.atp-backup-{}", codec::now_iso().replace([':', '.'], "-")));
        std::fs::write(&backup, &text).unwrap_or_else(|e| fail(e));
        println!("backup: {}", backup.display());
    }
    // Remember what we replace, once (re-running setup keeps the original values).
    if !state_path.exists() {
        let prev = json!({ "model_provider": doc.get("model_provider").and_then(|v| v.as_str()), "model": doc.get("model").and_then(|v| v.as_str()) });
        std::fs::write(&state_path, prev.to_string()).unwrap_or_else(|e| fail(e));
    }
    let cfg = Config::load();
    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "atp".into());
    let mut auth = Table::new();
    auth["command"] = value(exe);
    let mut args = Array::new();
    args.push("token");
    args.push("--local");
    auth["args"] = value(args);
    auth["timeout_ms"] = value(30_000);
    auth["refresh_interval_ms"] = value(3_600_000);
    let mut provider = Table::new();
    provider["name"] = value("atp (GitHub Copilot)");
    provider["base_url"] = value(format!("http://127.0.0.1:{}/v1", cfg.instance_port_default()));
    provider["wire_api"] = value("responses");
    provider["auth"] = Item::Table(auth);
    if doc.get("model_providers").is_none() {
        let mut t = Table::new();
        t.set_implicit(true);
        doc["model_providers"] = Item::Table(t);
    }
    doc["model_providers"]["atp"] = Item::Table(provider);
    doc["model_provider"] = value("atp");
    if let Some((_, m)) = cfg.models.iter().find(|(f, _)| f == "opus") {
        doc["model"] = value(m.as_str());
    }
    std::fs::write(&path, doc.to_string()).unwrap_or_else(|e| fail(e));
    println!("configured {}: model_provider = \"atp\" (auth: atp token). Restart Codex / the desktop app. Undo: atp setup codex --undo", path.display());
}


// Two workers are plenty for a local proxy (default would be one per CPU core).
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    // Clap normally quotes unexpected arguments, which could repeat a pasted secret.
    let cli = Cli::try_parse().unwrap_or_else(|err| {
        if err.use_stderr() && std::env::args_os().nth(1).is_some_and(|a| a == "activate") {
            fail("atp activate accepts no arguments; enter the invitation at the hidden prompt");
        }
        err.exit()
    });
    match cli.cmd {
        Cmd::Activate => cloud::invite::activate().await.unwrap_or_else(|e| fail(e)),
        Cmd::Invite(action) => cloud::invite::run(action).await.unwrap_or_else(|e| fail(e)),
        Cmd::Update { check } => update::run(check).await.unwrap_or_else(|e| fail(e)),
        Cmd::Skill { topic, action } => {
            let result = match action {
                None => skill::guide(topic.as_deref()),
                Some(SkillAction::Status) => skill::manage(skill::Mode::Status, None, true),
                Some(SkillAction::Install(t)) => skill::manage(skill::Mode::Install, t.client.as_deref(), t.all),
                Some(SkillAction::Uninstall(t)) => skill::manage(skill::Mode::Uninstall, t.client.as_deref(), t.all),
            };
            result.unwrap_or_else(|e| fail(e));
        }
        Cmd::Serve(opts) => {
            let cfg = instance_config(&opts);
            let pool = Arc::new(Pool::new(startup_accounts(&cfg).await));
            if let Err(e) = server::serve(cfg, pool).await {
                fail(e);
            }
        }
        Cmd::Claude { args } => run_claude(args).await,
        Cmd::Codex { args } => run_codex(args).await,
        Cmd::Use { backend } => backend::run(backend).unwrap_or_else(|e| fail(e)),
        Cmd::Token { no_start, cloud, local } => print_token(no_start, backend::is_cloud(local, cloud)).await,
        Cmd::Cloud(action) => cloud::run(action).await.unwrap_or_else(|e| fail(e)),
        Cmd::Doctor => onboarding::doctor().await.unwrap_or_else(|e| fail(e)),
        Cmd::Usage(opts) => report::run(opts).unwrap_or_else(|e| fail(e)),
        Cmd::Setup { target: SetupTarget::Codex, undo } => setup_codex(undo),
        Cmd::Account(AccountCmd::Add { name, token_stdin, from_gh }) => add_account(name, token_stdin, from_gh).await,
        Cmd::Account(AccountCmd::Import { file, only }) => import_accounts(file, only).await,
        Cmd::Account(AccountCmd::List { check }) => list_accounts(check).await,
        Cmd::Account(AccountCmd::Remove { name }) => {
            if store::remove_account(&name).unwrap_or_else(|e| fail(e)) {
                println!("removed {name}");
                reload_if_running(&Config::load()).await;
            } else {
                fail(format!("no account named {name}"));
            }
        }
        Cmd::Account(AccountCmd::Discover { import }) => discover_accounts(import).await,
        Cmd::Status(opts) => status(opts).await,
        Cmd::Stop(opts) => {
            let mut cfg = instance_config(&opts);
            match locate_instance(&cfg).await {
                Ok(Located::Found(p)) => {
                    cfg.port = p;
                    match local_http(&cfg, true).post(format!("{}/shutdown", base_url(&cfg))).send().await {
                        Ok(_) => println!("stopped atp instance {} on {}", cfg.instance, base_url(&cfg)),
                        Err(e) => fail(format!("could not stop {}: {e}", base_url(&cfg))),
                    }
                }
                _ => println!("atp instance {} is not running", cfg.instance),
            }
        }
        Cmd::Models { account, local, cloud } => {
            if backend::is_cloud(local, cloud) {
                if account.is_some() { fail("--account requires --local"); }
                for model in cloud::models().await.unwrap_or_else(|e| fail(e)) { println!("{model}"); }
            } else { models(account).await }
        },
    }
}
