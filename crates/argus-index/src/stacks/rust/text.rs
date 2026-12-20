//! Expressions that are strings, taken apart into what is written and what only
//! a run of the program knows: literals, `concat!`, `format!`, `a + b`,
//! constants and variables of the file.

use super::names::{Names, VarKind};
use super::tree::{squeeze, At, Tree};
use crate::facts::{push_text, template_key, Piece};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// Stands in a text for a line break that the string does not have: a `\` at
/// the end of a line of a literal. It is a space to SQL and nothing to a path.
const FOLD: char = '\u{c}';

/// How many names are followed from one to the next.
const DEPTH: usize = 12;

/// What the text is read for. SQL keeps a constant that holds one word apart
/// (`FROM {TABLE}`), because the table is then not written in the statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum For {
    Sql,
    Key,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Text {
    pub pieces: Vec<Piece>,
    /// The line of the file each line of the text is written on.
    pub lines: Vec<i64>,
    /// Put together from several parts, or held by a variable.
    pub assembled: bool,
    /// The literals it was read from.
    pub literals: Vec<At>,
}

impl Text {
    fn push(&mut self, text: &str, lines: &[i64]) {
        if self.lines.is_empty() {
            self.lines.push(lines[0]);
        }
        self.lines.extend(&lines[1..]);
        push_text(&mut self.pieces, text);
    }

    fn hole(&mut self, expression: &str, line: i64) {
        if self.lines.is_empty() {
            self.lines.push(line);
        }
        self.pieces.push(Piece::Hole(expression.to_string()));
        self.assembled = true;
    }

    fn append(&mut self, other: &Text) {
        self.assembled |= !self.pieces.is_empty() || other.assembled;
        self.literals.extend(&other.literals);
        if other.lines.is_empty() {
            return;
        }
        if self.lines.is_empty() {
            self.lines.push(other.lines[0]);
        }
        self.lines.extend(&other.lines[1..]);
        for piece in &other.pieces {
            match piece {
                Piece::Text(text) => push_text(&mut self.pieces, text),
                hole => self.pieces.push(hole.clone()),
            }
        }
    }

    /// The text when no part of it is missing.
    pub fn whole(&self) -> Option<String> {
        crate::facts::plain_text(&self.pieces).map(|t| t.replace(FOLD, ""))
    }

    /// As the key of a fact, `${...}` where a part is not known, and whether it
    /// is written out in one place.
    pub fn key(&self) -> (String, bool) {
        (template_key(&self.pieces).replace(FOLD, ""), !self.assembled)
    }

    /// What it costs to copy the text.
    fn size(&self) -> usize {
        let words = self.pieces.iter().map(|p| match p {
            Piece::Text(t) | Piece::Hole(t) => t.len() / 16 + 1,
        });
        words.sum::<usize>() + self.lines.len()
    }

    pub fn has_hole(&self) -> bool {
        self.pieces.iter().any(|p| matches!(p, Piece::Hole(_)))
    }

    /// The text for the reader of DDL: the lines of the file are its lines, and
    /// each unknown part is one word that [`Text::unmark`] knows again.
    pub fn marked(&self) -> String {
        let mut out = String::new();
        for (i, piece) in self.pieces.iter().enumerate() {
            match piece {
                Piece::Text(text) => out.push_str(text),
                Piece::Hole(_) => out.push_str(&format!("{MARK}{i}__")),
            }
        }
        out.replace(FOLD, "\n")
    }

    /// Writes the `${...}` of the unknown parts back into a name read from
    /// [`Text::marked`]. `None` when it has none.
    pub fn unmark(&self, name: &str) -> Option<String> {
        if !name.contains(MARK) {
            return None;
        }
        let mut out = String::new();
        let mut rest = name;
        while let Some(start) = rest.find(MARK) {
            out.push_str(&rest[..start]);
            rest = &rest[start + MARK.len()..];
            let number = rest.bytes().take_while(u8::is_ascii_digit).count();
            let hole = rest[..number].parse::<usize>().ok().and_then(|i| self.pieces.get(i));
            if let Some(Piece::Hole(expression)) = hole {
                out.push_str(&format!("${{{expression}}}"));
            }
            rest = rest[number..].strip_prefix("__").unwrap_or(&rest[number..]);
        }
        out.push_str(rest);
        Some(out)
    }

