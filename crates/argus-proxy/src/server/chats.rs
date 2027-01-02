//! The chats as one list: those with Codex, which Codex keeps (`argus-chat`), and those of Argus's
//! own agent with a model of this computer, which the board keeps. A chat belongs to the agent it
//! began with. Its id says which one that is, and for a new one its model does.

use super::Daemon;
use anyhow::Result;
use argus_board::{Board, ChatsAsk};
use argus_projects::Call;
use argus_providers::{ProviderId, Use, LOCAL};
use serde_json::{json, Value};
use std::cmp::Reverse;
use std::sync::Arc;

/// How a cursor of the list begins when there are chats of Argus's agent in it: up to which time
/// they were given. Codex's own one stands behind it.
const CURSOR: &str = "own.";

/// The time in `cursor` up to which the chats of Argus's agent were given, and Codex's part of it.
fn parted(cursor: Option<String>) -> (Option<i64>, Option<String>) {
    let parts = cursor.as_deref().and_then(|cursor| {
        let (until, codex) = cursor.strip_prefix(CURSOR)?.split_once('~')?;
        Some((until.parse().ok()?, codex.to_string()))
    });
    match parts {
        Some((until, codex)) => (Some(until), Some(codex)),
        None => (None, cursor),
    }
}

fn encoded(text: &str) -> String {
    let byte = |b: u8| match b {
        b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => char::from(b).to_string(),
        _ => format!("%{b:02X}"),
    };
    text.bytes().map(byte).collect()
}

/// `query` with another cursor.
fn with_cursor(query: &str, cursor: Option<&str>) -> String {
    let others = query
        .split('&')
        .filter(|part| !part.is_empty() && !part.starts_with("cursor="));
    let cursor = cursor.map(|cursor| format!("cursor={}", encoded(cursor)));
    others.map(String::from).chain(cursor).collect::<Vec<_>>().join("&")
}

fn updated(chat: &Value) -> i64 {
    chat["updated_at"].as_i64().unwrap_or_default()
}

/// A page of Codex's chats with those of `own`, the newest first. They come with the page that has
/// Codex's chats of their time; `until` is the time up to which an earlier page had them.
fn joined(mut page: Value, mut own: Vec<Value>, until: Option<i64>) -> Value {
    let next = page["next"].as_str().map(String::from);
    let Some(threads) = page["threads"].as_array_mut() else {
        return page;
    };
    let from = match next {
        // The list ends here: all that are left.
        None => i64::MIN,
        Some(_) => threads.iter().map(updated).min().unwrap_or(until.unwrap_or(i64::MAX)),
    };
    let is_first_of = |chat: &Value| until.is_none_or(|until| updated(chat) < until);
    let has_any = !own.is_empty();
    own.retain(|chat| is_first_of(chat) && updated(chat) >= from);
    threads.append(&mut own);
    threads.sort_by_key(|chat| Reverse(updated(chat)));
    if let Some(next) = next.filter(|_| has_any) {
        page["next"] = json!(format!("{CURSOR}{from}~{next}"));
    }
    page
}

