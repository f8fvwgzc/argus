//! What a chat says about itself: its state, what Codex may do in it, how the list is sorted, and
//! the facts over the conversation. Nothing here asks the daemon or draws.

use gpui::SharedString;
use serde_json::Value;

use super::model::Pick;
use crate::api::chat::{ChatModel, ChatStatus, ChatTokens, PlanStep, Thread, ThreadsQuery, thread_state};
use crate::api::models::SessionRow;
use crate::api::projects::TokenUse;
use crate::api::reviewer::ReviewItem;
use crate::ui::ask::cut;
use crate::ui::chat::one_line;
use crate::ui::projects::style::{Live, compact};
use crate::ui::widgets::{counted, day_group, n, task_name};

/// What Codex may do in a chat.
pub struct Access {
    pub id: &'static str,
    pub name: &'static str,
    pub text: &'static str,
}

/// Every access there is. Full access is not one of them: who wants it sets it in Codex.
pub const ACCESS: [Access; 4] = [
    Access {
        id: "read",
        name: "Read only",
        text: "Codex reads the code and changes nothing. It never asks.",
    },
    Access {
        id: "ask",
        name: "Ask before changes",
        text: "Codex reads the code and asks you before each change, except what you allowed for always.",
    },
    Access {
        id: "work",
        name: "Work in the folder",
        text: "Codex changes files in the folder, runs commands in its sandbox and asks before it needs more.",
    },
    Access {
        id: "config",
        name: "As set in Codex",
        text: "The sandbox and the approvals of Codex's own settings.",
    },
];

/// What Argus's own agent may do. It cannot ask in the middle of its work, and changes files only
/// where nobody else works.
pub const OWN_ACCESS: [Access; 2] = [
    Access {
        id: "read",
        name: "Read only",
        text: "Argus agent reads the code and changes nothing.",
    },
    Access {
        id: "work",
        name: "Work in a worktree",
        text: "Argus agent changes files in a git worktree, never in the project's own folder.",
    },
];

/// Who answers in a chat. `own`: with a model of this computer.
pub fn agent(own: bool) -> &'static str {
    if own { "Argus agent" } else { "Codex" }
}

/// What is said while a turn runs. A model of this computer can need a minute until its first word.
pub fn busy(own: bool, no_words: bool) -> &'static str {
    if own && no_words {
        "The model loads and reads"
    } else {
        "Working"
    }
}

/// The accesses of a chat.
pub fn accesses(own: bool) -> &'static [Access] {
    if own { &OWN_ACCESS } else { &ACCESS }
}

/// The access `id` in a chat with this agent: Argus's own reads only where Codex would ask.
pub fn access_of(own: bool, id: &str) -> &'static Access {
    match access(id).id {
        "read" | "ask" if own => &OWN_ACCESS[0],
        _ if own => &OWN_ACCESS[1],
        _ => access(id),
    }
}

/// The access with this id; an unknown one is [`ACCESS`]'s default for new chats.
pub fn access(id: &str) -> &'static Access {
    ACCESS.iter().find(|a| a.id == id).unwrap_or(&ACCESS[2])
}

/// What Codex may do with this access. `full`: its own settings have no sandbox.
pub fn access_text(access: &Access, full: bool) -> &'static str {
    match access.id {
        "config" if full => "Codex's own settings have no sandbox: it can change everything on this Mac.",
        _ => access.text,
    }
}

/// What stands over Start: what Codex may do, since the chosen row can be out of sight there.
pub fn start_hint(access: &Access, full: bool) -> String {
    format!("{} ⌘Return starts the chat.", access_text(access, full))
}

/// Said there too when Codex is set to a model that its list for this account does not have: OpenAI
/// can refuse it. Of a provider of the user's own the list knows nothing.
pub fn not_listed(status: &ChatStatus, set: &Pick) -> Option<String> {
    let model = set.model.as_str();
    let is_listed = status.models.iter().any(|m| m.id == model);
    let is_said = status.codex.account.starts_with("ChatGPT") && !status.models.is_empty() && !model.is_empty();
    (is_said && !is_listed).then(|| {
        format!("{model} is not in Codex's list of models. If the chat stops with an error, pick another model.")
    })
}

