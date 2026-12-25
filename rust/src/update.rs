//! Opt-in updates. Never run a remote script, use a client token or touch account state.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const REPO: &str = "weavejam/atp";
const LIMIT: u64 = 128 * 1024 * 1024;

fn version(s: &str) -> Result<[u64; 3]> {
    let parts: Vec<_> = s.split('.').collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err("expected a stable x.y.z release".into());
    }
    Ok([parts[0].parse()?, parts[1].parse()?, parts[2].parse()?])
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Package {
    Zip,
    Tar,
    Msi,
    Pkg,
    Deb,
}

fn package(exe: &Path) -> Result<(Package, &'static str)> {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => {
            if env::var_os("ProgramFiles")
                .map(PathBuf::from)
                .and_then(|p| p.join("atp/atp.exe").canonicalize().ok())
                .is_some_and(|p| p.as_path() == exe)
            {
                Ok((Package::Msi, "x86_64-pc-windows-msvc.msi"))
            } else {
                Ok((Package::Zip, "x86_64-pc-windows-msvc.zip"))
            }
        }
        ("macos", "x86_64" | "aarch64") if exe == Path::new("/usr/local/bin/atp") => {
            Ok((Package::Pkg, "universal-apple-darwin.pkg"))
        }
        ("macos", "x86_64" | "aarch64") => Ok((Package::Zip, "universal-apple-darwin.zip")),
        ("linux", "x86_64") if exe == Path::new("/usr/bin/atp") => Ok((Package::Deb, "amd64.deb")),
        ("linux", "x86_64") => Ok((Package::Tar, "x86_64-unknown-linux-gnu.tar.gz")),
        _ => Err("no official release for this platform".into()),
    }
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn verify(data: &[u8], digest: &str) -> Result<()> {
    if format!("sha256:{:x}", Sha256::digest(data)) != digest {
        return Err("release SHA256 mismatch; not installing".into());
    }
    Ok(())
}

fn replace(exe: &Path, archive: &Path, stage: &Path, expected: &str) -> Result<()> {
    // Extract only the binary, never archive-controlled paths or permissions.
    let new = stage.join(if cfg!(windows) { "atp.exe" } else { "atp" });
    let member = if cfg!(windows) { "atp.exe" } else { "atp" };
    let tar = if cfg!(windows) {
        PathBuf::from(env::var_os("SystemRoot").ok_or("missing SystemRoot")?)
            .join("System32/tar.exe")
    } else {
        PathBuf::from("/usr/bin/tar")
    };
    let status = Command::new(tar)
        .arg("-xOf")
        .arg(archive)
        .arg(member)
        .stdout(fs::File::create_new(&new)?)
        .status()?;
    if !status.success() || new.metadata()?.len() == 0 {
        return Err("could not unpack ATP".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    }
    let check = Command::new(&new).arg("--version").output()?;
    if !check.status.success()
        || String::from_utf8_lossy(&check.stdout).trim() != format!("atp {expected}")
    {
        return Err("unexpected binary version".into());
    }
    #[cfg(windows)]
    {
        // Running images cannot be overwritten. Keep the backup outside the cleanup guard.
        let backup = exe.with_extension(format!("old-{}", Uuid::new_v4()));
        fs::rename(exe, &backup)?;
        if let Err(e) = fs::rename(&new, exe) {
            fs::rename(&backup, exe)
                .map_err(|err| format!("{e}; restore {} manually: {err}", backup.display()))?;
            return Err(e.into());
        }
        if fs::remove_file(&backup).is_err() {
            eprintln!("Old image still in use: {}", backup.display());
        }
    }
    #[cfg(not(windows))]
    fs::rename(new, exe)?;
    Ok(())
}

pub async fn run(check: bool) -> Result<()> {
    let client = reqwest::Client::builder()
        .user_agent(concat!("atp/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .timeout(Duration::from_secs(120))
        .build()?;
    let release: Value = client
        .get(format!(
            "https://api.github.com/repos/{REPO}/releases/latest"
        ))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let latest = release["tag_name"]
        .as_str()
        .and_then(|s| s.strip_prefix('v'))
        .ok_or("missing release version")?;
    let current = env!("CARGO_PKG_VERSION");
    let (base, preview) = current.split_once('-').map_or((current, false), |(v, _)| (v, true));
    let newer = version(latest)? > version(base)? || (preview && version(latest)? == version(base)?);
    println!("ATP {current} · latest stable {latest}");
    if !newer {
        println!("Already up to date.");
        return Ok(());
    }
    if check {
        println!("Update available: atp update");
        return Ok(());
    }
    let exe = env::current_exe()?.canonicalize()?;
    let (kind, suffix) = package(&exe)?;
    let name = format!("atp-{latest}-{suffix}");
    let asset = release["assets"]
        .as_array()
        .and_then(|a| a.iter().find(|a| a["name"] == name))
        .ok_or("release is missing the required package")?;
    let digest = asset["digest"]
        .as_str()
        .ok_or("missing release SHA256 digest")?;
    let portable = matches!(kind, Package::Tar | Package::Zip);
    let root = if portable {
        exe.parent()
            .ok_or("missing installation directory")?
            .to_owned()
    } else {
        env::temp_dir()
    };
    let path = root.join(format!(".atp-update-{}", Uuid::new_v4()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&path)?;
    let stage = Stage(path);
    let archive = stage.0.join(&name);
    let mut response = client
        .get(format!(
            "https://github.com/{REPO}/releases/download/v{latest}/{name}"
        ))
        .send()
        .await?
        .error_for_status()?;
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if (data.len() + chunk.len()) as u64 > LIMIT {
            return Err("package too large".into());
        }
        data.extend_from_slice(&chunk);
    }
    verify(&data, digest)?;
    fs::File::create_new(&archive)?.write_all(&data)?;
    let status = match kind {
        Package::Zip | Package::Tar => {
            replace(&exe, &archive, &stage.0, latest)?;
            None
        }
        Package::Msi => Some(
            Command::new(
                PathBuf::from(env::var_os("SystemRoot").ok_or("missing SystemRoot")?)
                    .join("System32/msiexec.exe"),
            )
            .arg("/i")
            .arg(&archive)
            .arg("/norestart")
            .status()?,
        ),
        Package::Pkg => Some(
            Command::new("/usr/bin/sudo")
                .args(["/usr/sbin/installer", "-pkg"])
                .arg(&archive)
                .args(["-target", "/"])
                .status()?,
        ),
        Package::Deb => Some(
            Command::new("/usr/bin/sudo")
                .args(["/usr/bin/dpkg", "-i"])
                .arg(&archive)
                .status()?,
        ),
    };
    if let Some(s) = status {
        if !s.success() {
            return Err(format!("installer exited with {s}").into());
        }
    }
    println!("Installed ATP {latest}. Running proxy sessions stay on the previous version until restarted.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_only() {
        assert!(version("0.10.0").unwrap() > version("0.9.9").unwrap());
        for s in ["0.2", "0.2.0-rc1", "1.2.3/other", "../x"] {
            assert!(version(s).is_err())
        }
    }
    #[test]
    fn checksum_required() {
        let sha = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify(b"abc", sha).is_ok());
        assert!(verify(b"abd", sha).is_err());
        assert!(verify(b"abc", "").is_err())
    }
}
