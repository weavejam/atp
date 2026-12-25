//! Front-end prompts only. Never prompt from a background proxy or credential helper.
use crate::{
    backend::{self, Backend},
    cli_install, cloud, store, Config, ServeOpts,
};
use std::io::{self, IsTerminal, Write};

fn interactive() -> bool {
    io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && io::stderr().is_terminal()
        && std::env::var_os("CI").is_none()
}

fn confirm(prompt: &str) -> Result<bool, String> {
    if !interactive() {
        return Ok(false);
    }
    cli_install::confirm(&mut io::stdin().lock(), &mut io::stderr().lock(), prompt)
        .map_err(|e| e.to_string())
}

fn choose(input: &mut impl io::BufRead, output: &mut impl Write) -> Result<Backend, String> {
    writeln!(output,"\nATP · Agent Token Proxy\n\n  1   Local   Personal GitHub Copilot / configured local access\n  2   Cloud   ATP Hub · first sign-in creates your account\n  q   Cancel\n\nChoose a default for new launches. Override once with --local or --cloud.").map_err(|e|e.to_string())?;
    loop {
        write!(output, "Source [1 / 2 / q]: ")
            .and_then(|_| output.flush())
            .map_err(|e| e.to_string())?;
        let mut line = String::new();
        input.read_line(&mut line).map_err(|e| e.to_string())?;
        match line.trim().to_ascii_lowercase().as_str() {
            "1" | "local" => return Ok(Backend::Local),
            "2" | "cloud" => return Ok(Backend::Cloud),
            "" | "q" | "cancel" => return Err("cancelled; default unchanged".into()),
            _ => continue,
        }
    }
}

fn configured(cfg: &Config) -> Result<bool, String> {
    if !cfg.static_token.is_empty() || !cfg.github_tokens.is_empty() {
        return Ok(true);
    }
    Ok(!store::load_accounts()?.is_empty())
}

pub fn local_login(no_browser: bool) -> Result<(), String> {
    if !interactive() {
        return Err("local login needs a terminal; run `atp login --local` interactively".into());
    }
    let exe = cli_install::Client::Copilot.ensure()?;
    eprintln!("Opening the official GitHub Copilot CLI. This signs in Copilot, not ATP Hub. ATP will not copy the CLI credential.");
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("login");
    if no_browser {
        cmd.arg("--device-code");
    }
    let status = cmd
        .status()
        .map_err(|e| format!("cannot launch Copilot: {e}"))?;
    if !status.success() {
        return Err(format!(
            "Copilot login cancelled or unsuccessful ({status})"
        ));
    }
    if !configured(&Config::load())? {
        return Err("Copilot CLI signed in, but ATP has no separately authorized local access. Configure an ATP account or run `atp login` and `atp use cloud`. No credentials were imported.".into());
    }
    eprintln!("Copilot CLI login complete. ATP uses its own local configuration; see `atp whoami --local`.");
    Ok(())
}

pub async fn prepare(opts: &mut ServeOpts) -> Result<(), String> {
    if opts.local && opts.cloud {
        return Err("choose either --local or --cloud, not both".into());
    }
    let explicit = opts.local || opts.cloud;
    let preference = if explicit {
        None
    } else {
        backend::preference()?
    };
    let local_args = !opts.accounts.is_empty() || !opts.github_tokens.is_empty();
    let first = !explicit && preference.is_none() && !local_args;
    let prompt = first && interactive() && !configured(&Config::load())?;
    let source = if prompt {
        choose(&mut io::stdin().lock(), &mut io::stderr().lock())?
    } else if opts.cloud {
        Backend::Cloud
    } else {
        preference.unwrap_or(Backend::Local)
    };
    opts.cloud = source == Backend::Cloud;
    opts.local = !opts.cloud;
    if opts.cloud && local_args {
        return Err("cloud mode does not accept local account flags; use --local".into());
    }
    let cfg = crate::instance_config(opts);
    let mut remember = prompt;
    if opts.cloud {
        match cloud::session_status()? {
            Some((_, false)) => return Err(
                "Hub session expired. Run `atp logout --cloud`, then sign in to your server again."
                    .into(),
            ),
            None => {
                if !confirm("Sign in to https://atp.weavejam.com now?")? {
                    return Err("run `atp login` or `atp login --server URL` before launching in cloud mode".into());
                }
                cloud::sign_in_default().await?;
            }
            Some((origin, true)) if prompt => {
                if !confirm(&format!("Use the saved Hub at {origin} for new launches?"))? {
                    return Err("cancelled; default unchanged".into());
                }
            }
            _ => {}
        }
        if cloud::models().await?.is_empty() {
            if remember {
                backend::run(Some(source))?;
            }
            return Err("signed in, but no models are assigned. Ask your Hub administrator for access. Check with `atp whoami --cloud`.".into());
        }
    } else if !local_args && !configured(&cfg)? {
        if matches!(crate::locate_instance(&cfg).await?,crate::Located::Found(_)) {
            remember=false;
        }else if confirm("No ATP-local account configured. Open the official GitHub Copilot login? (Separate ATP access is required.)")? {
            local_login(false)?;
        }else{
            return Err("no local account configured. Run `atp login --local` in a terminal or use `atp login` and `atp use cloud`.".into());
        }
    }
    if remember {
        backend::run(Some(source))?;
    }
    Ok(())
}

