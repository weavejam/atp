//! Persist only a routing preference, never credentials. An invalid setting must not
//! silently send requests to a different provider.
use crate::store;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Backend {
    Local,
    Cloud,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Cloud => "cloud",
        }
    }
}

fn read(path: &Path) -> Result<Backend, String> {
    match fs::read_to_string(path) {
        Ok(s) => match s.trim() {
            "local" => Ok(Backend::Local),
            "cloud" => Ok(Backend::Cloud),
            _ => Err("invalid backend preference; run atp use local or atp use cloud".into()),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Backend::Local),
        Err(e) => Err(format!("cannot read backend preference: {e}")),
    }
}

fn save(path: &Path, backend: Backend) -> std::io::Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".backend-{}", uuid::Uuid::new_v4()));
    let mut f = fs::File::create_new(&tmp)?;
    let result = (|| {
        writeln!(f, "{}", backend.name())?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

fn resolve(path: &Path, local: bool, cloud: bool) -> Result<Backend, String> {
    match (local, cloud) {
        (true, true) => Err("choose either --local or --cloud, not both".into()),
        (true, false) => Ok(Backend::Local),
        (false, true) => Ok(Backend::Cloud),
        (false, false) => read(path),
    }
}

pub fn preference() -> Result<Option<Backend>, String> {
    let path = store::path("default-backend");
    if !path.try_exists().map_err(|e| e.to_string())? { return Ok(None); }
    read(&path).map(Some)
}

pub fn is_cloud(local: bool, cloud: bool) -> bool {
    resolve(&store::path("default-backend"), local, cloud).unwrap_or_else(|e| crate::fail(e))
        == Backend::Cloud
}

pub fn run(choice: Option<Backend>) -> Result<(), String> {
    let path = store::path("default-backend");
    if let Some(b) = choice {
        save(&path, b).map_err(|e| format!("cannot save default backend: {e}"))?;
    }
    let selected = read(&path)?;
    println!("Default backend: {}", selected.name());
    if choice == Some(Backend::Cloud) {
        println!("New requests use the signed-in ATP Hub. If needed, run atp login. No fallback to local accounts.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preference_and_overrides_are_separate() {
        let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let p = dir.join("default-backend");
        assert_eq!(read(&p).unwrap(), Backend::Local);
        save(&p, Backend::Cloud).unwrap();
        assert_eq!(resolve(&p, true, false).unwrap(), Backend::Local);
        assert_eq!(resolve(&p, false, false).unwrap(), Backend::Cloud);
        assert!(resolve(&p, true, true).is_err());
        save(&p, Backend::Local).unwrap();
        assert_eq!(resolve(&p, false, true).unwrap(), Backend::Cloud);
        assert_eq!(read(&p).unwrap(), Backend::Local);
        fs::write(&p, "invalid").unwrap();
        assert!(resolve(&p, false, false).is_err());
        assert_eq!(resolve(&p, true, false).unwrap(), Backend::Local);
        fs::remove_file(p).unwrap();
        fs::remove_dir(dir).unwrap();
    }
}
