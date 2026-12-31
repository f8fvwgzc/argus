//! The addresses of this computer with the networks they are in, and which addresses count
//! as private.
//!
//! The link binds to one address the user chose from this list and answers only sources on
//! a private network: the same Wi-Fi, LAN or VPN. Loopback counts only in lab mode, which
//! the tests turn on.

use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    str::FromStr,
    time::Duration,
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The environment variable that turns lab mode on (`1`): loopback addresses then count as
/// private, and port 0 may be bound. For tests on one computer only.
pub const LAB_ENV: &str = "ARGUS_TEAM_LAB";

/// Lab mode only: a file that says which addresses this computer has, in the place of the
/// system. macOS gives its loopback interface the one address 127.0.0.1, so a test on one
/// computer has no other way to see an address go and another one come. Each line is one
/// address: the interface, the address with its mask and, where it matters, its kind, for
/// example `en0 127.0.0.1/8 lan`. The file is read each time the addresses are asked for.
pub const LAB_ADDRESSES_ENV: &str = "ARGUS_TEAM_LAB_ADDRESSES";

/// Lab mode only: a whole number. So many times sooner is over what takes a minute or more
/// in the product: how long a join looks for its host, when a workspace where nobody
/// answers counts as lost, and how often the firewall is looked at. The texts say the time
/// that was really waited.
pub const LAB_HURRY_ENV: &str = "ARGUS_TEAM_LAB_HURRY";

pub fn lab_mode() -> bool {
    std::env::var(LAB_ENV).is_ok_and(|value| value == "1")
}

/// What a variable of the lab says, `None` outside lab mode.
pub(crate) fn lab_says(variable: &str) -> Option<String> {
    std::env::var(variable)
        .ok()
        .filter(|value| lab_mode() && !value.is_empty())
}

/// `time`, or in lab mode as much less as [`LAB_HURRY_ENV`] says.
pub(crate) fn hurried(time: Duration) -> Duration {
    let times = lab_says(LAB_HURRY_ENV).and_then(|times| times.parse::<u32>().ok());
    time / times.unwrap_or(1).max(1)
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

/// A network as the mask of an address gives it, written `192.168.1.0/24`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Network {
    /// Its first address: every bit behind the mask is zero.
    first: IpAddr,
    /// How many bits of an address name the network.
    bits: u8,
}

impl Network {
    /// The network of `ip` when `bits` of it name the network.
    pub fn of(ip: IpAddr, bits: u8) -> Network {
        match plain(ip) {
            IpAddr::V4(v4) => {
                let bits = bits.min(32);
                let mask = u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0);
                let first = IpAddr::V4(Ipv4Addr::from(u32::from(v4) & mask));
                Network { first, bits }
            }
            IpAddr::V6(v6) => {
                let bits = bits.min(128);
                let mask = u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0);
                let first = IpAddr::V6(Ipv6Addr::from(u128::from(v6) & mask));
                Network { first, bits }
            }
        }
    }

    pub fn has(&self, ip: IpAddr) -> bool {
        let ip = plain(ip);
        ip.is_ipv4() == self.first.is_ipv4() && Network::of(ip, self.bits) == *self
    }

    /// Whether the mask covers one address alone, as many VPNs set it. Then it says nothing
    /// about where the others are.
    pub fn is_one_address(&self) -> bool {
        self.bits == if self.first.is_ipv4() { 32 } else { 128 }
    }
}

impl fmt::Display for Network {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.first, self.bits)
    }
}

/// An address with its mask, `192.168.1.20/24`: the address, and how many bits the mask has.
fn with_mask(text: &str) -> Option<(IpAddr, u8)> {
    let (ip, bits) = text.split_once('/')?;
    let ip: IpAddr = ip.parse().ok()?;
    let bits: u8 = bits.parse().ok()?;
    (bits <= if ip.is_ipv4() { 32 } else { 128 }).then_some((ip, bits))
}

impl FromStr for Network {
    type Err = &'static str;
    fn from_str(text: &str) -> Result<Network, &'static str> {
        let (ip, bits) = with_mask(text).ok_or("a network is an address and the length of its mask")?;
        Ok(Network::of(ip, bits))
    }
}

impl Serialize for Network {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Network {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Network, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

/// One address the link could bind to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Address {
    pub ip: IpAddr,
    /// The interface, for example `en0`.
    pub name: String,
    pub kind: AddressKind,
    /// The network it is in, by the interface's mask.
    #[serde(skip)]
    pub network: Network,
}

impl Address {
    fn new(name: &str, ip: IpAddr, bits: u8, point_to_point: bool) -> Address {
        Address {
            ip,
            name: name.to_string(),
            kind: kind_of(ip, name, point_to_point),
            network: Network::of(ip, bits),
        }
    }

