//! Files in the data directory: `~/.switchboard`, or `$SB_HOME`.
use anyhow::{Context, Result};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub struct Paths(pub PathBuf);

impl Paths {
    pub fn find() -> Option<Paths> {
        let dir = std::env::var_os("SB_HOME").filter(|v| !v.is_empty()).map(PathBuf::from);
        dir.or_else(|| Some(home()?.join(".switchboard"))).map(Paths)
    }
    pub fn socket(&self) -> PathBuf {
        self.0.join("sb.sock")
    }
    pub fn db(&self) -> PathBuf {
        self.0.join("switchboard.db")
    }
    pub fn rules(&self) -> PathBuf {
        self.0.join("rules.toml")
    }
    pub fn port(&self) -> PathBuf {
        self.0.join("port")
    }
    /// Process id of the running daemon, for `make stop`.
    pub fn pid(&self) -> PathBuf {
        self.0.join("daemon.pid")
    }
    pub fn create(&self) -> Result<()> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.0)?;
        fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700))?;
        Ok(())
    }
    /// Random hex kept in a file, created on first use.
    pub fn secret(&self, name: &str) -> Result<String> {
        let path = self.0.join(name);
        if let Ok(s) = fs::read_to_string(&path)
            && s.trim().len() >= 32
        {
            return Ok(s.trim().to_owned());
        }
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        write_private(&path, hex.as_bytes())?;
        Ok(hex)
    }
    /// The UI address. The token is in the fragment, which browsers never send to a server.
    pub fn url(&self) -> Result<String> {
        let port = fs::read_to_string(self.port()).context("the daemon has not run yet; start it with `sb daemon`")?;
        Ok(format!("http://127.0.0.1:{}/#token={}", port.trim(), self.secret("token")?))
    }
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Replaces a file in one step, readable only by the user.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write_atomic(path, bytes, 0o600)
}

pub fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let tmp = path.with_extension(format!("sb-tmp-{}", std::process::id()));
    let mut f = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(mode))?;
    fs::rename(&tmp, path).with_context(|| path.display().to_string())
}
