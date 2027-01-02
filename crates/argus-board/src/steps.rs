//! One run as rows of the conversation: a step shows when it starts, and is
//! stored when it is done.

use crate::job::Task;
use crate::model::Mode;
use crate::rows::Rows;
use crate::talk::{Item, Kind, Ran, Talk, CODEX_SAYS};
use crate::Host;
use argus_projects::one_line;
use argus_providers::{Heard, Tokens};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

/// Characters kept of a tool's output and of its arguments.
const SHOWN: usize = 4_000;
const ARGS_MAX: usize = 300;
/// Characters kept of a warning.
const WARNING_MAX: usize = 600;

struct Open {
    seq: i64,
    since: Instant,
}

/// The rows of a run that goes on.
pub(crate) struct Steps {
    /// Where its rows are stored; `None` for a run outside every issue, whose rows its
    /// caller gets.
    issue: Option<String>,
    talk: Arc<Talk>,
    /// The developer's message, and the run that answers it.
    pub asked: i64,
    run: Open,
    /// Tool calls by their id.
    tools: HashMap<String, Open>,
    /// The message or thought being written, with its id.
    text: Option<(Kind, String, Open)>,
    over: bool,
    /// How many tools the model used.
    pub used: usize,
    /// Of a chat: the row of the run, which is its last one.
    ends: Option<Item>,
}

impl Steps {
    /// Add the developer's words and the run that answers them.
    pub(crate) fn begin(host: &dyn Host, task: &Task) -> Steps {
        let asked = task.talk.add(Item::new(Kind::User, &task.asked));
        // Behind the message it came with, and before the run that reads both.
        let team = task.block.as_ref().map(|block| task.talk.add(Item::team(block)));
        let run = Open {
            seq: task.talk.add(Item::run(task.mode, task.ran.clone())),
            since: Instant::now(),
        };
        let mut steps = Steps {
            issue: Some(task.issue.clone()),
            talk: task.talk.clone(),
            asked,
            run,
            tools: HashMap::new(),
            text: None,
            over: false,
            used: 0,
            ends: None,
        };
        steps.change(host, steps.asked, |_| {});
        if let Some(team) = team {
            steps.change(host, team, |_| {});
        }
        // Stored at its start too: the next daemon sees that this one ended in it.
        steps.change(host, steps.run.seq, |_| {});
        if let Some(note) = &task.note {
            steps.note(host, note);
        }
        steps
    }

    /// The developer's words in the chat `id`, and the turn that answers them. What it was and what
    /// it took stands behind its steps, as in the chats with Codex.
    pub(crate) fn of_chat(host: &dyn Host, id: &str, talk: &Arc<Talk>, text: &str, mode: Mode, ran: Ran) -> Steps {
        let asked = talk.add(Item::new(Kind::User, text));
        let steps = Steps {
            issue: Some(id.to_string()),
            talk: talk.clone(),
            asked,
            run: Open {
                seq: 0,
                since: Instant::now(),
            },
            tools: HashMap::new(),
            text: None,
            over: false,
            used: 0,
            ends: Some(Item::run(mode, ran)),
        };
        steps.change(host, asked, |_| {});
        steps
    }

    /// The rows of a run outside every issue, the run itself first. Nothing of it is stored.
    pub(crate) fn apart(mode: Mode, ran: Ran) -> Steps {
        let talk = Arc::new(Talk::default());
        let run = Open {
            seq: talk.add(Item::run(mode, ran)),
            since: Instant::now(),
        };
        Steps {
            issue: None,
            talk,
            asked: 0,
            run,
            tools: HashMap::new(),
            text: None,
            over: false,
            used: 0,
            ends: None,
        }
    }

    pub(crate) fn talk(&self) -> &Talk {
        &self.talk
    }

    /// What stands behind the other facts in the row of the turn, which comes with its end.
    pub(crate) fn pace(&mut self, pace: String) {
        if let Some(ran) = self.ends.as_mut().and_then(|row| row.ran.as_mut()) {
            ran.why = pace;
        }
    }

    /// Add a note to the developer, unless it was made before and still holds.
    pub(crate) fn note(&mut self, host: &dyn Host, note: &str) {
        if self.over || self.talk.noted(note) {
            return;
        }
        self.settle(host);
        let seq = self.talk.add(Item::new(Kind::Note, note));
        self.change(host, seq, |_| {});
    }

    /// Pass on what Codex says beside its steps.
    pub(crate) fn warn(&mut self, host: &dyn Host, warning: &str) {
        self.note(host, &format!("{CODEX_SAYS}{}", one_line(warning, WARNING_MAX)));
    }

    /// Change a row and store it.
    fn change(&self, host: &dyn Host, seq: i64, change: impl FnOnce(&mut Item)) {
        let (Some(item), Some(issue)) = (self.talk.change(seq, change), &self.issue) else {
            return;
        };
        if Rows(host.store()).put_item(issue, &item, host.now()).is_err() {
            eprintln!("argus: issue {issue}: a step of its run could not be stored");
        }
    }