    /// The file's line for a line of the text, counted from 0.
    pub fn line(&self, index: i64) -> i64 {
        let last = self.lines.last().copied().unwrap_or(1);
        usize::try_from(index)
            .ok()
            .and_then(|i| self.lines.get(i).copied())
            .unwrap_or(last)
    }
}

const MARK: &str = "argus_hole_";

type Known = HashMap<(At, For), Option<Rc<Text>>>;

/// Reads strings, with a limit on the whole work: names that hold names can
/// double a text at every step.
pub(super) struct Strings<'a, 't> {
    tree: &'t Tree<'a>,
    names: &'t Names,
    left: Cell<usize>,
    constants: RefCell<Known>,
}

/// Macros whose first string is a template with `{}`.
fn is_template_macro(name: &str) -> bool {
    matches!(
        name,
        "format" | "format_args" | "formatcp" | "formatdoc" | "const_format" | "format_compact"
    )
}

impl<'a, 't> Strings<'a, 't> {
    pub fn new(tree: &'t Tree<'a>, names: &'t Names) -> Strings<'a, 't> {
        Strings {
            tree,
            names,
            left: Cell::new(tree.len() * 64 + 100_000),
            constants: RefCell::new(HashMap::new()),
        }
    }

    /// The string `at` stands for, or `None` when it is none this file spells out.
    pub fn of(&self, at: At, want: For) -> Option<Text> {
        let mut text = Text::default();
        self.add(at, want, 0, &mut text).then_some(text)
    }

    /// The key of a fact written at `at`.
    pub fn key(&self, at: At) -> Option<(String, bool)> {
        self.of(at, For::Key).map(|t| t.key())
    }

    /// The value of a constant or variable named in a hole, when it is one word.
    pub fn word(&self, expression: &str, at: At) -> Option<String> {
        let name = expression.trim().trim_start_matches('&');
        let name = name.strip_prefix("self::").unwrap_or(name);
        let value = self.value_of(name, at)?.0;
        self.of(value, For::Key)?.whole()
    }

    /// Whether `at` is written as a string in place.
    pub fn is_literal(&self, at: At) -> bool {
        matches!(self.tree.kind(at), "string_literal" | "raw_string_literal")
    }

    /// Where the value of a name is written, and whether the name can have no
    /// other value.
    fn value_of(&self, name: &str, at: At) -> Option<(At, bool)> {
        if name.contains("::") {
            let path = self.names.expand(self.tree, name, at);
            return self
                .names
                .member(self.tree, name, at)
                .or_else(|| self.names.member(self.tree, &path, at))
                .map(|v| (v, true));
        }
        let var = &self.names.vars.get(self.names.vars.find(name, at)?).value;
        if var.maybe {
            return None;
        }
        Some((var.value?, var.kind == VarKind::Constant))
    }

    fn spend(&self, amount: usize) -> bool {
        let left = self.left.get();
        self.left.set(left.saturating_sub(amount));
        left > amount
    }

    /// Appends the string at `at`. False, with nothing added, when it is none.
    fn add(&self, at: At, want: For, depth: usize, out: &mut Text) -> bool {
        if depth > DEPTH || !self.spend(1) {
            return false;
        }
        let tree = self.tree;
        let at = tree.strip(at);
        match tree.kind(at) {
            "string_literal" | "raw_string_literal" => {
                let (value, lines) = decode(tree.text(at), tree.get(at).lines.0);
                if !self.spend(value.len() / 16 + 1) {
                    return false;
                }
                out.assembled |= !out.pieces.is_empty();
                out.push(&value, &lines);
                out.literals.push(at);
                true
            }
            "identifier" | "scoped_identifier" => self.add_named(&squeeze(tree.text(at)), at, want, depth, out),
            "binary_expression" => self.add_sum(at, want, depth, out),
            "macro_invocation" => self.add_macro(at, want, depth, out),
            "call_expression" => self.add_call(at, want, depth, out),
            _ => false,
        }
    }

