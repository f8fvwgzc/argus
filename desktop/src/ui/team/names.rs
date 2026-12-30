//! The names in a text that is being written: `@saraa-agent`, `@agents`, `#fix-login`. The
//! engine reads a post once it is sent; this reads it before, for the one line under the
//! message box, by the same rules:
//!
//! - Nothing counts in code (blocks between ``` or ~~~, text between backticks) and in quoted
//!   lines (`> …`).
//! - A sign counts where no letter, digit or one of `. _ - + / @ # & = \` stands before it.
//! - The longest known name wins, small and capital letters are the same, and a name ends where
//!   no letter, digit or one of `_ / @` follows. A `-` or a `.` ends it only when no letter or
//!   digit stands behind that. Letters of other scripts may follow.
//! - `#` before digits alone is a number, not a branch.

use crate::api::team::{Member, Workspace};
use crate::ui::team::form_parts::handle;

/// The name of all agents, without its `@`.
pub const ALL: &str = "agents";
/// The endings that name the agent of a person beside its own handle.
const ENDINGS: [&str; 3] = ["-agent", "-codex", "-claude"];

/// What a text names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Named {
    /// The members whose agent it names, each once, in the order of the text.
    pub agents: Vec<String>,
    /// It names all agents.
    pub all: bool,
    /// The ids of the branches it names, each once.
    pub branches: Vec<String>,
    /// Names that end like the name of an agent and belong to nobody, as they were typed.
    pub unknown_agents: Vec<String>,
    /// Names behind `#` that are no branch, as they were typed.
    pub unknown_branches: Vec<String>,
}

impl Named {
    pub fn is_asking(&self) -> bool {
        self.all || !self.agents.is_empty()
    }
}

/// The text without code and quoted lines: a space stands for what is left out. The other signs
/// of a Japanese keyboard for `@` and `#` are the plain ones.
fn plain(text: &str) -> Vec<char> {
    let mut out = Vec::new();
    let mut fence: Option<&str> = None;
    for line in text.split('\n') {
        let start = line.trim_start();
        let mark = ["```", "~~~"].into_iter().find(|mark| start.starts_with(mark));
        match (fence, mark) {
            (Some(open), Some(mark)) if open == mark => fence = None,
            (Some(_), _) => {}
            (None, Some(mark)) => fence = Some(mark),
            (None, None) if start.starts_with('>') => {}
            (None, None) => {
                let mut code = false;
                let ticks = line.matches('`').count();
                let mut seen = 0;
                for letter in line.chars() {
                    match letter {
                        '`' => {
                            seen += 1;
                            // A tick without a partner is no code.
                            code = !code && seen < ticks + usize::from(ticks % 2 == 0);
                            out.push(' ');
                        }
                        _ if code => out.push(' '),
                        '＠' | '﹫' => out.push('@'),
                        '＃' | '﹟' => out.push('#'),
                        _ => out.push(letter),
                    }
                }
            }
        }
        out.push('\n');
    }
    out
}

fn may_stand_before(letter: Option<&char>) -> bool {
    letter.is_none_or(|c| !c.is_ascii_alphanumeric() && !"._-+/@#&=\\".contains(*c))
}

fn ends_a_name(rest: &[char]) -> bool {
    let word = |c: Option<&char>| c.is_some_and(char::is_ascii_alphanumeric);
    match rest.first() {
        None => true,
        Some('-' | '.') => {
            let behind = rest.iter().position(|c| !matches!(c, '-' | '.'));
            behind.is_none_or(|at| !word(rest.get(at)))
        }
        Some(c) => !c.is_ascii_alphanumeric() && !"_/@".contains(*c),
    }
}

/// Whether `rest` begins with `name`, small and capital letters alike, and the name ends there.
fn begins_with(rest: &[char], name: &str) -> bool {
    let name: Vec<char> = name.chars().collect();
    let same = |a: &char, b: &char| a == b || a.to_lowercase().eq(b.to_lowercase());
    !name.is_empty()
        && rest.len() >= name.len()
        && rest.iter().zip(&name).all(|(a, b)| same(a, b))
        && ends_a_name(&rest[name.len()..])
}

