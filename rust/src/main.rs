//! atp — run Claude Code on GitHub Copilot models, with one or more Copilot accounts.
mod codec;
mod config;
mod github;
mod pool;
mod request;
mod response;
mod server;
mod store;
mod tokens;
mod usage;

use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use clap::{Parser, Subcommand};
use serde_json::{json, Value};

use crate::config::Config;
use crate::pool::{Account, Kind, Pool};

#[derive(Parser)]
#[command(name = "atp", version, about = "Run Claude Code on GitHub Copilot models through a local Anthropic-compatible proxy")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

/// Options that select which accounts / models a proxy instance uses. A non-default combination
/// runs as its own instance (own port, derived from the options unless --port is given).
#[derive(clap::Args, Clone, Default, Debug)]
struct ServeOpts {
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
    /// Run the proxy in the foreground
    Serve(ServeOpts),
    /// Start the matching proxy instance if needed and run `claude` through it.
    /// Leading --port/--github-token/--account/--map go to the proxy; everything else (or after --) to claude
    #[command(trailing_var_arg = true, disable_help_flag = true)]
    Claude {
        #[arg(allow_hyphen_values = true)]
        args: Vec<String>,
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
    },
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
}

/// Accounts the proxy serves: COPILOT_TOKEN (single, static), else stored accounts, else the gh CLI.
/// The accounts an instance serves. An explicit --account selection is never widened: if it
/// matches nothing the result is empty (no silent fallback to another account). Only an
/// unconfigured setup (no tokens, no stored accounts, no filter) uses the GitHub CLI's login.
pub fn build_accounts(cfg: &Config) -> Result<Vec<Arc<Account>>, String> {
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
        return Ok(vec![Account::new("gh", &cfg.gh_user, Kind::GhCli(cfg.gh_user.clone()), "")]);
    }
    Ok(stored.iter().map(|a| Account::new(&a.name, &a.login, Kind::Stored, &a.github_token)).collect())
}

/// Accounts for starting a server: like build_accounts, but an explicit selection that matches
/// nothing is an error.
fn startup_accounts(cfg: &Config) -> Vec<Arc<Account>> {
    let accounts = build_accounts(cfg).unwrap_or_else(|e| fail(e));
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
    let mut cfg = Config::load();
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
fn local_http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().expect("http client")
}

fn base_url(cfg: &Config) -> String {
    format!("http://127.0.0.1:{}", cfg.port)
}

async fn server_json(cfg: &Config, path: &str) -> Option<Value> {
    let res = local_http().get(format!("{}{path}", base_url(cfg))).send().await.ok()?;
    res.json().await.ok()
}

async fn running(cfg: &Config) -> bool {
    server_json(cfg, "/health").await.map_or(false, |v| v["ok"] == true)
}

