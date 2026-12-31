//! Why nobody answers: one small look at an address, and the sentence that says it.
//!
//! A dial that fails has no reason of its own: packets went out, nobody answered, and after
//! some seconds it is over. The system often knows more. A port nobody listens on, a computer
//! that is not there and a network that macOS keeps Argus out of give the socket that sent
//! there an error. The link's own socket serves every connection at once, and what it hears
//! of one address is not handed on. So after a dial that failed one byte goes to the same
//! address from a socket of its own, which waits a moment for such an error.
//!
//! - Only the address of a pasted invite or of a member is looked at, after the link has
//!   dialled it in vain. Nothing is searched for: no other address, no whole network.
//! - The byte is no packet of the link. An Argus that gets it drops it without an answer.
//! - A look waits up to [`WAIT`], so it has a thread of its own: it is never on the link's
//!   thread and never under a lock.

use crate::link::LinkStatus;
use crate::net::Address;
use crate::records::MemberRec;
use crate::team::{lock, Inner, Space};
use crate::text::{rfc3339, unix_of};
use crate::Fingerprint;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// How long the system has to say an error.
pub(crate) const WAIT: Duration = Duration::from_millis(700);
/// Members one round looks at. They are looked at one after the other.
const MEMBERS_A_ROUND: usize = 8;

/// What a look at an address found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Found {
    /// The system named an error: its number.
    Error(i32),
    /// Neither an error nor an answer.
    Silence,
    /// An Argus is there, and it is another computer than the one that is looked for.
    Stranger,
}

/// Who is looked for at the address. What helps is not the same for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Who {
    /// The host of an invite that was pasted here.
    Host,
    /// A member of a workspace where nobody is connected.
    Member,
}

/// What a finding means. Those that say more come later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Reason {
    Silent,
    /// The packet did not leave this computer, or no way leads there.
    Stopped,
    /// The computer is not there.
    Absent,
    /// The two computers chose addresses of different networks.
    Apart,
    Stranger,
    /// The computer is there, and nobody listens on the port.
    Closed,
}

/// The numbers are those of the system Argus runs on. On macOS: refused 61, host down 64, no
/// route to the host 65, network unreachable 51, address not available 49, not permitted 1,
/// permission denied 13.
fn reason(found: Found, own: &Address, target: SocketAddr) -> Reason {
    match found {
        Found::Stranger => Reason::Stranger,
        Found::Error(libc::ECONNREFUSED) => Reason::Closed,
        Found::Error(libc::ENETUNREACH | libc::EADDRNOTAVAIL) => Reason::Apart,
        _ if own.is_apart_from(target.ip()) => Reason::Apart,
        Found::Error(libc::EPERM | libc::EACCES) => Reason::Stopped,
        // macOS says it for an app that may not use the local network. Elsewhere it only
        // means that the computer did not answer.
        Found::Error(libc::EHOSTUNREACH) if cfg!(target_os = "macos") => Reason::Stopped,
        Found::Error(libc::EHOSTUNREACH | libc::EHOSTDOWN) => Reason::Absent,
        Found::Error(_) | Found::Silence => Reason::Silent,
    }
}

/// Why nobody answers at `target`, seen from the address `own` of this computer: one or two
/// finished sentences, with what the person can do.
fn sentence(reason: Reason, own: IpAddr, target: SocketAddr, who: Who) -> String {
    let (at, port) = (target.ip(), target.port());
    match (reason, who) {
        (Reason::Closed, _) => format!(
            "{at} is there, but Argus does not listen on port {port}. Turn the team link on there: Settings, Team \
             link."
        ),
        (Reason::Stranger, Who::Host) => format!(
            "Argus answers at {at}, but that is not the computer that made this link. Its address may be another one \
             now. Ask for a new link."
        ),
        (Reason::Stranger, Who::Member) => format!("{at} is the address of another computer now."),
        (Reason::Apart, _) => format!(
            "{at} is in another network than this computer ({own}). In Settings, Team link, both have to choose an \
             address of the same network."
        ),
        (Reason::Absent, _) => {
            format!("No computer answers at {at}. It is off, asleep or has another address now.")
        }
        (Reason::Stopped, _) if cfg!(target_os = "macos") => format!(
            "macOS did not let Argus reach {at}, or that computer is not in this network. Look at System Settings, \
             Privacy & Security, Local Network: Argus must be on there. When it is on, turn it off and on again."
        ),
        (Reason::Stopped, _) => {
            format!("This computer did not let Argus reach {at}. Look at the settings of its firewall.")
        }
        (Reason::Silent, Who::Host) => format!(
            "{at} does not answer. Is Argus open there, and is the invite still open? A firewall on that computer can \
             stop it too. It also works the other way round: make the workspace on this computer and invite that one."
        ),
        (Reason::Silent, Who::Member) => format!(
            "{at} does not answer. Is Argus open there, and is its team link on? A firewall on that computer can stop \
             it too."
        ),
    }
}

