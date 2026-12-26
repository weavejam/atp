use crate::cli_install::{confirm, find};
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::Path;

const STUB: &str = "---
name: atp
description: 'Use for ATP proxy setup, atp claude or codex, account selection, model mapping and ATP troubleshooting. Not general coding tasks.'
---
<!-- ATP managed guide v1 -->
Run `atp skill` for the offline topic index. Read only the relevant `atp skill <topic>` before acting. Never print credentials. Ask before changing persistent settings or accounts.
";

const TOPICS: &[(&str, &str, &str)] = &[
    ("start", "First run", "Run `atp doctor` and `atp use` first. In a terminal, launch `atp claude` or `atp codex`. An unconfigured user can choose Local or Cloud; this saves the default only after setup. Let the user handle approvals. See `atp skill login` for sign-in or `atp skill routing` for overrides."),
    ("login", "Browser login, registration and logout", "`atp login` or `atp login --cloud` signs into https://atp.weavejam.com. First sign-in creates a user, not a grant. Use `atp login --server https://hub.example` for a trusted self-hosted Hub. `--no-browser` shows manual instructions. Only the user should enter the device code. Check `atp whoami --cloud`; for invitations see `atp skill invite`. `atp logout --cloud` revokes the device session. Local: `atp login --local` opens the official Copilot CLI login, not a transfer of its credential to ATP. See `atp skill accounts`."),
    ("invite", "Hub activation and invitation management", "Have the user run `atp login`, verify `atp whoami`, then run `atp activate` themselves in a private terminal. They paste a code or same-Hub link at the hidden prompt and confirm with yes. Never ask for, print, capture or relay invitations, device codes or tokens. Managers authorize separately via `atp invite login [--server URL] [--no-browser]`; ordinary login cannot manage. Explain `atp invite create --name NAME` but leave creation to the user: one-time secrets are displayed only then. Default access is permanent for all models with existing limits unchanged; --days limits redemption only. See `atp invite create --help`. `atp invite list` shows metadata; `atp invite revoke ID` cancels pending invitations only. `atp invite logout` ends management only."),
    ("routing", "Default backend and one-shot overrides", "`atp use` shows the saved preference (initially local); `atp use local` or `atp use cloud` changes it for new commands. `atp claude --cloud` or `atp codex --local` overrides it once. Put proxy options before client arguments or `--`. Never switch providers silently. Confirm before sending project content to a Hub. Signing in alone does not change routing."),
    ("usage", "Daily usage and estimated API costs", "`atp usage --days 7` shows local calendar days. `atp usage --html` opens an offline report; `atp usage --json` is for automation. Amounts are estimates, not invoices. Never share a usage report without consent."),
    ("claude", "Launch Claude Code", "Use `atp claude` for an interactive session or `atp claude -- -p \"prompt\"` for one request. Put proxy options before `--`, e.g. `atp claude --local --account work -- -p \"prompt\"`. ATP supplies per-instance settings; do not edit global Claude settings."),
    ("codex", "Launch Codex or configure its desktop client", "Prefer `atp codex` or `atp codex -- exec \"prompt\"` for one run. Only with consent, `atp setup codex` changes the persistent provider for CLI and desktop. Restart the client. Undo with `atp setup codex --undo`."),
    ("accounts", "Local accounts and sign-out", "`atp whoami --local` lists ATP account names, not secrets. `atp login --local` runs the official Copilot CLI. Copilot sign-in alone does not provision ATP access. `atp account list --check` verifies saved ATP accounts online. Select one via `atp claude --local --account NAME`. Only with consent, `atp logout --local --account NAME` forgets an ATP entry, not other tools' logins. Never ask for tokens in chat."),
    ("models", "List models and set a per-run mapping", "Use `atp models --cloud` for assigned Hub models or `atp models --local --account NAME` for local availability. Substitute a returned ID in `atp claude --local --account NAME --map opus=MODEL`. Codex defaults to the opus mapping unless a client model is specified. Repeat `--map FAMILY=MODEL` for other families."),
    ("proxy", "Inspect, start or stop an instance", "Use `atp status` for the default instance, `atp serve` for foreground operation. Repeat the original proxy options when targeting an instance, e.g. `atp status --account work`. Confirm before `atp stop --account work` because other sessions may depend on it."),
    ("troubleshoot", "CLI, connectivity or model errors", "Start with `atp doctor`. It checks executable paths, ATP configuration, saved Hub session expiry and loopback health, not model entitlement. Missing CLI: check PATH and npm, then retry in a terminal. Connection failure: check `atp status` with the original proxy options and ensure NO_PROXY includes localhost and 127.0.0.1. Authorization or quota: see `atp skill accounts`. Model unavailable: see `atp skill models`. Redact logs before sharing."),
];

