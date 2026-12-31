//! `<data dir>/team.json`: the user's choices for the team link.
//!
//! The link is off until the user turns it on and picks one address. With the address the
//! user says yes to the network it is in: when this computer gets another address there, the
//! link goes on at that one by itself ([`TeamConfig::place`]). In every other network it
//! waits for a new choice.

use std::{
    fs,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
};

use anyhow::{bail, Context as _, Result};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::{
    identity::write_private,
    net::{same_interface, Address, Network},
};

pub const FILE: &str = "team.json";
/// The UDP port of the link unless the user picks another.
pub const DEFAULT_PORT: u16 = 8788;
/// The port of Argus's local HTTP server. The link never takes it.
pub const HTTP_PORT: u16 = 8787;
/// The longest device name, in characters.
pub const NAME_CHARS: usize = 60;
/// Networks that are remembered. The one that was chosen longest ago goes.
pub const NETWORKS_MAX: usize = 8;

/// A network the user said yes to: the link was turned on there, or moved there, by a click.
///
/// It is known by its interface and its range of addresses, and by nothing else. Another
/// Wi-Fi with the same range of addresses cannot be told from it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownNetwork {
    /// For example `en0`.
    pub interface: String,
    /// For example `192.168.1.0/24`.
    pub network: Network,
}

impl KnownNetwork {
    /// Whether `address` is in this network. The masks have to be the same too: a large
    /// range that has a smaller one in it is another network.
    fn has(&self, address: &Address) -> bool {
        self.network == address.network && same_interface(&self.interface, &address.name)
    }
}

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
    /// The networks the user said yes to, the one that was chosen last at the end. An
    /// earlier Argus does not know them and leaves them out when it writes the file.
    #[serde(deserialize_with = "readable", skip_serializing_if = "Vec::is_empty")]
    pub networks: Vec<KnownNetwork>,
}

/// The networks that can be read, the newest [`NETWORKS_MAX`] of them. They are a help and
/// no more: the switch and the address must not get lost over one of them.
fn readable<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<KnownNetwork>, D::Error> {
    let listed = Value::deserialize(deserializer)?;
    let one = |listed: &Value| serde_json::from_value(listed.clone()).ok();
    let mut networks: Vec<KnownNetwork> = listed.as_array().into_iter().flatten().filter_map(one).collect();
    networks.drain(..networks.len().saturating_sub(NETWORKS_MAX));
    Ok(networks)
}

