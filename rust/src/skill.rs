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
    ("start", "First run", "Check `atp account list`. If empty, see `atp skill accounts`. Launch `atp claude` or `atp codex`; the proxy starts automatically. If the CLI is missing, let the user confirm npm installation interactively."),
    ("claude", "Launch Claude Code", "Use `atp claude` for an interactive session or `atp claude -- -p \"prompt\"` for one request. Put proxy options before `--`, e.g. `atp claude --account work -- -p \"prompt\"`. ATP supplies per-instance settings; do not edit global Claude settings."),
    ("codex", "Launch Codex or configure its desktop client", "Prefer `atp codex` or `atp codex -- exec \"prompt\"` for one run. Only with consent, `atp setup codex` changes the persistent provider for CLI and desktop. Restart the client. Undo with `atp setup codex --undo`."),
    ("accounts", "Sign in or select an account", "Use `atp account list` locally; `atp account list --check` contacts GitHub. For a new login, ask the user to run `atp account add` and complete device authorization. Select a stored account with `atp claude --account NAME` or `atp codex --account NAME`. Never ask for a token in chat."),
    ("models", "List models and set a per-run mapping", "Run `atp models --account NAME` to check availability. Substitute a returned ID in `atp claude --account NAME --map opus=MODEL`. Codex defaults to the opus mapping unless a client model is specified. Repeat `--map FAMILY=MODEL` for other families."),
    ("proxy", "Inspect, start or stop an instance", "Use `atp status` for the default instance, `atp serve` for foreground operation. Repeat the original proxy options when targeting an instance, e.g. `atp status --account work`. Confirm before `atp stop --account work` because other sessions may depend on it."),
    ("troubleshoot", "CLI, connectivity or model errors", "Missing CLI: check PATH and npm, then retry in a terminal. Connection failure: check `atp status` with the original proxy options and ensure NO_PROXY includes localhost and 127.0.0.1. Authorization or quota: see `atp skill accounts`. Model unavailable: see `atp skill models`. Redact logs before sharing."),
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