/// What the looks at one address came to so far.
///
/// The system's answers change although nothing changed there: a computer that is off is
/// silent for some seconds, then "down" for twenty, then silent again. So a finding that says
/// more stays until less was found a few times in a row.
#[derive(Debug, Default)]
pub(crate) struct Word {
    said: Option<(Reason, String)>,
    less: u8,
}

impl Word {
    pub(crate) fn heard(&mut self, found: Found, own: &Address, target: SocketAddr, who: Who) {
        let reason = reason(found, own, target);
        // A host is looked at every few seconds, a member once a minute.
        let turns = match who {
            Who::Host => 3,
            Who::Member => 2,
        };
        if self.said.as_ref().is_some_and(|(known, _)| reason < *known) {
            self.less += 1;
            if self.less < turns {
                return;
            }
        }
        self.less = 0;
        self.said = Some((reason, sentence(reason, own.ip, target, who)));
    }

    pub(crate) fn text(&self) -> Option<&str> {
        self.said.as_ref().map(|(_, text)| text.as_str())
    }
}

/// Sends one byte from the address `own` of this computer to `target` and waits up to
/// [`WAIT`] for what the system says to it.
pub(crate) fn look(own: IpAddr, target: SocketAddr) -> Found {
    let asked = || -> io::Result<()> {
        let socket = UdpSocket::bind(SocketAddr::new(own, 0))?;
        socket.set_read_timeout(Some(WAIT))?;
        socket.connect(target)?;
        socket.send(&[0])?;
        socket.recv(&mut [0u8; 1]).map(|_| ())
    };
    match asked() {
        // Some other program has the port and answers what comes.
        Ok(()) => Found::Error(libc::ECONNREFUSED),
        Err(error) => match (error.kind(), error.raw_os_error()) {
            (io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted, _) => Found::Silence,
            (_, number) => number.map_or(Found::Silence, Found::Error),
        },
    }
}

/// The address `own` as this computer's list has it. One that is not there any more is taken
/// for a network of its own.
pub(crate) fn own_address(own: IpAddr, now: &[Address]) -> Address {
    let listed = now.iter().find(|address| address.ip == own);
    listed.cloned().unwrap_or_else(|| Address::alone(own))
}

// ---------------------------------------------------------------------------------------
// A workspace where nobody else is there
// ---------------------------------------------------------------------------------------

/// The looks at members nobody is connected to, by the address they are looked for at.
#[derive(Debug, Default)]
pub(crate) struct Looks {
    at: BTreeMap<SocketAddr, (Instant, Word)>,
    /// A round runs now.
    running: bool,
}

/// A workspace whose other members are all away, while the link listens.
struct Lost {
    /// Since when, in seconds.
    since: i64,
    /// Who is looked for and where first, the admin before the others.
    looks_for: Vec<(String, Option<SocketAddr>)>,
}

impl Inner {
    /// Whether everybody else of `space` is away for longer than [`crate::Pace::lost`], and
    /// this computer looks for them all that time.
    fn lost(&self, space: &Space, link: &LinkStatus) -> Option<Lost> {
        let since = link.since.map(unix_of).filter(|_| !space.rec.removed)?;
        let mut others: Vec<(&Fingerprint, &MemberRec)> = space.others().collect();
        let there = |id: &Fingerprint| space.live.get(id).is_some_and(|live| live.connected);
        if others.is_empty() || others.iter().any(|(id, _)| there(id)) {
            return None;
        }
        let seen = others.iter().filter_map(|(_, member)| member.last_seen).max();
        let since = seen.map_or(since, |seen| seen.max(since));
        let now = unix_of(SystemTime::now());
        if now.saturating_sub(since) < self.pace.lost.as_secs() as i64 {
            return None;
        }
        others.sort_by_key(|(id, member)| (**id != space.admin, member.name.to_lowercase(), **id));
        let place = |member: &MemberRec| self.dial(member).first().copied();
        let looks_for = others.iter().map(|(_, member)| (member.name.clone(), place(member)));
        Some(Lost {
            since,
            looks_for: looks_for.collect(),
        })
    }

