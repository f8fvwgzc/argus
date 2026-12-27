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

    /// The string that an argument of a macro stands for, in a statement.
    pub fn of_tokens(&self, tokens: &[At]) -> Text {
        let mut text = Text::default();
        self.add_tokens(tokens, For::Sql, 0, &mut text);
        text
    }

    /// The key of a fact written at `at`.
    pub fn key(&self, at: At) -> Option<(String, bool)> {
        self.of(at, For::Key).map(|t| t.key())
    }

    /// [`Strings::key`] for the tokens of an attribute or a macro: a string, a
    /// constant, `concat!(...)`; a hole for everything else.
    pub fn key_of_tokens(&self, tokens: &[At]) -> (String, bool) {
        let mut text = Text::default();
        self.add_tokens(tokens, For::Key, 0, &mut text);
        text.key()
    }

    /// The value of a constant or variable named in a hole, when it is one word.
    pub fn word(&self, expression: &str, at: At) -> Option<String> {
        let name = expression.trim().trim_start_matches('&');
        let name = name.strip_prefix("self::").unwrap_or(name);
        let value = self.value_of(name, at)?.0;
        self.of(value, For::Key)?.whole()
    }

    /// The names that a hole at the place of a table can stand for, and whether
    /// a constant or a variable holds just that word. What a call is given
    /// (`self.table("books")`), a field or a thing of a list is a word of which
    /// this file does not say that it is the name of a table.
    pub fn table_words(&self, expression: &str, at: At) -> (Vec<String>, bool) {
        if let Some(word) = self.word(expression, at) {
            return (vec![word], true);
        }
        let mut expression = expression.trim().trim_start_matches('&').to_string();
        for _ in 0..DEPTH {
            let Some(var) = self.names.vars.find(&expression, at) else {
                break;
            };
            let var = &self.names.vars.get(var).value;
            if let Some((list, place)) = var.each {
                return (self.words_of_list(list, place), false);
            }
            match var.value.filter(|_| !var.maybe) {
                Some(value) => expression = one_line(self.tree.text(value).trim_start_matches('&')),
                None => return (Vec::new(), false),
            }
        }
        (self.made(&expression, at, 0).into_iter().collect(), false)
    }

    /// What an expression at the place of a table makes, for a hole that is read
    /// at another place. With a sign in front it is not taken for what is written.
    pub fn guess(&self, expression: &str, at: At) -> String {
        match self.table_words(expression, at).0.as_slice() {
            [only] => format!("&\"{only}\""),
            _ => String::new(),
        }
    }

    /// The word that stands for a schema, when a constant or a variable holds it.
    pub fn schema(&self, expression: &str, at: At) -> Option<String> {
        let quoted = expression.strip_prefix('"').and_then(|e| e.strip_suffix('"'));
        let word = quoted.map(str::to_string).or_else(|| self.word(expression, at))?;
        crate::facts::table_name(&word)
    }

    /// The name of a table that an expression makes, as the source writes it:
    /// `self.table("books")`, `quote(&t("books"))?`, `self.members`. What a
    /// function of this file makes of the string is read there. The name of any
    /// other one must say that it makes nothing else than the name of the table:
    /// `history("books")` is another table, and `names.get("books")` any.
    fn made(&self, expression: &str, at: At, depth: usize) -> Option<String> {
        if depth > DEPTH || !self.spend(1) {
            return None;
        }
        let text = expression.trim().trim_start_matches(['&', '*']);
        let text = text.trim_end_matches('?').trim_end();
        if let Some(before) = text.strip_suffix(".await") {
            return self.made(before, at, depth + 1);
        }
        if let Some(string) = text.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            return (!string.contains('"')).then(|| string.to_string());
        }
        let Some((callee, arguments)) = cut_call(text) else {
            let field = || {
                let value = self.names.field_value(self.tree, text, at)?;
                let whole = self.of(value, For::Key).and_then(|t| t.whole());
                whole.or_else(|| self.made(&one_line(self.tree.text(value)), value, depth + 1))
            };
            return self.word(text, at).or_else(field);
        };
        let name = callee.rsplit(['.', ':']).next().unwrap_or(callee).trim();
        if let Some((value, _)) = callee.rsplit_once('.') {
            if keeps_text(name) || (arguments.is_empty() && is_called_to_name(name)) {
                return self.made(value, at, depth + 1);
            }
        }
        // A macro, or a sum of which the call is one part.
        if callee.contains(['"', '!', '+', '|', '{', '=']) {
            return None;
        }
        if let Some(function) = self.names.function_called(self.tree, callee, at) {
            if let Some(text) = self.returned(function, For::Key, depth) {
                return self.name_in(&text, function, &arguments, at, depth);
            }
        }
        if !is_called_to_name(name) && !matches!(callee, "String::from" | "Cow::from" | "Cow::Borrowed" | "Some" | "Ok")
        {
            return None;
        }
        let is_string = |a: &&str| a.trim_start_matches('&').starts_with('"');
        let mut strings = arguments.iter().copied().filter(is_string);
        match (strings.next(), strings.next(), arguments.as_slice()) {
            (Some(one), None, _) => self.made(one, at, depth + 1),
            (None, _, [only]) => self.made(only, at, depth + 1),
            _ => None,
        }
    }

    /// The name in what a function of the file returns when it is called with
    /// `arguments` at `at`. Only the schema in front of it may be unknown.
    fn name_in(&self, text: &Text, function: At, arguments: &[&str], at: At, depth: usize) -> Option<String> {
        let parameters = self.parameters(function);
        let mut name = String::new();
        for piece in &text.pieces {
            match piece {
                Piece::Text(text) => name.push_str(text),
                Piece::Hole(expression) => {
                    let place = parameters.iter().position(|p| *p == expression.trim_start_matches('&'));
                    match place.and_then(|i| self.made(arguments.get(i)?, at, depth + 1)) {
                        Some(word) => name.push_str(&word),
                        None => name = MARK.to_string(),
                    }
                }
            }
        }
        let Some(known) = name.strip_prefix(MARK) else {
            return Some(name);
        };
        let known = known.strip_prefix(['"', '`', ']']).unwrap_or(known);
        known.strip_prefix('.').map(str::to_string)
    }

    /// The strings of `["books", "loans"]`, or of one place of its tuples.
    fn words_of_list(&self, list: At, place: Option<usize>) -> Vec<String> {
        let tree = self.tree;
        let mut list = tree.strip(list);
        for _ in 0..DEPTH {
            let callee = tree.callee(list).filter(|_| tree.arguments(list).is_empty());
            let next = match (tree.kind(list), callee) {
                ("identifier" | "scoped_identifier", _) => self.value_of(&squeeze(tree.text(list)), list).map(|v| v.0),
                (_, Some(callee)) if tree.kind(callee) == "field_expression" => tree.child(callee, "value"),
                _ => break,
            };
            match next {
                Some(next) => list = tree.strip(next),
                None => return Vec::new(),
            }
        }
        if tree.kind(list) != "array_expression" {
            return Vec::new();
        }
        let things = tree.children(list).map(|thing| tree.strip(thing));
        let things = things.filter_map(|thing| match (place, tree.kind(thing)) {
            (None, _) => Some(thing),
            (Some(i), "tuple_expression") => tree.children(thing).nth(i),
            _ => None,
        });
        things.filter_map(|thing| self.of(thing, For::Key)?.whole()).collect()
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
        if depth > DEPTH {
            return false;
        }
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
            _ => self.add_own_macro(name, want, depth, out),
        }
    }

    /// `unpaid!()` of this file, which stands for a string or for `concat!(...)`.
    /// What it is given is a hole.
    fn add_own_macro(&self, name: &str, want: For, depth: usize, out: &mut Text) -> bool {
        if depth > DEPTH || !self.spend(1) {
            return false;
        }
        let Some(body) = self.names.macro_body(name) else {
            return false;
        };
        let groups = self.tree.groups(body);
        let mut text = Text::default();
        if let [only] = groups.as_slice() {
            self.add_tokens(only, want, depth + 1, &mut text);
        }
        if text.literals.is_empty() {
            return false;
        }
        out.append(&text);
        true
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
            // `select("books")` inside `format!`.
            [callee @ .., tokens] if !callee.is_empty() && tree.text(*tokens).starts_with('(') => {
                let arguments = tree.groups(*tokens);
                let arguments = arguments.iter().map(|g| one_line(tree.span(g[0], g[g.len() - 1])));
                want == For::Sql && self.add_result(&tree.joined(callee), arguments.collect(), first, depth, out)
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
        let written = |arguments: &[At]| -> Vec<String> { arguments.iter().map(|a| one_line(tree.text(*a))).collect() };
        if tree.kind(callee) == "field_expression" {
            let (Some(value), Some(method)) = (tree.child(callee, "value"), tree.child(callee, "field")) else {
                return false;
            };
            return match (tree.text(method), arguments.as_slice()) {
                (name, _) if keeps_text(name) => self.add(value, want, depth + 1, out),
                ("replace", [from, to]) if want == For::Sql => self.add_replaced(value, *from, *to, depth, out),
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
                _ if want == For::Sql && matches!(tree.kind(value), "self" | "identifier" | "field_expression") => {
                    self.add_result(&squeeze(tree.text(callee)), written(&arguments), at, depth, out)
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
            (path, _) => want == For::Sql && self.add_result(path, written(&arguments), at, depth, out),
        }
    }

    /// `"SELECT id FROM {schema}.books".replace("{schema}", schema)`.
    fn add_replaced(&self, value: At, from: At, to: At, depth: usize, out: &mut Text) -> bool {
        let mut text = Text::default();
        let from = self.of(from, For::Key).and_then(|t| t.whole());
        let Some(from) = from.filter(|f| !f.is_empty() && !f.contains(['\n', FOLD])) else {
            return false;
        };
        if !self.add(value, For::Sql, depth + 1, &mut text) {
            return false;
        }
        // What is put in: as in a template, one word that a name holds stays apart.
        let mut given = Text::default();
        let to = self.tree.strip(to);
        let is_known = match self.tree.kind(to) {
            "identifier" | "scoped_identifier" => {
                self.add_word(&squeeze(self.tree.text(to)), to, For::Sql, depth, &mut given)
            }
            _ => self.add(to, For::Sql, depth + 1, &mut given),
        };
        if !is_known || given.lines.len() > 1 {
            given = Text::default();
            given.hole(&one_line(self.tree.text(to)), self.tree.get(to).lines.0);
        }
        let mut pieces = Vec::new();
        for piece in std::mem::take(&mut text.pieces) {
            let Piece::Text(written) = piece else {
                pieces.push(piece);
                continue;
            };
            for (i, part) in written.split(&from).enumerate() {
                for piece in given.pieces.iter().filter(|_| i > 0) {
                    match piece {
                        Piece::Text(text) => push_text(&mut pieces, text),
                        hole => pieces.push(hole.clone()),
                    }
                }
                push_text(&mut pieces, part);
            }
        }
        text.pieces = pieces;
        text.assembled = true;
        out.append(&text);
        true
    }

    /// What a function of the file returns when that is one string, and its
    /// parameters as holes.
    fn returned(&self, function: At, want: For, depth: usize) -> Option<Text> {
        let tree = self.tree;
        let last = self.last_of(function)?;
        let returns = (function..tree.get(function).end).any(|at| tree.kind(at) == "return_expression");
        let mut text = Text::default();
        (!returns && self.add(last, want, depth + 1, &mut text)).then_some(text)
    }

    /// The last expression of a function.
    fn last_of(&self, function: At) -> Option<At> {
        self.tree.children(self.tree.child(function, "body")?).last()
    }

    /// The names of the parameters of a function, without `self`.
    fn parameters(&self, function: At) -> Vec<&'a str> {
        let tree = self.tree;
        tree.child(function, "parameters").map_or(Vec::new(), |list| {
            let all = tree.children(list).filter(|p| tree.kind(*p) == "parameter");
            all.map(|p| tree.child(p, "pattern").map_or("", |p| tree.text(p)))
                .collect()
        })
    }

    /// The statement that a function of the file makes:
    /// `fn select(table: &str) -> String { format!("SELECT id FROM {table}") }`.
    /// Where the string has a parameter, the argument takes its place.
    fn add_result(&self, callee: &str, arguments: Vec<String>, at: At, depth: usize, out: &mut Text) -> bool {
        let tree = self.tree;
        let Some(function) = self.names.function_called(tree, callee, at) else {
            return false;
        };
        let Some(mut text) = self.returned(function, For::Sql, depth) else {
            return false;
        };
        // `fn table(&self, name: &str)`, which makes a name and no statement: the
        // hole it fills is read by [`Strings::made`].
        let has_space = |piece: &Piece| matches!(piece, Piece::Text(t) if t.contains(char::is_whitespace));
        if !text.pieces.iter().any(has_space) {
            return false;
        }
        let parameters = self.parameters(function);
        let inside = self.last_of(function).unwrap_or(function);
        for piece in &mut text.pieces {
            let Piece::Hole(expression) = piece else { continue };
            let place = parameters.iter().position(|p| *p == expression.trim_start_matches('&'));
            *expression = match place.and_then(|i| arguments.get(i)) {
                Some(argument) => argument.clone(),
                // A name of the function says nothing where it is called.
                None => match self.word(expression, inside) {
                    Some(held) => format!("\"{held}\""),
                    None => self.guess(expression, inside),
                },
            };
        }
        text.assembled = true;
        out.append(&text);
        true
    }
}

/// Methods that hand on the string they are called on.
fn keeps_text(method: &str) -> bool {
    matches!(
        method,
        "to_string"
            | "to_owned"
            | "into"
            | "as_str"
            | "clone"
            | "as_ref"
            | "trim"
            | "unwrap"
            | "parse"
            | "into_owned"
            | "as_bytes"
            | "to_vec"
            | "expect"
            | "context"
            | "unwrap_or_default"
    )
}

/// Whether a function is called like one that makes the name of a table in SQL
/// out of the name it is given, and changes nothing but its schema or its
/// quotes: `table`, `quote_ident`, `full_table_name`.
fn is_called_to_name(function: &str) -> bool {
    const NAMING: &[&str] = &[
        "escape",
        "escaped",
        "ident",
        "identifier",
        "name",
        "qualified",
        "qualify",
        "quote",
        "quoted",
        "relation",
        "schema",
        "t",
        "table",
        "tbl",
    ];
    const BESIDE: &[&str] = &[
        "db", "for", "full", "fully", "get", "in", "of", "pg", "sql", "str", "string", "to", "with",
    ];
    super::tree::has_only_words(function, NAMING, BESIDE)
}

/// `x.f(a, b)` as `x.f` and its arguments.
fn cut_call(text: &str) -> Option<(&str, Vec<&str>)> {
    let mut open: Vec<usize> = Vec::new();
    // Where the arguments of the last call begin, and the commas between them.
    let mut cuts: Vec<usize> = Vec::new();
    let mut quoted = false;
    let mut escaped = false;
    for (i, c) in text.char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            _ if quoted => {}
            '(' | '[' | '{' => {
                if open.is_empty() {
                    cuts = vec![i];
                }
                open.push(i);
            }
            ',' if open.len() == 1 => cuts.push(i),
            ')' | ']' | '}' => {
                open.pop()?;
                if open.is_empty() && i + 1 == text.len() && c == ')' {
                    cuts.push(i);
                    let arguments = cuts.windows(2).map(|w| text[w[0] + 1..w[1]].trim());
                    return Some((&text[..cuts[0]], arguments.filter(|a| !a.is_empty()).collect()));
                }
            }
            _ => {}
        }
    }
    None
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
