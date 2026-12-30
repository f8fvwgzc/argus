//! Whom a text names: `@saraa` a person, `@saraa-agent` that person's agent, `@agents` all of
//! them, `#fix-login` a branch of the workspace.
//!
//! The text is all there is: everybody can read who is asked, a member with an earlier Argus
//! can type it, and an agent can write it. So every computer reads it in the same way, here,
//! with the names of its own member list.
//!
//! A name counts where a person would take it for one. Code, quotes, addresses and longer
//! words that only begin like a name do not count. In a post of an agent a name counts only as
//! the first word of a line: agents speak about each other all the time, and each name that
//! counts starts a run on somebody's computer.

use crate::records::PostRec;
use crate::team::Space;
use crate::Fingerprint;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The end of the name of every agent.
pub(crate) const AGENT: &str = "-agent";
/// The name of all agents.
const ALL: &str = "agents";
/// The names of the programs, for those who see a member's agent called by its program.
const PROGRAMS: [&str; 2] = ["-codex", "-claude"];
/// How many agents one post of an agent can name.
const BY_AGENT: usize = 2;

/// Whom a `@name` means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Whom {
    Person(Fingerprint),
    Agent(Fingerprint),
    AllAgents,
}

/// A name in a text: where its sign stands and how long it is with it, in characters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place<T> {
    pub at: usize,
    pub len: usize,
    pub what: T,
}

/// One small letter for one character, so that places stay what they are.
fn low(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

/// A name of the member list as the name to write: small letters and digits of any script.
fn plain(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        match c.is_alphanumeric() {
            true => out.push(low(c)),
            false if out.is_empty() || out.ends_with('-') => {}
            false => out.push('-'),
        }
    }
    match out.trim_end_matches('-') {
        "" => "member".to_string(),
        out => out.to_string(),
    }
}

/// The name to write for each of `members`, given with the names of the member list. A name that
/// means something else already, and every one of several that are equal, gets the first
/// characters of its member's id behind it.
pub(crate) fn handles_of(members: &[(Fingerprint, String)]) -> BTreeMap<Fingerprint, String> {
    let bare: Vec<(Fingerprint, String)> = members.iter().map(|(id, name)| (*id, plain(name))).collect();
    let twice =
        |handle: &str, all: &[(Fingerprint, String)]| all.iter().filter(|(_, other)| other == handle).count() > 1;
    let mut out: Vec<(Fingerprint, String)> = Vec::new();
    for (id, handle) in &bare {
        let taken = handle == ALL || handle.ends_with(AGENT) || twice(handle, &bare);
        out.push((
            *id,
            if taken {
                format!("{handle}-{}", &id.hex()[..4])
            } else {
                handle.clone()
            },
        ));
    }
    // Two ids that begin alike, or a name that looks like the one made for somebody else.
    if out.iter().any(|(_, handle)| twice(handle, &out)) {
        for ((id, handle), (_, bare)) in out.iter_mut().zip(&bare) {
            *handle = format!("{bare}-{}", &id.hex()[..12]);
        }
    }
    out.into_iter().collect()
}

/// The names a text is looked through for, the longest first.
pub(crate) struct Names<T> {
    known: Vec<(Vec<char>, T)>,
}

impl<T: Clone> Names<T> {
    pub(crate) fn new(names: impl IntoIterator<Item = (String, T)>) -> Names<T> {
        let mut known: Vec<(Vec<char>, T)> = Vec::new();
        for (name, what) in names {
            let name: Vec<char> = name.chars().map(low).collect();
            // The first one of a name holds.
            if !name.is_empty() && !known.iter().any(|(other, _)| *other == name) {
                known.push((name, what));
            }
        }
        known.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        Names { known }
    }

