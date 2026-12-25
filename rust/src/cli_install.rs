use std::io::{self, BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};

pub enum Client {
    Claude,
    Codex,
    Copilot,
}

pub(crate) fn find(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&paths) {
        #[cfg(windows)]
        for ext in ["exe", "cmd", "bat"] {
            let path = dir.join(format!("{name}.{ext}"));
            if path.is_file() {
                return Some(path);
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.join(name);
            if let Ok(meta) = path.metadata() {
                if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
                    return Some(path);
                }
            }
        }
    }
    None
}

pub(crate) fn confirm(
    input: &mut impl BufRead,
    output: &mut impl Write,
    prompt: &str,
) -> io::Result<bool> {
    write!(output, "{prompt} [y/N] ")?;
    output.flush()?;
    let mut answer = String::new();
    input.read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

impl Client {
    pub fn ensure(self) -> Result<PathBuf, String> {
        let (name, package) = match self {
            Self::Claude => ("claude", "@anthropic-ai/claude-code"),
            Self::Codex => ("codex", "@openai/codex"),
            Self::Copilot => ("copilot", "@github/copilot"),
        };
        if let Some(path) = find(name) {
            return Ok(path);
        }
        let install = format!("npm install -g {package}");
        let missing = format!("`{name}` not found on PATH");
        if !io::stdin().is_terminal()
            || !io::stderr().is_terminal()
            || std::env::var_os("CI").is_some()
        {
            return Err(format!("{missing}. Install it first: {install}"));
        }
        let npm = find("npm").ok_or_else(|| {
            format!("{missing}. Install Node.js with npm first, then run `{install}` or retry atp.")
        })?;
        let prompt = format!("atp: {missing}. Install globally with `{install}`?");
        if !confirm(&mut io::stdin().lock(), &mut io::stderr().lock(), &prompt)
            .map_err(|e| format!("cannot confirm installation: {e}"))?
        {
            return Err(format!(
                "installation cancelled. To install manually: {install}"
            ));
        }
        // Keep stdout reserved for the client's output, including JSON and piped output.
        let status = Command::new(npm)
            .args(["install", "-g", package])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .status()
            .map_err(|e| format!("cannot run `{install}`: {e}"))?;
        if !status.success() {
            return Err(format!("`{install}` failed ({status})"));
        }
        find(name).ok_or_else(|| {
            format!("npm finished but {missing}. Add npm's global bin directory to PATH and retry.")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_consent_and_only_one_line() {
        for answer in ["y", "Y", "yes", " YES ", "", "no", "n", "maybe", "yep"] {
            let text = format!("{answer}\nnext\n");
            let mut input = text.as_bytes();
            let mut output = Vec::new();
            assert_eq!(
                confirm(&mut input, &mut output, "Install?").unwrap(),
                matches!(answer, "y" | "Y" | "yes" | " YES ")
            );
            assert_eq!(input, b"next\n");
            assert_eq!(output, b"Install? [y/N] ");
        }
        assert!(!confirm(&mut io::empty(), &mut Vec::new(), "Install?").unwrap());
    }
}