impl Daemon {
    /// Answer `chat…`.
    pub(super) fn chat_api(self: &Arc<Self>, call: &Call) -> Result<Value> {
        let path: Vec<&str> = call.path.trim_end_matches('/').split('/').collect();
        let board: Arc<dyn argus_board::Host> = self.clone();
        let codex: Arc<dyn argus_chat::Host> = self.clone();
        match (call.method, &path[1..]) {
            (_, [id, ..]) if Board::has_chat(id) => self.board.chat(&board, call),
            ("GET", []) => {
                let mut said = self.local_models.of_chats(self.chats.handle(&codex, call)?);
                let own = self.board.recent_chats(&*board)?;
                if let Some(threads) = said["threads"].as_array_mut().filter(|_| !own.is_empty()) {
                    threads.extend(own);
                    threads.sort_by_key(|chat| Reverse(updated(chat)));
                }
                Ok(said)
            }
            ("POST", []) => match self.model_here(call.body) {
                Some(pick) => self.board.begin_chat(&board, pick, call),
                None => self.chats.handle(&codex, call),
            },
            ("GET", ["threads"]) => {
                call.only_local()?;
                let projects = call.param("project").filter(|ids| !ids.is_empty());
                let ask = ChatsAsk {
                    projects: projects.as_deref(),
                    search: &call.param("search").unwrap_or_default(),
                    archived: call.param("archived").is_some_and(|value| value == "1"),
                };
                let own = self.board.chats(&*board, &ask)?;
                let (until, cursor) = parted(call.param("cursor"));
                let query = with_cursor(call.query, cursor.as_deref());
                let call = Call { query: &query, ..*call };
                match self.chats.handle(&codex, &call) {
                    Ok(page) => Ok(joined(page, own, until)),
                    // Who works with the models of this computer needs no Codex. The page says what is
                    // the matter with it.
                    Err(error) if until.is_none() && (!own.is_empty() || !self.providers.near().is_empty()) => {
                        Ok(json!({ "threads": own, "next": null, "error": format!("{error:#}") }))
                    }
                    Err(error) => Err(error),
                }
            }
            _ => self.chats.handle(&codex, call),
        }
    }

    /// The model of this computer that a new chat is for: the one it names, or that of Codex's own
    /// settings when it names none.
    fn model_here(&self, body: &Value) -> Option<Use> {
        let text = |key: &str| body[key].as_str().unwrap_or("").trim().to_string();
        let model = match text("model") {
            model if model.is_empty() => {
                let home = argus_board::Host::codex_home(self);
                let set = argus_projects::own_model(&home, None).0?;
                let near = self.providers.near();
                near.iter().any(|near| near.model.id == set).then_some(set)?
            }
            model => model,
        };
        model.starts_with(LOCAL).then(|| Use {
            provider: ProviderId::Codex,
            model,
            effort: text("effort"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chats(times: &[i64]) -> Vec<Value> {
        times.iter().map(|at| json!({ "updated_at": at })).collect()
    }

    fn times(page: &Value) -> Vec<i64> {
        page["threads"].as_array().unwrap().iter().map(updated).collect()
    }

    #[test]
    fn each_chat_is_on_one_page_and_in_its_place() {
        let own = || chats(&[95, 60, 60, 10]);
        let first = joined(json!({ "threads": chats(&[90, 60]), "next": "a~b c" }), own(), None);
        assert_eq!(times(&first), [95, 90, 60, 60, 60]);
        let next = first["next"].as_str().unwrap();
        assert_eq!(next, "own.60~a~b c");
        let (until, cursor) = parted(Some(next.to_string()));
        assert_eq!((until, cursor.as_deref()), (Some(60), Some("a~b c")));
        // A page on which Codex found nothing moves nothing.
        let none = joined(json!({ "threads": [], "next": "c" }), own(), until);
        assert_eq!((times(&none), none["next"].as_str()), (vec![], Some("own.60~c")));
        let last = joined(json!({ "threads": chats(&[50]), "next": null }), own(), until);
        assert_eq!(times(&last), [50, 10]);
        assert!(last["next"].is_null());
    }

    #[test]
    fn without_own_chats_a_page_is_codexs() {
        let page = json!({ "threads": chats(&[90, 60]), "next": "a" });
        assert_eq!(joined(page.clone(), Vec::new(), None), page);
        assert_eq!(parted(Some("a".into())), (None, Some("a".to_string())));
        assert_eq!(parted(None), (None, None));
    }

    #[test]
    fn the_cursor_goes_to_codex_as_codex_gave_it() {
        let query = "project=p1&cursor=own.60~a&archived=1";
        assert_eq!(
            with_cursor(query, Some("a+/=")),
            "project=p1&archived=1&cursor=a%2B%2F%3D"
        );
        assert_eq!(with_cursor("", None), "");
    }
}
