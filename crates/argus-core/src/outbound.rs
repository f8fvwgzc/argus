//! Calls that leave this computer (to OpenAI, ChatGPT, GitHub and the AI
//! providers): which proxy they go through, and how the setting is said.
//!
//! The proxy comes from the environment first (the variables ureq reads, in
//! its order), and when none is set from the Mac's network settings
//! (`scutil --proxy`): the HTTPS proxy, its exceptions and "exclude simple
//! hostnames". A Mac that only has an automatic proxy configuration (a PAC
//! file) goes direct: Argus does not run PAC files. A local address never goes
//! through a proxy. Everything here is pure but [`Outbound::current`], which
//! reads the setting once per process and fails open: no proxy found, direct.
//!
//! A proxy URL is read strictly: only what every client of Argus can use (ureq
//! and the Anthropic SDK's reqwest). A variable with anything else, such as a
//! password with a `/` that is not written `%2F`, is passed over as ureq does,
//! and its value is never shown: it can hold a password.
//!
//! The client that uses this is `argus_providers::outbound`.

use serde::Serialize;
use std::fmt;
use std::net::IpAddr;
use std::sync::OnceLock;
use std::time::Duration;

/// The variables a proxy is read from, in this order (ureq's order).
pub const PROXY_VARS: [&str; 6] = [
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
];
/// The variables with hosts that go direct, comma-separated.
const NO_PROXY_VARS: [&str; 2] = ["NO_PROXY", "no_proxy"];
/// The proxy schemes every client can use; a value without one is `http`, and
/// `socks` is SOCKS5 (as ureq reads it) and is written `socks5`.
const SCHEMES: [&str; 6] = ["http", "https", "socks4", "socks4a", "socks5", "socks5h"];
/// The port of a system proxy that has none set (what an HTTP proxy listens on
/// by default, as other clients on the Mac assume).
const DEFAULT_PORT: u16 = 80;
/// How long `scutil` may take.
const SCUTIL_LIMIT: Duration = Duration::from_secs(2);
const SYSTEM_SETTINGS: &str = "system settings";

/// Where a proxy setting was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// The variable of that name.
    Env(&'static str),
    /// The Mac's network settings.
    System,
}

impl Source {
    /// In words: the variable's name, or "system settings".
    pub fn name(&self) -> &'static str {
        match self {
            Source::Env(var) => var,
            Source::System => SYSTEM_SETTINGS,
        }
    }
}

/// A proxy for outbound calls.
#[derive(Clone, PartialEq, Eq)]
pub struct Proxy {
    /// With a scheme, and with the user name and password when they were given.
    url: String,
    /// `host:port` (as given), never with a user name or password.
    address: String,
    source: Source,
    /// Hosts that go direct, as `NO_PROXY` writes them: `example.com` is that
    /// host and its subdomains.
    no_proxy: Vec<String>,
    /// Hosts that go direct, as the Mac's exceptions write them: `example.com`
    /// is that host only, `*.example.com` its subdomains (as Chrome reads them).
    bypass: Vec<String>,
    /// A host without a dot goes direct (the system's "exclude simple hostnames").
    simple_direct: bool,
    /// The system's HTTPS proxy is for `https://` only; a variable is for any scheme (as ureq).
    https_only: bool,
}

impl Proxy {
    /// The URL for the client. It can hold a password: never show or log it.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// `host:port`, without a user name or password: what may be shown.
    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    /// Whether a call to `host` (lower case) on `scheme` goes through this proxy.
    fn takes(&self, scheme: &str, host: &str) -> bool {
        if self.https_only && scheme != "https" {
            return false;
        }
        if self.simple_direct && !host.contains('.') && parse_ip(host).is_none() {
            return false;
        }
        !(self.no_proxy.iter().any(|entry| excepted(host, entry, true))
            || self.bypass.iter().any(|entry| excepted(host, entry, false)))
    }
}

/// Shows the address only: the URL can hold a password.
impl fmt::Debug for Proxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Proxy")
            .field("address", &self.address)
            .field("source", &self.source)
            .field("no_proxy", &self.no_proxy)
            .field("bypass", &self.bypass)
            .field("simple_direct", &self.simple_direct)
            .field("https_only", &self.https_only)
            .finish()
    }
}

/// The Mac's proxy settings, as `scutil --proxy` prints them. Only the
/// top-level keys count: the copies per network interface are left out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemProxy {
    /// The HTTPS proxy when it is turned on: host and port (80 when no port
    /// is set).
    pub https: Option<(String, u16)>,
    /// "Bypass proxy settings for these hosts and domains".
    pub exceptions: Vec<String>,
    /// "Exclude simple hostnames".
    pub exclude_simple: bool,
    /// An automatic proxy configuration is on: a PAC file, or one looked for
    /// on the network.
    pub automatic: bool,
}