impl Default for TeamConfig {
    fn default() -> TeamConfig {
        TeamConfig {
            on: false,
            port: DEFAULT_PORT,
            address: None,
            device_name: default_device_name(),
            networks: Vec::new(),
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

    /// The user said yes to the network of `address`: from now on it is the newest one.
    pub fn remember(&mut self, address: &Address) {
        // The mask of some VPNs covers one address, and that is another one each time: of
        // those the last one is enough, or they would push the other networks out.
        let same = |known: &KnownNetwork| {
            let alone = known.network.is_one_address() && address.network.is_one_address();
            known.has(address) || (alone && same_interface(&known.interface, &address.name))
        };
        self.networks.retain(|known| !same(known));
        self.networks.push(KnownNetwork {
            interface: address.name.clone(),
            network: address.network,
        });
        self.networks.drain(..self.networks.len().saturating_sub(NETWORKS_MAX));
    }

    /// Where the link belongs, of the addresses this computer has `now`: the address that
    /// was chosen, or another one in a network the user said yes to. `None` when there is
    /// neither: then only the user can say where it goes on.
    ///
    /// The network that was chosen last comes first. So a link that went on in the Wi-Fi
    /// while the VPN was away goes back to the VPN, where the others look for it.
    pub fn place<'a>(&self, now: &'a [Address]) -> Option<&'a Address> {
        let here = now.iter().find(|address| Some(address.ip) == self.address);
        let rank = |address: &Address| self.networks.iter().rposition(|known| known.has(address));
        let mut best: Option<(usize, &Address)> = None;
        for address in here.into_iter().chain(now) {
            if let Some(rank) = rank(address).filter(|rank| best.is_none_or(|(best, _)| *rank > best)) {
                best = Some((rank, address));
            }
        }
        match (here, here.and_then(rank), best) {
            // An address that is there is given up only for a network that was chosen later.
            (Some(_), Some(rank), Some((better, best))) if better > rank => Some(best),
            (Some(here), ..) => Some(here),
            (None, _, best) => best.map(|(_, address)| address),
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
            networks: vec![KnownNetwork {
                interface: "en0".to_string(),
                network: "192.168.1.0/24".parse().unwrap(),
            }],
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

    /// What an earlier Argus knows of the file.
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(default)]
    struct Earlier {
        on: bool,
        port: u16,
        address: Option<IpAddr>,
        device_name: String,
    }

    impl Default for Earlier {
        fn default() -> Earlier {
            Earlier {
                on: false,
                port: DEFAULT_PORT,
                address: None,
                device_name: String::new(),
            }
        }
    }

    #[test]
    fn the_file_goes_both_ways_between_this_argus_and_an_earlier_one() {
        let dir = tempfile::tempdir().unwrap();
        // As 0.9.0 wrote it.
        let earlier = r#"{"on":true,"port":9100,"address":"192.168.1.20","device_name":"Mac of Bat"}"#;
        fs::write(TeamConfig::path(dir.path()), earlier).unwrap();
        let mut config = TeamConfig::load(dir.path()).unwrap();
        assert_eq!(config.bind(), Some("192.168.1.20:9100".parse().unwrap()));
        assert_eq!(config.networks, []);
        // Without a network the file holds what it always held.
        config.save(dir.path()).unwrap();
        let text = |dir: &Path| fs::read_to_string(TeamConfig::path(dir)).unwrap();
        assert!(!text(dir.path()).contains("networks"));

        config.remember(&at("en0", "192.168.1.20/24"));
        config.save(dir.path()).unwrap();
        let read: Earlier = serde_json::from_str(&text(dir.path())).unwrap();
        assert_eq!(read, serde_json::from_str::<Earlier>(earlier).unwrap());
        let known: Value = serde_json::from_str(&text(dir.path())).unwrap();
        assert_eq!(
            known["networks"],
            serde_json::json!([{ "interface": "en0", "network": "192.168.1.0/24" }])
        );
    }

    #[test]
    fn a_network_that_cannot_be_read_does_not_cost_the_switch() {
        let dir = tempfile::tempdir().unwrap();
        let read = |networks: &str| {
            let text = format!(r#"{{"on":true,"address":"10.0.0.5","networks":{networks}}}"#);
            fs::write(TeamConfig::path(dir.path()), text).unwrap();
            let config = TeamConfig::load(dir.path()).unwrap();
            assert!(config.bind().is_some());
            config.networks
        };
        for bad in ["null", "7", r#"{"en0":"10.0.0.0/8"}"#, r#"[1, {"interface":"en0"}]"#] {
            assert_eq!(read(bad), [], "{bad}");
        }
        let one = r#"{"interface":"en0","network":"10.0.0.0/8"}"#;
        assert_eq!(
            read(&format!(r#"[{{"interface":"en0","network":"ten"}}, {one}]"#)).len(),
            1
        );
        // No more than are kept.
        assert_eq!(read(&format!("[{}]", vec![one; 20].join(","))).len(), NETWORKS_MAX);
    }

    /// An address as the system lists it.
    fn at(interface: &str, address: &str) -> Address {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("one");
        fs::write(&file, format!("{interface} {address}")).unwrap();
        crate::net::addresses_in(&file).remove(0)
    }

    #[test]
    fn eight_networks_are_remembered_and_the_newest_is_the_last() {
        let mut config = TeamConfig::default();
        for net in 1..=10 {
            config.remember(&at("en0", &format!("192.168.{net}.20/24")));
        }
        let shown = |config: &TeamConfig| -> Vec<String> {
            let one = |known: &KnownNetwork| format!("{} {}", known.interface, known.network);
            config.networks.iter().map(one).collect()
        };
        assert_eq!(config.networks.len(), NETWORKS_MAX);
        assert_eq!(shown(&config)[0], "en0 192.168.3.0/24");
        assert_eq!(shown(&config)[7], "en0 192.168.10.0/24");
        // One that is known already is not there twice: it becomes the newest.
        config.remember(&at("en0", "192.168.4.77/24"));
        assert_eq!(config.networks.len(), NETWORKS_MAX);
        assert_eq!(shown(&config)[7], "en0 192.168.4.0/24");
        // The same range at another interface, or with another mask, is another network.
        config.networks.truncate(1);
        config.remember(&at("en7", "192.168.3.20/24"));
        config.remember(&at("en0", "192.168.3.20/16"));
        assert_eq!(
            shown(&config),
            ["en0 192.168.3.0/24", "en7 192.168.3.0/24", "en0 192.168.0.0/16"]
        );
        // A VPN that gives one address, and another one each time, takes one place.
        for host in 2..=9 {
            config.remember(&at(&format!("utun{host}"), &format!("10.8.0.{host}/32")));
        }
        assert_eq!(shown(&config)[3..], ["utun9 10.8.0.9/32"]);
    }

    #[test]
    fn the_link_goes_on_only_in_a_network_the_user_said_yes_to() {
        let mut config = TeamConfig {
            on: true,
            ..TeamConfig::default()
        };
        let choose = |config: &mut TeamConfig, address: &Address| {
            config.address = Some(address.ip);
            config.remember(address);
        };
        let place = |config: &TeamConfig, now: &[Address]| config.place(now).map(|address| address.ip.to_string());
        let home = at("en0", "192.168.1.20/24");
        choose(&mut config, &home);
        assert_eq!(place(&config, std::slice::from_ref(&home)).unwrap(), "192.168.1.20");

        // Another address in the same network, here the second of three.
        let (elsewhere, moved) = (at("en0", "10.0.0.5/24"), at("en0", "192.168.1.31/24"));
        let vpn = at("utun4", "10.8.0.2/24");
        assert_eq!(
            place(&config, &[elsewhere.clone(), moved.clone(), vpn.clone()]).unwrap(),
            "192.168.1.31"
        );
        // Another Wi-Fi, the same range at another interface, and nothing at all.
        assert_eq!(place(&config, &[elsewhere.clone(), vpn.clone()]), None);
        assert_eq!(place(&config, &[at("bridge100", "192.168.1.31/24")]), None);
        assert_eq!(place(&config, &[]), None);

        // The user chose the VPN after that. While it is away the link is in the Wi-Fi it
        // knows, and when it is back, with another number, the link goes back to it.
        choose(&mut config, &vpn);
        assert_eq!(place(&config, &[home.clone(), vpn.clone()]).unwrap(), "10.8.0.2");
        assert_eq!(place(&config, std::slice::from_ref(&home)).unwrap(), "192.168.1.20");
        config.address = Some(home.ip);
        assert_eq!(
            place(&config, &[home.clone(), elsewhere.clone()]).unwrap(),
            "192.168.1.20"
        );
        let back = at("utun7", "10.8.0.6/24");
        assert_eq!(place(&config, &[home.clone(), back.clone()]).unwrap(), "10.8.0.6");
        // The user chooses the Wi-Fi again: now it is the newest, and the link stays.
        choose(&mut config, &home);
        assert_eq!(place(&config, &[home.clone(), back.clone()]).unwrap(), "192.168.1.20");

        // An address of a network that nobody wrote down is not left for another one: an
        // earlier Argus bound the link there, by the user's choice.
        config.address = Some(elsewhere.ip);
        assert_eq!(place(&config, &[home, elsewhere, back]).unwrap(), "10.0.0.5");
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