    /// The names behind `sign` in `text`. `before` may not stand in front of the sign and
    /// `behind` not after the name, and no plain letter or digit at both places.
    fn find(&self, text: &[char], sign: char, before: &str, behind: &str) -> Vec<Place<T>> {
        let mut out = Vec::new();
        for (at, _) in text.iter().enumerate().filter(|(_, c)| **c == sign) {
            let front = at.checked_sub(1).map(|at| text[at]);
            if front.is_some_and(|c| c.is_ascii_alphanumeric() || before.contains(c)) {
                continue;
            }
            let rest = &text[at + 1..];
            let begins = |name: &&(Vec<char>, T)| {
                let (name, _) = name;
                name.len() <= rest.len() && name.iter().zip(rest).all(|(a, b)| *a == low(*b))
            };
            // Only the longest one that is there: `@bat-agents` is not `@bat-agent`.
            let Some((name, what)) = self.known.iter().find(begins) else {
                continue;
            };
            if ends(&rest[name.len()..], behind) {
                out.push(Place {
                    at,
                    len: name.len() + 1,
                    what: what.clone(),
                });
            }
        }
        out
    }
}

/// Whether a name is over in front of `rest`: no plain letter, digit or one of `behind` follows,
/// and no `-`, `.` or `/` with a plain letter or digit after it. A letter of another script may
/// follow: `@saraa-agentさん`.
fn ends(rest: &[char], behind: &str) -> bool {
    let plain = |c: Option<&char>| c.is_some_and(char::is_ascii_alphanumeric);
    let next = rest.first();
    if plain(next) || next.is_some_and(|c| behind.contains(*c)) {
        return false;
    }
    !(matches!(next, Some('-' | '.' | '/')) && plain(rest.get(1)))
}

/// `text` with blanks for everything in which nobody is named: blocks of code, code inside a
/// line and quoted lines. Every other character stays at its place. The wide signs of Japanese
/// keyboards become the plain ones.
fn readable(text: &str) -> Vec<char> {
    without_code(text, true)
}

/// The same; with `quotes` false the quoted lines stay.
fn without_code(text: &str, quotes: bool) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let mut fence: Option<&str> = None;
    for (n, line) in text.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        let marks = [("```"), ("~~~")]
            .into_iter()
            .find(|marks| indent <= 3 && line[indent..].starts_with(marks));
        let hidden = match (marks, fence) {
            (Some(marks), None) => {
                fence = Some(marks);
                true
            }
            (Some(_), Some(open)) => {
                if line.trim().starts_with(open) {
                    fence = None;
                }
                true
            }
            (None, open) => open.is_some() || (quotes && line.trim_start().starts_with('>')),
        };
        if hidden {
            out.extend(line.chars().map(|_| ' '));
            continue;
        }
        let from = out.len();
        out.extend(line.chars().map(|c| match c {
            '＠' | '﹫' => '@',
            '＃' | '﹟' => '#',
            c => c,
        }));
        // Pairs of backticks and what is between them.
        let mut open: Option<usize> = None;
        for at in from..out.len() {
            if out[at] == '`' {
                match open.take() {
                    None => open = Some(at),
                    Some(begin) => out[begin..=at].fill(' '),
                }
            }
        }
    }
    out
}

/// Whether the place `at` is the first word of its line: only a list mark, a number or signs for
/// bold letters stand in front of it.
fn first_word(text: &[char], at: usize) -> bool {
    let begin = text[..at].iter().rposition(|c| *c == '\n').map_or(0, |n| n + 1);
    let mut front: &[char] = &text[begin..at];
    let skip_blanks = |text: &mut &[char]| {
        let blanks = text.iter().take_while(|c| c.is_whitespace()).count();
        *text = &text[blanks..];
        blanks > 0
    };
    skip_blanks(&mut front);
    let digits = front.iter().take_while(|c| c.is_ascii_digit()).count();
    let mark = match front.get(digits) {
        Some('.' | ')') if digits > 0 => digits + 1,
        Some('-' | '*') if digits == 0 => 1,
        _ => 0,
    };
    if mark > 0 {
        let mut rest = &front[mark..];
        if skip_blanks(&mut rest) {
            front = rest;
        }
    }
    matches!(front, [] | ['*' | '_'] | ['*', '*'] | ['_', '_'])
}