/// How outbound calls are made: the proxy, if any, and what was not read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outbound {
    pub proxy: Option<Proxy>,
    /// The Mac's automatic proxy configuration is on and was not read.
    pub automatic_ignored: bool,
    /// Variables that are set but hold no proxy URL Argus can use: passed over.
    pub unusable: Vec<&'static str>,
}

/// What the status shows of [`Outbound`]: no user name or password.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Summary {
    /// Whose certificates are trusted.
    pub certificates: &'static str,
    /// `host:port` of the proxy, or none (direct).
    pub proxy: Option<String>,
    /// Where the proxy was found: a variable's name or "system settings".
    pub proxy_from: Option<&'static str>,
    /// The Mac's automatic proxy configuration (a PAC file) is on and not read.
    pub pac_ignored: bool,
    /// All of it in one line, as in the log.
    pub text: String,
}

impl Outbound {
    /// This process's setting: the environment, else the Mac's settings, read
    /// on first use.
    pub fn current() -> &'static Outbound {
        static CURRENT: OnceLock<Outbound> = OnceLock::new();
        CURRENT.get_or_init(|| Outbound::choose(|name| std::env::var(name).ok(), system_settings))
    }

    /// The proxy of the variables `env` gives, else of the settings `system`
    /// gives (asked only then). `NO_PROXY` counts for either.
    pub fn choose(env: impl Fn(&str) -> Option<String>, system: impl FnOnce() -> Option<SystemProxy>) -> Outbound {
        let no_proxy: Vec<String> = NO_PROXY_VARS
            .iter()
            .find_map(|var| env(var))
            .map(|list| {
                list.split(',')
                    .map(str::trim)
                    .filter(|e| !e.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let mut unusable = Vec::new();
        for var in PROXY_VARS {
            let Some(value) = env(var) else { continue };
            if value.trim().is_empty() {
                continue;
            }
            let Some(ProxyUrl { url, address }) = proxy_url(&value) else {
                unusable.push(var);
                continue;
            };
            let proxy = Proxy {
                url,
                address,
                source: Source::Env(var),
                no_proxy,
                bypass: Vec::new(),
                simple_direct: false,
                https_only: false,
            };
            return Outbound {
                proxy: Some(proxy),
                automatic_ignored: false,
                unusable,
            };
        }
        let Some(system) = system() else {
            return Outbound {
                unusable,
                ..Outbound::default()
            };
        };
        let proxy = system.https.map(|(host, port)| {
            let address = format!("{host}:{port}");
            Proxy {
                url: format!("http://{address}"),
                address,
                source: Source::System,
                no_proxy,
                bypass: system.exceptions,
                simple_direct: system.exclude_simple,
                https_only: true,
            }
        });
        Outbound {
            proxy,
            automatic_ignored: system.automatic,
            unusable,
        }
    }

    /// The proxy a call to `url` goes through, or none: direct. A local
    /// address, or a URL that cannot be read, is always direct.
    pub fn proxy_for(&self, url: &str) -> Option<&Proxy> {
        let proxy = self.proxy.as_ref()?;
        let (scheme, host) = scheme_and_host(url)?;
        if is_loopback(&host) {
            return None;
        }
        proxy.takes(&scheme, &host).then_some(proxy)
    }

    /// Whose certificates are trusted: the system's (on a Mac, the keychain).
    pub fn certificates() -> &'static str {
        if cfg!(target_os = "macos") {
            "macOS trust store"
        } else {
            "system trust store"
        }
    }

    /// In one line, for the log: "macOS trust store, proxy proxy.example.com:8080 from
    /// system settings". Never a user name or password.
    pub fn describe(&self) -> String {
        let proxy = match &self.proxy {
            Some(p) => format!("proxy {} from {}", p.address, p.source.name()),
            None => "no proxy".to_string(),
        };
        let pac = if !self.automatic_ignored {
            ""
        } else if self.proxy.is_some() {
            " (the Mac's automatic proxy configuration, a PAC file, is not read)"
        } else {
            " (the Mac uses an automatic proxy configuration, a PAC file, which Argus does not read: calls go direct)"
        };
        // The names only: a value can hold a password.
        let unusable = match self.unusable.as_slice() {
            [] => String::new(),
            [one] => format!(" ({one} is set but is not a proxy URL Argus can use, so it is passed over)"),
            many => format!(
                " ({} are set but are not proxy URLs Argus can use, so they are passed over)",
                many.join(", ")
            ),
        };
        format!("{}, {proxy}{pac}{unusable}", Outbound::certificates())
    }

    pub fn summary(&self) -> Summary {
        Summary {
            certificates: Outbound::certificates(),
            proxy: self.proxy.as_ref().map(|p| p.address.clone()),
            proxy_from: self.proxy.as_ref().map(|p| p.source.name()),
            pac_ignored: self.automatic_ignored,
            text: self.describe(),
        }
    }
}

/// The Mac's proxy settings, or none: not a Mac, or `scutil` failed.
fn system_settings() -> Option<SystemProxy> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let mut command = std::process::Command::new("/usr/sbin/scutil");
    command.arg("--proxy");
    let out = crate::process::output(command, SCUTIL_LIMIT).ok().filter(|o| o.ok)?;
    Some(parse_scutil(&out.stdout))
}

