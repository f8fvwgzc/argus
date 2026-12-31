//! What is said while the computers of a workspace do not find each other, worked out from the
//! answers of the engine. Nothing here draws. Each says what is, and what the person can do.
//!
//! - [`MOVED`], [`moved_to`]: this computer is in a network nobody chose here yet, and the
//!   addresses the link can go on at.
//! - [`lost`]: the link listens, and nobody else of the workspace is there.
//! - [`stands`]: how a request to join stands, and why nobody answers it; [`in_short`]: the first
//!   sentence of it, for the sidebar.
//! - [`warnings`], [`reached`]: beside an invite, what keeps the others out, and whether a
//!   computer reached this one.
//!
//! An engine that does not look at any of it sends nothing, and nothing is said.

use super::agent_words::person;
use super::join_form::ended_words;
use super::link_page::kind_label;
use super::ready_card::and;
use super::words::{Local, host_of, moment};
use crate::api::team::{self, Address, Joining, LooksFor, TeamLink, Workspace, unix_of};
use crate::ui::widgets::DotState;

/// This computer is in a network nobody chose here yet.
pub const MOVED: &str = "This computer is in another network now.";
/// What a click on one of the addresses does.
pub const MOVED_HELP: &str = "Choose its address, and the team link goes on. Argus remembers this network.";
/// How long the engine looks for the host of an invite.
pub const LOOKS_ON: &str = "Argus goes on looking for 10 minutes.";
/// What brings the members of an old workspace together again, for its admin.
const ADMIN_HELPS: &str = "If nobody comes back, send a new invite. Nothing is lost.";
/// The same for a member: only the admin makes invites.
const MEMBER_HELPS: &str = "If nobody comes back, ask the admin for a new invite and paste its link here. Nothing is \
                            lost.";
/// How many members are named before the others are counted.
const NAMES: usize = 2;

/// What an address is called on its button: the network, where the engine gives a name a person
/// knows, else what kind it is. `en0` is a name for the system.
fn network(address: &Address) -> &str {
    let name = address.name.trim();
    let for_system = name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    match for_system {
        true => kind_label(&address.kind),
        false => name,
    }
}

/// An address the link can go on at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    pub ip: String,
    /// The words of its button: "Use 10.0.0.5 (Wi-Fi)".
    pub label: String,
    /// The one most people mean: the only one there is, or the only one that is of no VPN. Of
    /// several in the network around this computer the person knows which.
    pub main: bool,
}

/// The addresses this computer has in the network it is in now. Nothing while the link is where
/// it was, and nothing without an address: then there is nothing to choose, and the line about
/// the link says so.
pub fn moved_to(link: &TeamLink) -> Vec<Way> {
    let now = link.moved.as_ref().map_or(&[][..], |moved| &moved.now);
    let now: Vec<&Address> = now.iter().filter(|address| !address.ip.trim().is_empty()).collect();
    let around = |address: &Address| address.kind != "vpn";
    let several = now.iter().filter(|address| around(address)).count() > 1;
    let way = |address: &&Address| Way {
        ip: address.ip.clone(),
        label: match network(address) {
            "" => format!("Use {}", address.ip),
            network => format!("Use {} ({network})", address.ip),
        },
        main: now.len() == 1 || (around(address) && !several),
    };
    now.iter().map(way).collect()
}

/// Nobody else is there, and what helps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lost {
    /// That it is so, and who is looked for.
    pub line: String,
    /// Why nobody answers, when that is known, and what brings them together again.
    pub help: String,
    /// This person can make an invite; else one from the admin is pasted.
    pub admin: bool,
}

/// A member, and where: "Saraa at 192.168.1.20".
fn at(member: &LooksFor) -> String {
    match member.address.trim() {
        // This computer was never told where that one is.
        "" => person(&member.name).to_string(),
        address => format!("{} at {address}", person(&member.name)),
    }
}

