//! The items of a conversation Argus keeps itself, of a review, an issue or a chat, as the rows of a
//! [`super::chat::ChatView`]: the tools between two messages fold into one card, and a run is one
//! quiet line. The items come in parts: after the last one that is here, with those before it that
//! changed since, like a step that is done now.

use std::collections::HashSet;

use gpui::SharedString;

use super::chat::{Block, REFUSED, STOPPED, Step, StepKind, one_line};
use super::projects::style;
use super::reviewer::not_found;
use super::transcript::sentence;
use super::widgets::{Tone, pct, readable_error};
use crate::api::reviewer::ReviewItem;

/// Puts the news into the items by `seq`.
pub fn merge(items: &mut Vec<ReviewItem>, news: Vec<ReviewItem>) {
    for item in news {
        match items.binary_search_by_key(&item.seq, |i| i.seq) {
            Ok(at) => items[at] = item,
            Err(at) => items.insert(at, item),
        }
    }
}

/// Ends the steps that still run. A daemon that was killed never wrote them down, so the next one has
/// no news of them.
pub fn end(items: &mut [ReviewItem]) {
    for item in items.iter_mut().filter(|i| i.running) {
        (item.running, item.ok) = (false, Some(false));
    }
}

/// The rows of the chat. `version` gives the version of the row of a finding, or `None` when the
/// review does not have it (yet), and of a verdict.
pub fn blocks<'a>(
    items: impl IntoIterator<Item = &'a ReviewItem>,
    version: impl Fn(&ReviewItem) -> Option<u64>,
) -> Vec<Block> {
    let mut out = Vec::new();
    let mut burst: Vec<&ReviewItem> = Vec::new();
    // The turn has a message already, so another one went into it while it ran.
    let mut asked = false;
    for item in items {
        let id = item.seq.max(0) as u64;
        let text = || SharedString::from(item.text.clone());
        let rows = match item.kind.as_str() {
            "reasoning" | "tool" => {
                burst.push(item);
                continue;
            }
            "user" => {
                let pictures = item
                    .images
                    .iter()
                    .map(|path| SharedString::from(path.clone()))
                    .collect();
                let pictures = (!item.images.is_empty()).then_some(Block::Pictures { id, files: pictures });
                let words = (!item.text.is_empty()).then(|| Block::User { id, text: text() });
                let unread = (item.running && asked).then(|| Block::Note {
                    id,
                    text: "Codex reads this after the step it is at.".into(),
                    tone: Tone::Dim,
                });
                asked = true;
                pictures.into_iter().chain(words).chain(unread).collect()
            }
            "note" => vec![Block::Note {
                id,
                text: text(),
                tone: Tone::Dim,
            }],
            "run" => {
                asked = false;
                vec![run(item)]
            }
            // What the team said since the turn before: one folded line. A teammate wrote it,
            // so it is never drawn as the words of the agent.
            "team" if item.text.trim().is_empty() => Vec::new(),
            "team" => vec![Block::Team {
                id,
                count: item.count.max(0) as usize,
                text: text(),
            }],
            "finding" => match version(item) {
                Some(version) => vec![Block::Custom { id, version }],
                None => continue,
            },
            "verdict" => {
                let version = version(item).unwrap_or_default();
                vec![Block::Custom { id, version }, Block::Text { id, text: text() }]
            }
            "error" => vec![Block::Note {
                id,
                text: readable_error(&item.text).into(),
                tone: Tone::Bad,
            }],
            _ => {
                let missing = not_found(item.claims.as_ref()).map(|text| Block::Run { id, text: text.into() });
                std::iter::once(Block::Text { id, text: text() })
                    .chain(missing)
                    .collect()
            }
        };
        flush(&mut burst, &mut out);
        out.extend(rows);
    }
    flush(&mut burst, &mut out);
    out
}

fn flush(burst: &mut Vec<&ReviewItem>, out: &mut Vec<Block>) {
    let Some(first) = burst.first() else { return };
    out.push(Block::Steps {
        id: first.seq.max(0) as u64,
        summary: summary(burst).into(),
        steps: burst.iter().map(|i| step(i)).collect(),
    });
    burst.clear();
}