/// Who is named in `text`, in the order of the text. `by_agent` is the member whose agent wrote
/// it, `None` for a person.
pub(crate) fn mentions_in(text: &str, names: &Names<Whom>, by_agent: Option<Fingerprint>) -> Vec<Place<Whom>> {
    let text = readable(text);
    let found = names.find(&text, '@', "._-+/@#&=\\", "_/@");
    let Some(own) = by_agent else {
        return found;
    };
    let mut named: Vec<Whom> = Vec::new();
    let mut counts = |place: &Place<Whom>| {
        let asked = matches!(place.what, Whom::Agent(id) if id != own);
        // By the name every agent is told, not by the one of its program.
        let name: String = text[place.at..place.at + place.len].iter().map(|c| low(*c)).collect();
        if !asked || !name.ends_with(AGENT) || !first_word(&text, place.at) {
            return false;
        }
        if !named.contains(&place.what) && named.len() < BY_AGENT {
            named.push(place.what);
        }
        named.contains(&place.what)
    };
    found.into_iter().filter(|place| counts(place)).collect()
}

/// `text` for a page outside of the workspace, such as GitHub, where the names of this member
/// list belong to other people: `@saraa`, `@saraa-agent` and `@agents` lose their `@`, also in a
/// quoted line, and nobody else gets a message. All the rest stays as it was typed.
pub(crate) fn without_names(text: &str, names: &Names<Whom>) -> String {
    let found = names.find(&without_code(text, false), '@', "._-+/@#&=\\", "_/@");
    let signs: Vec<usize> = found.into_iter().map(|place| place.at).collect();
    let kept = text
        .chars()
        .enumerate()
        .filter(|(at, c)| *c != '@' || !signs.contains(at));
    kept.map(|(_, c)| c).collect()
}

/// The branches named in `text`, in the order of the text.
pub(crate) fn branches_in(text: &str, names: &Names<String>) -> Vec<Place<String>> {
    names.find(&readable(text), '#', "._-/#&=\\", "_")
}

impl Space {
    /// The name to write for each member that is not gone.
    pub(crate) fn handles(&self) -> BTreeMap<Fingerprint, String> {
        let here = self.members.iter().filter(|(_, member)| !member.left);
        let members: Vec<(Fingerprint, String)> = here.map(|(id, member)| (*id, member.name.clone())).collect();
        handles_of(&members)
    }

    pub(crate) fn names_of_members(&self) -> Names<Whom> {
        let handles = self.handles();
        let people = handles.iter().map(|(id, handle)| (handle.clone(), Whom::Person(*id)));
        let agents = handles
            .iter()
            .map(|(id, handle)| (format!("{handle}{AGENT}"), Whom::Agent(*id)));
        // Behind the real names: somebody can be called like the agent of another one.
        let programs = handles.iter().flat_map(|(id, handle)| {
            let by_program = PROGRAMS.map(|program| (format!("{handle}{program}"), Whom::Agent(*id)));
            by_program.into_iter()
        });
        let all = std::iter::once((ALL.to_string(), Whom::AllAgents));
        Names::new(people.chain(agents).chain(all).chain(programs))
    }

    /// The branches by their names. A name of digits alone is a number of something else.
    pub(crate) fn names_of_lanes(&self) -> Names<String> {
        let mut lanes = self.lane_names();
        // A closed one never hides an open one.
        lanes.sort_by_key(|lane| !lane.open);
        let plain = lanes
            .into_iter()
            .filter(|lane| !lane.name.chars().all(|c| c.is_ascii_digit()));
        Names::new(plain.map(|lane| (lane.name, lane.lid)))
    }

    /// Whom `post` names. A fact of Argus names nobody.
    pub(crate) fn mentions(&self, post: &PostRec, names: &Names<Whom>) -> Vec<Place<Whom>> {
        match (post.by.as_str(), Fingerprint::parse(&post.author)) {
            ("person", _) => mentions_in(&post.text, names, None),
            ("agent", Some(author)) => mentions_in(&post.text, names, Some(author)),
            _ => Vec::new(),
        }
    }
}

