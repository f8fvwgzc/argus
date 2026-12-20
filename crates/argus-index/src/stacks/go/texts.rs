//! Strings: what a literal, a constant, a `+` or `fmt.Sprintf` puts together.

use super::syntax::{field, unquote, unwrap};
use super::walk::{is_plain_name, Call, Reader, Value};
use crate::facts::{push_text, sql_refs, template_key, Piece, SqlRef};
use argus_core::SymbolRec;
use std::collections::HashSet;
use tree_sitter::Node;

/// A name as it goes into a fact, with a `${...}` hole for what is not known.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Key {
    pub text: String,
    pub literal: bool,
}

/// What became of a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    /// Nothing that was seen. It may still go to a database somewhere else.
    Open,
    /// A part of a longer string, which is the one to look at.
    Merged,
    /// Run as SQL.
    Run,
    /// Printed, logged, an error: no statement even when it reads like one.
    Shown,
}

/// One string that is written in the file, with everything that is added to it.
#[derive(Debug)]
pub(super) struct Written<'a> {
    pub pieces: Vec<Piece>,
    /// The pieces up to here are always in it; those after it only sometimes.
    always: Option<usize>,
    /// Where it starts in the file, in bytes.
    pub start: usize,
    pub lines: (i64, i64),
    /// Its lines in the file are the lines of the text (a string in backticks).
    pub raw: bool,
    pub owner: &'a SymbolRec,
    /// The function it is written in, "" outside of one.
    pub function: &'a str,
    /// The variable or constant it is the value of.
    pub variable: &'a str,
    pub top_level: bool,
    /// It is written behind a condition.
    pub conditional: bool,
    /// It is written in a function that takes a migration back.
    pub down: bool,
    pub used: Use,
    /// The function and the lines of the first call it was given to that is not known.
    pub given: Option<(&'a SymbolRec, (i64, i64))>,
    /// Something else can be in its place: a variable of the package, or a part
    /// that is one of several.
    pub may_change: bool,
    /// Another name stands for it too, so nothing may be added to it in place.
    pub shared: bool,
    refs: Option<std::rc::Rc<Vec<(SqlRef, bool)>>>,
}

/// The strings a value can be, by their number in `Reader::texts`.
#[derive(Debug, Clone)]
pub(super) struct Text {
    pub ids: Vec<usize>,
    /// It is this string and no other one.
    pub certain: bool,
}

/// More strings than this for one variable are not followed.
const MAX_CHOICES: usize = 8;

/// So many bytes of strings are copied into other strings for one file. A long
/// constant that is used a thousand times must not cost a thousand times its length.
const MAX_COPIED: usize = 4 * 1024 * 1024;

/// What one string gives to a longer one.
#[derive(Debug, Clone, Default)]
struct Part {
    pieces: Vec<Piece>,
    /// It is this string and no other one.
    certain: bool,
    always: Option<usize>,
    raw: bool,
    /// The line it starts on.
    line: Option<i64>,
}

impl Part {
    fn length(&self) -> usize {
        self.pieces.iter().map(piece_length).sum()
    }
}

impl Text {
    pub fn empty() -> Text {
        Text {
            ids: Vec::new(),
            certain: true,
        }
    }

    fn one(id: usize) -> Text {
        Text {
            ids: vec![id],
            certain: true,
        }
    }

    /// Every string of a list, one after the other: each of them is used.
    pub fn each_of(ids: &[usize]) -> Text {
        Text {
            ids: ids.to_vec(),
            certain: true,
        }
    }

    /// This string or the other one.
    pub fn or(mut self, other: Text) -> Text {
        for id in other.ids {
            if !self.ids.contains(&id) && self.ids.len() < MAX_CHOICES {
                self.ids.push(id);
            }
        }
        self.certain = self.certain && other.certain && self.ids.len() < 2;
        self
    }
}

impl<'a> Reader<'a> {
    fn add_text(&mut self, pieces: Vec<Piece>, node: Node<'a>, raw: bool) -> usize {
        let function = self.named_frame();
        self.texts.push(Written {
            pieces,
            always: None,
            start: node.start_byte(),
            lines: self.lines(node),
            raw,
            owner: self.owner(),
            function: function.map_or("", |f| f.name),
            variable: "",
            top_level: self.is_top_level(),
            conditional: self.conditions > 0,
            down: self.frame().is_some_and(|f| f.down),
            used: Use::Open,
            given: None,
            may_change: false,
            shared: false,
            refs: None,
        });
        self.texts.len() - 1
    }