    /// A constant or a variable.
    fn add_named(&self, name: &str, at: At, want: For, depth: usize, out: &mut Text) -> bool {
        let Some((value, constant)) = self.value_of(name, at) else {
            return false;
        };
        if constant {
            let known = self.constants.borrow().get(&(value, want)).cloned();
            let known = known.unwrap_or_else(|| {
                let mut text = Text::default();
                let text = self.add(value, want, depth + 1, &mut text).then(|| Rc::new(text));
                self.constants.borrow_mut().insert((value, want), text.clone());
                text
            });
            let Some(text) = known.filter(|t| self.spend(t.size())) else {
                return false;
            };
            out.append(&text);
            return true;
        }
        let mut text = Text::default();
        if !self.add(value, want, depth + 1, &mut text) {
            return false;
        }
        text.assembled = true;
        out.append(&text);
        true
    }

    /// `a + &b + "c"`, when one of them is a string.
    fn add_sum(&self, at: At, want: For, depth: usize, out: &mut Text) -> bool {
        let tree = self.tree;
        let mut operands = Vec::new();
        let mut left = at;
        while tree.kind(left) == "binary_expression" {
            let (Some(l), Some(r)) = (tree.child(left, "left"), tree.child(left, "right")) else {
                return false;
            };
            let between = tree.span(l, r);
            let sign = between
                .get(tree.text(l).len()..between.len() - tree.text(r).len())
                .unwrap_or("");
            if !sign.contains('+') {
                return false;
            }
            operands.push(r);
            left = tree.strip(l);
        }
        operands.push(left);
        let mut text = Text::default();
        for operand in operands.iter().rev() {
            if !self.add(*operand, want, depth + 1, &mut text) {
                text.hole(&one_line(tree.text(*operand)), tree.get(*operand).lines.0);
            }
        }
        if text.literals.is_empty() {
            return false;
        }
        out.append(&text);
        true
    }

    fn add_macro(&self, at: At, want: For, depth: usize, out: &mut Text) -> bool {
        let tree = self.tree;
        let (Some(name), Some(tokens)) = (
            tree.child(at, "macro"),
            tree.children(at).find(|c| tree.kind(*c) == "token_tree"),
        ) else {
            return false;
        };
        self.add_macro_tokens(super::tree::last_segment(tree.text(name)), tokens, want, depth, out)
    }

    fn add_macro_tokens(&self, name: &str, tokens: At, want: For, depth: usize, out: &mut Text) -> bool {
        match name {
            "concat" | "concatcp" | "indoc" => {
                let mut text = Text::default();
                for group in self.tree.groups(tokens) {
                    self.add_tokens(&group, want, depth, &mut text);
                }
                if text.literals.is_empty() {
                    return false;
                }
                out.append(&text);
                true
            }
            _ if is_template_macro(name) => self.add_template(tokens, want, depth, out),
            _ => false,
        }
    }

    /// One argument of a macro: a string, a name, another macro, or a hole.
    fn add_tokens(&self, group: &[At], want: For, depth: usize, out: &mut Text) {
        let tree = self.tree;
        let group = match group {
            [sign, rest @ ..] if tree.kind(*sign) == "&" => rest,
            all => all,
        };
        let Some(first) = group.first().copied() else { return };
        let line = tree.get(first).lines.0;
        let known = match group {
            [one] if self.is_literal(*one) => self.add(*one, want, depth + 1, out),
            [one] if matches!(tree.kind(*one), "integer_literal" | "boolean_literal") => {
                out.push(tree.text(*one), &[line]);
                true
            }
            [one] if tree.kind(*one) == "identifier" => self.add_word(tree.text(*one), first, want, depth, out),
            [name, sign, tokens] if tree.kind(*sign) == "!" && tree.kind(*tokens) == "token_tree" => {
                self.add_macro_tokens(tree.text(*name), *tokens, want, depth + 1, out)
            }
            many if many.len() > 1 && tree.joined(many).contains("::") => {
                self.add_word(&tree.joined(many), first, want, depth, out)
            }
            _ => false,
        };
        if !known {
            out.hole(&one_line(tree.span(first, group[group.len() - 1])), line);
        }
    }