/// "Codex · GPT-6-Luna · high · 31 s · 12K tokens · 45% thinking · The default".
fn run(item: &ReviewItem) -> Block {
    let tokens = item.tokens.input + item.tokens.output;
    let thought = item.tokens.reasoning;
    let facts = [
        item.provider.clone(),
        item.label.clone(),
        item.ms.filter(|ms| *ms > 0).map(style::duration).unwrap_or_default(),
        match tokens {
            0 => String::new(),
            n => format!("{} tokens", style::compact(n)),
        },
        match thought {
            ..=0 => String::new(),
            _ => format!("{} thinking", pct(thought, item.tokens.output)),
        },
        match item.ok {
            Some(false) if item.text == STOPPED => STOPPED.into(),
            Some(false) => "did not finish".into(),
            _ => String::new(),
        },
        item.why.clone(),
    ];
    let facts: Vec<String> = facts.into_iter().filter(|f| !f.is_empty()).collect();
    Block::Run {
        id: item.seq.max(0) as u64,
        text: facts.join(" · ").into(),
    }
}

/// What a tool is for, in the words of the summary line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Work {
    /// What is under review.
    Change,
    Read,
    Search,
    Trace,
    History,
    GitHub,
    Memory,
    Command,
    Edit,
    Web,
    Picture,
    /// Codex has others work for it, each in a conversation of its own.
    Agent,
    /// One of Claude's own that has no common name, or one of another MCP server.
    Other,
    /// Writing down a finding or the verdict; only shown when the runtime refused it.
    Report,
    Think,
}

/// The tools of the Reviewer, and the steps of the CLIs under the same names (`argus-board`); any
/// other is one of the code graph.
fn work(item: &ReviewItem) -> Work {
    match item.tool.as_deref().unwrap_or_default() {
        "" => Work::Think,
        "list_changes" | "read_diff" => Work::Change,
        "read_file" => Work::Read,
        "search_code" => Work::Search,
        "history" => Work::History,
        "pr_info" | "ci_checks" | "deployments" => Work::GitHub,
        "past_reviews" | "recall_memory" | "retain_memory" => Work::Memory,
        "report_finding" | "update_finding" | "finish_review" => Work::Report,
        "shell" => Work::Command,
        "edit" => Work::Edit,
        "web_search" => Work::Web,
        "view_image" => Work::Picture,
        "generate_image" => Work::Other,
        "spawn_agent" | "send_input" | "send_message" | "followup_task" | "wait" | "list_agents"
        | "interrupt_agent" | "resume_agent" | "close_agent" => Work::Agent,
        // "Task" of Claude, and "github search_issues", where the server stands before the name.
        tool if tool.contains(|c: char| !c.is_ascii_lowercase() && c != '_') => Work::Other,
        _ => Work::Trace,
    }
}