    /// An address that no interface has now: of its network nothing is known.
    pub(crate) fn alone(ip: IpAddr) -> Address {
        Address::new("", ip, 128, false)
    }

    /// Whether `target` is surely in another network than this address, so that no packet
    /// finds the way: one of the two is an address of a VPN and the other is not in it, or
    /// one is IPv4 and the other IPv6. Two addresses of one company's LAN can have different
    /// networks and still reach each other: of those nothing is said.
    pub fn is_apart_from(&self, target: IpAddr) -> bool {
        let target = plain(target);
        if target.is_ipv4() != self.ip.is_ipv4() {
            return true;
        }
        if self.network.has(target) {
            return false;
        }
        let shared = |ip: IpAddr| matches!(ip, IpAddr::V4(v4) if is_shared_range(v4));
        match (shared(self.ip), shared(target)) {
            // One VPN hands out both, whatever its mask says.
            (true, true) => false,
            (false, false) => self.kind == AddressKind::Vpn && !self.network.is_one_address(),
            _ => true,
        }
    }
}

/// The addresses of this computer the link may bind to, LAN first.
///
/// Only interfaces that are up, and only private addresses. IPv6 link-local addresses are
/// left out: binding one needs the interface's scope, which a pasted link cannot carry.
pub fn addresses(lab: bool) -> Vec<Address> {
    let found = interfaces().into_iter().filter(|one| one.up && may_bind(one.ip, lab));
    in_order(
        found
            .map(|one| Address::new(&one.name, one.ip, one.bits, one.point_to_point))
            .collect(),
    )
}

/// The addresses that the file of [`LAB_ADDRESSES_ENV`] names. A line that is none is left
/// out, and without the file this computer has no address.
pub(crate) fn addresses_in(file: &Path) -> Vec<Address> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let read = |line: &str| {
        let mut words = line.split_whitespace();
        let name = words.next()?;
        let (ip, bits) = words.next().and_then(with_mask)?;
        let mut address = Address::new(name, ip, bits, false);
        match words.next() {
            Some("lan") => address.kind = AddressKind::Lan,
            Some("vpn") => address.kind = AddressKind::Vpn,
            _ => {}
        }
        may_bind(ip, true).then_some(address)
    };
    in_order(text.lines().filter_map(read).collect())
}

fn in_order(mut found: Vec<Address>) -> Vec<Address> {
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

/// What the names of tunnel interfaces begin with. A number follows that can be another one
/// each time the tunnel comes up.
const TUNNELS: [&str; 7] = ["utun", "tun", "tap", "wg", "zt", "ppp", "ipsec"];

fn kind_of(ip: IpAddr, interface: &str, point_to_point: bool) -> AddressKind {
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

/// Whether two names of interfaces mean the same one. A tunnel counts without its number.
pub(crate) fn same_interface(a: &str, b: &str) -> bool {
    let tunnel = |name: &str| {
        let kind = name.trim_end_matches(|c: char| c.is_ascii_digit());
        TUNNELS.iter().find(|tunnel| **tunnel == kind).copied()
    };
    a == b || tunnel(a).is_some_and(|kind| tunnel(b) == Some(kind))
}

/// One address of one interface as the system lists it.
struct Interface {
    name: String,
    ip: IpAddr,
    /// How many bits of the address name its network.
    bits: u8,
    /// Up and running.
    up: bool,
    point_to_point: bool,
}

/// Not built for this system yet: no address is offered, so the link cannot be turned on.
#[cfg(not(unix))]
fn interfaces() -> Vec<Interface> {
    Vec::new()
}

/// How many bytes of a mask may be read, at most `whole`. macOS and the BSDs leave out the
/// zeros at its end, and its first byte says how long the rest is.
///
/// # Safety
/// `mask` is one of the list that getifaddrs made, and the list is still there.
#[cfg(unix)]
unsafe fn mask_length(mask: *const libc::sockaddr, whole: usize) -> usize {
    #[cfg(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    // SAFETY: the first byte is always there.
    return usize::from(unsafe { (*mask).sa_len }).min(whole);
    #[cfg(not(any(
        target_vendor = "apple",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    )))]
    {
        let _ = mask;
        whole
    }
}