    /// A name inside a template: what it holds, when that is a string, but for
    /// SQL not when it is one word.
    fn add_word(&self, name: &str, at: At, want: For, depth: usize, out: &mut Text) -> bool {
        let mut text = Text::default();
        if !self.add_named(name, at, want, depth, &mut text) {
            return false;
        }
        if want == For::Sql && text.whole().is_some_and(|t| !t.trim().contains(char::is_whitespace)) {
            return false;
        }
        out.append(&text);
        out.assembled = true;
        true
    }

    /// `format!("/orders/{}/{item}", id)`.
    fn add_template(&self, tokens: At, want: For, depth: usize, out: &mut Text) -> bool {
        let tree = self.tree;
        let groups = tree.groups(tokens);
        let mut template = Text::default();
        match groups.first() {
            Some(first) => self.add_tokens(first, For::Key, depth, &mut template),
            None => return false,
        }
        if template.literals.is_empty() || template.has_hole() {
            return false;
        }
        let mut named: HashMap<&str, &[At]> = HashMap::new();
        let mut positional: Vec<&[At]> = Vec::new();
        for group in &groups[1..] {
            match group.as_slice() {
                [name, sign, rest @ ..] if tree.kind(*sign) == "=" && !rest.is_empty() => {
                    named.insert(tree.text(*name), rest);
                }
                other => positional.push(other),
            }
        }
        let Some(written) = crate::facts::plain_text(&template.pieces) else {
            return false;
        };
        let mut text = Text {
            literals: template.literals.clone(),
            ..Text::default()
        };
        let mut line = 0;
        let mut next = 0;
        for part in template_parts(&written) {
            let now = template.line(line);
            match part {
                Part::Text(words) => {
                    let breaks = words.matches(['\n', FOLD]).count() as i64;
                    let lines: Vec<i64> = (line..=line + breaks).map(|l| template.line(l)).collect();
                    text.push(&words, &lines);
                    line += breaks;
                }
                Part::Hole(name) => {
                    let group = match name.parse::<usize>() {
                        Ok(index) => positional.get(index).copied(),
                        Err(_) if name.is_empty() => {
                            next += 1;
                            positional.get(next - 1).copied()
                        }
                        Err(_) => named.get(name.as_str()).copied(),
                    };
                    match group {
                        Some(group) => self.add_tokens(group, want, depth, &mut text),
                        None if self.add_word(&name, tokens, want, depth, &mut text) => {}
                        None => text.hole(&name, now),
                    }
                }
            }
        }
        text.assembled |= groups.len() > 1 || written.contains('{');
        out.append(&text);
        true
    }

