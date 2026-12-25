//! What was written and not sent: the text, its pictures, and what was picked with them. A page goes
//! when the window closes and Argus stays in the menu bar, so [`ChatData`] has the drafts, and a page
//! shows one of them.
//!
//! [`ChatData`]: super::ChatData

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{App, Entity, SharedString, Window};
use gpui_component::input::TextareaState;

use super::model::Picks;
use super::pictures::{self, Pictures};
use super::start::Choice;
use crate::api::chat::Message;
use crate::ui::composer;

/// What stands in a message box. `P` is what can be picked beside it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft<P> {
    pub text: String,
    pub files: Vec<PathBuf>,
    pub picks: P,
}

impl<P> Draft<P> {
    /// What stands in this box now.
    pub fn of(input: &Entity<TextareaState>, pictures: &Entity<Pictures>, picks: P, cx: &App) -> Self {
        Self {
            text: input.read(cx).value().to_string(),
            files: pictures.read(cx).files().to_vec(),
            picks,
        }
    }

    /// Puts it into the box; what was picked comes back.
    pub fn show(
        self,
        input: &Entity<TextareaState>,
        pictures: &Entity<Pictures>,
        window: &mut Window,
        cx: &mut App,
    ) -> P {
        // The cursor stays where it is in a text that is there already.
        if input.read(cx).value() != self.text {
            composer::put(input, self.text, window, cx);
        }
        pictures.update(cx, |pictures, cx| pictures.set(self.files, cx));
        self.picks
    }

    /// Takes out what the daemon has. What was written after it stays.
    fn take_out(&mut self, message: &Message) {
        if let Some(rest) = after(&self.text, &message.text) {
            self.text = rest.to_string();
        }
        self.files = pictures::without(std::mem::take(&mut self.files), &message.images);
    }
}

impl Draft<Picks> {
    /// The daemon has this message, and the chat what was picked for it.
    pub fn sent(&mut self, message: &Message) {
        self.take_out(message);
        self.picks.sent(message);
    }
}

impl Draft<Choice> {
    /// The daemon has begun a chat with this message. What was chosen stays for the next chat.
    pub fn sent(&mut self, message: &Message) {
        self.take_out(message);
    }
}

/// The text after `message`; `None` when that is not what `text` begins with (any more).
fn after<'a>(text: &'a str, message: &str) -> Option<&'a str> {
    let rest = text.trim_start().strip_prefix(message)?;
    Some(rest.trim_start())
}

/// The drafts of the page that starts a chat, and of every chat.
#[derive(Debug, Default)]
pub struct Drafts {
    pub new: Draft<Choice>,
    chats: HashMap<SharedString, Draft<Picks>>,
}

impl Drafts {
    pub fn of(&self, id: &str) -> Draft<Picks> {
        self.chats.get(id).cloned().unwrap_or_default()
    }

    pub fn keep(&mut self, id: SharedString, draft: Draft<Picks>) {
        if draft == Draft::default() {
            self.chats.remove(&id);
        } else {
            self.chats.insert(id, draft);
        }
    }

    /// The daemon has a message; `None`: the one that began a chat.
    pub fn sent(&mut self, to: Option<&SharedString>, message: &Message) {
        let Some(id) = to else {
            return self.new.sent(message);
        };
        let mut draft = self.of(id);
        draft.sent(message);
        self.keep(id.clone(), draft);
    }

    /// The page that starts a chat opens the one it has begun. What was written there since goes along:
    /// the user is still writing. What was chosen stays for the next chat.
    pub fn begun(&mut self, id: SharedString) {
        let draft = Draft {
            text: std::mem::take(&mut self.new.text),
            files: std::mem::take(&mut self.new.files),
            picks: Picks::default(),
        };
        self.keep(id, draft);
    }

