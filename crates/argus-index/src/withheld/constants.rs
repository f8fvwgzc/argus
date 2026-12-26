//! The constants of a program: `SECRET_KEY = os.getenv("SECRET_KEY", "...")` of Python and
//! `const DATABASE = { password: "..." }` of JavaScript. The line of a constant stands in lists and
//! answers as the signature of a function does, so a text in its value that can be a secret is left
//! out there as in a file of settings. A program also has names, rules and messages about secrets,
//! and those are shown. Who asks for the lines of the file gets them as they are.

use super::{names, values, withhold, NOT_SHOWN};
use crate::BODY_CAP;
use std::borrow::Cow;
use std::ops::Range;
use tree_sitter::Node;

/// A file where a value has a name in front of it too.
const LIKE_SETTINGS: &str = "constants.toml";
/// A name that says nothing about its value.
const PLAIN: &str = "text";
/// Calls that hand a text on, or take it when a setting is not there: `os.getenv("KEY", "...")`,
/// `new TextEncoder().encode("...")`. What others are given is mostly a rule or a message:
/// `z.string().min(8, "At least 8 letters")`.
const HANDS_ON: &str = "getenv get env config field secretstr default str bytes bytearray encode decode from \
    b64encode b64decode btoa atob";
/// No name of such a call is longer.
const LONGEST_CALL: usize = 40;

/// The texts of a constant that can be a secret: where they stand, and what is shown there.
#[derive(Debug, Default)]
pub(crate) struct Secrets(Vec<(Range<usize>, String)>);

impl Secrets {
    /// Reads `value`, or the whole assignment of it, as far as a body is kept. Several names can
    /// share one: `const [user, password] = [...]`. The one that says the most speaks for all.
    pub(crate) fn of(names: &[&str], value: Node, src: &[u8]) -> Secrets {
        let written = |node: Node| String::from_utf8_lossy(&src[node.byte_range()]);
        let mut found = Vec::new();
        let end = value.start_byte() + BODY_CAP;
        let name = names
            .iter()
            .max_by_key(|name| (names::key(name), names::is_webhook(name)));
        // What the texts are the value of: `DATABASE.password`.
        let mut places = vec![name.map_or("", |name| *name).to_string()];
        // Each with its place, and whether it is given to a call that makes something else of it.
        let mut nodes = vec![(value, 0, false)];
        while let Some((node, place, is_given)) = nodes.pop().filter(|(node, ..)| node.start_byte() < end) {
            let field = |name: &str| node.child_by_field_name(name);
            match node.kind() {
                "string" | "template_string" => {
                    let text = written(node);
                    let setting = match is_said(&text, is_given) {
                        true => PLAIN,
                        false => &places[place],
                    };
                    let shown = without_secret(setting, &text);
                    found.extend(shown.map(|shown| (node.byte_range(), shown)));
                }
                // `{"password": "..."}`, `connect(password="...")`
                "pair" | "keyword_argument" => {
                    let key = field("key").or_else(|| field("name")).map(written).unwrap_or_default();
                    let key = key.trim_matches(['"', '\'']).replace(|c| !is_of_name(c), "_");
                    let is_given = is_given && names::key(&key) <= names::Says::About;
                    nodes.extend(field("value").map(|value| (value, places.len(), is_given)));
                    places.push(format!("{}.{key}", places[place]));
                }
                // The name in `os.environ["API_KEY"]` is no value.
                "subscript" | "subscript_expression" => {
                    let of = field("value").or_else(|| field("object"));
                    nodes.extend(of.map(|of| (of, place, is_given)));
                }
                "call" | "call_expression" | "new_expression" => {
                    let called = field("function").or_else(|| field("constructor"));
                    let hands_on = called.is_some_and(|called| {
                        // A long chain of calls is read once, not again for each of them.
                        let from = called.start_byte().max(called.end_byte().saturating_sub(LONGEST_CALL));
                        let name = String::from_utf8_lossy(&src[from..called.end_byte()]).to_ascii_lowercase();
                        let last = name.rsplit(|c| !is_of_name(c)).next().unwrap_or("");
                        names::is_one_of(HANDS_ON, last)
                    });
                    nodes.extend(field("arguments").map(|given| (given, place, is_given || !hands_on)));
                    nodes.extend(called.map(|called| (called, place, is_given)));
                }
                // What `MODE == "token"` asks for.
                "comparison_operator" => {}
                "binary_expression" if field("operator").is_some_and(|sign| compares(&written(sign))) => {}
                _ => {
                    let mut c = node.walk();
                    let inside: Vec<Node> = node.named_children(&mut c).collect();
                    nodes.extend(inside.into_iter().rev().map(|inside| (inside, place, is_given)));
                }
            }
        }
        Secrets(found)
    }

    /// The source from `from` to `to` without them.
    pub(crate) fn left_out<'s>(&self, from: usize, to: usize, src: &'s [u8]) -> Cow<'s, [u8]> {
        let mut shown = Vec::new();
        let mut at = from;
        for (range, text) in self
            .0
            .iter()
            .filter(|(range, _)| from <= range.start && range.end <= to)
        {
            shown.extend_from_slice(&src[at..range.start]);
            shown.extend_from_slice(text.as_bytes());
            at = range.end;
        }
        match at == from {
            true => Cow::Borrowed(&src[from..to]),
            false => {
                shown.extend_from_slice(&src[at..to]);
                Cow::Owned(shown)
            }
        }
    }
}

fn is_of_name(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

fn compares(sign: &str) -> bool {
    matches!(
        sign,
        "==" | "===" | "!=" | "!==" | "<" | ">" | "<=" | ">=" | "in" | "instanceof"
    )
}

/// Whether a text in quotes speaks of a secret and is none: a name of one (`"access_token"`,
/// `"secrets:read"`), or a sentence. What a call is given can also be two words, or a pattern.
fn is_said(written: &str, is_given: bool) -> bool {
    let text = written.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let text = text.trim_matches(['"', '\'', '`']);
    let is_pattern = || text.contains(['^', '$', '\\', '(', '[', '*', '+', '?']);
    values::is_sentence(text)
        || is_given && text.contains(char::is_whitespace)
        || values::is_wordy(text) && (names::tells_of_secret(text) || is_given && is_pattern())
}

/// A text in quotes as it is shown when a setting is given it. `None` when all of it may be.
fn without_secret(setting: &str, written: &str) -> Option<String> {
    // The letters of `rb"..."` stay.
    let (letters, text) = written.split_at(written.find(['"', '\'', '`']).unwrap_or(0));
    let template = text
        .strip_prefix('`')
        .map(|text| text.strip_suffix('`').unwrap_or(text));
    let front = format!("{setting} = ");
    let line = match template {
        // It can go over lines and have quotes in it.
        Some(template) => format!("{front}'''{template}'''"),
        None => format!("{front}{text}"),
    };
    let Cow::Owned(shown) = withhold(LIKE_SETTINGS, &line) else {
        return None;
    };
    let shown = match template {
        Some(_) => format!("`{NOT_SHOWN}`"),
        None => shown.strip_prefix(&front).unwrap_or(NOT_SHOWN).to_string(),
    };
    Some(format!("{letters}{shown}"))
}