/// What is said over the chat while nobody else of the workspace is there.
pub fn lost(workspace: &Workspace) -> Option<Lost> {
    let lost = workspace.lost.as_ref()?;
    let mut who: Vec<String> = lost.looks_for.iter().take(NAMES).map(at).collect();
    match lost.looks_for.len().saturating_sub(NAMES) {
        0 => {}
        1 => who.push("1 other".into()),
        n => who.push(format!("{n} others")),
    }
    let line = match who.is_empty() {
        true => "Nobody else is online.".to_string(),
        false => format!("Nobody else is online. Argus looks for {}.", and(&who)),
    };
    let helps = if lost.admin { ADMIN_HELPS } else { MEMBER_HELPS };
    let help = match said(lost.hint.as_deref()) {
        Some(why) => format!("{why} {helps}"),
        None => helps.to_string(),
    };
    Some(Lost {
        line,
        help,
        admin: lost.admin,
    })
}

/// A text of the engine that says something.
fn said(text: Option<&str>) -> Option<&str> {
    text.map(str::trim).filter(|text| !text.is_empty())
}

/// How a request to join that this computer sent stands, in finished sentences; the name of the
/// workspace stands over them. While the host was not reached the text says that: that the admin
/// has not answered would promise that somebody can see the request.
pub fn stands(joining: &Joining) -> (DotState, String) {
    match joining.state.as_str() {
        team::state::WAITING if joining.reached == Some(false) => (
            DotState::Working,
            match said(joining.hint.as_deref()) {
                Some(why) => format!("{why} {LOOKS_ON}"),
                None => format!("Looking for {}.", host_of(&joining.host)),
            },
        ),
        team::state::WAITING => (DotState::Working, "The admin has not let you in yet.".into()),
        team::state::JOINED => (DotState::Up, "You are in.".into()),
        state @ (team::state::REFUSED | team::state::FAILED) => {
            (DotState::Down, ended_words(state, joining.why.as_deref()))
        }
        // A state of a later engine.
        other => (DotState::Unknown, other.to_string()),
    }
}

/// The first sentence of [`stands`]: what the sidebar has room for. The row leads to the rest.
pub fn in_short(joining: &Joining) -> String {
    let whole = stands(joining).1;
    match whole.split_once(". ") {
        Some((first, _)) => format!("{first}."),
        None => whole,
    }
}

/// What keeps the others from reaching this computer.
pub fn warnings(link: &TeamLink) -> Vec<String> {
    let known = link.warnings.as_deref().unwrap_or_default();
    known
        .iter()
        .filter_map(|text| said(Some(text)))
        .map(str::to_string)
        .collect()
}