/// How many bits of `ip` its interface's mask covers. All of them when there is no mask or
/// one that names no network: then nothing more is known than the address itself.
///
/// # Safety
/// `mask` is null or one of the list that getifaddrs made, and the list is still there.
#[cfg(unix)]
unsafe fn mask_bits(ip: IpAddr, mask: *const libc::sockaddr) -> u8 {
    let (at, size) = match ip {
        IpAddr::V4(_) => (std::mem::offset_of!(libc::sockaddr_in, sin_addr), 4),
        IpAddr::V6(_) => (std::mem::offset_of!(libc::sockaddr_in6, sin6_addr), 16),
    };
    let all = size as u8 * 8;
    if mask.is_null() {
        return all;
    }
    let mut raw = [0u8; std::mem::size_of::<libc::sockaddr_in6>()];
    // SAFETY: the mask is as long as `mask_length` says, which is at most the length up to
    // the end of an address, and `raw` has room for that.
    unsafe {
        let length = mask_length(mask, at + size);
        std::ptr::copy_nonoverlapping(mask.cast::<u8>(), raw.as_mut_ptr(), length);
    }
    let bits = raw[at..at + size]
        .iter()
        .fold(0u128, |bits, byte| bits << 8 | u128::from(*byte));
    let bits = bits << (128 - u32::from(all));
    let ones = bits.leading_ones();
    match ones > 0 && ones + bits.trailing_zeros() == 128 {
        true => ones as u8,
        false => all,
    }
}

