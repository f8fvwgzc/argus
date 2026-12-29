//! The addresses of this computer, and which addresses count as private.
//!
//! The link binds to one address the user chose from this list and answers only sources on
//! a private network: the same Wi-Fi, LAN or VPN. Loopback counts only in lab mode, which
//! the tests turn on.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use serde::Serialize;

/// The environment variable that turns lab mode on (`1`): loopback addresses then count as
/// private, and port 0 may be bound. For tests on one computer only.
pub const LAB_ENV: &str = "ARGUS_TEAM_LAB";

pub fn lab_mode() -> bool {
    std::env::var(LAB_ENV).is_ok_and(|value| value == "1")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AddressKind {
    /// Wi-Fi or cable.
    Lan,
    /// A VPN or a mesh network (100.64/10, or a tunnel interface).
    Vpn,
    /// This computer only. Listed in lab mode only.
    Loopback,
}

/// One address the link could bind to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Address {
    pub ip: IpAddr,
    /// The interface, for example `en0`.
    pub name: String,
    pub kind: AddressKind,
}

/// The addresses of this computer the link may bind to, LAN first.
///
/// Only interfaces that are up, and only private addresses. IPv6 link-local addresses are
/// left out: binding one needs the interface's scope, which a pasted link cannot carry.
pub fn addresses(lab: bool) -> Vec<Address> {
    let mut found: Vec<Address> = interfaces()
        .into_iter()
        .filter(|(_, ip, up, _)| *up && may_bind(*ip, lab))
        .map(|(name, ip, _, point_to_point)| Address {
            kind: kind_of(ip, &name, point_to_point),
            ip,
            name,
        })
        .collect();
    found.sort_by(|a, b| (a.kind, &a.name, a.ip).cmp(&(b.kind, &b.name, b.ip)));
    found.dedup();
    found
}

/// True when the link may bind to this address: a private one of a kind a pasted link can
/// name, or loopback in lab mode.
pub fn may_bind(ip: IpAddr, lab: bool) -> bool {
    let ip = plain(ip);
    if ip.is_loopback() {
        return lab;
    }
    match ip {
        IpAddr::V4(_) => is_private_source(ip, lab),
        IpAddr::V6(v6) => is_unique_local(v6),
    }
}

/// True when a packet from this source is answered at all: RFC 1918, 100.64/10, link-local,
/// IPv6 unique local and link-local. Loopback only in lab mode. Every other source is
/// ignored before the handshake.
pub fn is_private_source(ip: IpAddr, lab: bool) -> bool {
    match plain(ip) {
        IpAddr::V4(v4) => {
            if v4.is_loopback() {
                return lab;
            }
            v4.is_private() || is_shared_range(v4) || v4.is_link_local()
        }
        IpAddr::V6(v6) => {
            if v6.is_loopback() {
                return lab;
            }
            is_unique_local(v6) || is_link_local_v6(v6)
        }
    }
}

/// An IPv4 address written as IPv6 (`::ffff:a.b.c.d`) is judged as the IPv4 address it is.
pub fn plain(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 => v4,
    }
}

/// 100.64.0.0/10: the range VPN and mesh networks hand out.
fn is_shared_range(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..128).contains(&b)
}

/// fc00::/7.
fn is_unique_local(ip: Ipv6Addr) -> bool {
    ip.segments()[0] & 0xfe00 == 0xfc00
}

/// fe80::/10.
fn is_link_local_v6(ip: Ipv6Addr) -> bool {
    ip.segments()[0] & 0xffc0 == 0xfe80
}

fn kind_of(ip: IpAddr, interface: &str, point_to_point: bool) -> AddressKind {
    const TUNNELS: [&str; 7] = ["utun", "tun", "tap", "wg", "zt", "ppp", "ipsec"];
    if ip.is_loopback() {
        return AddressKind::Loopback;
    }
    let shared = matches!(ip, IpAddr::V4(v4) if is_shared_range(v4));
    if shared || point_to_point || TUNNELS.iter().any(|prefix| interface.starts_with(prefix)) {
        AddressKind::Vpn
    } else {
        AddressKind::Lan
    }
}

/// Not built for this system yet: no address is offered, so the link cannot be turned on.
#[cfg(not(unix))]
fn interfaces() -> Vec<(String, IpAddr, bool, bool)> {
    Vec::new()
}