/// Beside an open invite: whether a computer that is no member reached this one. The admin sees
/// there whether the network lets the others through. `None`: the engine does not look at it.
pub fn reached(link: &TeamLink, now: i64, local: Local) -> Option<String> {
    link.warnings.as_ref()?;
    let Some(knocked) = &link.knocked else {
        return Some(
            "No computer has reached this one yet. If macOS asks here whether Argus may use the network, click Allow."
                .into(),
        );
    };
    let when = unix_of(&knocked.at).and_then(|at| moment(at, now, local));
    let when = when.map(|when| format!(" {when}")).unwrap_or_default();
    Some(format!("{} reached this computer{when}.", knocked.address.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::{Knocked, Moved};
    use crate::ui::widgets::LocalTime;

    fn address(ip: &str, name: &str, kind: &str) -> Address {
        Address {
            ip: ip.into(),
            name: name.into(),
            kind: kind.into(),
        }
    }

    #[test]
    fn another_network_has_a_button_for_each_address() {
        let link = |now: Vec<Address>| TeamLink {
            on: true,
            moved: Some(Moved {
                was: "192.168.1.24".into(),
                now,
            }),
            ..Default::default()
        };
        let labels = |link: &TeamLink| -> Vec<String> { moved_to(link).into_iter().map(|way| way.label).collect() };
        let two = link(vec![
            address("10.0.0.5", "Wi-Fi", "lan"),
            address("100.64.0.7", "utun4", "vpn"),
            address(" ", "en7", "lan"),
        ]);
        // A name of the system says nothing to a person: then the kind stands there.
        assert_eq!(labels(&two), ["Use 10.0.0.5 (Wi-Fi)", "Use 100.64.0.7 (VPN)"]);
        assert_eq!(moved_to(&two)[0].ip, "10.0.0.5", "what is sent is the address alone");
        assert_eq!(labels(&link(vec![address("10.0.0.5", "", "")])), ["Use 10.0.0.5"]);
        assert!(moved_to(&link(Vec::new())).is_empty());
        assert!(moved_to(&TeamLink::default()).is_empty());
        // One of them stands out where it is clear which one is meant.
        let main = |now: Vec<Address>| -> Vec<bool> { moved_to(&link(now)).iter().map(|way| way.main).collect() };
        let (wifi, cable) = (
            address("10.0.0.5", "Wi-Fi", "lan"),
            address("10.0.0.6", "Ethernet", "lan"),
        );
        let vpn = address("100.64.0.7", "utun4", "vpn");
        assert_eq!(main(vec![vpn.clone(), wifi.clone()]), [false, true]);
        assert_eq!(main(vec![vpn.clone()]), [true]);
        assert_eq!(main(vec![wifi, cable, vpn]), [false, false, false]);
    }

    #[test]
    fn nobody_else_is_there_says_who_is_looked_for_and_what_helps() {
        let shop = |admin: bool, hint: Option<&str>, members: &[(&str, &str)]| Workspace {
            lost: Some(team::Lost {
                since: "2026-12-31T10:00:00Z".into(),
                looks_for: members
                    .iter()
                    .map(|(name, address)| LooksFor {
                        name: name.to_string(),
                        address: address.to_string(),
                    })
                    .collect(),
                admin,
                hint: hint.map(str::to_string),
            }),
            ..Default::default()
        };
        let saraa = ("Saraa", "192.168.1.20");
        let one = lost(&shop(false, None, &[saraa])).unwrap();
        assert_eq!(
            one.line,
            "Nobody else is online. Argus looks for Saraa at 192.168.1.20."
        );
        assert_eq!((one.help.as_str(), one.admin), (MEMBER_HELPS, false));
        let two = lost(&shop(true, Some(" Saraa is asleep. "), &[saraa, ("Tomo", "")])).unwrap();
        // An address that was never told is not made up.
        assert_eq!(
            two.line,
            "Nobody else is online. Argus looks for Saraa at 192.168.1.20 and Tomo."
        );
        assert_eq!(two.help, format!("Saraa is asleep. {ADMIN_HELPS}"));
        let many = [saraa, ("Tomo", "10.0.0.5"), ("Anu", ""), ("Oyu", "")];
        assert!(
            lost(&shop(true, None, &many))
                .unwrap()
                .line
                .ends_with("Saraa at 192.168.1.20, Tomo at 10.0.0.5 and 2 others.")
        );
        assert!(
            lost(&shop(true, None, &many[..3]))
                .unwrap()
                .line
                .ends_with("and 1 other.")
        );
        assert_eq!(lost(&shop(true, None, &[])).unwrap().line, "Nobody else is online.");
        assert_eq!(lost(&Workspace::default()), None);
        for help in [ADMIN_HELPS, MEMBER_HELPS] {
            assert!(help.ends_with("Nothing is lost."));
        }
    }

    fn joining(state: &str) -> Joining {
        Joining {
            id: "g_1".into(),
            workspace_name: "cart-demo".into(),
            host: "192.168.1.20:8788".into(),
            state: state.into(),
            ..Default::default()
        }
    }

    #[test]
    fn a_request_to_join_says_where_it_stands_and_why() {
        // An engine that does not say whether the host answered: the admin is waited for.
        assert_eq!(
            stands(&joining("waiting")),
            (DotState::Working, "The admin has not let you in yet.".into())
        );
        let reached = |reached: bool, hint: Option<&str>| Joining {
            reached: Some(reached),
            hint: hint.map(str::to_string),
            ..joining("waiting")
        };
        assert_eq!(
            stands(&reached(false, None)),
            (DotState::Working, "Looking for 192.168.1.20.".into())
        );
        let silent = reached(
            false,
            Some("192.168.1.20 does not answer. Look at that computer: macOS may ask there."),
        );
        assert_eq!(
            stands(&silent).1,
            "192.168.1.20 does not answer. Look at that computer: macOS may ask there. Argus goes on looking for 10 \
             minutes."
        );
        // It answered since: the reason of before is none any more.
        let hint = silent.hint.clone();
        assert_eq!(stands(&reached(true, hint.as_deref())), stands(&joining("waiting")));
        let ended = |state: &str, why: Option<&str>| {
            stands(&Joining {
                why: why.map(str::to_string),
                ..joining(state)
            })
        };
        assert_eq!(ended("refused", None), (DotState::Down, "The admin refused.".into()));
        assert_eq!(
            ended("refused", Some("Ask Bat first.")).1,
            "The admin refused. Ask Bat first."
        );
        assert_eq!(
            ended("failed", Some("The code is not the one of this invite.")),
            (DotState::Down, "The code is not the one of this invite.".into())
        );
        assert!(ended("failed", None).1.starts_with("It did not work."));
        assert_eq!(ended("joined", None).0, DotState::Up);
        assert_eq!(ended("later", None), (DotState::Unknown, "later".into()));
    }

    #[test]
    fn the_sidebar_says_the_first_sentence() {
        let with = |hint: &str| {
            in_short(&Joining {
                reached: Some(false),
                hint: Some(hint.into()),
                ..joining("waiting")
            })
        };
        // The points of an address end no sentence.
        assert_eq!(
            with("No computer answers at 192.168.1.20. It is off, asleep or has another address now."),
            "No computer answers at 192.168.1.20."
        );
        assert_eq!(in_short(&joining("waiting")), "The admin has not let you in yet.");
        assert_eq!(in_short(&joining("refused")), "The admin refused.");
    }

    #[test]
    fn an_invite_says_whether_a_computer_reached_this_one() {
        let local = |at: i64| {
            Some(LocalTime {
                year: 2026,
                month: 12,
                day: 1 + at.div_euclid(86_400) as u32,
                hour: (at.rem_euclid(86_400) / 3_600) as u32,
                minute: (at.rem_euclid(3_600) / 60) as u32,
                second: 0,
            })
        };
        let link = |warnings: Option<&[&str]>, at: Option<&str>| TeamLink {
            warnings: warnings.map(|all| all.iter().map(|text| text.to_string()).collect()),
            knocked: at.map(|at| Knocked {
                address: "192.168.1.20".into(),
                at: at.into(),
            }),
            ..Default::default()
        };
        // An engine that does not look at it: "nobody yet" would not be true.
        assert_eq!(super::reached(&link(None, None), 0, &local), None);
        let nobody = super::reached(&link(Some(&[]), None), 0, &local).unwrap();
        assert!(nobody.starts_with("No computer has reached this one yet.") && nobody.ends_with("click Allow."));
        assert_eq!(
            super::reached(&link(Some(&[]), Some("1970-01-01T17:26:00Z")), 70_000, &local).as_deref(),
            Some("192.168.1.20 reached this computer at 17:26.")
        );
        assert_eq!(
            super::reached(&link(Some(&[]), Some("soon")), 0, &local).as_deref(),
            Some("192.168.1.20 reached this computer.")
        );
        assert_eq!(warnings(&link(Some(&[" The firewall. ", ""]), None)), ["The firewall."]);
        assert!(warnings(&link(None, None)).is_empty());
    }
}