/// `mentions` and `branches` of a post in the local API.
pub(crate) fn places_json(mentions: &[Place<Whom>], branches: &[Place<String>]) -> (Value, Value) {
    let mentions = mentions.iter().map(|place| {
        let (member, agent) = match place.what {
            Whom::Person(id) => (Some(id.hex()), false),
            Whom::Agent(id) => (Some(id.hex()), true),
            Whom::AllAgents => (None, true),
        };
        json!({ "at": place.at, "len": place.len, "member": member, "agent": agent, "all": member.is_none() })
    });
    let branches = branches
        .iter()
        .map(|place| json!({ "at": place.at, "len": place.len, "id": place.what }));
    (mentions.collect(), branches.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: u8 = 1;
    const PEOPLE: [(u8, &str); 4] = [(ME, "Saraa"), (2, "Bat"), (3, "Tomo"), (4, "田中")];

    fn id(n: u8) -> Fingerprint {
        Fingerprint::from_bytes([n; 32])
    }

    fn members() -> Vec<(Fingerprint, String)> {
        PEOPLE.iter().map(|(n, name)| (id(*n), name.to_string())).collect()
    }

    /// As [`Space::names_of_members`] makes them.
    fn names() -> Names<Whom> {
        let handles = handles_of(&members());
        let people = handles.iter().map(|(id, handle)| (handle.clone(), Whom::Person(*id)));
        let agents = handles
            .iter()
            .map(|(id, handle)| (format!("{handle}{AGENT}"), Whom::Agent(*id)));
        let all = std::iter::once((ALL.to_string(), Whom::AllAgents));
        let by_program = handles
            .iter()
            .map(|(id, handle)| (format!("{handle}-codex"), Whom::Agent(*id)));
        Names::new(people.chain(agents).chain(all).chain(by_program))
    }

    fn lanes() -> Names<String> {
        let all = ["login", "fix-login", "feature/prices", "v2.1", "ログイン修正", "fff"];
        Names::new(all.map(|name| (name.to_string(), name.to_string())))
    }

    fn word(whom: Whom) -> String {
        let name = |id: Fingerprint| handles_of(&members())[&id].clone();
        match whom {
            Whom::Person(id) => name(id),
            Whom::Agent(id) => format!("{}{AGENT}", name(id)),
            Whom::AllAgents => ALL.to_string(),
        }
    }

    fn at(text: &str, by_agent: bool) -> Vec<String> {
        let found = mentions_in(text, &names(), by_agent.then(|| id(ME)));
        found.into_iter().map(|place| word(place.what)).collect()
    }

    #[test]
    fn on_github_the_names_of_the_members_belong_to_other_people() {
        for (typed, shown) in [
            (
                "@saraa, @Saraa-Agent and @agents did it",
                "saraa, Saraa-Agent and agents did it",
            ),
            ("(cc @bat-codex, @tomo.)", "(cc bat-codex, tomo.)"),
            ("> @bat which field?\nThe token.", "> bat which field?\nThe token."),
            (
                "thanks @octocat, @saraasan and @bats",
                "thanks @octocat, @saraasan and @bats",
            ),
            (
                "`@saraa` and @agents/core, bat@bat.dev",
                "`@saraa` and @agents/core, bat@bat.dev",
            ),
            ("```\n@bat\n```\n@bat", "```\n@bat\n```\nbat"),
            ("＠saraa @田中さん", "＠saraa 田中さん"),
            ("no name", "no name"),
        ] {
            assert_eq!(without_names(typed, &names()), shown, "{typed}");
        }
    }

    #[test]
    fn every_example_of_a_name_that_counts_or_does_not() {
        let person = [
            ("@saraa-agent where is the cookie set?", vec!["saraa-agent"]),
            ("Hi all, @Saraa-Agent: please look.", vec!["saraa-agent"]),
            ("@saraa-agentさん、見てください", vec!["saraa-agent"]),
            ("＠agents who knows why the login fails?", vec!["agents"]),
            ("(cc @bat-agent, @tomo-agent)", vec!["bat-agent", "tomo-agent"]),
            ("ask @田中-agent.", vec!["田中-agent"]),
            ("@bat, did you see it?", vec!["bat"]),
            ("@bat-codex please", vec!["bat-agent"]),
            ("mail bat@bat-agent.dev", vec![]),
            ("npm i @agents/core", vec![]),
            ("```\n@agents.tool\n```", vec![]),
            ("use `@bat-agent` for that", vec![]),
            ("> @bat-agent which field?\nI did that.", vec![]),
            ("@bat-agents hello", vec![]),
            ("https://x.dev/@bat-agent", vec![]),
            ("~~~\n@bat-agent\n```\n@bat-agent\n~~~\n@tomo-agent", vec!["tomo-agent"]),
        ];
        for (text, expected) in person {
            assert_eq!(at(text, false), expected, "a person wrote: {text}");
        }
        let agent = [
            ("Fixed it.\n@bat-agent Which field holds the token?", vec!["bat-agent"]),
            ("- **@bat-agent** please add the field `token`.", vec!["bat-agent"]),
            ("**@tomo-agent**, is `price` in cents?", vec!["tomo-agent"]),
            (
                "1. @bat-agent takes the api.\n2. @tomo-agent takes deploy.",
                vec!["bat-agent", "tomo-agent"],
            ),
            ("As @bat-agent said, the api answers 401.", vec![]),
            ("Done, thanks @bat-agent!", vec![]),
            ("@agents who is free?", vec![]),
            ("@bat please look", vec![]),
            ("@bat-codex please look", vec![]),
            ("@saraa-agent goes on with step 2", vec![]),
            (
                "@bat-agent a\n@tomo-agent b\n@田中-agent c",
                vec!["bat-agent", "tomo-agent"],
            ),
        ];
        for (text, expected) in agent {
            assert_eq!(at(text, true), expected, "an agent wrote: {text}");
        }
    }

    #[test]
    fn every_example_of_a_branch_that_counts_or_does_not() {
        let found = |text: &str| -> Vec<String> {
            let places = branches_in(text, &lanes());
            places.into_iter().map(|place| place.what).collect()
        };
        let counts = [
            ("@bat-agent #login is red", vec!["login"]),
            ("see #fix-login.", vec!["fix-login"]),
            ("(#Login)", vec!["login"]),
            ("#feature/prices, please", vec!["feature/prices"]),
            ("＃loginを見て", vec!["login"]),
            ("#ログイン修正 の件", vec!["ログイン修正"]),
            ("#login and #fix-login", vec!["login", "fix-login"]),
            ("released as #v2.1!", vec!["v2.1"]),
            ("**#login** first", vec!["login"]),
            ("#login-", vec!["login"]),
        ];
        for (text, expected) in counts {
            assert_eq!(found(text), expected, "{text}");
        }
        for text in [
            "fixes #12",
            "https://x.dev/page#login",
            "# login",
            "`#login` in the text",
            "color #ffffff",
            "#login-form",
            "#login/api",
            "a#login",
            "#include <login>",
            "> #login\nno",
        ] {
            assert_eq!(found(text), Vec::<String>::new(), "{text}");
        }
    }

    #[test]
    fn a_place_is_counted_in_characters_with_its_sign() {
        let text = "日本 `@bat-agent` ＠Bat-Agent, #login";
        let places = mentions_in(text, &names(), None);
        assert_eq!(places.len(), 1);
        let (at, len) = (places[0].at, places[0].len);
        assert_eq!(text.chars().skip(at).take(len).collect::<String>(), "＠Bat-Agent");
        let places = branches_in(text, &lanes());
        let (at, len) = (places[0].at, places[0].len);
        assert_eq!(text.chars().skip(at).take(len).collect::<String>(), "#login");
    }

    #[test]
    fn no_two_members_have_one_name_to_write() {
        let short = |n: u8| id(n).hex()[..4].to_string();
        let given = [
            (id(1), "Saraa"),
            (id(2), "saraa"),
            (id(3), "Agents"),
            (id(4), "Bat Agent"),
            (id(5), "Mac of Tomo (work)"),
            (id(6), "***"),
        ];
        let members: Vec<(Fingerprint, String)> = given.map(|(id, name)| (id, name.to_string())).to_vec();
        let handles = handles_of(&members);
        assert_eq!(handles[&id(1)], format!("saraa-{}", short(1)));
        assert_eq!(handles[&id(2)], format!("saraa-{}", short(2)));
        assert_eq!(handles[&id(3)], format!("agents-{}", short(3)));
        assert_eq!(handles[&id(4)], format!("bat-agent-{}", short(4)));
        assert_eq!(handles[&id(5)], "mac-of-tomo-work");
        assert_eq!(handles[&id(6)], "member");
        // A name that looks like the one made for somebody else.
        let mut members = members;
        members.push((id(7), format!("Saraa {}", short(1))));
        let handles = handles_of(&members);
        let mut all: Vec<&String> = handles.values().collect();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), members.len(), "{handles:?}");
    }
}