/// The state of a chat as a dot and words; `None` for one that rests.
pub fn state(thread: &Thread) -> Option<(Live, &'static str)> {
    Some(match thread.state.as_str() {
        thread_state::RUNNING => (Live::Working, "Working"),
        thread_state::WAITING => (Live::NeedsYou, "Waits for you"),
        thread_state::FAILED => (Live::Failed, "Stopped on an error"),
        thread_state::ELSEWHERE => (Live::Muted, "Open in another Codex"),
        _ => return None,
    })
}

/// A chat's title as it is shown.
pub fn title(thread: &Thread) -> SharedString {
    match task_name(&thread.title) {
        title if title.is_empty() => "Untitled chat".into(),
        title => title.into(),
    }
}

// ------------------------------------------------------------------------------------------
// The list
// ------------------------------------------------------------------------------------------

/// The chats of the list as they are now. `open` is what the daemon has in memory: it is newer than
/// `listed`, and has the chat that has just begun.
pub fn current(listed: &[Thread], open: &[Thread], query: &ThreadsQuery) -> Vec<Thread> {
    let search = query.search.to_lowercase();
    let wanted = |t: &Thread| {
        t.archived == query.archived
            && query.takes(t.project_id.as_deref())
            && (search.is_empty()
                || t.title.to_lowercase().contains(&search)
                || t.last.to_lowercase().contains(&search))
    };
    let new = open
        .iter()
        .filter(|t| wanted(t) && !listed.iter().any(|l| l.id == t.id));
    let known = listed.iter().map(|t| open.iter().find(|o| o.id == t.id).unwrap_or(t));
    new.chain(known.filter(|t| t.archived == query.archived))
        .cloned()
        .collect()
}

/// A page that was asked for again, and the older ones behind it: those before the last of the new
/// page. What is missing from the page although it is newer is gone, or in the archive. For a
/// `search` that is not so: a chat found by its name stands on the first page, however old it is.
pub fn renewed(page: Vec<Thread>, before: &[Thread], search: &str) -> Vec<Thread> {
    let last = page.last().filter(|_| search.is_empty());
    let oldest = last.map_or(i64::MAX, |t| t.updated_at);
    let older = before
        .iter()
        .filter(|t| t.updated_at < oldest && !page.iter().any(|p| p.id == t.id));
    let older: Vec<Thread> = older.cloned().collect();
    page.into_iter().chain(older).collect()
}

/// A line of the list.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Head(SharedString),
    Chat(Box<Thread>),
}

/// The chats that wait for the user, those at work, then the others under the day of their last
/// message, newest first.
pub fn lines(mut chats: Vec<Thread>, now: i64) -> Vec<Line> {
    chats.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
    let head = |t: &Thread| match t.state.as_str() {
        thread_state::WAITING => (0, "Waits for you".to_string()),
        thread_state::RUNNING => (1, "At work".to_string()),
        _ => (2, day_group(t.updated_at, now)),
    };
    // Stable: within a group the order by time stays.
    chats.sort_by_key(|t| head(t).0);
    let mut lines = Vec::with_capacity(chats.len() + 6);
    let mut last = None;
    for chat in chats {
        let group = head(&chat);
        if last.as_ref() != Some(&group) {
            lines.push(Line::Head(group.1.clone().into()));
            last = Some(group);
        }
        lines.push(Line::Chat(Box::new(chat)));
    }
    lines
}