fn render(topic: Option<&str>) -> Result<String, String> {
    if let Some(name) = topic {
        return TOPICS
            .iter()
            .find(|t| t.0 == name)
            .map(|(_, title, text)| format!("# {title}\n\n{text}\n"))
            .ok_or_else(|| format!("unknown topic `{name}`; run `atp skill` for the index"));
    }
    let mut out = String::from("# ATP — read only the topic you need. Never print tokens.\n");
    for (name, title, _) in TOPICS {
        out.push_str(&format!("- `atp skill {name}` — {title}\n"));
    }
    out.push_str(
        "Guide management: `atp skill install`, `atp skill status`, `atp skill uninstall`.\n",
    );
    Ok(out)
}

pub fn guide(topic: Option<&str>) -> Result<(), String> {
    print!("{}", render(topic)?);
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Install,
    Status,
    Uninstall,
}

#[derive(Debug, PartialEq)]
enum State {
    Missing,
    Managed,
    Other,
}

fn inspect(path: &Path) -> io::Result<State> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::Missing),
        Err(e) => Err(e),
        Ok(m)
            if m.is_file()
                && m.len() == STUB.len() as u64
                && fs::read(path)? == STUB.as_bytes() =>
        {
            Ok(State::Managed)
        }
        Ok(_) => Ok(State::Other),
    }
}

fn apply(path: &Path, mode: Mode) -> io::Result<()> {
    match mode {
        Mode::Install => {
            fs::create_dir_all(path.parent().unwrap())?;
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)?
                .write_all(STUB.as_bytes())
        }
        Mode::Uninstall if inspect(path)? == State::Managed => fs::remove_file(path),
        _ => Err(io::Error::other("not an unmodified ATP guide")),
    }
}

pub fn manage(mode: Mode, client: Option<&str>, all: bool) -> Result<(), String> {
    let home = std::env::home_dir().ok_or("cannot locate user home directory")?;
    let mut pending = Vec::new();
    for (name, dir) in [
        ("claude", ".claude"),
        ("codex", ".agents"),
        ("copilot", ".copilot"),
    ] {
        if client.is_some_and(|c| c != name) {
            continue;
        }
        let path = home.join(dir).join("skills/atp/SKILL.md");
        let state = inspect(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if mode == Mode::Install
            && client.is_none()
            && !all
            && state == State::Missing
            && find(name).is_none()
            && !home.join(format!(".{name}")).is_dir()
        {
            continue;
        }
        let label = match state {
            State::Managed => "installed (guide v1)",
            State::Missing => "not installed",
            State::Other => "custom or modified; skipped",
        };
        println!("{name}: {label} — {}", path.display());
        if matches!(
            (mode, state),
            (Mode::Install, State::Missing) | (Mode::Uninstall, State::Managed)
        ) {
            pending.push(path);
        }
    }
    if mode == Mode::Status {
        return Ok(());
    }
    if pending.is_empty() {
        println!("No changes. Use `atp skill status` to check all paths.");
        return Ok(());
    }
    if !io::stdin().is_terminal()
        || !io::stderr().is_terminal()
        || !io::stdout().is_terminal()
        || std::env::var_os("CI").is_some()
    {
        return Err("run interactively to confirm guide changes".into());
    }
    let verb = if mode == Mode::Install {
        "Install"
    } else {
        "Remove"
    };
    let prompt = format!("{verb} {} ATP guide(s)?", pending.len());
    if !confirm(&mut io::stdin().lock(), &mut io::stderr().lock(), &prompt)
        .map_err(|e| e.to_string())?
    {
        return Err("cancelled; no files changed".into());
    }
    for path in pending {
        apply(&path, mode).map_err(|e| format!("{}: {e}", path.display()))?;
        println!("{verb}: {}", path.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn index_and_topics_are_separate() {
        let index = render(None).unwrap();
        for &(name, _, body) in TOPICS {
            assert!(index.contains(&format!("atp skill {name}`")));
            assert!(!index.contains(body));
            let page = render(Some(name)).unwrap();
            assert!(page.contains(body));
            assert_eq!(TOPICS.iter().filter(|t| page.contains(t.2)).count(), 1);
        }
        assert!(render(Some("unknown")).is_err());
    }

    #[test]
    fn preserve_custom_files() {
        let dir = std::env::temp_dir().join(format!("atp-skill-test-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("SKILL.md");
        assert_eq!(inspect(&path).unwrap(), State::Missing);
        apply(&path, Mode::Install).unwrap();
        assert_eq!(inspect(&path).unwrap(), State::Managed);
        apply(&path, Mode::Uninstall).unwrap();
        assert!(!path.exists());
        fs::write(&path, "user notes").unwrap();
        assert_eq!(inspect(&path).unwrap(), State::Other);
        assert!(apply(&path, Mode::Install).is_err());
        assert!(apply(&path, Mode::Uninstall).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"user notes");
        fs::remove_file(path).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