/// Read what `scutil --proxy` prints.
pub fn parse_scutil(text: &str) -> SystemProxy {
    let mut depth = 0usize;
    let mut in_exceptions = false;
    let mut top: Vec<(&str, &str)> = Vec::new();
    let mut exceptions = Vec::new();
    for line in text.lines().map(str::trim) {
        if line == "}" {
            depth = depth.saturating_sub(1);
            in_exceptions = false;
            continue;
        }
        let Some((key, value)) = line.split_once(" : ") else {
            if line.ends_with('{') {
                depth += 1;
            }
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if value.ends_with('{') {
            depth += 1;
            in_exceptions = depth == 2 && key == "ExceptionsList";
        } else if depth == 1 {
            top.push((key, value));
        } else if in_exceptions && !value.is_empty() {
            exceptions.push(value.to_string());
        }
    }
    let get = |key: &str| top.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let on = |key: &str| get(key).is_some_and(|v| v.parse::<i64>().is_ok_and(|n| n != 0));
    let https = if on("HTTPSEnable") {
        get("HTTPSProxy").and_then(proxy_host).map(|host| {
            let port = get("HTTPSPort").and_then(|p| p.parse::<u16>().ok()).filter(|p| *p != 0);
            (host, port.unwrap_or(DEFAULT_PORT))
        })
    } else {
        None
    };
    SystemProxy {
        https,
        exceptions,
        exclude_simple: on("ExcludeSimpleHostnames"),
        automatic: on("ProxyAutoConfigEnable") || on("ProxyAutoDiscoveryEnable"),
    }
}

/// The host of a system proxy setting: a name or an address, with brackets
/// for IPv6; none when it is empty or has anything else.
fn proxy_host(value: &str) -> Option<String> {
    let value = value.split_once("://").map_or(value, |(_, rest)| rest);
    let value = value.trim().trim_end_matches('/');
    let bare = value.trim_start_matches('[').trim_end_matches(']');
    if bare.contains(':') {
        bare.parse::<std::net::Ipv6Addr>().ok()?;
        return Some(format!("[{}]", bare.to_ascii_lowercase()));
    }
    name_or_ipv4(bare)
}

/// A host name or an IPv4 address, in lower case; none for anything a client
/// could not read: other characters, an empty label, or a last label of
/// digits that is not a whole IPv4 address (a URL parser takes it for one).
fn name_or_ipv4(host: &str) -> Option<String> {
    let labels: Vec<&str> = host.split('.').collect();
    let ok = labels.iter().all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    });
    if !ok {
        return None;
    }
    let last = labels.last()?.to_ascii_lowercase();
    let numeric = last.bytes().all(|b| b.is_ascii_digit()) || last.starts_with("0x");
    if numeric && host.parse::<std::net::Ipv4Addr>().is_err() {
        return None;
    }
    Some(host.to_ascii_lowercase())
}

/// A proxy URL from a variable, as the clients get it and as it is shown.
struct ProxyUrl {
    /// `scheme://[userinfo@]host[:port]`, rebuilt from the parts that were read.
    url: String,
    /// `host[:port]` in lower case: never a user name or password.
    address: String,
}

/// Read a proxy URL from a variable: `[scheme://][user[:password]@]host[:port][/]`.
/// None for anything else, so that every client can use what is accepted and
/// nothing of a password can end up in `address`: one `@` at most, and only
/// before the host; no path, query or fragment; a port from 1 to 65535; a user
/// name and password of URL characters, with `%` and two hex digits for others.
fn proxy_url(value: &str) -> Option<ProxyUrl> {
    let value = value.trim();
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let (scheme, rest) = match value.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("http".to_string(), value),
    };
    let scheme = if scheme == "socks" {
        "socks5".to_string()
    } else {
        scheme
    };
    if !SCHEMES.contains(&scheme.as_str()) {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if !(tail.is_empty() || tail == "/") {
        return None;
    }
    let (userinfo, hostport) = match authority.split_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    if let Some(userinfo) = userinfo {
        if !userinfo_ok(userinfo) {
            return None;
        }
    }
    let (host, port) = match hostport.strip_prefix('[') {
        Some(v6) => {
            let (ip, after) = v6.split_once(']')?;
            ip.parse::<std::net::Ipv6Addr>().ok()?;
            let port = match after {
                "" => None,
                _ => Some(after.strip_prefix(':')?),
            };
            (format!("[{}]", ip.to_ascii_lowercase()), port)
        }
        None => {
            let (host, port) = match hostport.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (hostport, None),
            };
            (name_or_ipv4(host)?, port)
        }
    };
    let port = match port {
        None => None,
        Some(digits) => {
            if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(digits.parse::<u16>().ok().filter(|p| *p != 0)?)
        }
    };
    let address = match port {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    let url = match userinfo {
        Some(userinfo) => format!("{scheme}://{userinfo}@{address}"),
        None => format!("{scheme}://{address}"),
    };
    Some(ProxyUrl { url, address })
}