fn step(item: &ReviewItem) -> Step {
    use Work::{Command, Edit, Picture, Read, Search, Web};
    let work = work(item);
    let kind = match work {
        Work::Change | Work::Read | Work::Picture => StepKind::Read,
        Work::Search => StepKind::Search,
        Work::Command => StepKind::Command,
        Work::Edit => StepKind::Edit,
        Work::Web => StepKind::Web,
        Work::Memory => StepKind::Memory,
        Work::Report | Work::Think => StepKind::Thought,
        Work::Trace | Work::History | Work::GitHub | Work::Agent | Work::Other => StepKind::Tool,
    };
    let args = item.args.as_deref().filter(|a| !a.is_empty());
    let title = match (item.tool.as_deref().filter(|t| !t.is_empty()), args) {
        _ if !item.files.is_empty() => file_names(item),
        // The icon says the rest, and a command stays as it was typed.
        (Some(_), Some(args)) if matches!(work, Read | Search | Command | Edit | Web | Picture) => args.into(),
        (Some(tool), args) if work == Work::Other => args.map_or(tool.into(), |args| format!("{tool} {args}")),
        (Some("wait"), None) => "Wait for an agent".into(),
        (Some(tool), args) => {
            let tool = tool.replace('_', " ");
            sentence(&args.map_or(tool.clone(), |args| format!("{tool} {args}")))
        }
        (None, _) => {
            let first = item.text.lines().next().unwrap_or("Thought");
            sentence(first.trim_matches('*'))
        }
    };
    let output = item.output.clone().filter(|o| !o.is_empty());
    let thought = item.tool.is_none().then(|| under_title(&item.text)).flatten();
    let lines = item.files.iter().map(|f| (f.added, f.removed));
    let (added, removed) = lines.fold((0, 0), |sum, file| (sum.0 + file.0, sum.1 + file.1));
    let ended = match item.text == STOPPED {
        true => Some(STOPPED),
        false => is_refused(item).then_some(REFUSED),
    };
    let took = item.ms.filter(|ms| *ms > 0).map(style::duration);
    let note = match ended {
        Some(ended) => ended.to_string(),
        None if added + removed > 0 => format!("+{added} −{removed}"),
        None => took.unwrap_or_default(),
    };
    Step {
        id: item.seq.max(0) as u64,
        kind,
        title: title.into(),
        note: note.into(),
        detail: output.or(thought).map(SharedString::from),
        failed: item.ok == Some(false) && ended.is_none(),
        running_since: item.running.then_some(item.at),
    }
}

/// What a thought says under its title: the row has that already. One without a title is whole.
fn under_title(thought: &str) -> Option<String> {
    let (first, rest) = thought.split_once('\n')?;
    let has_title = first.starts_with("**") && first.trim_end().ends_with("**");
    let shown = if has_title { rest.trim() } else { thought };
    (!shown.is_empty()).then(|| shown.to_string())
}

/// The user said no to this step, or nothing: the daemon's words for it.
fn is_refused(item: &ReviewItem) -> bool {
    let said = item.output.as_deref();
    matches!(said, Some("Not done: it was refused." | "Not done: nobody said yes."))
}

/// "src/a.rs, src/b.rs and 3 more files".
fn file_names(item: &ReviewItem) -> String {
    let names: Vec<&str> = item.files.iter().map(|f| f.path.as_str()).collect();
    match names.len() {
        0..=3 => names.join(", "),
        n => format!("{}, {} and {} more files", names[0], names[1], n - 2),
    }
}