    /// The value of a string literal.
    pub fn write(&mut self, literal: Node<'a>) -> Text {
        let mut pieces = Vec::new();
        push_text(&mut pieces, &unquote(self.text(literal)));
        Text::one(self.add_text(pieces, literal, literal.kind() == "raw_string_literal"))
    }

    /// A text the language knows and nobody wrote here (`http.MethodGet`).
    pub fn constant(&mut self, node: Node<'a>, text: &str) -> Value<'a> {
        let id = self.add_text(vec![Piece::Text(text.to_string())], node, false);
        self.texts[id].used = Use::Shown;
        Value::Text(Text::one(id))
    }

    /// What a value stands for in a name: its text, or a hole.
    pub fn key(&self, value: &Value<'a>, node: Node<'a>) -> Key {
        let keys = self.keys(value, node);
        match <[Key; 1]>::try_from(keys) {
            Ok([key]) => key,
            Err(_) => self.hole_key(node),
        }
    }

    fn hole_key(&self, node: Node<'a>) -> Key {
        Key {
            text: format!("${{{}}}", self.hole(node)),
            literal: false,
        }
    }

    /// The same for a place that may have several names, one after the other:
    /// `for _, path := range []string{"/a", "/b"} { r.GET(path, list) }`.
    pub fn keys(&self, value: &Value<'a>, node: Node<'a>) -> Vec<Key> {
        let Value::Text(text) = value else {
            return vec![self.hole_key(node)];
        };
        if text.ids.is_empty() {
            return vec![self.hole_key(node)];
        }
        let each = text.ids.iter().map(|id| &self.texts[*id]);
        each.map(|written| Key {
            text: template_key(&written.pieces),
            literal: text.certain && written.is_fixed(),
        })
        .collect()
    }

    /// The text of a value when nothing in it is open.
    pub fn plain(&self, value: &Value<'a>) -> Option<String> {
        let Value::Text(text) = value else { return None };
        let [only] = text.ids.as_slice() else { return None };
        crate::facts::plain_text(&self.texts[*only].pieces)
    }

    /// How an expression is named inside `${...}`: as written when it is a name,
    /// otherwise only what it calls, because a `/` or `}` would break the key.
    pub fn hole(&self, node: Node<'a>) -> String {
        let node = unwrap(node);
        let text = self.text(node);
        if is_plain_name(text) {
            return text.to_string();
        }
        let function = field(node, "function").map_or("", |f| self.text(f));
        if is_plain_name(function) {
            format!("{function}()")
        } else {
            "...".to_string()
        }
    }

    /// Whether a string may still be copied; counts it when it may.
    fn may_copy(&mut self, id: usize) -> bool {
        let length: usize = self.texts[id].pieces.iter().map(piece_length).sum();
        self.copied += length;
        self.copied <= MAX_COPIED
    }

    /// What a value gives to a longer string, for each string it can be. A string
    /// nobody else uses is moved, so that a long chain of `+` costs its length once.
    fn parts_of(&mut self, value: &Value<'a>, node: Node<'a>) -> Vec<Part> {
        let hole = Part {
            pieces: vec![Piece::Hole(self.hole(node))],
            certain: true,
            ..Part::default()
        };
        let Value::Text(text) = value else {
            // `%d` of a number that is written.
            let number = unwrap(node);
            if number.kind() == "int_literal" {
                return vec![Part {
                    pieces: vec![Piece::Text(self.text(number).to_string())],
                    ..hole
                }];
            }
            return vec![hole];
        };
        if text.ids.is_empty() {
            return vec![Part {
                certain: true,
                ..Part::default()
            }];
        }
        let mut out = Vec::new();
        for id in text.ids.iter().copied() {
            if self.texts[id].shared && !self.may_copy(id) {
                out.push(hole.clone());
                continue;
            }
            let written = &mut self.texts[id];
            if written.used == Use::Open {
                written.used = Use::Merged;
            }
            out.push(Part {
                pieces: if written.shared {
                    written.pieces.clone()
                } else {
                    std::mem::take(&mut written.pieces)
                },
                certain: text.certain && !written.may_change,
                always: written.always,
                raw: written.raw,
                line: Some(written.lines.0),
            });
        }
        out
    }

    /// The only string of a value, or a hole.
    fn part_of(&mut self, value: &Value<'a>, node: Node<'a>) -> Part {
        let mut parts = self.parts_of(value, node);
        match parts.pop() {
            Some(part) if parts.is_empty() => part,
            _ => Part {
                pieces: vec![Piece::Hole(self.hole(node))],
                ..Part::default()
            },
        }
    }

    /// A string that starts with `part` and goes on with `pieces`.
    fn add_part(&mut self, part: Part, pieces: Vec<Piece>, node: Node<'a>) -> usize {
        let mut all = part.pieces;
        push_pieces(&mut all, pieces);
        let id = self.add_text(all, node, part.raw);
        self.texts[id].always = part.always;
        self.texts[id].may_change = !part.certain;
        if let Some(line) = part.line.filter(|l| *l >= self.lines(node).0) {
            self.texts[id].lines.0 = line;
        }
        id
    }

    /// `left + right`.
    pub fn concatenate(
        &mut self,
        node: Node<'a>,
        left: (Value<'a>, Node<'a>),
        right: (Value<'a>, Node<'a>),
    ) -> Value<'a> {
        let is_text = |v: &Value| matches!(v, Value::Text(_));
        if !is_text(&left.0) && !is_text(&right.0) {
            return Value::Unknown;
        }
        let mut lefts = self.parts_of(&left.0, left.1);
        let mut rights = self.parts_of(&right.0, right.1);
        let count = lefts.len().max(rights.len());
        let pairs: Vec<(Part, Part)> = if count == 1 {
            lefts.pop().zip(rights.pop()).into_iter().collect()
        } else if lefts.len().min(rights.len()) > 1 {
            // Which goes with which is not known.
            return Value::Unknown;
        } else {
            // `"DELETE FROM " + table` for each of a list of tables.
            let one = if lefts.len() == 1 { &lefts } else { &rights };
            self.copied += count * one.iter().map(Part::length).sum::<usize>();
            if self.copied > MAX_COPIED {
                return Value::Unknown;
            }
            let nth = |parts: &[Part], i: usize| parts.get(i).or(parts.first()).cloned();
            (0..count).filter_map(|i| nth(&lefts, i).zip(nth(&rights, i))).collect()
        };
        let mut out = Text::empty();
        for (mut part, more) in pairs {
            if !more.certain || more.always.is_some() {
                part.always.get_or_insert(part.pieces.len());
            }
            out.ids.push(self.add_part(part, more.pieces, node));
        }
        Value::Text(out)
    }