/// Every address of every interface: (interface, address, up and running, point to point).
#[cfg(unix)]
fn interfaces() -> Vec<(String, IpAddr, bool, bool)> {
    use std::ffi::CStr;
    let mut found = Vec::new();
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `head` with a list it allocates, or fails and leaves it alone.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return found;
    }
    let mut next = head;
    while !next.is_null() {
        // SAFETY: `next` is a node of the list getifaddrs made; the list lives until
        // freeifaddrs below, and nothing else changes it.
        let entry = unsafe { &*next };
        next = entry.ifa_next;
        if entry.ifa_addr.is_null() || entry.ifa_name.is_null() {
            continue;
        }
        // SAFETY: `ifa_addr` is not null and points at a socket address whose first field
        // says which kind it is; it is read as that kind only.
        let ip = unsafe {
            match i32::from((*entry.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let v4 = &*entry.ifa_addr.cast::<libc::sockaddr_in>();
                    IpAddr::V4(Ipv4Addr::from(v4.sin_addr.s_addr.to_ne_bytes()))
                }
                libc::AF_INET6 => {
                    let v6 = &*entry.ifa_addr.cast::<libc::sockaddr_in6>();
                    IpAddr::V6(Ipv6Addr::from(v6.sin6_addr.s6_addr))
                }
                _ => continue,
            }
        };
        // SAFETY: `ifa_name` is not null and is a C string that lives as long as the list.
        let name = unsafe { CStr::from_ptr(entry.ifa_name) }.to_string_lossy().into_owned();
        let flags = entry.ifa_flags as i64;
        let up = flags & i64::from(libc::IFF_UP) != 0 && flags & i64::from(libc::IFF_RUNNING) != 0;
        let point_to_point = flags & i64::from(libc::IFF_POINTOPOINT) != 0;
        found.push((name, ip, up, point_to_point));
    }
    // SAFETY: `head` came from getifaddrs and is freed once; no reference into it is kept.
    unsafe { libc::freeifaddrs(head) };
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    #[test]
    fn private_sources_are_the_private_ranges_only() {
        for yes in [
            "10.0.0.1",
            "10.255.255.254",
            "172.16.0.1",
            "172.31.255.1",
            "192.168.1.20",
            "100.64.0.1",
            "100.127.255.254",
            "169.254.10.10",
            "fd12:3456:789a::1",
            "fc00::1",
            "fe80::1",
            "::ffff:192.168.1.20",
        ] {
            assert!(is_private_source(ip(yes), false), "{yes}");
        }
        for no in [
            "8.8.8.8",
            "172.15.255.255",
            "172.32.0.1",
            "192.169.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "0.0.0.0",
            "255.255.255.255",
            "224.0.0.251",
            "2001:db8::1",
            "::",
            "::ffff:8.8.8.8",
            "ff02::1",
        ] {
            assert!(!is_private_source(ip(no), false), "{no}");
            assert!(!is_private_source(ip(no), true), "{no} in lab mode");
        }
    }

    #[test]
    fn loopback_counts_only_in_lab_mode() {
        for loopback in ["127.0.0.1", "127.8.8.8", "::1", "::ffff:127.0.0.1"] {
            assert!(!is_private_source(ip(loopback), false), "{loopback}");
            assert!(is_private_source(ip(loopback), true), "{loopback}");
            assert!(!may_bind(ip(loopback), false), "{loopback}");
            assert!(may_bind(ip(loopback), true), "{loopback}");
        }
    }

    #[test]
    fn the_link_binds_private_addresses_but_not_every_address() {
        assert!(may_bind(ip("192.168.1.20"), false));
        assert!(may_bind(ip("100.64.0.5"), false));
        assert!(may_bind(ip("fd00::5"), false));
        assert!(!may_bind(ip("0.0.0.0"), true));
        assert!(!may_bind(ip("::"), true));
        assert!(!may_bind(ip("8.8.8.8"), true));
        // A link-local IPv6 address needs a scope a link text cannot carry.
        assert!(!may_bind(ip("fe80::1"), true));
    }

    #[test]
    fn addresses_get_their_label() {
        assert_eq!(kind_of(ip("192.168.1.20"), "en0", false), AddressKind::Lan);
        assert_eq!(kind_of(ip("10.8.0.2"), "utun4", false), AddressKind::Vpn);
        assert_eq!(kind_of(ip("100.100.1.2"), "en0", false), AddressKind::Vpn);
        assert_eq!(kind_of(ip("10.0.0.2"), "gif0", true), AddressKind::Vpn);
        assert_eq!(kind_of(ip("127.0.0.1"), "lo0", false), AddressKind::Loopback);
        assert_eq!(serde_json::to_string(&AddressKind::Lan).unwrap(), "\"lan\"");
    }

    #[cfg(unix)]
    #[test]
    fn this_computer_lists_loopback_only_in_lab_mode() {
        let plain = addresses(false);
        assert!(plain.iter().all(|a| a.kind != AddressKind::Loopback));
        assert!(plain.iter().all(|a| may_bind(a.ip, false)));

        let lab = addresses(true);
        assert!(
            lab.iter()
                .any(|a| a.ip == ip("127.0.0.1") && a.kind == AddressKind::Loopback),
            "{lab:?}"
        );
        // LAN comes first, loopback last.
        let kinds: Vec<AddressKind> = lab.iter().map(|a| a.kind).collect();
        let mut sorted = kinds.clone();
        sorted.sort();
        assert_eq!(kinds, sorted);
    }
}
