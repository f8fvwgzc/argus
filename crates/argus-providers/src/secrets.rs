//! The API keys (`<data dir>/secrets.json`, mode 0600) and the addresses they
//! may go to.
//!
//! A key leaves this process only towards the host it was given for, or in the
//! environment of the CLI of the same company. It is wrapped in [`Secret`],
//! which prints as `***`.

use crate::file::Saved;
use crate::ProviderId;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const FILE: &str = "secrets.json";

/// A text that must not be shown: an API key.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

impl Secret {
    /// The key in `text`, trimmed. Refused when it holds a space, a control
    /// character or anything else that cannot be in a header.
    pub fn parse(text: &str) -> Result<Secret> {
        let text = text.trim();
        if text.is_empty() {
            bail!("the API key is empty");
        }
        if text.len() > 1000 || !text.chars().all(|c| c.is_ascii_graphic()) {
            bail!("the API key has characters an API key cannot have");
        }
        Ok(Secret(text.to_string()))
    }

    /// The key itself: for a header or the environment of a child, never for a
    /// text somebody reads.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The value of the `Authorization` header.
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }

    /// `text` without the key, and without what is left of one: a provider
    /// repeats a refused key with its middle starred out.
    pub fn redact(&self, text: &str) -> String {
        let text = text.replace(&self.0, "***");
        let mut out = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(at) = rest.find("sk-") {
            let (before, key) = rest.split_at(at);
            out.push_str(before);
            let starts_word = !before.ends_with(|c: char| c.is_alphanumeric());
            let end = key
                .find(|c: char| !(c.is_ascii_alphanumeric() || "-_*".contains(c)))
                .unwrap_or(key.len());
            out.push_str(if starts_word && end > 8 { "***" } else { &key[..end] });
            rest = &key[end..];
        }
        out + rest
    }
}

/// The company's own address of an API.
pub(crate) fn own_url(api: ProviderId) -> &'static str {
    match api.api() {
        ProviderId::Anthropic => "https://api.anthropic.com",
        _ => "https://api.openai.com/v1",
    }
}

/// The names inside `secrets.json` of an API's key and of the address it was
/// given for.
fn names(api: ProviderId) -> (&'static str, &'static str) {
    match api.api() {
        ProviderId::Anthropic => ("anthropic_api_key", "anthropic_api_key_for"),
        _ => ("openai_api_key", "openai_api_key_for"),
    }
}

/// The variables of this process that may hold the key of `id`, the first that
/// is set counts. Codex has one of its own, which no other program reads.
pub(crate) fn variables(id: ProviderId) -> &'static [&'static str] {
    match id {
        ProviderId::Codex => &["CODEX_API_KEY", "OPENAI_API_KEY"],
        ProviderId::Openai => &["OPENAI_API_KEY"],
        ProviderId::Claude | ProviderId::Anthropic => &["ANTHROPIC_API_KEY"],
    }
}

/// Scheme, host and port of an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Origin {
    scheme: String,
    host: String,
    port: u16,
}

/// The address `text` without a trailing `/`, and its origin. Only https, or
/// http to this machine: the key travels with every request.
pub(crate) fn parse_base_url(text: &str) -> Result<(String, Origin)> {
    let text = text.trim().trim_end_matches('/');
    let url: ureq::http::Uri = text
        .parse()
        .map_err(|_| anyhow!("the address of the API is not a URL"))?;
    let (Some(scheme), Some(authority)) = (url.scheme_str(), url.authority()) else {
        bail!("the address of the API must start with https://");
    };
    // The client of these calls panics on a port or a host that is none.
    if url::Url::parse(text).is_err() {
        bail!("the address of the API is not a URL");
    }
    if authority.as_str().contains('@') || text.contains(['?', '#']) {
        bail!("the address of the API must not hold a user name, a query or a fragment");
    }
    let host = authority.host().to_ascii_lowercase();
    let port = match scheme {
        "https" => 443,
        "http" if is_loopback(&host) => 80,
        "http" => bail!("http is only allowed to this machine; use https"),
        _ => bail!("the address of the API must start with https://"),
    };
    let origin = Origin {
        scheme: scheme.to_string(),
        host,
        port: authority.port_u16().unwrap_or(port),
    };
    Ok((text.to_string(), origin))
}