/// How many chats wait and work: the line under the title of the list, and of the icon's tooltip.
pub fn at_work<'a>(open: impl IntoIterator<Item = &'a Thread>) -> Option<String> {
    let (mut waiting, mut running) = (0, 0);
    for chat in open {
        waiting += usize::from(chat.is_waiting());
        running += usize::from(chat.is_running());
    }
    let waits = match waiting {
        0 => None,
        1 => Some("1 waits for you".to_string()),
        n => Some(format!("{n} wait for you")),
    };
    let runs = (running > 0).then(|| format!("{running} at work"));
    let parts: Vec<String> = waits.into_iter().chain(runs).collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The chats that wait for the user as one line of the menu-bar panel: the id of the newest, its
/// name or how many there are, and what they do.
pub fn waiting(open: &[Thread]) -> Option<(SharedString, SharedString, &'static str)> {
    let waiting = || open.iter().filter(|t| t.is_waiting());
    let newest = waiting().max_by_key(|t| t.updated_at)?;
    let (name, does) = match waiting().count() {
        1 => (title(newest), "Waits for you"),
        n => (format!("{n} chats").into(), "Wait for you"),
    };
    Some((newest.id.clone().into(), name, does))
}

// ------------------------------------------------------------------------------------------
// The facts
// ------------------------------------------------------------------------------------------

/// "GPT-6.2 Sol · high"; the id where Codex does not name the model.
pub fn model_name(models: &[ChatModel], model: &str, effort: &str) -> String {
    let name = models.iter().find(|m| m.id == model).map_or(model, |m| m.name.as_str());
    let parts: Vec<&str> = [name, effort].into_iter().filter(|part| !part.is_empty()).collect();
    parts.join(" · ")
}

/// What a new chat is started with when nothing is picked: "As set in Codex (GPT-6.2 Sol · high)".
pub fn as_set(models: &[ChatModel], pick: &Pick) -> String {
    match model_name(models, &pick.model, &pick.effort) {
        name if name.is_empty() => "As set in Codex".into(),
        name => format!("As set in Codex ({name})"),
    }
}

/// The tokens of a chat, as every other page counts them.
pub fn token_use(t: &ChatTokens) -> TokenUse {
    TokenUse {
        input: t.input,
        cached: t.cached,
        output: t.output,
        reasoning: t.reasoning,
        total: t.input + t.output,
    }
}

/// The tokens at which Codex summarizes this chat; `None` where it goes by the window alone. The
/// limit of its project counts first, then the one of Codex's own settings, then the one that Argus
/// gives its chats (`status.compaction`), and last what Codex's list has for the model. Never later
/// than at 90% of the model's window.
pub fn compacts_at(status: Option<&Value>, chat: &Thread) -> Option<i64> {
    let compaction = status.and_then(|status| status.get("compaction"));
    let set = |key: &str| compaction?[key].as_i64();
    let of_model = |key: &str| {
        let mut models = compaction?["models"].as_array()?.iter();
        models.find(|m| m["id"].as_str() == Some(&chat.model))?[key].as_i64()
    };
    let limits = [chat.compact_limit, set("config_limit"), set("limit"), of_model("own")];
    let limit = limits.into_iter().flatten().find(|limit| *limit > 0)?;
    // The chat has the window that Codex goes by, also one set in its config: it calls 95% of it
    // so. Before the first answer there is the one of the list.
    let own = chat.tokens.as_ref().map(|tokens| tokens.window * 18 / 19);
    let own = own.filter(|most| *most > 0);
    let most = own.or_else(|| of_model("window").map(|window| window * 9 / 10));
    Some(most.filter(|most| *most > 0).map_or(limit, |most| limit.min(most)))
}

/// The tokens from which on Argus's own agent goes on with a short form of a chat.
fn shortens_at(tokens: &ChatTokens) -> Option<i64> {
    (tokens.window > 0).then_some(tokens.window * 60 / 100)
}

/// How full a chat with Argus's own agent is.
pub fn own_fill(tokens: &ChatTokens) -> Option<Fill> {
    let (used, limit) = (compact(tokens.context), shortens_at(tokens)?);
    (tokens.context > 0).then(|| Fill {
        share: tokens.context as f64 / limit as f64,
        of: format!("{used} of {}", compact(limit)),
        text: format!(
            "{used} tokens. From {} on, the next message goes with a short form of the conversation.",
            compact(limit)
        ),
    })
}

/// How full a chat is, and what happens when it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Fill {
    /// From 0 to 1.
    pub share: f64,
    /// "82K of 150K".
    pub of: String,
    pub text: String,
}

pub fn fill(tokens: &ChatTokens, compacts_at: Option<i64>) -> Option<Fill> {
    let used = compact(tokens.context);
    let limit = compacts_at.filter(|limit| tokens.window <= 0 || *limit < tokens.window);
    let (full, text) = match limit {
        Some(limit) => (
            limit,
            format!(
                "{used} tokens. At {} Codex summarizes the conversation and goes on with the summary.",
                compact(limit)
            ),
        ),
        None => (
            tokens.window,
            format!("{used} of the {} tokens this model can hold.", compact(tokens.window)),
        ),
    };
    (full > 0 && tokens.context > 0).then(|| Fill {
        share: tokens.context as f64 / full as f64,
        of: format!("{used} of {}", compact(full)),
        text,
    })
}