    /// Note what the model says or does. Nothing is added to a run that is over:
    /// what it left behind may still write.
    pub(crate) fn hear(&mut self, host: &dyn Host, heard: Heard) {
        if self.over {
            return;
        }
        match heard {
            Heard::Text { id, text } => self.write(host, Kind::Assistant, id, text),
            Heard::Reasoning { id, text } => self.write(host, Kind::Reasoning, id, text),
            Heard::Tool {
                id,
                name,
                args,
                output,
                ms,
                ok,
            } => {
                let args = Some(one_line(&args, ARGS_MAX)).filter(|args| !args.is_empty());
                if let Some(open) = self.tools.get(&id) {
                    // Codex starts a web search from a script before it says what it looks for.
                    self.talk.change(open.seq, |item| item.args = item.args.take().or(args));
                } else {
                    self.settle(host);
                    self.used += 1;
                    let mut item = Item::new(Kind::Tool, "");
                    item.tool = Some(name);
                    item.args = args;
                    item.running = true;
                    let open = Open {
                        seq: self.talk.add(item),
                        since: Instant::now(),
                    };
                    self.tools.insert(id.clone(), open);
                }
                if let Some(output) = output {
                    self.output(host, &id, &output, ms, ok);
                }
            }
        }
    }

    /// The text so far of a message or a thought.
    fn write(&mut self, host: &dyn Host, kind: Kind, id: String, text: String) {
        if text.trim().is_empty() {
            return;
        }
        if let Some((_, _, open)) = self.text.as_ref().filter(|(k, i, _)| *k == kind && *i == id) {
            self.talk.change(open.seq, |item| item.text = text);
            return;
        }
        self.settle(host);
        let item = Item {
            running: true,
            ..Item::new(kind, text)
        };
        let open = Open {
            seq: self.talk.add(item),
            since: Instant::now(),
        };
        self.text = Some((kind, id, open));
    }

    /// The text being written is complete.
    pub(crate) fn settle(&mut self, host: &dyn Host) {
        if let Some((_, _, open)) = self.text.take() {
            self.change(host, open.seq, |item| {
                item.running = false;
                item.ms = open.since.elapsed().as_millis() as i64;
            });
        }
    }

    /// The tool call `id` has ended.
    pub(crate) fn output(&mut self, host: &dyn Host, id: &str, output: &str, ms: Option<u64>, ok: bool) {
        if let Some(open) = self.tools.remove(id) {
            self.change(host, open.seq, |item| {
                item.output = Some(shown(output)).filter(|output| !output.is_empty());
                item.ms = ms.unwrap_or(open.since.elapsed().as_millis() as u64) as i64;
                item.ok = ok;
                item.running = false;
            });
        }
    }

    /// The run is over: with an error it says so, and a step that did not end
    /// is not ok. Returns how long it took, in milliseconds.
    pub(crate) fn end(&mut self, host: &dyn Host, ok: bool, tokens: Option<Tokens>, error: Option<&str>) -> u64 {
        self.settle(host);
        for (_, open) in std::mem::take(&mut self.tools) {
            self.change(host, open.seq, |item| {
                item.ok = false;
                item.running = false;
            });
        }
        if let Some(error) = error {
            let seq = self.talk.add(Item {
                ok: false,
                ..Item::new(Kind::Error, error)
            });
            self.change(host, seq, |_| {});
        }
        let ms = self.run.since.elapsed().as_millis() as u64;
        if let Some(row) = self.ends.take() {
            self.run.seq = self.talk.add(row);
        }
        self.change(host, self.run.seq, |item| {
            item.ms = ms as i64;
            item.tokens = tokens;
            item.ok = ok;
            item.running = false;
        });
        self.over = true;
        ms
    }
}

/// At most [`SHOWN`] characters of an output: its start says what it is, its
/// end how it went.
fn shown(output: &str) -> String {
    let output = output.trim_end();
    let extra = output.chars().count().saturating_sub(SHOWN);
    if extra == 0 {
        return output.to_string();
    }
    let head = SHOWN / 4;
    let start: String = output.chars().take(head).collect();
    let end: String = output.chars().skip(head + extra).collect();
    format!("{start}\n… {extra} characters left out …\n{end}")
}

/// What the model does now, for one line of a card.
pub(crate) fn in_words(heard: &Heard) -> Option<String> {
    match heard {
        // Without the Markdown heading marks it may start with.
        Heard::Text { text, .. } => Some(text.trim_start().trim_start_matches('#').trim_start().to_string()),
        Heard::Reasoning { .. } => None,
        Heard::Tool { name, args, .. } => Some(match name.as_str() {
            "shell" => args.clone(),
            "edit" => format!("Edited {args}"),
            "web_search" if args.is_empty() => "Searching the web".to_string(),
            "web_search" => format!("Searching: {args}"),
            name => format!("{} {args}", name.replace('_', " ")),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_output_keeps_its_start_and_its_end() {
        let text = format!("start{}end\n", "x".repeat(SHOWN));
        let short = shown(&text);
        assert!(short.starts_with("startx") && short.ends_with("xend"));
        assert!(short.contains("… 8 characters left out …"), "{short}");
        assert_eq!(shown(" a\n"), " a");
    }

    #[test]
    fn a_step_is_said_in_a_few_words() {
        let text = |text: &str| {
            in_words(&Heard::Text {
                id: String::new(),
                text: text.into(),
            })
        };
        assert_eq!(text("\n## Plan\n1. Read").unwrap(), "Plan\n1. Read");
        assert_eq!(text("Done.").unwrap(), "Done.");
        let tool = |name: &str, args: &str| {
            let heard = Heard::Tool {
                id: String::new(),
                name: name.into(),
                args: args.into(),
                output: None,
                ms: None,
                ok: true,
            };
            in_words(&heard).unwrap()
        };
        assert_eq!(tool("shell", "cargo test"), "cargo test");
        assert_eq!(tool("edit", "a.rs"), "Edited a.rs");
        assert_eq!(tool("search_symbols", "due"), "search symbols due");
        assert_eq!(tool("web_search", "gpui"), "Searching: gpui");
        assert_eq!(tool("web_search", ""), "Searching the web");
    }
}