/// "Read 6 files, ran 2 commands, checked GitHub".
fn summary(burst: &[&ReviewItem]) -> String {
    /// The words for one and for several, in the order they are said.
    const WORDS: [(Work, &str, &str); 14] = [
        (Work::Change, "read the change", "read # parts of the change"),
        (Work::Read, "read a file", "read # files"),
        (Work::Search, "searched the code", "searched the code # times"),
        (Work::Trace, "traced the code graph", "traced the code graph # times"),
        (Work::History, "looked at the history", "looked at the history"),
        (Work::GitHub, "checked GitHub", "checked GitHub"),
        (Work::Command, "ran a command", "ran # commands"),
        (Work::Edit, "edited a file", "edited files # times"),
        (Work::Web, "searched the web", "searched the web # times"),
        (Work::Picture, "looked at a picture", "looked at # pictures"),
        (Work::Agent, "worked with an agent", "worked with agents"),
        (Work::Other, "used another tool", "used # other tools"),
        (Work::Memory, "used its memory", "used its memory"),
        (Work::Report, "checked its findings", "checked its findings"),
    ];
    let done = || burst.iter().filter(|i| !is_refused(i));
    let count = |wanted: Work| done().filter(|i| work(i) == wanted).count();
    // A file that was edited twice is one file.
    let files = done().flat_map(|i| &i.files).map(|f| f.path.as_str());
    let files = files.collect::<HashSet<_>>().len();
    let parts: Vec<String> = WORDS
        .into_iter()
        .filter_map(|(work, one, many)| match count(work) {
            _ if work == Work::Edit && files > 1 => Some(format!("edited {files} files")),
            _ if work == Work::Edit && files == 1 => Some(one.to_string()),
            0 => None,
            1 => Some(one.to_string()),
            n => Some(many.replace('#', &n.to_string())),
        })
        .collect();
    if parts.is_empty() {
        let refused = burst.iter().rfind(|i| is_refused(i));
        return refused.map_or("Thought".into(), |item| one_line(&step(item).title));
    }
    sentence(&parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::reviewer::{ChangedFile, Claims, NotFound, ReviewTokens};

    fn item(seq: i64, kind: &str, text: &str) -> ReviewItem {
        ReviewItem {
            seq,
            kind: kind.into(),
            text: text.into(),
            ..Default::default()
        }
    }

    fn tool(seq: i64, name: &str, args: &str, running: bool) -> ReviewItem {
        ReviewItem {
            tool: Some(name.into()),
            args: Some(args.into()),
            running,
            ..item(seq, "tool", "")
        }
    }

    #[test]
    fn steps_fold_and_findings_stand_alone() {
        let items = [
            item(1, "user", "Review #12"),
            tool(2, "read_diff", "src/a.rs", false),
            tool(3, "trace_callers", "save", false),
            item(4, "finding", "f1"),
            item(5, "finding", "unknown"),
            ReviewItem {
                args: Some("request_changes".into()),
                ..item(6, "verdict", "It loses data.")
            },
        ];
        let blocks = blocks(&items, |item| match item.text.as_str() {
            "f1" => Some(7),
            "It loses data." => Some(9),
            _ => None,
        });
        assert!(matches!(&blocks[0], Block::User { id: 1, .. }));
        let Block::Steps { summary, steps, .. } = &blocks[1] else {
            panic!("{:?}", blocks[1]);
        };
        assert_eq!(summary.as_ref(), "Read the change, traced the code graph");
        assert_eq!(steps[0].title.as_ref(), "Read diff src/a.rs");
        assert_eq!(blocks[2], Block::Custom { id: 4, version: 7 });
        assert_eq!(blocks[3], Block::Custom { id: 6, version: 9 });
        assert!(matches!(&blocks[4], Block::Text { id: 6, .. }));
        assert_eq!(blocks.len(), 5);
    }

    #[test]
    fn an_edit_names_its_files_and_how_much_changed() {
        let edit = |seq, paths: &[&str]| ReviewItem {
            files: paths
                .iter()
                .map(|path| ChangedFile {
                    path: path.to_string(),
                    added: 3,
                    removed: 1,
                    ..Default::default()
                })
                .collect(),
            ms: Some(20),
            ..tool(seq, "edit", "4 files", false)
        };
        let items = [
            edit(1, &["a.rs"]),
            edit(2, &["a.rs", "b.rs"]),
            edit(3, &["a.rs", "b.rs", "c.rs", "d.rs"]),
        ];
        let steps = |items: &[ReviewItem]| match &blocks(items, |_| None)[..] {
            [Block::Steps { summary, steps, .. }] => (summary.to_string(), steps.clone()),
            other => panic!("{other:?}"),
        };
        let (summary, shown) = steps(&items);
        assert_eq!(summary, "Edited 4 files", "each one counts once");
        let shown: Vec<_> = shown.iter().map(|s| (s.title.as_ref(), s.note.as_ref())).collect();
        assert_eq!(
            shown,
            [
                ("a.rs", "+3 −1"),
                ("a.rs, b.rs", "+6 −2"),
                ("a.rs, b.rs and 2 more files", "+12 −4")
            ]
        );
        assert_eq!(steps(&items[..1]).0, "Edited a file");
    }

    #[test]
    fn pictures_stand_over_the_words_they_came_with() {
        let with = |text: &str| ReviewItem {
            images: vec!["/a.png".into(), "/b.png".into()],
            ..item(1, "user", text)
        };
        let pictures = Block::Pictures {
            id: 1,
            files: vec!["/a.png".into(), "/b.png".into()],
        };
        let shown = blocks(&[with("Why?")], |_| None);
        assert_eq!(shown[0], pictures);
        assert!(matches!(&shown[1], Block::User { id: 1, .. }));
        assert_eq!(blocks(&[with("")], |_| None), [pictures], "no empty bubble");
    }

    #[test]
    fn a_message_into_a_running_turn_says_that_it_is_not_read_yet() {
        let sent = |seq| ReviewItem {
            running: true,
            ..item(seq, "user", "Use the other name.")
        };
        let notes = |items: &[ReviewItem]| {
            let shown = blocks(items, |_| None);
            shown.iter().filter(|b| matches!(b, Block::Note { .. })).count()
        };
        let step = tool(2, "shell", "npm test", true);
        assert_eq!(notes(&[item(1, "user", "Rename it."), step.clone(), sent(3)]), 1);
        assert_eq!(
            notes(&[item(1, "user", "Rename it."), step, item(3, "user", "Go on.")]),
            0
        );
        // The first one of a turn is read at once.
        assert_eq!(notes(&[sent(1)]), 0);
        assert_eq!(notes(&[item(1, "user", "Rename it."), item(2, "run", ""), sent(3)]), 0);
    }

    #[test]
    fn what_the_team_said_is_one_folded_row() {
        let team = |seq, text: &str, count| ReviewItem {
            count,
            ..item(seq, "team", text)
        };
        let lines = "Bat: The totals are on the shared branch.\nBat shared fix/price-rounding";
        let items = [
            item(1, "user", "Go on"),
            team(2, lines, 2),
            item(3, "run", "work"),
            tool(4, "shell", "npm test", false),
            item(5, "assistant", "Done."),
        ];
        let shown = blocks(&items, |_| None);
        assert!(matches!(&shown[0], Block::User { id: 1, .. }));
        assert_eq!(
            shown[1],
            Block::Team {
                id: 2,
                count: 2,
                text: lines.into()
            }
        );
        assert!(matches!(&shown[2], Block::Run { id: 3, .. }));
        assert!(matches!(&shown[3], Block::Steps { id: 4, .. }));
        assert!(matches!(&shown[4], Block::Text { id: 5, .. }));
        // It does not end a burst of steps wrongly, and it is never the agent's words.
        assert!(!shown.iter().any(|b| matches!(b, Block::Text { id: 2, .. })));
        // Without a count, with a count that makes no sense, and without words.
        let odd = blocks(
            &[team(1, "Saraa joined", 0), team(2, "Tomo left", -4), team(3, " \n", 3)],
            |_| None,
        );
        assert_eq!(odd.len(), 2, "a row without words is not drawn");
        assert!(matches!(&odd[0], Block::Team { id: 1, count: 0, .. }));
        assert!(matches!(&odd[1], Block::Team { id: 2, count: 0, .. }));
    }

    #[test]
    fn a_kind_of_a_later_engine_never_breaks_the_page() {
        let later = ReviewItem {
            count: 7,
            tool: Some("later_tool".into()),
            ..item(2, "handover", "Bat takes this issue.")
        };
        let items = [
            item(1, "user", "Go on"),
            later,
            item(3, "", ""),
            item(-4, "later", "x"),
            item(5, "assistant", "Done."),
        ];
        let shown = blocks(&items, |_| None);
        assert_eq!(shown.len(), items.len(), "each is a row: {shown:?}");
        assert!(matches!(&shown[0], Block::User { id: 1, .. }));
        assert!(matches!(&shown[4], Block::Text { id: 5, .. }));
    }

    #[test]
    fn a_tool_of_another_server_is_not_the_code_graph() {
        let items = [
            tool(1, "github search_issues", "flaky", false),
            tool(2, "view_image", "/a.png", false),
            item(3, "note", "Codex summarized the conversation so far."),
        ];
        let shown = blocks(&items, |_| None);
        let Block::Steps { summary, steps, .. } = &shown[0] else {
            panic!("{shown:?}");
        };
        assert_eq!(summary.as_ref(), "Looked at a picture, used another tool");
        assert_eq!(
            steps[0].title.as_ref(),
            "github search_issues flaky",
            "its name as it is"
        );
        assert_eq!(steps[1].title.as_ref(), "/a.png");
        assert!(matches!(&shown[1], Block::Note { tone: Tone::Dim, .. }));

        let agent = [tool(1, "spawn_agent", "helper", false), tool(2, "wait", "", false)];
        let shown = blocks(&agent, |_| None);
        let Block::Steps { summary, steps, .. } = &shown[0] else {
            panic!("{shown:?}");
        };
        assert_eq!(summary.as_ref(), "Worked with agents");
        assert_eq!(steps[0].title.as_ref(), "Spawn agent helper");
        assert_eq!(steps[1].title.as_ref(), "Wait for an agent");
    }

    #[test]
    fn a_name_that_is_missing_stands_under_the_answer() {
        let claims = |missing: &[&str]| {
            let not_found = missing.iter().map(|name| NotFound {
                text: name.to_string(),
                ..Default::default()
            });
            Some(Claims {
                checked: 2,
                not_found: not_found.collect(),
                ..Default::default()
            })
        };
        let answer = |seq, claims| ReviewItem {
            claims,
            ..item(seq, "assistant", "See `save`.")
        };
        let items = [
            answer(1, None),
            answer(2, claims(&[])),
            answer(3, claims(&["Cart::save"])),
        ];
        let rows = blocks(&items, |_| None);
        assert_eq!(rows.len(), 4, "{rows:?}");
        let text = "Not found in this version: Cart::save".into();
        assert_eq!(rows[3], Block::Run { id: 3, text });
    }

    #[test]
    fn the_steps_of_the_clis_read_like_those_of_the_reviewer() {
        let items = [
            tool(1, "shell", "cargo test", false),
            tool(2, "shell", "git diff", false),
            tool(3, "edit", "src/a.rs", false),
            tool(4, "find_dependencies", "save", false),
            tool(5, "TodoWrite", "", false),
        ];
        let blocks = blocks(&items, |_| None);
        let [Block::Steps { summary, steps, .. }] = blocks.as_slice() else {
            panic!("{blocks:?}");
        };
        assert_eq!(
            summary.as_ref(),
            "Traced the code graph, ran 2 commands, edited a file, used another tool"
        );
        let titles: Vec<&str> = steps.iter().map(|s| s.title.as_ref()).collect();
        assert_eq!(
            titles,
            [
                "cargo test",
                "git diff",
                "src/a.rs",
                "Find dependencies save",
                "TodoWrite"
            ]
        );
        assert_eq!(steps[0].kind, StepKind::Command);
    }

    #[test]
    fn a_run_is_one_line() {
        let done = ReviewItem {
            provider: "Codex".into(),
            label: "GPT-6-Luna · high".into(),
            why: "The default".into(),
            ms: Some(31_000),
            tokens: ReviewTokens {
                input: 11_000,
                output: 1_000,
                ..Default::default()
            },
            ok: Some(true),
            ..item(7, "run", "plan")
        };
        let line = |item: &ReviewItem| match run(item) {
            Block::Run { text, .. } => text.to_string(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            line(&done),
            "Codex · GPT-6-Luna · high · 31 s · 12K tokens · The default"
        );
        let thought = ReviewItem {
            tokens: ReviewTokens {
                reasoning: 450,
                ..done.tokens.clone()
            },
            why: String::new(),
            ..done.clone()
        };
        assert!(line(&thought).ends_with("12K tokens · 45% thinking"));
        let running = ReviewItem {
            ms: None,
            ok: None,
            tokens: ReviewTokens::default(),
            running: true,
            ..done.clone()
        };
        assert_eq!(line(&running), "Codex · GPT-6-Luna · high · The default");
        let failed = ReviewItem {
            ok: Some(false),
            why: String::new(),
            ..done
        };
        assert!(line(&failed).ends_with("did not finish"));
        let stopped = ReviewItem {
            text: "stopped".into(),
            ..failed
        };
        assert!(line(&stopped).ends_with("12K tokens · stopped"));
    }

    #[test]
    fn a_thought_says_its_title_once() {
        let of = |text: &str| {
            let step = step(&item(1, "reasoning", text));
            (step.title.to_string(), step.detail.map(|d| d.to_string()))
        };
        let more = "The test fails.\n\n**Planning it**\n\nOne place.";
        assert_eq!(
            of(&format!("**Looking at it**\n\n{more}")),
            ("Looking at it".into(), Some(more.into()))
        );
        assert_eq!(of("**Looking at it**"), ("Looking at it".into(), None));
        assert_eq!(of("**Looking at it**\n\n"), ("Looking at it".into(), None));
        // The row cuts a first line that is no title: it stays in the text.
        let long = "I read **both** files\nand then the test.";
        assert_eq!(of(long), ("I read **both** files".into(), Some(long.into())));
    }

    #[test]
    fn what_the_user_ended_did_not_fail() {
        let ended = |text: &str, output: &str| ReviewItem {
            text: text.into(),
            output: Some(output.into()),
            ms: Some(900),
            ok: Some(false),
            files: vec![ChangedFile {
                path: "a.rs".into(),
                added: 3,
                ..Default::default()
            }],
            ..tool(1, "edit", "a.rs", false)
        };
        let of = |text: &str, output: &str| {
            let step = step(&ended(text, output));
            (step.failed, step.note.to_string())
        };
        assert_eq!(of("", "no such file"), (true, "+3 −0".to_string()));
        assert_eq!(of("stopped", ""), (false, "stopped".to_string()));
        assert_eq!(of("", "Not done: it was refused."), (false, "refused".to_string()));
        assert_eq!(of("", "Not done: nobody said yes."), (false, "refused".to_string()));
    }

    #[test]
    fn what_was_refused_is_not_told_as_done() {
        let refused = ReviewItem {
            output: Some("Not done: it was refused.".into()),
            ok: Some(false),
            ..tool(3, "shell", "rm -rf build\necho gone", false)
        };
        let thought = item(1, "reasoning", "**Looking**");
        let read = tool(2, "read_file", "src/a.rs", false);
        assert_eq!(summary(&[&thought, &read, &refused]), "Read a file");
        assert_eq!(summary(&[&thought, &refused]), "rm -rf build …");
        assert_eq!(summary(&[&thought]), "Thought");
    }

    #[test]
    fn every_run_of_a_conversation_names_the_model_that_answered() {
        let by = |seq, provider: &str, label: &str| ReviewItem {
            provider: provider.into(),
            label: label.into(),
            ..item(seq, "run", "discuss")
        };
        let items = [
            item(1, "user", "Why?"),
            by(2, "Claude", "Opus · high"),
            item(3, "assistant", "Because of the cache."),
            item(4, "user", "And now?"),
            by(5, "Codex", "GPT-6-Luna · high"),
            item(6, "assistant", "It is fixed."),
        ];
        let named: Vec<String> = blocks(&items, |_| None)
            .into_iter()
            .filter_map(|block| match block {
                Block::Run { text, .. } => Some(text.to_string()),
                _ => None,
            })
            .collect();
        assert_eq!(named, ["Claude · Opus · high", "Codex · GPT-6-Luna · high"]);
    }

    #[test]
    fn a_step_nobody_will_finish_stops_running() {
        let mut items = vec![
            tool(1, "shell", "git diff", false),
            tool(2, "shell", "cargo test", true),
        ];
        end(&mut items);
        let blocks = blocks(&items, |_| None);
        let [Block::Steps { steps, .. }] = blocks.as_slice() else {
            panic!("{blocks:?}");
        };
        let shown: Vec<_> = steps.iter().map(|s| (s.running_since, s.failed)).collect();
        assert_eq!(shown, [(None, false), (None, true)]);
    }

    #[test]
    fn news_take_their_place() {
        let mut items = vec![
            item(1, "user", "x"),
            tool(2, "read_diff", "a", true),
            item(3, "reasoning", "y"),
        ];
        merge(
            &mut items,
            vec![tool(2, "read_diff", "a", false), item(4, "assistant", "z")],
        );
        let shown: Vec<(i64, bool)> = items.iter().map(|i| (i.seq, i.running)).collect();
        assert_eq!(shown, [(1, false), (2, false), (3, false), (4, false)]);
    }
}