pub fn local_identity() -> Result<(), String> {
    let cfg = Config::load();
    let accounts = store::load_accounts()?
        .into_iter()
        .map(|a| a.name)
        .collect::<Vec<_>>();
    println!(
        "{}",
        serde_json::json!({"backend":"local","accounts":accounts,"environment":!cfg.static_token.is_empty()||!cfg.github_tokens.is_empty()})
    );
    Ok(())
}

pub async fn local_logout(account: Option<String>) -> Result<(), String> {
    let list = store::load_accounts()?;
    let name = match account {
        Some(n) if list.iter().any(|a| a.name == n) => n,
        Some(_) => return Err("unknown ATP account; check `atp whoami --local`".into()),
        None if list.is_empty() => {
            println!(
                "No ATP-local accounts saved. Other tools and environment variables are unchanged."
            );
            return Ok(());
        }
        None if list.len() == 1 => list[0].name.clone(),
        None => {
            return Err(
                "multiple ATP accounts; select one with `atp logout --local --account NAME`".into(),
            )
        }
    };
    if !confirm(&format!(
        "Forget ATP-local account {name:?} on this machine?"
    ))? {
        return Err("cancelled; no account removed".into());
    }
    if !store::remove_account(&name)? {
        return Err("account no longer exists".into());
    }
    println!("Removed the saved ATP account. Stop any running local proxies to end in-memory access. GitHub and other tools are unchanged.");
    Ok(())
}

pub async fn doctor() -> Result<(), String> {
    let pref = backend::preference()?.unwrap_or(Backend::Local);
    println!(
        "ATP {} · default {}",
        env!("CARGO_PKG_VERSION"),
        pref.name()
    );
    for tool in ["claude", "codex", "copilot", "node", "npm"] {
        println!(
            "{tool:16} {}",
            if cli_install::find(tool).is_some() {
                "on PATH"
            } else {
                "not found"
            }
        )
    }
    let local = Config::load();
    println!(
        "Local access     {}",
        match configured(&local) {
            Ok(true) => "configured (not verified)",
            Ok(false) => "not configured",
            Err(_) => "account store unreadable",
        }
    );
    println!(
        "Hub session      {}",
        match cloud::session_status() {
            Ok(Some((_, true))) => "saved (not verified)",
            Ok(Some(_)) => "expired",
            Ok(None) => "not signed in",
            Err(_) => "credential store unavailable",
        }
    );
    for cloud in [false, true] {
        let cfg = crate::instance_config(&ServeOpts {
            local: !cloud,
            cloud,
            ..Default::default()
        });
        let name = if cloud { "Cloud proxy" } else { "Local proxy" };
        let res = crate::instance_on_port(&cfg).await;
        println!(
            "{name:16} {} on 127.0.0.1:{}",
            if res.as_deref() == Some(&cfg.instance) {
                "running"
            } else {
                "not detected"
            },
            cfg.port
        );
    }
    println!("No model requests made. Use `atp skill login` for setup.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn menu_is_explicit() {
        let mut out = Vec::new();
        assert_eq!(
            choose(&mut &b"invalid\n2\n"[..], &mut out).unwrap(),
            Backend::Cloud
        );
        assert_eq!(
            choose(&mut &b"local\n"[..], &mut out).unwrap(),
            Backend::Local
        );
        for s in ["", "\n", "q\n"] {
            assert!(choose(&mut s.as_bytes(), &mut out).is_err())
        }
    }
    #[test]
    fn auth_commands() {
        use clap::Parser;
        for args in [
            "login --local",
            "login --cloud",
            "login --server https://hub.example",
            "logout --local --account work",
            "whoami --local",
            "doctor",
        ] {
            assert!(
                crate::Cli::try_parse_from(std::iter::once("atp").chain(args.split_whitespace()))
                    .is_ok(),
                "{args}"
            )
        }
        for args in [
            "login --local --server https://example.com",
            "login --local --cloud",
            "logout --local --cloud",
            "whoami --local --cloud",
            "logout --account work",
        ] {
            assert!(
                crate::Cli::try_parse_from(std::iter::once("atp").chain(args.split_whitespace()))
                    .is_err(),
                "{args}"
            )
        }
    }
    #[test]
    fn passthrough() {
        let (o, a) = crate::split_claude_args(
            ["--cloud", "--", "--local", "-p", "two words"]
                .into_iter()
                .map(String::from)
                .collect(),
        );
        assert!(o.cloud && !o.local);
        assert_eq!(a, ["--local", "-p", "two words"])
    }
}