    /// `text += more`.
    pub fn append(&mut self, mut text: Text, more: &Value<'a>, node: Node<'a>, sometimes: bool) -> Text {
        let more = self.part_of(more, node);
        let sometimes = sometimes || !more.certain || more.always.is_some();
        if text.ids.is_empty() {
            let part = Part {
                certain: !sometimes,
                ..Part::default()
            };
            return Text {
                ids: vec![self.add_part(part, more.pieces, node)],
                certain: true,
            };
        }
        for id in &mut text.ids {
            if self.texts[*id].shared {
                if !self.may_copy(*id) {
                    continue;
                }
                let old = &mut self.texts[*id];
                if old.used == Use::Open {
                    old.used = Use::Merged;
                }
                let part = Part {
                    pieces: old.pieces.clone(),
                    certain: !old.may_change,
                    always: old.always,
                    raw: old.raw,
                    line: Some(old.lines.0),
                };
                let (start, lines) = (old.start, old.lines);
                *id = self.add_part(part, Vec::new(), node);
                (self.texts[*id].start, self.texts[*id].lines) = (start, lines);
            }
            let written = &mut self.texts[*id];
            written.refs = None;
            if sometimes {
                written.always.get_or_insert(written.pieces.len());
            }
            // Kept apart from what stands in front, which may be there always.
            written.pieces.extend(more.pieces.iter().cloned());
        }
        text
    }