    /// `lost` of a workspace: `null`, or since when nobody is there, who is looked for and
    /// where, whether this computer is the admin's, and why nobody answers.
    pub(crate) fn lost_json(&self, space: &Space) -> Value {
        let Some(lost) = self.lost(space, &self.link.status()) else {
            return Value::Null;
        };
        let first = lost.looks_for.iter().find_map(|(_, at)| *at);
        // The admin's computer answers, and has no place for this one: nothing is wrong with
        // the network then.
        let hint = match (space.is_in(), first) {
            (false, _) => Some(NOT_ON_THE_LIST.to_string()),
            (true, Some(at)) => {
                let looks = lock(&self.looks);
                looks.at.get(&at).and_then(|(_, word)| word.text()).map(str::to_string)
            }
            (true, None) => None,
        };
        let looks_for = lost.looks_for.iter();
        // No address: this computer was never told one.
        let ip = |at: &Option<SocketAddr>| at.map(|at| at.ip().to_string()).unwrap_or_default();
        let looks_for = looks_for.map(|(name, at)| json!({ "name": name, "address": ip(at) }));
        json!({
            "since": rfc3339(lost.since),
            "looks_for": looks_for.collect::<Vec<Value>>(),
            "admin": space.is_admin(),
            "hint": hint,
        })
    }

    /// Why the workspaces where nobody is there get no answer: one look for each of them at
    /// the member that is looked for first, every [`crate::Pace::lost`] at most. The link
    /// goes on dialling all of them beside it.
    pub(crate) fn look_for_the_lost(&self) {
        let link = self.link.status();
        let Some(bound) = link.bound else {
            lock(&self.looks).at.clear();
            return;
        };
        let targets: Vec<SocketAddr> = {
            let st = self.state();
            let asked = st.spaces.values().filter(|space| space.is_in());
            asked
                .filter_map(|space| self.lost(space, &link)?.looks_for.iter().find_map(|(_, at)| *at))
                .collect()
        };
        let due: Vec<SocketAddr> = {
            let mut looks = lock(&self.looks);
            looks.at.retain(|at, _| targets.contains(at));
            if looks.running {
                return;
            }
            let waits = |at: &SocketAddr| {
                looks
                    .at
                    .get(at)
                    .is_some_and(|(tried, _)| tried.elapsed() < self.pace.lost)
            };
            let mut due: Vec<SocketAddr> = targets.into_iter().filter(|at| !waits(at)).collect();
            due.sort();
            due.dedup();
            due.truncate(MEMBERS_A_ROUND);
            if due.is_empty() {
                return;
            }
            looks.running = true;
            due
        };
        // Where a member was yesterday another computer can be today, also this one.
        let known = |at: &SocketAddr| (*at == bound || self.link.is_stranger(at)).then_some(Found::Stranger);
        let due: Vec<(SocketAddr, Option<Found>)> = due.into_iter().map(|at| (at, known(&at))).collect();
        let (looks, own) = (self.looks.clone(), own_address(bound.ip(), &self.link.addresses()));
        let round = std::thread::Builder::new().name("argus-team-probe".to_string());
        let started = round.spawn({
            let looks = looks.clone();
            move || look_at_all(&looks, &own, &due)
        });
        if started.is_err() {
            lock(&looks).running = false;
        }
    }
}

/// What a workspace says whose admin's computer is there and does not know this one.
const NOT_ON_THE_LIST: &str =
    "The admin's computer answers, but it does not have this computer on its list any more. Ask the admin for a new \
     invite.";