async fn reload_if_running(cfg: &Config) {
    if running(cfg).await {
        if local_http().post(format!("{}/reload", base_url(cfg))).send().await.is_ok() {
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
    for a in build_accounts(&cfg).unwrap_or_else(|e| fail(e)).into_iter().filter(|a| account.as_ref().map_or(true, |n| &a.name == n)) {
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
        // CreateProcess passes every inheritable handle to the child. If atp's own stdin/stdout/stderr
        // are pipes (e.g. `atp claude -p ... | grep`), the long-lived server would keep them open and the
        // reader would never see EOF. Make them non-inheritable just for this spawn.
        let _guard = win::NoInheritStdio::new();
        return cmd.spawn().map(|_| ()).map_err(|e| e.to_string());
    }
    #[cfg(not(windows))]
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    extern "system" {
        fn GetStdHandle(n: u32) -> *mut c_void;
        fn GetHandleInformation(h: *mut c_void, flags: *mut u32) -> i32;
        fn SetHandleInformation(h: *mut c_void, mask: u32, flags: u32) -> i32;
    }
    const HANDLE_FLAG_INHERIT: u32 = 1;
    const STD_HANDLES: [u32; 3] = [-10i32 as u32, -11i32 as u32, -12i32 as u32];

    /// Clears HANDLE_FLAG_INHERIT on the std handles; restores the previous flags on drop.
    pub struct NoInheritStdio(Vec<(*mut c_void, u32)>);

    impl NoInheritStdio {
        pub fn new() -> Self {
            let mut saved = vec![];
            for id in STD_HANDLES {
                unsafe {
                    let h = GetStdHandle(id);
                    if h.is_null() || h as isize == -1 {
                        continue;
                    }
                    if saved.iter().any(|(seen, _)| *seen == h) {
                        continue; // stdout and stderr can be the same handle
                    }
                    let mut flags = 0u32;
                    if GetHandleInformation(h, &mut flags) != 0 {
                        saved.push((h, flags & HANDLE_FLAG_INHERIT));
                        SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
                    }
                }
            }
            NoInheritStdio(saved)
        }
    }

    impl Drop for NoInheritStdio {
        fn drop(&mut self) {
            for (h, flag) in &self.0 {
                unsafe {
                    SetHandleInformation(*h, HANDLE_FLAG_INHERIT, *flag);
                }
            }
        }
    }
}

fn claude_settings(cfg: &Config, no_proxy: &str) -> Value {
    json!({ "env": {
        "ANTHROPIC_BASE_URL": base_url(cfg),
        "ANTHROPIC_AUTH_TOKEN": "atp",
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

async fn run_claude(raw: Vec<String>) {
    let (opts, args) = split_claude_args(raw);
    let mut cfg = instance_config(&opts);
    let located = locate_instance(&cfg).await.unwrap_or_else(|e| fail(e));
    if let Located::Vacant(p) = located {
        cfg.port = p;
        startup_accounts(&cfg); // fail here, with a clear message, rather than in the background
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
    // Loopback must bypass any HTTP proxy, or Esc never reaches atp (and costs tokens).
    let mut no_proxy: Vec<String> = vec!["127.0.0.1".into(), "localhost".into()];
    for v in [std::env::var("NO_PROXY").ok(), std::env::var("no_proxy").ok()].into_iter().flatten() {
        no_proxy.extend(v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()));
    }
    no_proxy.dedup();
    let no_proxy = no_proxy.join(",");
    let settings_path = store::path(&format!("claude-settings-{}.json", cfg.instance));
    eprintln!("atp: claude via {} (instance {}, {} account(s))", base_url(&cfg), cfg.instance, server_json(&cfg, "/health").await.map(|h| h["accounts"].to_string()).unwrap_or("?".into()));
    std::fs::write(&settings_path, serde_json::to_string_pretty(&claude_settings(&cfg, &no_proxy)).unwrap()).unwrap_or_else(|e| fail(e));

    // Ctrl+C belongs to claude; atp just waits for it.
    tokio::spawn(async {
        loop {
            let _ = tokio::signal::ctrl_c().await;
        }
    });
    let status = tokio::process::Command::new("claude")
        .arg("--settings")
        .arg(&settings_path)
        .args(&args)
        .env("NO_PROXY", &no_proxy)
        .env("no_proxy", &no_proxy)
        .status()
        .await
        .unwrap_or_else(|e| fail(format!("cannot run claude: {e}")));
    std::process::exit(status.code().unwrap_or(1));
}

// Two workers are plenty for a local proxy (default would be one per CPU core).
#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Serve(opts) => {
            let cfg = instance_config(&opts);
            let pool = Arc::new(Pool::new(startup_accounts(&cfg)));
            if let Err(e) = server::serve(cfg, pool).await {
                fail(e);
            }
        }
        Cmd::Claude { args } => run_claude(args).await,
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
        Cmd::Status(opts) => status(opts).await,
        Cmd::Stop(opts) => {
            let mut cfg = instance_config(&opts);
            match locate_instance(&cfg).await {
                Ok(Located::Found(p)) => {
                    cfg.port = p;
                    match local_http().post(format!("{}/shutdown", base_url(&cfg))).send().await {
                        Ok(_) => println!("stopped atp instance {} on {}", cfg.instance, base_url(&cfg)),
                        Err(e) => fail(format!("could not stop {}: {e}", base_url(&cfg))),
                    }
                }
                _ => println!("atp instance {} is not running", cfg.instance),
            }
        }
        Cmd::Models { account } => models(account).await,
    }
}