    /// The user goes on in the chat `to`, a copy of `from`.
    pub fn go_along(&mut self, from: &str, to: SharedString) {
        if let Some(draft) = self.chats.remove(from) {
            self.chats.insert(to, draft);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::chats::model::Pick;

    fn draft<P>(text: &str, files: &[&str], picks: P) -> Draft<P> {
        Draft {
            text: text.into(),
            files: files.iter().map(PathBuf::from).collect(),
            picks,
        }
    }

    fn message(text: &str, images: &[&str]) -> Message {
        Message {
            text: text.into(),
            images: images.iter().map(|path| path.to_string()).collect(),
            ..Default::default()
        }
    }

    fn picks(access: Option<&str>, model: Option<&str>) -> Picks {
        Picks {
            access: access.map(str::to_string),
            model: model.map(|model| Pick {
                model: model.into(),
                effort: "high".into(),
            }),
        }
    }

    #[test]
    fn what_was_written_to_a_chat_waits_for_it() {
        let mut drafts = Drafts::default();
        let written = draft("Go on with the tests\n", &["/a.png"], picks(Some("ask"), None));
        drafts.keep("a".into(), written.clone());
        drafts.keep("b".into(), draft("Why?", &[], Picks::default()));
        assert_eq!(drafts.of("a"), written);
        assert_eq!(drafts.of("a"), written, "a page that is made anew finds it too");
        assert_eq!(drafts.of("c"), Draft::default());
        drafts.keep("a".into(), Draft::default());
        assert_eq!(drafts.chats.len(), 1, "nothing is kept of an empty box");
        // A pick alone is worth keeping.
        drafts.keep("a".into(), draft("", &[], picks(None, Some("sol"))));
        assert_eq!(drafts.of("a").picks, picks(None, Some("sol")));
    }

    #[test]
    fn a_sent_message_leaves_nothing_behind() {
        let mut drafts = Drafts::default();
        let picked = picks(Some("ask"), Some("sol"));
        drafts.keep("a".into(), draft(" Why?\n", &["/a.png"], picked.clone()));
        let mut sent = message("Why?", &["/a.png"]);
        (sent.access, sent.model) = (Some("ask".into()), Some("sol".into()));
        drafts.sent(Some(&"a".into()), &sent);
        assert!(drafts.chats.is_empty());
        // Written and added while it was on its way; a pick that was not sent stays too.
        drafts.keep("a".into(), draft("Why?\n\nAnd now?", &["/a.png", "/b.png"], picked));
        drafts.sent(Some(&"a".into()), &message("Why?", &["/a.png"]));
        assert_eq!(
            drafts.of("a"),
            draft("And now?", &["/b.png"], picks(Some("ask"), Some("sol")))
        );
        drafts.sent(Some(&"b".into()), &message("Why?", &[]));
        assert_eq!(drafts.of("b"), Draft::default());
    }

    #[test]
    fn a_text_that_was_changed_on_its_way_stays() {
        assert_eq!(after("Why?", "Why?"), Some(""));
        assert_eq!(after("  Why?\n\nAnd now?", "Why?"), Some("And now?"));
        assert_eq!(after("Why not?", "Why?"), None);
        assert_eq!(after("", "Why?"), None);
    }

    #[test]
    fn the_message_that_begins_a_chat_leaves_the_page_that_starts_one() {
        let mut drafts = Drafts::default();
        drafts.keep("a".into(), draft("Fix the test", &[], Picks::default()));
        drafts.new = draft("Fix the test\n", &["/a.png"], Choice::default());
        drafts.sent(None, &message("Fix the test", &["/a.png"]));
        assert_eq!(drafts.new, Draft::default());
        assert_eq!(drafts.of("a").text, "Fix the test", "of another chat");
    }

    #[test]
    fn what_is_written_while_a_chat_begins_goes_along() {
        let mut drafts = Drafts {
            new: draft("Fix the test\nand the docs", &["/a.png", "/b.png"], Choice::default()),
            ..Default::default()
        };
        drafts.sent(None, &message("Fix the test", &["/a.png"]));
        drafts.begun("t1".into());
        assert_eq!(drafts.of("t1"), draft("and the docs", &["/b.png"], Picks::default()));
        assert_eq!(drafts.new, Draft::default(), "nothing stands in front of the next one");
        // Mostly there is nothing.
        drafts.begun("t2".into());
        assert_eq!(drafts.chats.len(), 1);
    }

    #[test]
    fn a_copy_of_a_chat_takes_the_draft_along() {
        let mut drafts = Drafts::default();
        let written = draft("Go on with the tests", &["/a.png"], picks(Some("ask"), None));
        drafts.keep("a".into(), written.clone());
        drafts.go_along("a", "copy".into());
        assert_eq!((drafts.of("copy"), drafts.of("a")), (written.clone(), Draft::default()));
        drafts.go_along("a", "copy".into());
        assert_eq!(drafts.of("copy"), written, "nothing was written there");
    }
}