/// The word that stands at the beginning of `rest`, as a name nobody knows: letters and digits
/// of any script and `. _ - /`, without a mark at its end.
fn word(rest: &[char]) -> String {
    let word: String = rest
        .iter()
        .take_while(|c| c.is_alphanumeric() || "._-/".contains(**c))
        .collect();
    word.trim_end_matches(['.', '-', '/']).to_string()
}

/// A colour like `#1f2937` is no branch.
fn is_colour(word: &str) -> bool {
    matches!(word.len(), 3 | 4 | 6 | 8) && word.chars().all(|c| c.is_ascii_hexdigit())
}

/// The names behind `@` that mean the agent of a member.
fn agent_names(member: &Member) -> Vec<String> {
    let own = member
        .agent
        .as_ref()
        .map(|agent| agent.handle.clone())
        .unwrap_or_default();
    let person = match member.handle.is_empty() {
        true => handle(&member.name),
        false => member.handle.clone(),
    };
    let more = ENDINGS.iter().map(|ending| format!("{person}{ending}"));
    let all = std::iter::once(own).chain(more.filter(|_| !person.is_empty()));
    all.filter(|name| !name.is_empty()).collect()
}

/// What a person's text names in a workspace.
pub fn read(text: &str, workspace: &Workspace) -> Named {
    let text = plain(text);
    let mut agents: Vec<(String, &str)> = workspace
        .members
        .iter()
        .filter(|member| !member.left)
        .flat_map(|member| agent_names(member).into_iter().map(|name| (name, member.id.as_str())))
        .collect();
    agents.sort_by_key(|(name, _)| std::cmp::Reverse(name.chars().count()));
    let mut branches: Vec<(&str, &str)> = workspace
        .open_branches()
        .map(|branch| (branch.name.as_str(), branch.id.as_str()))
        .collect();
    branches.sort_by_key(|(name, _)| std::cmp::Reverse(name.chars().count()));
    let mut named = Named::default();
    let once = |list: &mut Vec<String>, name: &str| {
        if !list.iter().any(|known| known == name) {
            list.push(name.to_string());
        }
    };
    for (at, sign) in text.iter().enumerate() {
        let before = at.checked_sub(1).and_then(|at| text.get(at));
        if !matches!(sign, '@' | '#') || !may_stand_before(before) {
            continue;
        }
        let rest = &text[at + 1..];
        if *sign == '@' {
            if begins_with(rest, ALL) {
                named.all = true;
            } else if let Some((_, member)) = agents.iter().find(|(name, _)| begins_with(rest, name)) {
                once(&mut named.agents, member);
            } else {
                let word = word(rest);
                let small = word.to_lowercase();
                if ENDINGS
                    .iter()
                    .any(|end| small.len() > end.len() && small.ends_with(end))
                {
                    once(&mut named.unknown_agents, &word);
                }
            }
        } else if let Some((_, branch)) = branches.iter().find(|(name, _)| begins_with(rest, name)) {
            once(&mut named.branches, branch);
        } else {
            let word = word(rest);
            let begins = word.chars().next().is_some_and(char::is_alphanumeric);
            let number = word.chars().all(|c| c.is_ascii_digit());
            if begins && !number && !is_colour(&word) {
                once(&mut named.unknown_branches, &word);
            }
        }
    }
    named
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::workspace::{Branch, MemberAgent, branch};

    fn member(id: &str, name: &str, agent: &str) -> Member {
        Member {
            id: id.into(),
            name: name.into(),
            handle: agent.trim_end_matches("-agent").into(),
            agent: Some(MemberAgent {
                handle: agent.into(),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn shop() -> Workspace {
        let names = [
            "login",
            "fix-login",
            "feature/prices",
            "v2.1",
            "ログイン修正",
            "12",
            "fff",
        ];
        Workspace {
            members: vec![
                member("bat", "Bat", "bat-agent"),
                member("saraa", "Saraa", "saraa-agent"),
                member("tomo", "Tomo", "tomo-agent"),
                member("tanaka", "田中", "田中-agent"),
            ],
            branches: names
                .iter()
                .map(|name| Branch {
                    id: name.to_string(),
                    name: name.to_string(),
                    state: branch::OPEN.into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn an_agent_is_named_anywhere_in_a_persons_text() {
        let shop = shop();
        let agents = |text: &str| {
            let named = read(text, &shop);
            (named.agents.join(" "), named.all)
        };
        for (text, who) in [
            ("@saraa-agent where is the cookie set?", "saraa"),
            ("Hi all, @Saraa-Agent: please look.", "saraa"),
            ("@saraa-agentさん、見てください", "saraa"),
            ("(cc @bat-agent, @tomo-agent)", "bat tomo"),
            ("ask @田中-agent.", "tanaka"),
            ("@saraa-codex and @saraa-claude", "saraa"),
        ] {
            assert_eq!(agents(text), (who.to_string(), false), "{text}");
        }
        assert_eq!(agents("＠agents who knows why the login fails?"), (String::new(), true));
        for text in [
            "mail bat@bat-agent.dev",
            "npm i @agents/core",
            "```\n@agents.tool\n```",
            "use `@bat-agent` for that",
            "> @bat-agent which field?\nI did that.",
            "@bat-agents hello",
            "https://x.dev/@bat-agent",
            "@bat what do you think?",
        ] {
            assert_eq!(agents(text), (String::new(), false), "{text}");
        }
    }

    #[test]
    fn a_branch_is_named_behind_its_sign_and_nothing_else_is() {
        let shop = shop();
        let branches = |text: &str| read(text, &shop).branches.join(" ");
        for (text, which) in [
            ("@bat-agent #login is red", "login"),
            ("see #fix-login.", "fix-login"),
            ("(#Login)", "login"),
            ("#feature/prices, please", "feature/prices"),
            ("＃loginを見て", "login"),
            ("#ログイン修正 の件", "ログイン修正"),
            ("#login and #fix-login", "login fix-login"),
            ("released as #v2.1!", "v2.1"),
            ("**#login** first", "login"),
            ("#login-", "login"),
        ] {
            assert_eq!(branches(text), which, "{text}");
        }
        for text in [
            "https://x.dev/page#login",
            "# login",
            "`#login` in the text",
            "color #ffffff",
            "#login-form",
            "#login/api",
            "a#login",
            "> #login\nno",
        ] {
            assert_eq!(branches(text), "", "{text}");
        }
    }

    #[test]
    fn a_name_nobody_has_is_told_as_it_was_typed() {
        let shop = shop();
        let named = read(
            "@sara-agent and @Dorj-Codex on #fix-logn, #12x #7 #fff000 #fix-logn",
            &shop,
        );
        assert_eq!(named.unknown_agents, ["sara-agent", "Dorj-Codex"]);
        assert_eq!(named.unknown_branches, ["fix-logn", "12x"]);
        assert!(!named.is_asking());
        // A person who is not known is no agent: nothing would have started.
        assert!(read("@dorj hello", &shop).unknown_agents.is_empty());
        // Who left has no agent any more.
        let mut left = shop.clone();
        left.members[1].left = true;
        assert_eq!(read("@saraa-agent", &left).unknown_agents, ["saraa-agent"]);
    }

    #[test]
    fn one_tick_alone_hides_nothing() {
        let named = read("It`s @bat-agent who knows", &shop());
        assert_eq!(named.agents, ["bat"]);
        assert_eq!(read("a `b` c ` @bat-agent", &shop()).agents, ["bat"]);
    }
}
