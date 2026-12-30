//! The posts of a workspace as blocks of a conversation: who said it, what it answers, where the
//! names in it lead, and what was done. The rows come from [`words::rows`]; this adds what the
//! drawing of a post needs. Nothing here draws.

use std::rc::Rc;

use super::agent_words::{person, program};
use super::words::{self, Local, Row, files};
use crate::api::team::{self, Post, Workspace};
use crate::ui::chat::{Block, Go, Name, TeamPost, marked};
use crate::ui::widgets::Tone;

/// Characters of an answered post that its answer shows.
const QUOTE: usize = 90;

/// The rows of the channel as blocks. A day line is numbered by its day, a post by its number in
/// the channel: a row keeps its number for good, so the chat only adds.
pub fn blocks(posts: &[Post], workspace: &Workspace, now: i64, local: Local) -> Vec<Block> {
    let id = |seq: i64| seq.max(0) as u64;
    let of = |seq: i64| {
        let at = posts.binary_search_by_key(&seq, |post| post.seq).ok()?;
        posts.get(at)
    };
    let mut blocks = Vec::new();
    for row in words::rows(posts, now, local) {
        let (seq, who, when) = match row {
            Row::Day { day, label } => {
                blocks.push(Block::Note {
                    id: id(day),
                    text: label.into(),
                    tone: Tone::Dim,
                });
                continue;
            }
            Row::Fact { seq, text } => {
                blocks.push(Block::Run {
                    id: id(seq),
                    text: text.into(),
                });
                continue;
            }
            Row::Mine { seq, .. } => (seq, String::new(), String::new()),
            Row::Said { seq, who, when, .. } => (seq, who, when),
        };
        if let Some(post) = of(seq) {
            blocks.push(Block::Post {
                id: id(seq),
                post: Rc::new(drawn(post, who, when, posts, workspace)),
            });
        }
    }
    blocks
}

/// A post as it is drawn. `who`: the line over it, empty where the row before is by the same.
fn drawn(post: &Post, who: String, when: String, posts: &[Post], workspace: &Workspace) -> TeamPost {
    let agent = post.author.kind == team::author::AGENT;
    let words = without_work_line(post, workspace);
    let names = names(post, workspace);
    let markdown = agent || !names.is_empty();
    TeamPost {
        by: match (agent, who.is_empty()) {
            (true, false) => program(post.author.agent.as_deref().unwrap_or_default())
                .to_string()
                .into(),
            _ => "".into(),
        },
        who: who.into(),
        agent,
        when: when.into(),
        mine: words::is_mine(post),
        answers: answers(post, posts),
        text: match markdown {
            true => marked(words, &names, agent).into(),
            false => words.to_string().into(),
        },
        markdown,
        foot: foot(post, workspace),
    }
}

/// The text of a post without the line Argus wrote at the end of an answer ("Branch fix-login ·
/// 3 files"): the same stands under the words, with the ways to it ([`foot`]). Only that line, as
/// Argus writes it, and never the only one.
fn without_work_line<'a>(post: &'a Post, workspace: &Workspace) -> &'a str {
    let text = post.text.as_str();
    let branch = post.refs.lane.as_deref().filter(|_| !post.refs.work.is_empty());
    let Some(branch) = branch.and_then(|id| workspace.branch(id)) else {
        return text;
    };
    let Some((words, last)) = text.trim_end().rsplit_once('\n') else {
        return text;
    };
    let of_argus = last
        .strip_prefix("Branch ")
        .and_then(|rest| rest.strip_prefix(branch.name.as_str()))
        .is_some_and(|rest| rest.starts_with(" · "));
    match of_argus && !words.trim().is_empty() {
        true => words.trim_end(),
        false => text,
    }
}

/// The names the engine found in a text, with where they lead. A branch the workspace does not
/// have any more leads nowhere.
fn names(post: &Post, workspace: &Workspace) -> Vec<Name> {
    let place = |at: i64, len: i64| Some((usize::try_from(at).ok()?, usize::try_from(len).ok()?));
    let people = post.mentions.iter().filter_map(|name| {
        let (at, len) = place(name.at, name.len)?;
        Some((at, len, Go::People))
    });
    let branches = post.branches.iter().filter_map(|name| {
        let (at, len) = place(name.at, name.len)?;
        workspace.branch(&name.id)?;
        Some((at, len, Go::Branch(name.id.clone())))
    });
    people.chain(branches).collect()
}

/// The beginning of a text in one line, without the names it is addressed to.
fn beginning(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut rest = line.as_str();
    while let Some((_, behind)) = rest.split_once(' ').filter(|(first, _)| first.starts_with('@')) {
        rest = behind;
    }
    match rest.char_indices().nth(QUOTE) {
        Some((at, _)) => format!("{}…", rest[..at].trim_end()),
        None => rest.to_string(),
    }
}

