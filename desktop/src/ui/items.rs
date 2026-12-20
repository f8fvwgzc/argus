//! The items of a conversation Argus keeps itself, of a review or of an issue, as the rows of a
//! [`super::chat::ChatView`]: the tools between two messages fold into one card, and a run is one
//! quiet line. The items come in parts: after the last one that is here, with those before it that
//! changed since, like a step that is done now.

use gpui::SharedString;

use super::chat::{Block, Step, StepKind};
use super::projects::style;
use super::reviewer::not_found;
use super::transcript::sentence;
use super::widgets::{Tone, readable_error};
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
pub fn blocks(items: &[ReviewItem], version: impl Fn(&ReviewItem) -> Option<u64>) -> Vec<Block> {
    let mut out = Vec::new();
    let mut burst: Vec<&ReviewItem> = Vec::new();
    for item in items {
        let id = item.seq.max(0) as u64;
        let text = || SharedString::from(item.text.clone());
        let rows = match item.kind.as_str() {
            "reasoning" | "tool" => {
                burst.push(item);
                continue;
            }
            "user" => vec![Block::User { id, text: text() }],
            "run" => vec![run(item)],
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

/// "Codex · GPT-6-Luna · high · 31 s · 12K tokens · The default".
fn run(item: &ReviewItem) -> Block {
    let tokens = item.tokens.input + item.tokens.output;
    let facts = [
        item.provider.clone(),
        item.label.clone(),
        item.ms.filter(|ms| *ms > 0).map(style::duration).unwrap_or_default(),
        match tokens {
            0 => String::new(),
            n => format!("{} tokens", style::compact(n)),
        },
        match item.ok {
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
    /// One of Claude's own that has no common name.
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
        tool if tool.starts_with(|c: char| c.is_ascii_uppercase()) => Work::Other,
        _ => Work::Trace,
    }
}

fn step(item: &ReviewItem) -> Step {
    let work = work(item);
    let kind = match work {
        Work::Change | Work::Read => StepKind::Read,
        Work::Search => StepKind::Search,
        Work::Command => StepKind::Command,
        Work::Edit => StepKind::Edit,
        Work::Web => StepKind::Web,
        Work::Memory => StepKind::Memory,
        Work::Report | Work::Think => StepKind::Thought,
        Work::Trace | Work::History | Work::GitHub | Work::Other => StepKind::Tool,
    };
    let args = item.args.as_deref().filter(|a| !a.is_empty());
    let title = match (item.tool.as_deref().filter(|t| !t.is_empty()), args) {
        // The icon says the rest, and a command stays as it was typed.
        (Some(_), Some(args)) if matches!(work, Work::Command | Work::Edit | Work::Web) => args.into(),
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
    let thought = (item.tool.is_none() && item.text.contains('\n')).then(|| item.text.clone());
    Step {
        id: item.seq.max(0) as u64,
        kind,
        title: title.into(),
        note: item
            .ms
            .filter(|ms| *ms > 0)
            .map(style::duration)
            .unwrap_or_default()
            .into(),
        detail: output.or(thought).map(SharedString::from),
        failed: item.ok == Some(false),
        running_since: item.running.then_some(item.at),
    }
}

/// "Read 6 files, ran 2 commands, checked GitHub".
fn summary(burst: &[&ReviewItem]) -> String {
    /// The words for one and for several, in the order they are said.
    const WORDS: [(Work, &str, &str); 12] = [
        (Work::Change, "read the change", "read # parts of the change"),
        (Work::Read, "read a file", "read # files"),
        (Work::Search, "searched the code", "searched the code # times"),
        (Work::Trace, "traced the code graph", "traced the code graph # times"),
        (Work::History, "looked at the history", "looked at the history"),
        (Work::GitHub, "checked GitHub", "checked GitHub"),
        (Work::Command, "ran a command", "ran # commands"),
        (Work::Edit, "edited a file", "edited files # times"),
        (Work::Web, "searched the web", "searched the web # times"),
        (Work::Other, "used another tool", "used # other tools"),
        (Work::Memory, "used its memory", "used its memory"),
        (Work::Report, "checked its findings", "checked its findings"),
    ];
    let count = |wanted: Work| burst.iter().filter(|i| work(i) == wanted).count();
    let parts: Vec<String> = WORDS
        .into_iter()
        .filter_map(|(work, one, many)| match count(work) {
            0 => None,
            1 => Some(one.to_string()),
            n => Some(many.replace('#', &n.to_string())),
        })
        .collect();
    if parts.is_empty() {
        return "Thought".into();
    }
    sentence(&parts.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::reviewer::{Claims, NotFound, ReviewTokens};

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