/// One look at each address of `due` from the address `own`, unless it is known what is there.
fn look_at_all(looks: &Mutex<Looks>, own: &Address, due: &[(SocketAddr, Option<Found>)]) {
    for (target, known) in due {
        let found = known.unwrap_or_else(|| look(own.ip, *target));
        let mut looks = lock(looks);
        let (tried, word) = looks
            .at
            .entry(*target)
            .or_insert_with(|| (Instant::now(), Word::default()));
        *tried = Instant::now();
        word.heard(found, own, *target, Who::Member);
    }
    lock(looks).running = false;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::addresses_in;

    /// The address of this computer as a line of the lab's list says it.
    fn own(line: &str) -> Address {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("one");
        std::fs::write(&file, line).unwrap();
        addresses_in(&file).remove(0)
    }

    /// The numbers are written out here as macOS has them: a wrong one would send a person
    /// to the wrong settings.
    #[cfg(target_os = "macos")]
    #[test]
    fn every_finding_has_its_sentence() {
        const REFUSED: Found = Found::Error(61);
        const HOST_DOWN: Found = Found::Error(64);
        const NO_ROUTE: Found = Found::Error(65);
        const NET_UNREACHABLE: Found = Found::Error(51);
        const NOT_AVAILABLE: Found = Found::Error(49);
        const NOT_PERMITTED: Found = Found::Error(1);
        const DENIED: Found = Found::Error(13);

        let wifi = own("en0 192.168.1.20/24");
        let vpn = own("utun4 10.8.0.2/24");
        let mesh = own("utun4 100.64.0.5/32");
        let there = "192.168.1.21:8788";
        let closed = "192.168.1.21 is there, but Argus does not listen on port 8788. Turn the team link on there: \
                      Settings, Team link.";
        let stopped = "macOS did not let Argus reach 192.168.1.21, or that computer is not in this network. Look at \
                       System Settings, Privacy & Security, Local Network: Argus must be on there. When it is on, \
                       turn it off and on again.";
        let absent = "No computer answers at 192.168.1.21. It is off, asleep or has another address now.";
        let silent = "192.168.1.21 does not answer. Is Argus open there, and is the invite still open? A firewall on \
                      that computer can stop it too. It also works the other way round: make the workspace on this \
                      computer and invite that one.";
        let away = "192.168.1.21 does not answer. Is Argus open there, and is its team link on? A firewall on that \
                    computer can stop it too.";
        let apart = |target: &str, own: &str| {
            format!(
                "{target} is in another network than this computer ({own}). In Settings, Team link, both have to \
                 choose an address of the same network."
            )
        };
        let apart_here = apart("192.168.1.21", "192.168.1.20");
        let (from_vpn, from_mesh) = (apart("192.168.1.21", "10.8.0.2"), apart("192.168.1.21", "100.64.0.5"));
        let to_mesh = apart("100.64.0.9", "192.168.1.20");
        let of_two_kinds = apart("fd00::5", "192.168.1.20");
        let stranger = "Argus answers at 192.168.1.21, but that is not the computer that made this link. Its address \
                        may be another one now. Ask for a new link.";
        let taken = "192.168.1.21 is the address of another computer now.";
        let mesh_silent = silent.replace("192.168.1.21", "100.64.0.9");

        for (found, own, target, who, expected) in [
            (REFUSED, &wifi, there, Who::Host, closed),
            (REFUSED, &wifi, there, Who::Member, closed),
            (NO_ROUTE, &wifi, there, Who::Host, stopped),
            (NOT_PERMITTED, &wifi, there, Who::Host, stopped),
            (DENIED, &wifi, there, Who::Member, stopped),
            (HOST_DOWN, &wifi, there, Who::Host, absent),
            (HOST_DOWN, &wifi, there, Who::Member, absent),
            (NET_UNREACHABLE, &wifi, there, Who::Host, &apart_here),
            (NOT_AVAILABLE, &wifi, there, Who::Host, &apart_here),
            (Found::Silence, &wifi, there, Who::Host, silent),
            (Found::Silence, &wifi, there, Who::Member, away),
            // An error that says nothing here is silence: no room in a buffer, say.
            (Found::Error(55), &wifi, there, Who::Host, silent),
            (Found::Stranger, &wifi, there, Who::Host, stranger),
            (Found::Stranger, &wifi, there, Who::Member, taken),
            // One of the two addresses is one of a VPN, and the other is not in it.
            (Found::Silence, &vpn, there, Who::Host, &from_vpn),
            (NO_ROUTE, &vpn, there, Who::Host, &from_vpn),
            (HOST_DOWN, &mesh, there, Who::Member, &from_mesh),
            (Found::Silence, &wifi, "100.64.0.9:8788", Who::Host, &to_mesh),
            (Found::Silence, &wifi, "[fd00::5]:8788", Who::Host, &of_two_kinds),
            // Both are in the same VPN, though its mask covers one address.
            (Found::Silence, &mesh, "100.64.0.9:8788", Who::Host, &mesh_silent),
            // A computer that says no is there, whatever the networks look like.
            (REFUSED, &vpn, there, Who::Host, closed),
        ] {
            let target: SocketAddr = target.parse().unwrap();
            let said = sentence(reason(found, own, target), own.ip, target, who);
            assert_eq!(said, expected, "{found:?} from {} to {target} for {who:?}", own.ip);
        }
    }

    #[test]
    fn a_look_finds_what_the_system_says() {
        let here: IpAddr = "127.0.0.1".parse().unwrap();
        let quiet = UdpSocket::bind((here, 0)).unwrap();
        let began = Instant::now();
        assert_eq!(look(here, quiet.local_addr().unwrap()), Found::Silence);
        assert!(
            began.elapsed() >= WAIT - Duration::from_millis(20),
            "it waited for an error"
        );
        let mut byte = [0u8; 4];
        assert_eq!(quiet.recv_from(&mut byte).unwrap().0, 1, "one byte went out");

        let closed = quiet.local_addr().unwrap();
        drop(quiet);
        let began = Instant::now();
        assert_eq!(look(here, closed), Found::Error(libc::ECONNREFUSED));
        assert!(began.elapsed() < WAIT, "an error is told at once");

        // This computer does not have the address any more.
        let gone: IpAddr = "10.254.253.252".parse().unwrap();
        assert_eq!(look(gone, closed), Found::Error(libc::EADDRNOTAVAIL));
        let own = own_address(gone, &crate::net::addresses(true));
        assert_eq!((own.ip, own.network.is_one_address()), (gone, true));

        // A program that is not Argus has the port.
        let other = UdpSocket::bind((here, 0)).unwrap();
        let at = other.local_addr().unwrap();
        let echo = std::thread::spawn(move || {
            let (size, from) = other.recv_from(&mut [0u8; 4]).unwrap();
            other.send_to(b"hello", from).unwrap();
            size
        });
        assert_eq!(look(here, at), Found::Error(libc::ECONNREFUSED));
        assert_eq!(echo.join().unwrap(), 1);
    }

    #[test]
    fn a_finding_that_says_more_stays_until_less_was_found_several_times() {
        let own = own("en0 192.168.1.20/24");
        let at: SocketAddr = "192.168.1.21:8788".parse().unwrap();
        let absent = Found::Error(libc::EHOSTDOWN);
        let mut word = Word::default();
        assert_eq!(word.text(), None);
        let mut hear = |found: Found, who: Who| {
            word.heard(found, &own, at, who);
            word.text().unwrap().to_string()
        };
        // The first finding is said at once, and so is one that says more.
        assert!(hear(Found::Silence, Who::Host).contains("does not answer. Is Argus open there"));
        assert!(hear(absent, Who::Host).starts_with("No computer answers at 192.168.1.21."));
        // The same computer is silent for a while: it is still not there.
        assert!(hear(Found::Silence, Who::Host).starts_with("No computer"));
        assert!(hear(Found::Silence, Who::Host).starts_with("No computer"));
        assert!(hear(absent, Who::Host).starts_with("No computer"));
        assert!(hear(Found::Silence, Who::Host).starts_with("No computer"));
        assert!(hear(Found::Silence, Who::Host).starts_with("No computer"));
        // Three times in a row: it came up, and something keeps Argus out now.
        assert!(hear(Found::Silence, Who::Host).contains("does not answer"));
        assert!(hear(Found::Error(libc::ECONNREFUSED), Who::Host).contains("is there, but Argus does not listen"));
        // A member is looked at once a minute: twice is enough.
        assert!(hear(absent, Who::Member).contains("is there, but"));
        assert!(hear(absent, Who::Member).starts_with("No computer"));
    }
}
