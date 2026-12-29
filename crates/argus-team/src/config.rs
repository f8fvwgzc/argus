//! `<data dir>/team.json`: the user's choices for the team link.
//!
//! The link is off until the user turns it on and picks one address.

use std::{
    fs,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::{bail, Context as _, Result};
use serde::{Deserialize, Serialize};

use crate::identity::write_private;

pub const FILE: &str = "team.json";
/// The UDP port of the link unless the user picks another.
pub const DEFAULT_PORT: u16 = 8788;
/// The port of Argus's local HTTP server. The link never takes it.
pub const HTTP_PORT: u16 = 8787;
/// The longest device name, in characters.
pub const NAME_CHARS: usize = 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamConfig {
    /// The one switch. Nothing is bound while it is off.
    pub on: bool,
    pub port: u16,
    /// The one address of this computer the link binds to. `None` until the user chose.
    pub address: Option<IpAddr>,
    /// How teammates see this computer.
    pub device_name: String,
}

impl Default for TeamConfig {
    fn default() -> TeamConfig {
        TeamConfig {
            on: false,
            port: DEFAULT_PORT,
            address: None,
            device_name: default_device_name(),
        }
    }
}

impl TeamConfig {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join(FILE)
    }

    /// The stored choices, or the defaults (off) when nothing was stored.
    pub fn load(data_dir: &Path) -> Result<TeamConfig> {
        let path = TeamConfig::path(data_dir);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(TeamConfig::default()),
            Err(error) => return Err(error).context("could not read team.json"),
        };
        let mut config: TeamConfig = serde_json::from_str(&text).context("team.json is not what Argus wrote")?;
        config.device_name = clean_device_name(&config.device_name);
        if config.device_name.is_empty() {
            config.device_name = default_device_name();
        }
        check_port(config.port)?;
        Ok(config)
    }

    /// Stores the choices (mode 0600).
    pub fn save(&self, data_dir: &Path) -> Result<()> {
        check_port(self.port)?;
        fs::create_dir_all(data_dir).context("could not make the data folder")?;
        let mut text = serde_json::to_string_pretty(self).context("could not write team.json")?;
        text.push('\n');
        write_private(&TeamConfig::path(data_dir), text.as_bytes())
    }

    /// Where the link binds when it is on and an address was chosen.
    pub fn bind(&self) -> Option<SocketAddr> {
        match (self.on, self.address) {
            (true, Some(address)) => Some(SocketAddr::new(address, self.port)),
            _ => None,
        }
    }
}

/// A port the link may take: 1024 to 65535 and not the HTTP port.
pub fn check_port(port: u16) -> Result<()> {
    if port < 1024 {
        bail!("The port must be 1024 or higher.");
    }
    if port == HTTP_PORT {
        bail!("Port {HTTP_PORT} is taken by Argus itself. Pick another port.");
    }
    Ok(())
}

/// A device name as it is stored and sent: one line, no control or direction characters,
/// at most [`NAME_CHARS`] characters.
pub fn clean_device_name(name: &str) -> String {
    crate::pair::clean_name(name, NAME_CHARS)
}

/// The computer's own name, without the `.local` ending.
pub fn default_device_name() -> String {
    let name = host_name();
    let name = name.strip_suffix(".local").unwrap_or(&name);
    let name = clean_device_name(name);
    if name.is_empty() {
        "This computer".to_string()
    } else {
        name
    }
}

#[cfg(not(unix))]
fn host_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

#[cfg(unix)]
fn host_name() -> String {
    let mut buffer = [0u8; 256];
    // SAFETY: the buffer is valid for its whole length and gethostname writes at most that
    // many bytes; the last byte is never handed over, so the text always ends in a zero.
    let done = unsafe { libc::gethostname(buffer.as_mut_ptr().cast(), buffer.len() - 1) };
    if done != 0 {
        return String::new();
    }
    let end = buffer.iter().position(|b| *b == 0).unwrap_or(0);
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn nothing_stored_means_off() {
        let dir = tempfile::tempdir().unwrap();
        let config = TeamConfig::load(dir.path()).unwrap();
        assert!(!config.on);
        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.address, None);
        assert!(!config.device_name.is_empty());
        assert_eq!(config.bind(), None);
        // Reading stores nothing.
        assert!(!TeamConfig::path(dir.path()).exists());
    }

    #[test]
    fn choices_are_stored_private_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let config = TeamConfig {
            on: true,
            port: 9100,
            address: Some("192.168.1.20".parse().unwrap()),
            device_name: "Mac of Bat".to_string(),
        };
        config.save(dir.path()).unwrap();
        let path = TeamConfig::path(dir.path());
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(TeamConfig::load(dir.path()).unwrap(), config);
        assert_eq!(config.bind(), Some("192.168.1.20:9100".parse().unwrap()));

        // On with no address binds nothing.
        let no_address = TeamConfig {
            address: None,
            ..config.clone()
        };
        assert_eq!(no_address.bind(), None);
        let off = TeamConfig { on: false, ..config };
        assert_eq!(off.bind(), None);
    }

    #[test]
    fn fields_that_are_missing_take_their_defaults_and_unknown_ones_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(TeamConfig::path(dir.path()), r#"{"on":true,"later":1}"#).unwrap();
        let config = TeamConfig::load(dir.path()).unwrap();
        assert!(config.on);
        assert_eq!(config.port, DEFAULT_PORT);
        assert_eq!(config.bind(), None);
    }

    #[test]
    fn a_bad_port_or_a_damaged_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = TeamConfig {
            port: HTTP_PORT,
            ..TeamConfig::default()
        };
        assert!(config.save(dir.path()).is_err());
        config.port = 80;
        assert!(config.save(dir.path()).is_err());
        assert!(!TeamConfig::path(dir.path()).exists());

        fs::write(TeamConfig::path(dir.path()), "{not json").unwrap();
        assert!(TeamConfig::load(dir.path()).is_err());
        fs::write(TeamConfig::path(dir.path()), r#"{"port":8787}"#).unwrap();
        assert!(TeamConfig::load(dir.path()).is_err());
    }

    #[test]
    fn a_device_name_is_one_clean_line() {
        assert_eq!(clean_device_name("  Mac\nof\u{202e} Bat\t"), "Mac of Bat");
        assert_eq!(clean_device_name(&"x".repeat(200)).chars().count(), NAME_CHARS);
        assert!(!default_device_name().is_empty());
        assert!(!default_device_name().ends_with(".local"));
    }
}