/// Every address of every interface.
#[cfg(unix)]
fn interfaces() -> Vec<Interface> {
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
        found.push(Interface {
            name,
            ip,
            // SAFETY: the mask belongs to this entry of the list, or is null.
            bits: unsafe { mask_bits(ip, entry.ifa_netmask) },
            up: flags & i64::from(libc::IFF_UP) != 0 && flags & i64::from(libc::IFF_RUNNING) != 0,
            point_to_point: flags & i64::from(libc::IFF_POINTOPOINT) != 0,
        });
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

    #[cfg(unix)]
    fn json_keys(address: &Address) -> Vec<String> {
        let value = serde_json::to_value(address).unwrap();
        value.as_object().unwrap().keys().cloned().collect()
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

    #[test]
    fn a_network_is_an_address_with_its_mask() {
        let network = |text: &str| text.parse::<Network>().unwrap();
        let home = Network::of(ip("192.168.1.20"), 24);
        assert_eq!(
            (home.to_string().as_str(), home),
            ("192.168.1.0/24", network("192.168.1.77/24"))
        );
        assert!(home.has(ip("192.168.1.255")) && home.has(ip("::ffff:192.168.1.7")));
        assert!(!home.has(ip("192.168.2.20")) && !home.has(ip("fd00::20")));
        // The same first address with another mask is another network.
        assert_ne!(network("10.0.0.0/8"), network("10.0.0.0/16"));
        let v6 = Network::of(ip("fd12:3456:789a:1::5"), 64);
        assert_eq!(v6.to_string(), "fd12:3456:789a:1::/64");
        assert!(v6.has(ip("fd12:3456:789a:1:ffff::1")) && !v6.has(ip("fd12:3456:789a:2::5")));
        // The ends: one address, and every address.
        assert!(network("100.64.0.5/32").has(ip("100.64.0.5")) && !network("100.64.0.5/32").has(ip("100.64.0.4")));
        assert!(network("0.0.0.0/0").has(ip("203.0.113.9")) && network("::/0").has(ip("fd00::1")));
        // More bits than an address has are all of them.
        assert_eq!(Network::of(ip("10.0.0.5"), 200), network("10.0.0.5/32"));

        assert_eq!(serde_json::to_string(&home).unwrap(), "\"192.168.1.0/24\"");
        assert_eq!(serde_json::from_str::<Network>("\"192.168.1.0/24\"").unwrap(), home);
        for bad in [
            "",
            "192.168.1.0",
            "192.168.1.0/",
            "192.168.1.0/33",
            "fd00::/129",
            "home/24",
            "10.0.0.0/-1",
        ] {
            assert!(bad.parse::<Network>().is_err(), "{bad}");
        }
    }

    #[test]
    fn two_addresses_are_apart_only_when_that_is_sure() {
        let own = |name: &str, text: &str| {
            let (ip, bits) = with_mask(text).unwrap();
            Address::new(name, ip, bits, false)
        };
        for (name, address, target, apart) in [
            // One Wi-Fi, and two networks of one company that can be joined by a router.
            ("en0", "192.168.1.20/24", "192.168.1.21", false),
            ("en0", "10.1.0.20/16", "10.2.0.20", false),
            // One side chose its VPN and the other its Wi-Fi.
            ("en0", "192.168.1.20/24", "100.100.1.2", true),
            ("utun4", "100.100.1.5/32", "192.168.1.21", true),
            ("utun4", "10.8.0.2/24", "192.168.1.21", true),
            // One VPN, whose mask covers the own address alone.
            ("utun4", "100.100.1.5/32", "100.100.1.2", false),
            ("utun4", "10.8.0.2/24", "10.8.0.9", false),
            // Such a mask says nothing about where the others are.
            ("utun4", "10.8.0.2/32", "10.8.0.9", false),
            ("utun4", "10.8.0.2/32", "192.168.1.21", false),
            // IPv4 here and IPv6 there.
            ("en0", "192.168.1.20/24", "fd00::5", true),
            ("en0", "fd00::20/64", "192.168.1.21", true),
            ("en0", "fd00::20/64", "fd00::5", false),
        ] {
            assert_eq!(
                own(name, address).is_apart_from(ip(target)),
                apart,
                "{address} on {name} to {target}"
            );
        }
    }

    #[test]
    fn a_tunnel_is_the_same_interface_with_another_number() {
        assert!(same_interface("en0", "en0") && same_interface("utun3", "utun11"));
        assert!(!same_interface("en0", "en1") && !same_interface("utun3", "tun3"));
        assert!(!same_interface("utun3", "en3") && !same_interface("bridge100", "bridge101"));
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_mask_of_macos_is_read_as_long_as_it_is() {
        // The length in front, then the kind, two bytes for the port, and the mask without
        // the zeros at its end.
        let bits = |ip_text: &str, bytes: &[u8]| {
            let mut mask = [0xffu8; 32];
            mask[..bytes.len()].copy_from_slice(bytes);
            // SAFETY: a buffer that is longer than every mask.
            unsafe { mask_bits(ip(ip_text), mask.as_ptr().cast()) }
        };
        assert_eq!(bits("10.0.0.5", &[5, 0, 0, 0, 255]), 8);
        assert_eq!(bits("192.168.1.20", &[7, 0, 0, 0, 255, 255, 255]), 24);
        assert_eq!(bits("192.168.1.20", &[16, 2, 0, 0, 255, 255, 255, 0]), 24);
        assert_eq!(bits("172.16.9.9", &[8, 0, 0, 0, 255, 255, 240, 0]), 20);
        assert_eq!(bits("100.64.0.5", &[16, 2, 0, 0, 255, 255, 255, 255]), 32);
        assert_eq!(
            bits(
                "fd00::5",
                &[16, 30, 0, 0, 0, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255]
            ),
            64
        );
        // Without a mask, with an empty one and with one that has a hole, no other address
        // is taken for one of the same network.
        assert_eq!(bits("10.0.0.5", &[0]), 32);
        assert_eq!(bits("10.0.0.5", &[8, 0, 0, 0, 0, 0, 0, 0]), 32);
        assert_eq!(bits("10.0.0.5", &[8, 0, 0, 0, 255, 0, 255, 0]), 32);
        // SAFETY: null is allowed.
        assert_eq!(unsafe { mask_bits(ip("fd00::5"), std::ptr::null()) }, 128);
    }

    #[test]
    fn a_file_can_say_in_the_lab_which_addresses_there_are() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("addresses");
        assert_eq!(addresses_in(&file), [], "no file, no address");
        let text =
            "lo0 127.0.0.1/8\n\nutun4 127.0.1.1/24 vpn\nen0 10.0.0.5/16 lan\nen0 8.8.8.8/8\nen0 10.0.0.6\n nonsense";
        std::fs::write(&file, text).unwrap();
        let found: Vec<(String, String, AddressKind)> = addresses_in(&file)
            .into_iter()
            .map(|one| (format!("{} {}", one.name, one.ip), one.network.to_string(), one.kind))
            .collect();
        let expected = [
            ("en0 10.0.0.5", "10.0.0.0/16", AddressKind::Lan),
            ("utun4 127.0.1.1", "127.0.1.0/24", AddressKind::Vpn),
            ("lo0 127.0.0.1", "127.0.0.0/8", AddressKind::Loopback),
        ];
        assert_eq!(
            found,
            expected.map(|(name, network, kind)| (name.to_string(), network.to_string(), kind))
        );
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
        // The system says which network it is in.
        let own = lab.iter().find(|a| a.ip == ip("127.0.0.1")).unwrap();
        assert_eq!(own.network.to_string(), "127.0.0.0/8");
        // The JSON of an address has the three keys it always had.
        let keys = json_keys(own);
        assert_eq!(keys, ["ip", "name", "kind"]);
        // LAN comes first, loopback last.
        let kinds: Vec<AddressKind> = lab.iter().map(|a| a.kind).collect();
        let mut sorted = kinds.clone();
        sorted.sort();
        assert_eq!(kinds, sorted);
    }
}