    /// Calls that hand the string on: `"x".to_string()`, `String::from("x")`.
    fn add_call(&self, at: At, want: For, depth: usize, out: &mut Text) -> bool {
        let tree = self.tree;
        let Some(callee) = tree.callee(at) else { return false };
        let arguments = tree.arguments(at);
        if tree.kind(callee) == "field_expression" {
            let (Some(value), Some(method)) = (tree.child(callee, "value"), tree.child(callee, "field")) else {
                return false;
            };
            return match (tree.text(method), arguments.as_slice()) {
                (
                    "to_string" | "to_owned" | "into" | "as_str" | "clone" | "as_ref" | "trim" | "unwrap" | "parse"
                    | "into_owned" | "as_bytes" | "to_vec",
                    [],
                ) => self.add(value, want, depth + 1, out),
                ("expect" | "context" | "unwrap_or_default", _) => self.add(value, want, depth + 1, out),
                // `Url::join`: what is written is a path below an address.
                ("join", [path]) if want == For::Key => {
                    let mut below = Text::default();
                    if !self.add(*path, want, depth + 1, &mut below) {
                        return false;
                    }
                    let mut text = Text::default();
                    if !self.add(value, want, depth + 1, &mut text) {
                        text.hole(&one_line(tree.text(value)), tree.get(value).lines.0);
                    }
                    let written = below.key().0;
                    let ends = matches!(text.pieces.last(), Some(Piece::Text(t)) if t.ends_with('/'));
                    let line = tree.get(*path).lines.0;
                    if !ends && !written.starts_with('/') {
                        text.push("/", &[line]);
                    }
                    text.append(&below);
                    text.assembled = true;
                    out.append(&text);
                    true
                }
                _ => false,
            };
        }
        let path = squeeze(tree.text(callee));
        match (path.as_str(), arguments.as_slice()) {
            (
                "String::from"
                | "Url::parse"
                | "reqwest::Url::parse"
                | "url::Url::parse"
                | "Uri::from_static"
                | "Cow::from"
                | "Cow::Borrowed"
                | "ShortString::from"
                | "Uri::try_from"
                | "AssertSqlSafe"
                | "sqlx::AssertSqlSafe",
                [value],
            ) => self.add(*value, want, depth + 1, out),
            // `url("/orders")`: a function of the project that puts an address
            // in front, as far as one can tell.
            (_, [value]) if want == For::Key && self.is_literal(tree.strip(*value)) => {
                let mut below = Text::default();
                if !self.add(*value, want, depth + 1, &mut below) || !below.key().0.starts_with('/') {
                    return false;
                }
                let mut text = Text::default();
                text.hole(&one_line(tree.text(callee)), tree.get(callee).lines.0);
                text.append(&below);
                out.append(&text);
                true
            }
            _ => false,
        }
    }
}

enum Part {
    Text(String),
    Hole(String),
}

/// A template of `format!` cut at its `{...}`.
fn template_parts(template: &str) -> Vec<Part> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                text.push('{');
            }
            '}' => {
                if chars.peek() == Some(&'}') {
                    chars.next();
                }
                text.push('}');
            }
            '{' => {
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                let inner: String = chars.by_ref().take_while(|c| *c != '}').collect();
                let name = inner.split(':').next().unwrap_or("").trim();
                parts.push(Part::Hole(name.to_string()));
            }
            _ => text.push(c),
        }
    }
    if !text.is_empty() {
        parts.push(Part::Text(text));
    }
    parts
}

/// Source text on one line, cut at 80 characters.
pub(super) fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(80).collect()
}

/// What a literal stands for, and the line of the file each of its lines is on.
fn decode(written: &str, first_line: i64) -> (String, Vec<i64>) {
    let mut lines = vec![first_line];
    let mut line = first_line;
    let (body, raw) = match written.find('"') {
        Some(open) => {
            let hashes = written[..open].matches('#').count();
            let close = written.len().saturating_sub(hashes + 1).max(open + 1);
            (
                written.get(open + 1..close).unwrap_or(""),
                written[..open].contains('r'),
            )
        }
        None => ("", true),
    };
    let mut out = String::with_capacity(body.len());
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\n' {
            line += 1;
            lines.push(line);
            out.push(c);
            continue;
        }
        if c != '\\' || raw {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => {
                lines.push(line);
                out.push('\n');
            }
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('x') => {
                let digits: String = chars.by_ref().take(2).collect();
                out.extend(u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32));
            }
            Some('u') => {
                let digits: String = chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                out.extend(
                    u32::from_str_radix(&digits.replace('_', ""), 16)
                        .ok()
                        .and_then(char::from_u32),
                );
            }
            // The line break and the spaces after it are not in the string.
            Some(c @ ('\n' | '\r')) => {
                let mut breaks = i64::from(c == '\n');
                while let Some(space) = chars.peek().copied().filter(|c| c.is_whitespace()) {
                    breaks += i64::from(space == '\n');
                    chars.next();
                }
                line += breaks;
                lines.push(line);
                out.push(FOLD);
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    (out, lines)
}