fn is_loopback(host: &str) -> bool {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    host == "localhost" || bare.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// True when a key for one address may go to the other.
pub(crate) fn same_host(a: &str, b: &str) -> bool {
    let origin = |url| parse_base_url(url).ok().map(|(_, origin)| origin);
    origin(a) == origin(b)
}

/// The stored keys, each with the address it was given for.
#[derive(Debug, Clone, Default)]
pub(crate) struct Keys {
    keys: HashMap<ProviderId, (Secret, String)>,
    /// Why the file could not be read, for the user.
    pub damage: Option<String>,
}

impl Keys {
    /// `saved` are the settings, `None` when they could not be read. A key from
    /// before its address was kept with it is for the one that is set; when
    /// nobody knows which that was, its address stays empty and it goes nowhere.
    pub(crate) fn load(data_dir: &Path, saved: Option<&Saved>) -> Keys {
        let file = match read(data_dir) {
            Ok(file) => file,
            Err(e) => {
                eprintln!("argus: warning: {e:#}");
                return Keys {
                    damage: Some(format!("The saved API keys are not used: {e:#}.")),
                    ..Keys::default()
                };
            }
        };
        let text = |name: &str| file.get(name).and_then(Value::as_str);
        let mut keys = HashMap::new();
        for api in [ProviderId::Openai, ProviderId::Anthropic] {
            let (name, address) = names(api);
            let Some(key) = text(name).and_then(|key| Secret::parse(key).ok()) else {
                continue;
            };
            let url = text(address).unwrap_or_else(|| {
                let url = saved.map_or("", |saved| saved.base_url(api));
                if let Err(e) = store(data_dir, api, Some((&key, url))) {
                    eprintln!("argus: warning: {e:#}");
                }
                url
            });
            keys.insert(api, (key, url.to_string()));
        }
        Keys { keys, damage: None }
    }

    /// The key of `api`, when it was given for the host of `url`.
    pub(crate) fn for_address(&self, api: ProviderId, url: &str) -> Option<&Secret> {
        let (key, given_for) = self.keys.get(&api)?;
        same_host(given_for, url).then_some(key)
    }

    pub(crate) fn has(&self, api: ProviderId) -> bool {
        self.keys.contains_key(&api)
    }
}

/// The whole file; empty when there is none. The error says where the file is
/// and nothing of what it holds.
fn read(data_dir: &Path) -> Result<Map<String, Value>> {
    let path = data_dir.join(FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Map::new()),
        Err(e) => bail!("{} cannot be read ({e})", path.display()),
    };
    serde_json::from_slice(&bytes).map_err(|_| anyhow!("{} is damaged; repair the file or delete it", path.display()))
}

/// Store the key of an API with the address it is for, or remove it. What else
/// the file holds stays; one that cannot be read is left as it is.
pub(crate) fn store(data_dir: &Path, api: ProviderId, key: Option<(&Secret, &str)>) -> Result<()> {
    let path = data_dir.join(FILE);
    let (name, address) = names(api);
    let mut file = read(data_dir).context(match key {
        Some(_) => "the API key could not be saved",
        None => "the API key could not be removed",
    })?;
    match key {
        Some((key, url)) => {
            file.insert(name.to_string(), Value::from(key.expose()));
            file.insert(address.to_string(), Value::from(url));
        }
        None => {
            file.remove(name);
            file.remove(address);
        }
    }
    if !file.is_empty() {
        return write_private(&path, &serde_json::to_vec_pretty(&file)?).context("the API key could not be saved");
    }
    match std::fs::remove_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e).context("the API key could not be removed"),
        _ => Ok(()),
    }
}

/// Replace `path` in one step with a file only this user can read, from its
/// creation on.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().ok_or_else(|| anyhow!("no folder to write to"))?;
    std::fs::create_dir_all(dir)?;
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let temporary = dir.join(format!(".argus-{}-{count}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = (|| -> Result<()> {
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-proj-abcdefghijklmnop";

    #[test]
    fn the_key_is_never_printed() {
        let key = Secret::parse(&format!(" {KEY}\n")).unwrap();
        assert_eq!(format!("{key:?} {:?}", Some(&key)), "*** Some(***)");
        assert_eq!(key.redact(&format!("bad key {KEY}.")), "bad key ***.");
        assert_eq!(
            key.redact("Incorrect API key provided: sk-proj-ab*********mnop. See task-list"),
            "Incorrect API key provided: ***. See task-list"
        );
        for bad in ["", "  ", "a\nb", "a b", "a\u{7}b", "ключ"] {
            let error = format!("{:#}", Secret::parse(bad).unwrap_err());
            assert!(bad.trim().is_empty() || !error.contains(bad), "{error}");
        }
    }

    #[test]
    fn base_urls() {
        for good in [
            "https://api.openai.com/v1/",
            "http://127.0.0.1:8080/v1",
            "http://localhost:1",
            "http://[::1]:9/v1",
        ] {
            assert!(parse_base_url(good).is_ok(), "{good}");
        }
        for bad in [
            "http://api.openai.com/v1",
            "http://localhost.example.com",
            "http://127.0.0.1.example.com",
            "https://user:pw@api.openai.com",
            "https://api.openai.com/v1?x=1",
            "https://api.openai.com/v1#x",
            "ftp://api.openai.com",
            "file:///etc/passwd",
            "api.openai.com",
            "https://api.openai.com:87870/v1",
            "https://256.0.0.1/v1",
            "",
        ] {
            assert!(parse_base_url(bad).is_err(), "{bad}");
        }
        assert!(same_host("https://api.openai.com/v1", "https://API.openai.com:443/v2"));
        assert!(!same_host("https://api.openai.com/v1", "https://example.com/v1"));
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_private_and_keeps_what_else_it_holds() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        // A wide file from elsewhere is replaced, not written into.
        std::fs::write(&file, r#"{"other":"kept"}"#).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
        let key = Secret::parse(KEY).unwrap();
        let url = "https://example.com/v1";
        let stored = |api| Keys::load(dir.path(), None).for_address(api, url).cloned();
        store(dir.path(), ProviderId::Openai, Some((&key, url))).unwrap();
        store(dir.path(), ProviderId::Anthropic, Some((&key, url))).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(stored(ProviderId::Openai), Some(key.clone()));
        store(dir.path(), ProviderId::Openai, None).unwrap();
        assert_eq!(stored(ProviderId::Openai), None);
        assert_eq!(stored(ProviderId::Anthropic), Some(key));
        assert_eq!(read(dir.path()).unwrap()["other"], "kept");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no temporary file is left"
        );
    }
}