/// "answers Bat: where is the login checked?", and the number of that post. Nothing while the
/// post is not held: what it said is not known here then.
fn answers(post: &Post, posts: &[Post]) -> Option<(gpui::SharedString, Option<u64>)> {
    let held: Vec<&Post> = post
        .refs
        .re
        .iter()
        .filter_map(|id| posts.iter().rev().find(|other| other.id == *id))
        .collect();
    let first = held.first()?;
    let author = &first.author;
    let who = match (author.kind == team::author::AGENT, author.me) {
        (false, true) => "you".to_string(),
        (true, true) => "your agent".to_string(),
        (false, false) => person(&author.name).to_string(),
        (true, false) => format!("{}'s agent", person(&author.name)),
    };
    let more = match held.len() {
        1 => String::new(),
        n => format!(" · and {} more", n - 1),
    };
    let line = format!("answers {who}: {}{more}", beginning(&first.text));
    Some((line.into(), Some(first.seq.max(0) as u64)))
}

/// What was done, under the words: the branch, the files it changed, and the pull requests it
/// opened.
fn foot(post: &Post, workspace: &Workspace) -> Vec<(gpui::SharedString, Option<Go>)> {
    let mut foot: Vec<(gpui::SharedString, Option<Go>)> = Vec::new();
    let refs = &post.refs;
    let changed: i64 = refs.work.iter().map(|work| work.files.max(0)).sum();
    let branch = refs.lane.as_deref().and_then(|id| workspace.branch(id));
    if changed > 0 {
        let repos: Vec<String> = refs
            .work
            .iter()
            .filter(|work| work.files > 0)
            .map(|work| work.repo.clone())
            .collect();
        let place = workspace.repo_names(&repos).join(", ");
        foot.extend(branch.map(|branch| {
            let name = format!("#{}", branch.name);
            (name.into(), Some(Go::Branch(branch.id.clone())))
        }));
        foot.push((format!("{} in {place}", files(changed)).into(), None));
        foot.extend(branch.map(|branch| {
            let go = Go::Changes {
                branch: branch.id.clone(),
                member: post.author.member.clone(),
                agent: post.author.kind == team::author::AGENT,
            };
            ("Show changes".into(), Some(go))
        }));
    }
    foot.extend(refs.pull.iter().map(|pull| {
        let known = branch
            .and_then(|branch| branch.repo(&pull.repo))
            .and_then(|repo| repo.pull.as_ref())
            .filter(|known| known.number == pull.number)
            .and_then(|known| known.url.clone())
            .filter(|url| url.starts_with("https://"));
        let text = format!("Pull request #{} in {}", pull.number, workspace.repo_name(&pull.repo));
        (text.into(), known.map(Go::Web))
    }));
    foot
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::team::{Author, Refs};
    use crate::api::workspace::{Branch, BranchMention, BranchRepo, Mention, Pull, PullRef, Repo, WorkRef, branch};

    fn shop() -> Workspace {
        Workspace {
            repos: ["web", "api"]
                .map(|name| Repo {
                    id: format!("r_{name}"),
                    name: name.into(),
                    ..Default::default()
                })
                .into(),
            branches: vec![Branch {
                id: "b_1".into(),
                name: "fix-login".into(),
                state: branch::OPEN.into(),
                repos: vec![BranchRepo {
                    repo: "r_web".into(),
                    pull: Some(Pull {
                        number: 12,
                        url: Some("https://github.com/x/web/pull/12".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn post(seq: i64, by: (&str, &str, bool), text: &str) -> Post {
        Post {
            seq,
            id: format!("p_{seq}"),
            at: "2026-12-30T14:02:00Z".into(),
            kind: "note".into(),
            text: text.into(),
            author: Author {
                member: by.0.to_lowercase(),
                name: by.0.into(),
                kind: by.1.into(),
                agent: (by.1 == "agent").then(|| "claude".into()),
                me: by.2,
            },
            ..Default::default()
        }
    }

    fn posts(posts: &[Post]) -> Vec<TeamPost> {
        blocks(posts, &shop(), 0, &|_| None)
            .into_iter()
            .filter_map(|block| match block {
                Block::Post { post, .. } => Some((*post).clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn an_answer_of_an_agent_says_whom_it_answers_and_what_it_did() {
        let asked = Post {
            mentions: vec![Mention {
                at: 0,
                len: 12,
                agent: true,
                ..Default::default()
            }],
            branches: vec![BranchMention {
                at: 41,
                len: 10,
                id: "b_1".into(),
            }],
            ..post(
                1,
                ("Bat", "person", true),
                "@saraa-agent where is the login checked? #fix-login",
            )
        };
        let answer = Post {
            refs: Refs {
                re: vec!["p_1".into()],
                lane: Some("b_1".into()),
                work: vec![WorkRef {
                    repo: "r_web".into(),
                    files: 3,
                    ..Default::default()
                }],
                pull: vec![PullRef {
                    repo: "r_web".into(),
                    number: 12,
                }],
                ..Default::default()
            },
            ..post(
                2,
                ("Saraa", "agent", false),
                "In `api src/auth.ts:42` the cookie is **set**.\n\nBranch fix-login · 3 files · pull request 12",
            )
        };
        let shown = posts(&[asked, answer]);
        assert!(shown[0].mine && shown[0].who.is_empty());
        assert_eq!(
            shown[0].text.as_ref(),
            "[\\@saraa\\-agent](argus:people) where is the login checked\\? [\\#fix\\-login](argus:branch/b_1)"
        );
        let answer = &shown[1];
        assert_eq!(
            (answer.who.as_ref(), answer.by.as_ref()),
            ("Saraa's agent", "Claude Code")
        );
        let (line, number) = answer.answers.clone().unwrap();
        assert_eq!(line.as_ref(), "answers you: where is the login checked? #fix-login");
        assert_eq!(number, Some(1));
        // Its Markdown is drawn as Markdown.
        assert!(answer.markdown && answer.text.contains("**set**"));
        // The line Argus wrote under it is drawn once, with the ways to it.
        assert!(answer.text.ends_with("**set**."), "{}", answer.text);
        let foot: Vec<&str> = answer.foot.iter().map(|(text, _)| text.as_ref()).collect();
        assert_eq!(
            foot,
            [
                "#fix-login",
                "3 files in web",
                "Show changes",
                "Pull request #12 in web"
            ]
        );
        assert_eq!(answer.foot[0].1, Some(Go::Branch("b_1".into())));
        assert_eq!(
            answer.foot[2].1,
            Some(Go::Changes {
                branch: "b_1".into(),
                member: "saraa".into(),
                agent: true
            })
        );
        assert_eq!(
            answer.foot[3].1,
            Some(Go::Web("https://github.com/x/web/pull/12".into()))
        );
    }

    #[test]
    fn only_the_line_of_argus_is_left_out_of_an_answer() {
        let said = |text: &str, work: bool| {
            let mut answer = post(1, ("Saraa", "agent", false), text);
            answer.refs.lane = Some("b_1".into());
            if work {
                answer.refs.work = vec![WorkRef::default()];
            }
            without_work_line(&answer, &shop()).to_string()
        };
        assert_eq!(said("Done.\n\nBranch fix-login · 3 files\n", true), "Done.");
        for whole in [
            // Another branch, words that only begin like it, and an answer of nothing else.
            "Done.\n\nBranch prices · 3 files",
            "Done.\n\nBranch fix-login is ready",
            "Branch fix-login · 3 files",
            "Branch fix-login · 3 files\nand more",
        ] {
            assert_eq!(said(whole, true), whole);
        }
        let talk = "Done.\n\nBranch fix-login · 3 files";
        assert_eq!(said(talk, false), talk, "nothing was sent, so nothing stands under it");
    }

    #[test]
    fn words_of_a_teammate_are_shown_as_they_were_written() {
        let shown = posts(&[
            post(1, ("Bat", "person", false), "a *b* [x](https://x.dev)"),
            Post {
                branches: vec![BranchMention {
                    at: 4,
                    len: 5,
                    id: "b_gone".into(),
                }],
                ..post(2, ("Bat", "person", false), "see #gone")
            },
        ]);
        assert_eq!(shown[0].text.as_ref(), "a *b* [x](https://x.dev)");
        assert!(!shown[0].markdown, "no address in it becomes a link");
        assert_eq!(shown[0].who.as_ref(), "Bat");
        // The branch is not there any more: its name is only a word.
        assert_eq!((shown[1].text.as_ref(), shown[1].markdown), ("see #gone", false));
        // The same speaker right after: no second line with the name.
        assert!(shown[1].who.is_empty());
    }

    #[test]
    fn what_is_answered_is_said_only_while_it_is_known() {
        let answer = |re: &[&str]| Post {
            refs: Refs {
                re: re.iter().map(|id| id.to_string()).collect(),
                ..Default::default()
            },
            ..post(9, ("Saraa", "agent", false), "Yes.")
        };
        let asked = [
            post(
                1,
                ("Bat", "person", false),
                &format!("@saraa-agent @tomo-agent {}", "word ".repeat(40)),
            ),
            post(2, ("Tomo", "agent", false), "And the price?"),
        ];
        let line = |re: &[&str]| {
            let all: Vec<Post> = asked.iter().cloned().chain([answer(re)]).collect();
            posts(&all).pop().unwrap().answers.map(|(line, _)| line.to_string())
        };
        assert_eq!(line(&["p_7"]), None);
        assert_eq!(line(&["p_2"]).unwrap(), "answers Tomo's agent: And the price?");
        let long = line(&["p_1", "p_2"]).unwrap();
        assert!(
            long.starts_with("answers Bat: word word") && long.ends_with("word… · and 1 more"),
            "{long}"
        );
    }
}