/// What Argus did for this chat, from its row in the status: only what happened.
pub fn argus_did(row: &SessionRow) -> Option<String> {
    let messages =
        (row.prompts_rewritten > 0).then(|| format!("{} rewritten", counted(row.prompts_rewritten, "message")));
    let (removed, added) = (row.removed_tokens_sent, row.added_tokens_sent);
    let tokens = match (removed, added) {
        (..=0, ..=0) => None,
        (_, ..=0) => Some(format!("{} tokens kept out", compact(removed))),
        (..=0, _) => Some(format!("{} tokens added", compact(added))),
        _ => Some(format!(
            "{} tokens kept out, {} added",
            compact(removed),
            compact(added)
        )),
    };
    // One pack names several places, so this counts how often some were sent.
    let places = (row.packs_added > 0).then(|| match row.packs_added {
        1 => "places from the code graph, once".to_string(),
        times => format!("places from the code graph, {} times", n(times)),
    });
    let requests = row
        .requests
        .filter(|n| *n > 0)
        .map(|n| format!("in {}", counted(n, "request")));
    let parts: Vec<String> = messages.into_iter().chain(tokens).chain(places).collect();
    if parts.is_empty() {
        return None;
    }
    let what = parts.join(" · ");
    Some(match requests {
        Some(requests) => format!("Argus: {what} · {requests}"),
        None => format!("Argus: {what}"),
    })
}

/// Under a chat that another Codex has open.
pub const ELSEWHERE: &str = "This chat is open in another Codex. Close it there, or go on in a copy. After its \
                             terminal is closed, Codex keeps it for about a minute more.";

/// What keeps Argus from helping, each with what to do about it: Codex's requests do not go through
/// it, or its hook is not trusted yet. Codex skips such a hook without a word. And what is to be
/// known of a Codex that runs, such as an update that waits for the running work.
pub fn obstacles(status: &ChatStatus) -> Vec<String> {
    let said = |text: &str, otherwise: &str| match text.trim() {
        "" => otherwise.to_string(),
        text => text.replace('`', ""),
    };
    let around = (!status.is_through()).then(|| {
        said(
            &status.route_note,
            "Codex sends its requests to OpenAI without Argus. Chats work, but Argus cannot help in them.",
        )
    });
    let untrusted = (status.wrap.state == "untrusted").then(|| {
        said(
            &status.wrap.text,
            "Command output is not shortened yet: start codex in a terminal, type /hooks and trust the hook of Argus.",
        )
    });
    // While it is not ready, the note says why, and stands at the message box.
    let codex = &status.codex;
    let note = (codex.ready && !codex.note.trim().is_empty()).then(|| said(&codex.note, ""));
    around.into_iter().chain(untrusted).chain(note).collect()
}

/// How many steps of a plan are done, and that in words with the step Codex is at.
pub fn plan(steps: &[PlanStep]) -> Option<(usize, String)> {
    if steps.is_empty() {
        return None;
    }
    let done = steps.iter().filter(|s| s.status == "done").count();
    let count = format!("{done} of {} done", steps.len());
    let text = match steps.iter().find(|s| s.status == "running") {
        Some(now) => format!("{count} · {}", now.step),
        None => count,
    };
    Some((done, text))
}

/// "Still running: npm run dev", for the commands that go on after their turn, and all of them for the
/// tooltip, which has to fit into the window: a long script is cut there. The name of an agent can be its
/// whole task: the line cuts it, so that the command stays in sight.
pub fn goes_on(commands: &[(Option<&str>, &str)]) -> Option<(String, String)> {
    const NAME: usize = 24;
    const LINES: usize = 24;
    let line = match commands {
        [] => return None,
        [(None, command)] => format!("Still running: {}", one_line(command)),
        [(Some(agent), command)] => {
            let (agent, command) = (cut(agent, NAME), one_line(command));
            format!("Still running, from the agent \"{agent}\": {command}")
        }
        many => format!("Still running: {} commands", many.len()),
    };
    let every = commands.iter().map(|(agent, command)| match agent {
        Some(agent) => format!("Agent \"{agent}\": {command}"),
        None => command.to_string(),
    });
    let every = every.collect::<Vec<_>>().join("\n");
    let whole = match every.match_indices('\n').nth(LINES - 1) {
        Some((end, _)) => format!("{}\n…", &every[..end]),
        None => every,
    };
    Some((line, whole))
}