    /// `fmt.Sprintf(format, ...)`: what is known goes in, the rest is a hole.
    pub fn formatted(&mut self, call: &Call<'a>) -> Value<'a> {
        let Some((format @ Value::Text(_), node)) = call.arg(0) else {
            return Value::Unknown;
        };
        let formats = self.parts_of(format, node);
        let given: Vec<Part> = call.each().skip(1).map(|(v, n)| self.part_of(v, n)).collect();
        let mut out = Text::empty();
        for format in formats {
            let mut certain = format.certain && format.always.is_none();
            let mut pieces = Vec::new();
            let mut next = 0;
            for piece in &format.pieces {
                let Piece::Text(text) = piece else {
                    pieces.push(piece.clone());
                    continue;
                };
                let mut rest = text.as_str();
                while let Some(at) = rest.find('%') {
                    push_text(&mut pieces, &rest[..at]);
                    let (verb, length) = verb(&rest[at..]);
                    rest = &rest[at + length..];
                    let Verb::Argument(index) = verb else {
                        push_text(&mut pieces, "%");
                        continue;
                    };
                    let index = index.unwrap_or(next);
                    next = index + 1;
                    let part = given.get(index).filter(|p| {
                        self.copied += p.length();
                        self.copied <= MAX_COPIED
                    });
                    match part {
                        Some(part) => {
                            certain &= part.certain && part.always.is_none();
                            push_pieces(&mut pieces, part.pieces.clone());
                        }
                        None => pieces.push(Piece::Hole("...".to_string())),
                    }
                }
                push_text(&mut pieces, rest);
            }
            let start = Part {
                pieces: Vec::new(),
                certain,
                always: None,
                ..format
            };
            out.ids.push(self.add_part(start, pieces, call.node));
        }
        Value::Text(out)
    }

    /// The tables a string names as SQL, and for each whether it is always there.
    pub fn tables_of(&mut self, id: usize) -> std::rc::Rc<Vec<(SqlRef, bool)>> {
        if let Some(refs) = &self.texts[id].refs {
            return refs.clone();
        }
        let written = &self.texts[id];
        let all = sql_refs(&written.pieces);
        let always: Option<HashSet<(String, bool)>> = written.always.map(|end| {
            let refs = sql_refs(&written.pieces[..end.min(written.pieces.len())]);
            refs.into_iter().map(|r| (r.table, r.write)).collect()
        });
        let fixed = !written.may_change;
        let refs: Vec<(SqlRef, bool)> = all
            .into_iter()
            .map(|r| {
                let sure = always
                    .as_ref()
                    .is_none_or(|known| known.contains(&(r.table.clone(), r.write)));
                let known = r.known;
                (r, sure && known && fixed)
            })
            .collect();
        let refs = std::rc::Rc::new(refs);
        self.texts[id].refs = Some(refs.clone());
        refs
    }
}

impl Written<'_> {
    /// It is this text, with nothing open in it.
    fn is_fixed(&self) -> bool {
        self.is_whole() && !self.may_change && self.pieces.iter().all(|p| matches!(p, Piece::Text(_)))
    }

    /// Nothing was added to it behind a condition.
    pub fn is_whole(&self) -> bool {
        self.always.is_none()
    }

    /// Whether it has a word of a statement about the schema.
    pub fn names_schema(&self) -> bool {
        self.pieces.iter().any(|p| {
            let Piece::Text(text) = p else { return false };
            let lower = text.to_ascii_lowercase();
            ["create ", "alter ", "drop ", "comment on", "create\n", "create\t"]
                .iter()
                .any(|w| lower.contains(w))
        })
    }

    /// Whether it starts like a statement, also one that names no table.
    pub fn starts_statement(&self) -> bool {
        let Some(Piece::Text(text)) = self.pieces.first() else {
            return false;
        };
        let word: String = text
            .trim_start()
            .chars()
            .take(MAX_WORD)
            .take_while(|c| c.is_ascii_alphabetic())
            .collect();
        STATEMENTS.contains(&word.to_ascii_uppercase().as_str())
    }
}

const MAX_WORD: usize = 10;

/// The words a statement starts with that names a table, or one about the schema.
const STATEMENTS: &[&str] = &[
    "ALTER", "COMMENT", "CREATE", "DELETE", "DROP", "INSERT", "SELECT", "TRUNCATE", "UPDATE", "WITH",
];

fn piece_length(piece: &Piece) -> usize {
    match piece {
        Piece::Text(t) | Piece::Hole(t) => t.len(),
    }
}

fn push_pieces(to: &mut Vec<Piece>, more: Vec<Piece>) {
    for piece in more {
        match piece {
            Piece::Text(t) => push_text(to, &t),
            hole => to.push(hole),
        }
    }
}

enum Verb {
    Percent,
    /// The argument it names (`%[2]s` is 1), or the next one.
    Argument(Option<usize>),
}

/// The verb at the start of `text`, which starts with `%`, and its length.
fn verb(text: &str) -> (Verb, usize) {
    let mut index = None;
    let mut chars = text.char_indices().skip(1).peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '%' => return (Verb::Percent, i + 1),
            '[' => {
                let end = text[i..].find(']').map(|e| i + e);
                if let Some(end) = end {
                    index = text[i + 1..end].parse::<usize>().ok().and_then(|n| n.checked_sub(1));
                    while chars.peek().is_some_and(|(j, _)| *j <= end) {
                        chars.next();
                    }
                }
            }
            '+' | '-' | '#' | ' ' | '0'..='9' | '.' | '*' => {}
            c => return (Verb::Argument(index), i + c.len_utf8()),
        }
    }
    (Verb::Percent, text.len())
}