/// A user name and password every client reads the same: not empty; letters,
/// digits, `-._~!$&'()*+,;=:`, and `%` with two hex digits; UTF-8 once decoded.
fn userinfo_ok(userinfo: &str) -> bool {
    let bytes = userinfo.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            let byte = bytes
                .get(i + 1..i + 3)
                .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))
                .and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
            let Some(byte) = byte else { return false };
            decoded.push(byte);
            i += 3;
            continue;
        }
        if !(b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:".contains(&b)) {
            return false;
        }
        decoded.push(b);
        i += 1;
    }
    std::str::from_utf8(&decoded).is_ok()
}

/// The scheme and the host of `url`, in lower case, without brackets.
fn scheme_and_host(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.trim().split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let address = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let host = match address.strip_prefix('[') {
        Some(v6) => v6.split(']').next()?,
        None => address.split(':').next()?,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then(|| (scheme.to_ascii_lowercase(), host))
}

/// A host of this computer: `localhost`, a name under it, a loopback
/// address, or "any address" (which reaches this computer too).
pub fn is_loopback(host: &str) -> bool {
    let host = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback() || ip.is_unspecified() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        Err(_) => false,
    }
}

/// Whether `host` (lower case) is on an exception `entry`: `*`, a host,
/// `*.domain` or `.domain` (the domain and its subdomains), a prefix such as
/// `10.*`, or an address or a network such as `169.254/16`. A plain host
/// covers its subdomains too when `subdomains` is set: `NO_PROXY` (curl)
/// reads it so, the Mac's exceptions (Chrome) do not.
fn excepted(host: &str, entry: &str, subdomains: bool) -> bool {
    let entry = entry.trim().to_ascii_lowercase();
    if entry.is_empty() {
        return false;
    }
    if entry == "*" {
        return true;
    }
    if let Some(ip) = parse_ip(host) {
        if in_network(ip, &entry) {
            return true;
        }
    }
    if let Some(prefix) = entry.strip_suffix('*') {
        return !prefix.is_empty() && host.starts_with(prefix);
    }
    let (domain, subdomains) = match entry.strip_prefix("*.").or_else(|| entry.strip_prefix('.')) {
        Some(domain) => (domain, true),
        None => (entry.as_str(), subdomains),
    };
    !domain.is_empty()
        && (host == domain || subdomains && host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.')))
}

/// An address, with or without brackets; IPv4 may leave out its last parts
/// (`169.254` is `169.254.0.0`), as the Mac's exceptions do.
fn parse_ip(text: &str) -> Option<IpAddr> {
    let text = text.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = text.parse::<IpAddr>() {
        return Some(ip);
    }
    let parts: Vec<&str> = text.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let mut octets = [0u8; 4];
    for (octet, part) in octets.iter_mut().zip(&parts) {
        *octet = part.parse().ok()?;
    }
    Some(IpAddr::from(octets))
}

/// Whether `ip` is in the network `entry` (`10.0.0.0/8`, `fe80::/10`, or one address).
fn in_network(ip: IpAddr, entry: &str) -> bool {
    let (net, bits) = match entry.split_once('/') {
        Some((net, bits)) => match bits.parse::<u32>() {
            Ok(bits) => (net, Some(bits)),
            Err(_) => return false,
        },
        None => (entry, None),
    };
    // A name is not a network: only digits, dots, colons and hex.
    if !net.chars().all(|c| c.is_ascii_hexdigit() || ".:[]".contains(c)) {
        return false;
    }
    match (ip, parse_ip(net)) {
        (IpAddr::V4(ip), Some(IpAddr::V4(net))) => {
            let bits = bits.unwrap_or(32).min(32);
            let mask = u32::MAX.checked_shl(32 - bits).unwrap_or(0);
            u32::from(ip) & mask == u32::from(net) & mask
        }
        (IpAddr::V6(ip), Some(IpAddr::V6(net))) => {
            let bits = bits.unwrap_or(128).min(128);
            let mask = u128::MAX.checked_shl(128 - bits).unwrap_or(0);
            u128::from(ip) & mask == u128::from(net) & mask
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `scutil --proxy` prints with an HTTPS proxy, exceptions, and a copy
    /// per interface that must not count.
    const ENABLED: &str = "<dictionary> {
  ExceptionsList : <array> {
    0 : *.local
    1 : 169.254/16
    2 : *.acme.internal
  }
  ExcludeSimpleHostnames : 1
  FTPPassive : 1
  HTTPEnable : 1
  HTTPPort : 3128
  HTTPProxy : web.example.com
  HTTPSEnable : 1
  HTTPSPort : 8080
  HTTPSProxy : proxy.example.com
  __SCOPED__ : <dictionary> {
    en0 : <dictionary> {
      ExceptionsList : <array> {
        0 : scoped.example.com
      }
      HTTPSEnable : 1
      HTTPSPort : 9999
      HTTPSProxy : other.example.com
    }
  }
}
";

    fn no_env(_: &str) -> Option<String> {
        None
    }

    fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string())
    }

    fn env_of_one(var: &'static str, value: &'static str) -> impl Fn(&str) -> Option<String> {
        move |name| (name == var).then(|| value.to_string())
    }

    fn system(text: &'static str) -> impl FnOnce() -> Option<SystemProxy> {
        move || Some(parse_scutil(text))
    }

    #[test]
    fn an_https_proxy_with_exceptions_is_read_from_the_top_level_only() {
        let s = parse_scutil(ENABLED);
        assert_eq!(s.https, Some(("proxy.example.com".to_string(), 8080)));
        assert_eq!(s.exceptions, ["*.local", "169.254/16", "*.acme.internal"]);
        assert!(s.exclude_simple);
        assert!(!s.automatic);
    }

    #[test]
    fn a_proxy_that_is_turned_off_is_none() {
        let s = parse_scutil(
            "<dictionary> {
  HTTPSEnable : 0
  HTTPSPort : 8080
  HTTPSProxy : proxy.example.com
}
",
        );
        assert_eq!(s.https, None);
        assert_eq!(
            parse_scutil("<dictionary> {\n  FTPPassive : 1\n}\n"),
            SystemProxy::default()
        );
        assert_eq!(parse_scutil(""), SystemProxy::default());
        assert_eq!(parse_scutil("not what scutil prints"), SystemProxy::default());
    }

    #[test]
    fn a_proxy_without_a_port_uses_port_80_and_one_without_a_host_is_none() {
        let s = parse_scutil("<dictionary> {\n  HTTPSEnable : 1\n  HTTPSProxy : proxy.example.com\n}\n");
        assert_eq!(s.https, Some(("proxy.example.com".to_string(), 80)));
        let s = parse_scutil(
            "<dictionary> {\n  HTTPSEnable : 1\n  HTTPSPort : nope\n  HTTPSProxy : proxy.example.com\n}\n",
        );
        assert_eq!(s.https, Some(("proxy.example.com".to_string(), 80)));
        let s = parse_scutil("<dictionary> {\n  HTTPSEnable : 1\n  HTTPSPort : 8080\n}\n");
        assert_eq!(s.https, None);
        let s = parse_scutil("<dictionary> {\n  HTTPSEnable : 1\n  HTTPSPort : 8080\n  HTTPSProxy : bad host\n}\n");
        assert_eq!(s.https, None);
    }

    #[test]
    fn only_a_pac_file_goes_direct_and_says_so() {
        let pac = "<dictionary> {
  ProxyAutoConfigEnable : 1
  ProxyAutoConfigURLString : http://wpad.example.com/proxy.pac
}
";
        let s = parse_scutil(pac);
        assert!(s.automatic);
        assert_eq!(s.https, None);
        let out = Outbound::choose(no_env, system(pac));
        assert_eq!(out.proxy, None);
        assert!(out.automatic_ignored);
        assert_eq!(out.proxy_for("https://api.example.com/v1"), None);
        let line = out.describe();
        assert!(line.contains("no proxy"), "{line}");
        assert!(line.contains("PAC file"), "{line}");
        assert!(line.contains("go direct"), "{line}");
        // Finding a configuration on the network is the same.
        assert!(parse_scutil("<dictionary> {\n  ProxyAutoDiscoveryEnable : 1\n}\n").automatic);
    }

    #[test]
    fn the_system_proxy_is_used_for_https_and_its_exceptions_go_direct() {
        let out = Outbound::choose(no_env, system(ENABLED));
        let p = out.proxy_for("https://api.example.com/v1/responses").expect("proxied");
        assert_eq!(p.address(), "proxy.example.com:8080");
        assert_eq!(p.url(), "http://proxy.example.com:8080");
        assert_eq!(p.source(), &Source::System);
        assert_eq!(
            out.describe(),
            format!(
                "{}, proxy proxy.example.com:8080 from system settings",
                Outbound::certificates()
            )
        );
        for direct in [
            "https://printer.local/",
            "https://169.254.10.20/x",
            "https://llm.acme.internal/v1",
            "https://acme.internal/v1",
            // Exclude simple hostnames.
            "https://gateway/v1",
            // The HTTPS proxy is for https only.
            "http://api.example.com/v1",
        ] {
            assert_eq!(out.proxy_for(direct), None, "{direct}");
        }
        assert!(out.proxy_for("https://acme.internal.example.com/").is_some());
    }

    #[test]
    fn a_variable_comes_before_the_system_and_the_system_is_not_read() {
        let out = Outbound::choose(env_of(&[("HTTPS_PROXY", "http://env.example.com:3128")]), || {
            panic!("the system settings must not be read when a variable is set")
        });
        let p = out.proxy.as_ref().unwrap();
        assert_eq!(
            (p.address(), p.source()),
            ("env.example.com:3128", &Source::Env("HTTPS_PROXY"))
        );
        // A variable is for any scheme, as ureq does.
        assert!(out.proxy_for("http://api.example.com/").is_some());
        assert!(out.describe().ends_with("proxy env.example.com:3128 from HTTPS_PROXY"));
        // ureq's order: ALL_PROXY first; an empty or unusable value is passed over.
        let out = Outbound::choose(
            env_of(&[
                ("ALL_PROXY", "  "),
                ("all_proxy", "ftp://nope.example.com"),
                ("https_proxy", "lower.example.com:8888"),
                ("HTTP_PROXY", "http://last.example.com"),
            ]),
            system(ENABLED),
        );
        let p = out.proxy.unwrap();
        assert_eq!(
            (p.address(), p.url()),
            ("lower.example.com:8888", "http://lower.example.com:8888")
        );
        // No variable: the system's.
        let out = Outbound::choose(env_of(&[("NO_PROXY", "skip.example.com")]), system(ENABLED));
        assert_eq!(out.proxy.as_ref().unwrap().source(), &Source::System);
        assert_eq!(out.proxy_for("https://skip.example.com/"), None);
        assert!(out.proxy_for("https://api.example.com/").is_some());
        // Neither: direct, as before.
        assert_eq!(Outbound::choose(no_env, || None), Outbound::default());
    }

    #[test]
    fn a_local_address_never_goes_through_a_proxy() {
        for out in [
            Outbound::choose(no_env, system(ENABLED)),
            Outbound::choose(env_of(&[("ALL_PROXY", "http://env.example.com:3128")]), || None),
        ] {
            for url in [
                "http://127.0.0.1:8787/v1",
                "https://127.0.0.1:9/v1",
                "https://127.1.2.3/",
                "https://localhost:8443/",
                "https://LOCALHOST./",
                "https://app.localhost/",
                "https://[::1]:8443/",
                "https://[::ffff:127.0.0.1]/",
                "https://0.0.0.0:80/",
                "not a url",
            ] {
                assert_eq!(out.proxy_for(url), None, "{url}");
            }
            assert!(out.proxy_for("https://api.example.com/").is_some());
        }
        assert!(!is_loopback("127.example.com"));
        assert!(!is_loopback("10.0.0.1"));
    }

    #[test]
    fn exceptions_as_the_mac_and_no_proxy_write_them() {
        for subdomains in [true, false] {
            assert!(excepted("anything.example.com", "*", subdomains));
            assert!(excepted("example.com", "example.com", subdomains));
            assert!(excepted("api.example.com", ".example.com", subdomains));
            assert!(excepted("api.example.com", "*.EXAMPLE.com", subdomains));
            assert!(!excepted("notexample.com", "example.com", subdomains));
            assert!(!excepted("example.com.evil.test", "example.com", subdomains));
            assert!(excepted("10.1.2.3", "10.*", subdomains));
            assert!(excepted("10.1.2.3", "10.0.0.0/8", subdomains));
            assert!(!excepted("11.1.2.3", "10.0.0.0/8", subdomains));
            assert!(excepted("172.20.0.5", "172.16.0.0/12", subdomains));
            assert!(!excepted("172.32.0.5", "172.16.0.0/12", subdomains));
            assert!(excepted("192.168.1.5", "192.168.1.5", subdomains));
            assert!(excepted("fe80::1", "fe80::/10", subdomains));
            assert!(!excepted("2001:db8::1", "fe80::/10", subdomains));
            assert!(!excepted("api.example.com", "10.0.0.0/8", subdomains));
            assert!(!excepted("api.example.com", "", subdomains));
        }
        // A plain host: its subdomains too for NO_PROXY (curl), that host only
        // on the Mac (Chrome).
        assert!(excepted("api.example.com", "example.com", true));
        assert!(!excepted("api.example.com", "example.com", false));
    }

    #[test]
    fn a_plain_mac_exception_is_that_host_only_and_no_proxy_takes_its_subdomains() {
        let mac = "<dictionary> {
  ExceptionsList : <array> {
    0 : acme.example
    1 : *.corp.example
  }
  HTTPSEnable : 1
  HTTPSPort : 8080
  HTTPSProxy : proxy.example.com
}
";
        let out = Outbound::choose(no_env, system(mac));
        assert_eq!(out.proxy_for("https://acme.example/"), None);
        assert!(out.proxy_for("https://api.acme.example/").is_some());
        assert_eq!(out.proxy_for("https://api.corp.example/"), None);
        // NO_PROXY with the system's proxy: curl's rule.
        let out = Outbound::choose(env_of(&[("NO_PROXY", "acme.example")]), system(mac));
        assert_eq!(out.proxy_for("https://api.acme.example/"), None);
        // NO_PROXY with a variable's proxy.
        let out = Outbound::choose(
            env_of(&[
                ("HTTPS_PROXY", "http://proxy.example.com:8080"),
                ("no_proxy", "acme.example, .corp.example"),
            ]),
            || None,
        );
        for direct in [
            "https://acme.example/",
            "https://api.acme.example/",
            "https://x.corp.example/",
        ] {
            assert_eq!(out.proxy_for(direct), None, "{direct}");
        }
        assert!(out.proxy_for("https://api.example.com/").is_some());
    }

    /// Values a proxy variable may hold, with what is shown of each.
    const GOOD: [(&str, &str, &str); 14] = [
        (
            "http://proxy.example.com:8080",
            "http://proxy.example.com:8080",
            "proxy.example.com:8080",
        ),
        (
            "proxy.example.com:3128",
            "http://proxy.example.com:3128",
            "proxy.example.com:3128",
        ),
        (
            "HTTP://Proxy.Example.com:8080/",
            "http://proxy.example.com:8080",
            "proxy.example.com:8080",
        ),
        (
            "https://proxy.example.com",
            "https://proxy.example.com",
            "proxy.example.com",
        ),
        (
            "socks://proxy.example.com:1080",
            "socks5://proxy.example.com:1080",
            "proxy.example.com:1080",
        ),
        (
            "socks5h://proxy.example.com:1080",
            "socks5h://proxy.example.com:1080",
            "proxy.example.com:1080",
        ),
        (
            "socks4a://proxy.example.com:1080",
            "socks4a://proxy.example.com:1080",
            "proxy.example.com:1080",
        ),
        ("http://10.0.0.1:3128", "http://10.0.0.1:3128", "10.0.0.1:3128"),
        ("http://[FD00::1]:8080", "http://[fd00::1]:8080", "[fd00::1]:8080"),
        (
            "http://proxy_1.example.com:65535",
            "http://proxy_1.example.com:65535",
            "proxy_1.example.com:65535",
        ),
        (
            "http://dev:s3cret@proxy.example.com:8080",
            "http://dev:s3cret@proxy.example.com:8080",
            "proxy.example.com:8080",
        ),
        (
            "http://dev:pa%2Fss@proxy.example.com:8080",
            "http://dev:pa%2Fss@proxy.example.com:8080",
            "proxy.example.com:8080",
        ),
        (
            "http://dev:pa:ss@proxy.example.com:8080",
            "http://dev:pa:ss@proxy.example.com:8080",
            "proxy.example.com:8080",
        ),
        (
            "http://d.e-v_~:a!$&'()*+,;=@proxy.example.com:8080",
            "http://d.e-v_~:a!$&'()*+,;=@proxy.example.com:8080",
            "proxy.example.com:8080",
        ),
    ];

    /// Values no client can use the same way, or that could show a password
    /// (the user `zuser`, a password with `qpw`).
    const BAD: [&str; 27] = [
        "http://zuser:qpw1/qpw2@proxy.example.com:8080",
        "http://zuser:qpw1#qpw2@proxy.example.com:8080",
        "http://zuser:qpw1?qpw2@proxy.example.com:8080",
        "http://zuser:12/qpw2@proxy.example.com:8080",
        "http://zuser:qpw1@qpw2@proxy.example.com:8080",
        "http://zuser:qpw%zz@proxy.example.com:8080",
        "http://zuser:qpw%FF@proxy.example.com:8080",
        "http://zuser:qpw1 qpw2@proxy.example.com:8080",
        "http://zuser:qpwä@proxy.example.com:8080",
        "http://@proxy.example.com:8080",
        "http://proxy.example.com:99999",
        "http://proxy.example.com:0",
        "http://proxy.example.com:",
        "http://proxy.example.com:80a",
        "http://proxy.example.com:8080/path",
        "http://proxy.example.com:8080?x=1",
        "ftp://proxy.example.com",
        "file:///etc/proxy",
        "http://",
        "http://.example.com",
        "http://proxy..example.com",
        "http://prox y.example.com",
        "http://10.0.0.256:80",
        "http://proxy.123:80",
        "http://[fd00::1:8080",
        "http://[proxy.example.com]:8080",
        "http://proxy.example.com:8080:9090",
    ];

    #[test]
    fn a_proxy_url_is_read_into_a_url_for_the_clients_and_an_address_to_show() {
        for (value, url, address) in GOOD {
            let out = Outbound::choose(env_of_one("HTTPS_PROXY", value), || None);
            let p = out.proxy.as_ref().unwrap_or_else(|| panic!("{value}"));
            assert_eq!((p.url(), p.address()), (url, address), "{value}");
            assert!(out.unusable.is_empty(), "{value}");
        }
    }

    #[test]
    fn an_unusable_variable_is_passed_over_named_and_never_shown() {
        for value in BAD {
            assert!(proxy_url(value).is_none(), "{value}");
            // The next variable counts, as ureq reads them.
            let env = move |name: &str| match name {
                "ALL_PROXY" => Some(value.to_string()),
                "https_proxy" => Some("http://next.example.com:3128".to_string()),
                _ => None,
            };
            let out = Outbound::choose(env, || panic!("a variable is set"));
            let p = out.proxy.as_ref().unwrap();
            assert_eq!(
                (p.address(), p.source()),
                ("next.example.com:3128", &Source::Env("https_proxy"))
            );
            assert_eq!(out.unusable, ["ALL_PROXY"]);
            let line = out.describe();
            assert!(line.contains("ALL_PROXY is set but is not a proxy URL"), "{line}");
            // Nothing of the value is shown, in the log line, the status or the debug output.
            let summary = serde_json::to_string(&out.summary()).unwrap();
            for shown in [line, summary, format!("{out:?}")] {
                for secret in ["zuser", "qpw", "proxy.example.com"] {
                    assert!(!shown.contains(secret), "{value}: {shown}");
                }
            }
            // Alone, it goes to the system's setting, or direct.
            let out = Outbound::choose(env_of_one("HTTPS_PROXY", value), || None);
            assert_eq!(out.proxy, None, "{value}");
            assert!(out.describe().contains("no proxy (HTTPS_PROXY is set"), "{value}");
        }
        // An empty variable is not set.
        let out = Outbound::choose(env_of_one("HTTPS_PROXY", "  "), || None);
        assert_eq!(out, Outbound::default());
        // Two that cannot be used.
        let out = Outbound::choose(
            env_of(&[
                ("ALL_PROXY", "ftp://a.example.com"),
                ("HTTP_PROXY", "http://b.example.com:0"),
            ]),
            || None,
        );
        assert!(
            out.describe()
                .contains("ALL_PROXY, HTTP_PROXY are set but are not proxy URLs"),
            "{}",
            out.describe()
        );
    }

    #[test]
    fn no_password_is_shown() {
        let out = Outbound::choose(
            env_of(&[("HTTPS_PROXY", "http://dev:s3cret@proxy.example.com:8080")]),
            || None,
        );
        let p = out.proxy.as_ref().unwrap();
        assert_eq!(p.url(), "http://dev:s3cret@proxy.example.com:8080");
        assert_eq!(p.address(), "proxy.example.com:8080");
        let summary = serde_json::to_string(&out.summary()).unwrap();
        for shown in [out.describe(), format!("{out:?}"), summary] {
            assert!(!shown.contains("s3cret") && !shown.contains("dev:"), "{shown}");
        }
    }

    #[test]
    fn the_summary_has_the_fields_of_the_status() {
        let out = Outbound::choose(no_env, system(ENABLED));
        let v = serde_json::to_value(out.summary()).unwrap();
        assert_eq!(v["certificates"], Outbound::certificates());
        assert_eq!(v["proxy"], "proxy.example.com:8080");
        assert_eq!(v["proxy_from"], "system settings");
        assert_eq!(v["pac_ignored"], false);
        assert_eq!(v["text"], out.describe());
        let direct = serde_json::to_value(Outbound::default().summary()).unwrap();
        assert_eq!(direct["proxy"], serde_json::Value::Null);
        assert!(direct["text"].as_str().unwrap().ends_with(", no proxy"));
    }

    #[test]
    fn an_ipv6_system_proxy_gets_brackets() {
        let s = parse_scutil("<dictionary> {\n  HTTPSEnable : 1\n  HTTPSPort : 8080\n  HTTPSProxy : fd00::1\n}\n");
        assert_eq!(s.https, Some(("[fd00::1]".to_string(), 8080)));
        let out = Outbound::choose(no_env, || Some(s));
        assert_eq!(out.proxy.unwrap().url(), "http://[fd00::1]:8080");
    }
}