/// The files that the edits of a chat changed.
pub fn changed_files(items: &[ReviewItem]) -> usize {
    let done = items.iter().filter(|i| i.ok != Some(false) && !i.running);
    let files = done.flat_map(|i| &i.files);
    files
        .map(|f| f.path.as_str())
        .collect::<std::collections::HashSet<_>>()
        .len()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::models::from_value;
    use crate::api::reviewer::ChangedFile;
    use crate::ui::widgets::unix_now;

    fn chat(id: &str, state: &str, updated_at: i64) -> Thread {
        Thread {
            id: id.into(),
            title: format!("Chat {id}"),
            project_id: Some("p1".into()),
            state: state.into(),
            updated_at,
            ..Default::default()
        }
    }

    fn ids(chats: &[Thread]) -> Vec<&str> {
        chats.iter().map(|t| t.id.as_str()).collect()
    }

    #[test]
    fn a_model_of_this_computer_is_waited_for_in_other_words() {
        assert_eq!(busy(true, true), "The model loads and reads");
        assert_eq!([busy(true, false), busy(false, true)], ["Working"; 2]);
    }

    #[test]
    fn argus_agent_has_two_accesses() {
        let ids = |own: bool| ["read", "ask", "work", "config", ""].map(|id| access_of(own, id).id);
        assert_eq!(ids(true), ["read", "read", "work", "work", "work"]);
        assert_eq!(ids(false), ["read", "ask", "work", "config", "work"]);
        let own = ChatTokens {
            context: 3_000,
            window: 8_000,
            ..Default::default()
        };
        let fill = own_fill(&own).unwrap();
        assert_eq!(fill.share, 0.625);
        assert!(fill.of.starts_with("3") && fill.text.contains("short form"), "{fill:?}");
        assert_eq!(own_fill(&ChatTokens { window: 0, ..own }), None);
    }

    #[test]
    fn who_waits_stands_first_then_who_works_then_the_days() {
        let now = unix_now();
        let day = 86_400;
        let lines = lines(
            vec![
                chat("old", "idle", now - 40 * day),
                chat("a", "idle", now),
                chat("runs", "running", now - 2 * day),
                chat("waits", "waiting", now - 3 * day),
                chat("runs-newer", "running", now - day),
            ],
            now,
        );
        let shown: Vec<String> = lines
            .iter()
            .map(|line| match line {
                Line::Head(name) => format!("# {name}"),
                Line::Chat(t) => t.id.clone(),
            })
            .collect();
        assert_eq!(
            shown[..7],
            [
                "# Waits for you",
                "waits",
                "# At work",
                "runs-newer",
                "runs",
                "# Today",
                "a"
            ]
        );
        assert_eq!(shown.last().map(String::as_str), Some("old"));
        assert_eq!(shown.len(), 9, "a head for the day of the old one: {shown:?}");
    }

    #[test]
    fn the_list_shows_what_the_daemon_has_in_memory() {
        let listed = [chat("a", "idle", 5), chat("b", "idle", 4)];
        let mut archived = chat("b", "idle", 4);
        archived.archived = true;
        let mut other = chat("c", "running", 9);
        other.project_id = Some("p2".into());
        let open = [chat("a", "waiting", 6), chat("new", "running", 7), archived, other];
        let all = ThreadsQuery::default();
        let shown = current(&listed, &open, &all);
        assert_eq!(ids(&shown), ["new", "c", "a"], "the archived one is gone from the list");
        assert_eq!(shown[2].state, "waiting");
        let project = ThreadsQuery {
            project: Some("p1".into()),
            ..Default::default()
        };
        assert_eq!(ids(&current(&listed, &open, &project)), ["new", "a"]);
        let search = ThreadsQuery {
            search: "NEW".into(),
            ..Default::default()
        };
        // What the daemon found stays, whatever it found it by.
        assert_eq!(ids(&current(&listed[..1], &open, &search)), ["new", "a"]);
        let archive = ThreadsQuery {
            archived: true,
            ..Default::default()
        };
        assert_eq!(ids(&current(&[], &open, &archive)), ["b"]);
    }

    #[test]
    fn a_page_asked_for_again_keeps_the_older_ones_and_drops_what_is_gone() {
        let before = [
            chat("a", "idle", 9),
            chat("b", "idle", 8),
            chat("c", "idle", 3),
            chat("d", "idle", 2),
        ];
        // "c" was written in, "b" went to the archive.
        let page = vec![chat("c", "idle", 10), chat("a", "idle", 9)];
        assert_eq!(ids(&renewed(page, &before, "")), ["c", "a", "b", "d"]);
        let page = vec![chat("c", "idle", 10), chat("a", "idle", 7)];
        assert_eq!(ids(&renewed(page.clone(), &before, "")), ["c", "a", "d"]);
        assert_eq!(ids(&renewed(page, &before, "word")), ["c", "a", "b", "d"]);
        assert!(
            renewed(Vec::new(), &before, "").len() == before.len(),
            "nothing new says nothing"
        );
    }

    #[test]
    fn over_start_stands_what_codex_may_do() {
        let hint = |id: &str, full| start_hint(access(id), full);
        assert_eq!(
            hint("read", false),
            "Codex reads the code and changes nothing. It never asks. ⌘Return starts the chat."
        );
        assert!(hint("work", false).starts_with("Codex changes files in the folder"));
        assert!(hint("config", true).starts_with("Codex's own settings have no sandbox"));
    }

    #[test]
    fn a_model_that_codex_does_not_list_is_named() {
        let mut status = ChatStatus::default();
        let said = |status: &ChatStatus, model: &str| {
            let (model, effort) = (model.into(), "low".into());
            not_listed(status, &Pick { model, effort })
        };
        status.codex.account = "ChatGPT Pro".into();
        assert_eq!(said(&status, "old"), None, "the list is not there yet");
        status.models.push(ChatModel {
            id: "sol".into(),
            ..Default::default()
        });
        assert_eq!((said(&status, "sol"), said(&status, "")), (None, None));
        assert!(said(&status, "old").unwrap().starts_with("old is not in Codex's list"));
        status.codex.account = "API key".into();
        assert_eq!(said(&status, "old"), None, "it can be a model of another provider");
    }

    #[test]
    fn the_state_is_always_words() {
        for (state_, word) in [
            ("running", "Working"),
            ("waiting", "Waits for you"),
            ("failed", "Stopped on an error"),
            ("elsewhere", "Open in another Codex"),
        ] {
            assert_eq!(state(&chat("a", state_, 1)).unwrap().1, word);
        }
        assert_eq!(state(&chat("a", "idle", 1)), None);
        assert_eq!(at_work(&[chat("a", "idle", 1)]), None);
        let open = [
            chat("a", "waiting", 1),
            chat("b", "running", 1),
            chat("c", "running", 1),
        ];
        assert_eq!(at_work(&open).as_deref(), Some("1 waits for you · 2 at work"));
        assert_eq!(title(&Thread::default()), "Untitled chat");
    }

    #[test]
    fn the_panel_names_the_chat_that_waits() {
        let line = |open: &[Thread]| waiting(open).map(|(id, name, does)| format!("{id}: {name} | {does}"));
        assert_eq!(line(&[chat("a", "running", 9), chat("b", "idle", 8)]), None);
        let mut open = vec![chat("a", "running", 9), chat("b", "waiting", 5)];
        assert_eq!(line(&open).as_deref(), Some("b: Chat b | Waits for you"));
        open.extend([chat("c", "waiting", 7), chat("d", "waiting", 6)]);
        assert_eq!(line(&open).as_deref(), Some("c: 3 chats | Wait for you"));
    }

    #[test]
    fn what_codex_is_set_to_is_named() {
        let models: Vec<ChatModel> = [("gpt-6.2-sol", "GPT-6.2 Sol")]
            .map(|(id, name)| ChatModel {
                id: id.into(),
                name: name.into(),
                ..Default::default()
            })
            .into();
        let set = |model: &str, effort: &str| {
            let (model, effort) = (model.into(), effort.into());
            as_set(&models, &Pick { model, effort })
        };
        assert_eq!(set("gpt-6.2-sol", "high"), "As set in Codex (GPT-6.2 Sol · high)");
        assert_eq!(set("my-own", ""), "As set in Codex (my-own)");
        assert_eq!(set("", ""), "As set in Codex", "nobody has said it yet");
    }

    #[test]
    fn how_full_a_chat_is_counts_up_to_the_summary() {
        let tokens = ChatTokens {
            context: 75_000,
            window: 500_000,
            ..Default::default()
        };
        let at = |compaction: Value, project: Option<i64>| {
            let chat = Thread {
                model: "gpt-6-luna".into(),
                compact_limit: project,
                ..Default::default()
            };
            compacts_at(Some(&json!({ "compaction": compaction })), &chat)
        };
        // Argus's chats have the limit that is set, also where the list has another one for the model.
        let models = json!([{"id": "gpt-6-luna", "own": 90_000, "limit": 90_000}]);
        let argus = json!({"state": "argus", "limit": 150_000, "config_limit": null, "models": models});
        assert_eq!(at(argus.clone(), None), Some(150_000));
        assert_eq!(at(argus, Some(100_000)), Some(100_000));
        let config = json!({"state": "config", "limit": 150_000, "config_limit": 200_000});
        assert_eq!(at(config, None), Some(200_000));
        assert_eq!(
            at(json!({"state": "off", "limit": 0, "models": models}), None),
            Some(90_000)
        );
        assert_eq!(at(json!({"state": "off", "limit": 0, "models": []}), None), None);
        let models = json!([{"id": "gpt-6-luna", "window": 272_000, "own": null}]);
        let high = json!({"state": "argus", "limit": 250_000, "models": models});
        assert_eq!(at(high.clone(), None), Some(244_800), "90% of the window");
        // With an API key Argus sees no list. Then the chat itself says it, once it has an answer.
        let unlisted = |window: i64| {
            let chat = Thread {
                model: "gpt-6.2-sol".into(),
                tokens: Some(ChatTokens {
                    window,
                    ..Default::default()
                }),
                ..Default::default()
            };
            compacts_at(Some(&json!({ "compaction": high })), &chat)
        };
        assert_eq!((unlisted(258_400), unlisted(0)), (Some(244_800), Some(250_000)));
        // `model_context_window` in Codex's config makes it another one than the list has.
        let widened = |window: i64, limit: i64| {
            let chat = Thread {
                model: "gpt-6-luna".into(),
                tokens: Some(ChatTokens {
                    window,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let config = json!({"state": "config", "config_limit": limit, "models": models});
            compacts_at(Some(&json!({ "compaction": config })), &chat)
        };
        assert_eq!(widened(828_400, 600_000), Some(600_000));
        assert_eq!(widened(190_000, 250_000), Some(180_000));
        assert_eq!(
            compacts_at(Some(&json!({})), &Thread::default()),
            None,
            "an older daemon"
        );

        let half = fill(&tokens, Some(150_000)).unwrap();
        assert_eq!((half.share, half.of.as_str()), (0.5, "75K of 150K"));
        assert!(half.text.contains("At 150K Codex summarizes"), "{}", half.text);
        let alone = fill(&tokens, None).unwrap();
        assert_eq!((alone.share, alone.text.contains("500K")), (0.15, true));
        // A limit the model never reaches is none.
        assert_eq!(fill(&tokens, Some(900_000)).unwrap().share, 0.15);
        assert_eq!(fill(&ChatTokens::default(), Some(150_000)), None);
    }

    #[test]
    fn what_argus_did_is_said_with_both_sides() {
        assert_eq!(argus_did(&SessionRow::default()), None);
        let row = SessionRow {
            requests: Some(42),
            packs_added: 1,
            prompts_rewritten: 2,
            removed_tokens_sent: 118_000,
            added_tokens_sent: 3_000,
            ..Default::default()
        };
        assert_eq!(
            argus_did(&row).unwrap(),
            "Argus: 2 messages rewritten · 118K tokens kept out, 3K added · places from the code graph, once · in 42 requests"
        );
        let more = SessionRow {
            packs_added: 3,
            ..Default::default()
        };
        assert_eq!(argus_did(&more).unwrap(), "Argus: places from the code graph, 3 times");
        let only_added = SessionRow {
            added_tokens_sent: 3_000,
            ..Default::default()
        };
        assert_eq!(argus_did(&only_added).unwrap(), "Argus: 3K tokens added");
    }

    #[test]
    fn what_keeps_argus_from_helping_is_said_in_its_own_words_or_ours() {
        let status = |value: Value| from_value::<ChatStatus>(&value);
        assert!(obstacles(&ChatStatus::default()).is_empty());
        assert!(obstacles(&status(json!({"through": true, "wrap": {"state": "on"}}))).is_empty());
        let silent = status(json!({"through": false, "wrap": {"state": "untrusted"}}));
        let [around, untrusted] = &obstacles(&silent)[..] else {
            panic!()
        };
        assert!(around.contains("without Argus") && untrusted.contains("/hooks"));
        let said = status(json!({"wrap": {"state": "untrusted", "text": "Type `/hooks` in `codex`."}}));
        assert_eq!(obstacles(&said), ["Type /hooks in codex."]);
        let codex = |ready: bool| json!({"through": true, "codex": {"ready": ready, "note": "Codex was updated."}});
        assert_eq!(obstacles(&status(codex(true))), ["Codex was updated."]);
        assert!(obstacles(&status(codex(false))).is_empty());
    }

    #[test]
    fn a_plan_says_how_far_it_is_and_what_comes_now() {
        let step = |step: &str, status: &str| PlanStep {
            step: step.into(),
            status: status.into(),
        };
        assert_eq!(plan(&[]), None);
        let mut steps = [step("Read", "done"), step("Write", "running"), step("Test", "pending")];
        assert_eq!(plan(&steps), Some((1, "1 of 3 done · Write".into())));
        steps[1].status = "done".into();
        assert_eq!(plan(&steps), Some((2, "2 of 3 done".into())));
    }

    #[test]
    fn a_file_that_was_changed_twice_counts_once() {
        let edit = |paths: &[&str], ok| ReviewItem {
            ok: Some(ok),
            files: paths
                .iter()
                .map(|path| ChangedFile {
                    path: path.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let asked = ReviewItem {
            running: true,
            ..edit(&["d"], true)
        };
        let items = [edit(&["a", "b"], true), edit(&["a"], true), edit(&["c"], false), asked];
        assert_eq!(changed_files(&items), 2);
    }

    #[test]
    fn a_command_that_goes_on_is_named() {
        let (own, of_agent) = ((None, "npm run dev"), (Some("helper"), "npm test -- --watch"));
        let said = |commands: &[(Option<&str>, &str)]| goes_on(commands).unwrap_or_default();
        let text = |line: &str, whole: &str| (line.to_string(), whole.to_string());
        assert_eq!(goes_on(&[]), None);
        assert_eq!(said(&[own]), text("Still running: npm run dev", "npm run dev"));
        assert_eq!(
            said(&[of_agent]),
            text(
                "Still running, from the agent \"helper\": npm test -- --watch",
                "Agent \"helper\": npm test -- --watch"
            )
        );
        assert_eq!(
            said(&[own, of_agent]),
            text(
                "Still running: 2 commands",
                "npm run dev\nAgent \"helper\": npm test -- --watch"
            )
        );
        // The line has one line, and the command is seen on it.
        assert_eq!(
            said(&[(Some("Start the server of the shop and keep it"), "cd web\nnpm start")]),
            text(
                "Still running, from the agent \"Start the server of the…\": cd web …",
                "Agent \"Start the server of the shop and keep it\": cd web\nnpm start"
            )
        );
        // A long script fits into the window.
        let script = |lines: usize| vec!["echo"; lines].join("\n");
        assert_eq!(said(&[(None, &script(24))]).1, script(24));
        assert_eq!(said(&[(None, &script(25))]).1, script(24) + "\n…");
    }
}
