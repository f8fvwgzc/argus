//! Where a file defines a type, and which names stand there. Every language is
//! read by its brackets or its indents, with a rule or two of its own.

use super::source::{Lang, Source};
use super::types::{can_be_type, listed, rust_impl, Own, Types, DEFINES, HARMLESS, IN_HEADS, KINDS, MODIFIERS, OWN};
use super::words::{is_word_byte, squash};
use std::collections::HashSet;

/// The names that a pair of braces declares right inside.
#[derive(Default)]
struct Inside<'t> {
    names: Vec<&'t str>,
    /// A macro, a spread or a computed name: there can be more.
    open: bool,
}

/// What the braces hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Body {
    /// Functions and fields. A comma after the brackets of a function is one of its head.
    Members,
    /// Things with commas between them: variants, fields, the keys of an object.
    List,
}

/// True where a line can end a declaration without a `;`.
fn ends_at_lines(lang: Lang) -> bool {
    matches!(lang, Lang::Script | Lang::Go | Lang::Braces)
}

impl<'t> Source<'t> {
    /// The line at `i` does not go on with what was before it.
    fn new_line(&self, i: usize) -> bool {
        let goes_on = "( [ { , : = | & && || + - * / ? . => :: < extends implements where with new return";
        self.first(i)
            && (self.word(i).is_some() || matches!(self.text(i), "#" | "@" | "[" | "*" | "}" | "\"" | "'"))
            && !listed(goes_on, self.before(i))
            && !listed("extends implements where with", self.text(i))
    }

    /// The names declared right inside the braces at `open`.
    fn inside(&self, open: usize, body: Body) -> Inside<'t> {
        let close = self.pair(open);
        let mut out = Inside::default();
        let mut i = open + 1;
        while i < close {
            let start = i;
            let mut name = None;
            // The name is the last word before a mark that ends it.
            let mark = loop {
                match self.text(i) {
                    _ if i >= close => break "",
                    "#" if self.is(i + 1, "[") => i = self.after(i + 1),
                    "@" => {
                        i = self.path(i + 1).1;
                        if self.is(i, "(") {
                            i = self.after(i);
                        }
                    }
                    "pub" if self.is(i + 1, "(") => i = self.after(i + 1),
                    "[" => {
                        out.open |= self.lang == Lang::Script && name.is_none();
                        i = self.after(i);
                    }
                    "." if self.lang == Lang::Script => {
                        out.open = true;
                        i += 1;
                    }
                    "<" => i = self.after_angles(i).unwrap_or(i + 1),
                    "!" if self.lang == Lang::Rust => {
                        (out.open, name) = (true, None);
                        break "!";
                    }
                    "" | "(" | ":" | "=" | ";" | "," | "{" | "}" | "=>" => break self.text(i),
                    // `total?: T`, `total!: T`, `?int $total`
                    "?" | "!" => i += 1,
                    text => {
                        if name.is_some() && ends_at_lines(self.lang) && self.new_line(i) {
                            break "\n";
                        }
                        name = self.word(i).map(|_| text).or(name);
                        i += 1;
                    }
                }
            };
            if mark == ":" && name.is_some_and(|n| listed("public private protected default signals slots", n)) {
                i += 1;
                continue;
            }
            out.names.extend(name);
            if mark != "\n" {
                i = self.member_end(i, close, mark == "(" && body == Body::Members);
            }
            i = i.max(start + 1);
        }
        out
    }

    /// The place after the member whose name ended at `i`.
    fn member_end(&self, from: usize, close: usize, function: bool) -> usize {
        let (mut i, mut value) = (from, false);
        while i < close {
            if i > from && ends_at_lines(self.lang) && self.new_line(i) {
                return i;
            }
            match self.text(i) {
                ";" => return i + 1,
                "," if !function => return i + 1,
                "{" => {
                    i = self.after(i);
                    if !value {
                        return i;
                    }
                }
                "(" | "[" => i = self.after(i),
                "<" => i = self.after_angles(i).unwrap_or(i + 1),
                "=" | "=>" => (value, i) = (true, i + 1),
                _ => i += 1,
            }
        }
        close
    }

    /// The names of the attributes and decorators before the type whose keyword
    /// stands at `i`; those of a `derive` apart. The bool says that there is one
    /// that cannot be read.
    fn attributes(&self, mut i: usize) -> (Vec<&'t str>, Vec<&'t str>, bool) {
        let (mut names, mut derived, mut strange) = (Vec::new(), Vec::new(), false);
        while let Some(before) = i.checked_sub(1) {
            match self.text(before) {
                word if listed(MODIFIERS, word) && !self.is(before.wrapping_sub(1), "@") => i = before,
                "]" => {
                    let open = self.pair(before);
                    if open > before || !self.is(open.wrapping_sub(1), "#") {
                        strange |= open < before && self.first(open);
                        break;
                    }
                    self.attribute(open + 1, before, &mut names, &mut derived);
                    i = open - 1;
                }
                text => {
                    let mut at = before;
                    if text == ")" {
                        let open = self.pair(before);
                        if open > before {
                            break;
                        }
                        if self.before(open) == "pub" {
                            i = open - 1;
                            continue;
                        }
                        at = open.wrapping_sub(1);
                    }
                    // `@a.b(…)`
                    while self.word(at).is_some() && self.before(at) == "." {
                        at = at.wrapping_sub(2);
                    }
                    if self.word(at).is_none() || self.before(at) != "@" {
                        break;
                    }
                    names.push(self.text(at));
                    i = at - 1;
                }
            }
        }
        (names, derived, strange)
    }

    /// The attributes of Rust between two places: one, or those of a `cfg_attr`.
    fn attribute(&self, from: usize, to: usize, names: &mut Vec<&'t str>, derived: &mut Vec<&'t str>) {
        let mut i = from;
        while i < to {
            let (path, end) = self.path(i);
            let Some(name) = path.last() else {
                i += 1;
                continue;
            };
            if self.is(end, "(") && *name == "derive" {
                let inside = (end + 1..self.pair(end)).filter(|i| self.word(*i).is_some() && !self.is(i + 1, "::"));
                derived.extend(inside.map(|i| self.text(i)));
            } else {
                names.push(name);
            }
            // Without brackets it is no attribute that is right, and its end is the end of the file.
            if path == ["cfg_attr"] && self.is(end, "(") {
                // What comes after the condition are attributes again.
                let close = self.pair(end);
                i = end + 1;
                while i < close && !self.is(i, ",") {
                    i = if self.is(i, "(") { self.after(i) } else { i + 1 };
                }
                continue;
            }
            i = if self.is(end, "(") { self.after(end) } else { end };
        }
    }

    /// True for the first part of a path that leads into this version.
    fn is_ours(&self, name: &str, own: &Own) -> bool {
        // `core` can also be a module of the file itself.
        let std = self.lang == Lang::Rust && listed("std core alloc", name) && !self.has_module(name);
        !std && (listed("crate self super Self", name) || own.modules.contains(&name.replace('-', "_")))
    }

    /// Rust: the file has a `mod name;`.
    fn has_module(&self, name: &str) -> bool {
        name != "std" && (1..self.tokens.len()).any(|i| self.is(i, name) && self.is(i - 1, "mod"))
    }

    /// What the file gets from elsewhere, and what it gives another name.
    fn imports(&self, own: &Own) -> Imports<'t> {
        let (mut out, mut renamed) = (HashSet::new(), HashSet::new());
        let ours = |name: &str| self.is_ours(name, own);
        let mut i = 0;
        while i < self.tokens.len() {
            let start = i;
            i += 1;
            let statement = match self.lang {
                Lang::Rust => {
                    self.is(start, "use") && matches!(self.before(start), "" | ";" | "}" | "{" | "]" | "pub" | ")")
                }
                Lang::Go | Lang::Java => self.is(start, "import") && self.first(start),
                Lang::Python | Lang::Script => self.first(start) && matches!(self.text(start), "from" | "import"),
                Lang::Ruby | Lang::Braces => break,
            };
            if !statement {
                continue;
            }
            let end = self.statement_end(start);
            let names = || (start + 1..end).filter_map(|i| self.word(i));
            match self.lang {
                Lang::Go => {
                    for at in start + 1..end {
                        let whole = self.string(at);
                        let mut path = whole.rsplit('/');
                        let last = path.next().unwrap_or("");
                        let version = last.strip_prefix('v').is_some_and(|v| v.parse::<u32>().is_ok());
                        let last = if version { path.next().unwrap_or(last) } else { last };
                        let of_package = own.in_go(whole).unwrap_or_else(|| ours(last));
                        if !last.is_empty() && !of_package {
                            let other_name = self.word(at - 1).filter(|w| *w != "import" && !self.first(at));
                            out.insert(other_name.unwrap_or(last));
                        }
                    }
                }
                Lang::Java => out.extend(names().next_back().filter(|name| !ours(name))),
                Lang::Script => {
                    let module = (start + 1..end)
                        .map(|i| self.string(i))
                        .find(|s| !s.is_empty())
                        .unwrap_or("");
                    let near = module.starts_with(['.', '~', '#']) || module.starts_with("@/");
                    if !near && !own.packages.contains(package_of(module)) {
                        out.extend(names());
                    }
                }
                _ => {
                    let at = if self.is(start + 1, "::") { start + 2 } else { start + 1 };
                    let module = self.word(at);
                    if module.is_some_and(|m| !ours(m)) {
                        out.extend(names());
                    } else {
                        let new_names = (start + 1..end).filter(|i| self.before(*i) == "as");
                        renamed.extend(new_names.filter_map(|i| self.word(i)));
                    }
                }
            }
            i = end.max(i);
        }
        Imports { foreign: out, renamed }
    }

    /// The end of the statement at `i`: its `;`, or the next line outside of brackets.
    fn statement_end(&self, from: usize) -> usize {
        let mut i = from + 1;
        while i < self.tokens.len() {
            match self.text(i) {
                ";" => return i,
                _ if self.lang != Lang::Rust && self.first(i) => return i,
                "(" | "{" if self.lang != Lang::Rust => i = self.after(i),
                _ => i += 1,
            }
        }
        i
    }
}

/// What a file imports.
struct Imports<'t> {
    /// Names that the files of the version cannot explain.
    foreign: HashSet<&'t str>,
    /// Other names for things of the version: nobody looks for what they were.
    renamed: HashSet<&'t str>,
}

/// The package that a script imports with `module`: `@pay/cards` of
/// `@pay/cards/visa`.
fn package_of(module: &str) -> &str {
    let parts = if module.starts_with('@') { 2 } else { 1 };
    let end = module.match_indices('/').nth(parts - 1).map(|(i, _)| i);
    &module[..end.unwrap_or(module.len())]
}

impl Types {
    /// Note what this file says about the types in `ask`.
    pub(super) fn scan(&mut self, source: &Source, ask: &HashSet<&str>) {
        let own = std::mem::take(&mut self.own);
        let reader = Reader {
            source,
            ask,
            imports: source.imports(&own),
            own: &own,
        };
        for i in 0..source.tokens.len() {
            let Some(name) = source.word(i) else { continue };
            if ask.contains(name) {
                self.uses(&reader, i, name);
            }
            match source.lang {
                Lang::Rust if name == "impl" => self.rust_block(&reader, i),
                Lang::Rust if source.is(i + 1, "!") => self.rust_macro(&reader, i),
                Lang::Go => self.go(&reader, i, name),
                Lang::Python | Lang::Ruby if source.first(i) => self.indented(&reader, i, name),
                _ => {}
            }
        }
        if matches!(source.lang, Lang::Python | Lang::Script) {
            self.set_from_outside(source, ask);
        }
        self.own = own;
    }

    /// `basket.total = …` of a language where every thing can get a new name at
    /// any time: a type of this file may have it then.
    fn set_from_outside(&mut self, source: &Source, ask: &HashSet<&str>) {
        // `self.total = …` and `Basket.total = …` say whose name it is.
        let known = |of: &str| listed(OWN, of) || can_be_type(of);
        let set = |i: &usize| {
            source.before(*i) == "."
                && source.is(i + 1, "=")
                && self.names.contains(source.text(*i))
                && !known(source.before(i - 1))
        };
        let names: Vec<String> = (0..source.tokens.len())
            .filter(set)
            .map(|i| squash(source.text(i).as_bytes()))
            .collect();
        if names.is_empty() {
            return;
        }
        let here: HashSet<&str> = source
            .tokens
            .iter()
            .map(|t| t.text)
            .filter(|t| ask.contains(t))
            .collect();
        for name in here {
            let t = self.types.entry(name.to_string()).or_default();
            t.near.extend(names.iter().cloned());
        }
    }

    /// A type is named at `i`: its definition, or something that is put on it
    /// from outside (`Basket.total = …`).
    fn uses(&mut self, reader: &Reader, i: usize, name: &str) {
        let source = reader.source;
        let before = source.before(i);
        let from_elsewhere = match before {
            "::" | "." => {
                let mut root = i;
                while matches!(source.before(root), "::" | ".") && source.word(root.wrapping_sub(2)).is_some() {
                    root -= 2;
                }
                reader.is_foreign(source.text(root), true)
            }
            _ => reader.is_foreign(name, false),
        };
        if from_elsewhere {
            // A library has a type of this name too, and the text may mean that one.
            self.types.entry(name.to_string()).or_default().open = true;
        }
        let script = source.lang == Lang::Script;
        match source.lang {
            Lang::Go | Lang::Ruby | Lang::Python => {}
            _ if listed(KINDS, before) => self.braces(reader, i, name),
            _ if script => self.script_value(reader, i, name),
            _ => {}
        }
        // `Basket.total = …`, `Basket.prototype.total = …`, `fun Basket.total()`,
        // and in C++ `int Basket::total() const {`.
        let at = if source.is(i + 2, "prototype") { i + 4 } else { i + 2 };
        let (Some(member), join) = (source.word(at), source.text(at - 1)) else {
            return;
        };
        let there = match source.lang {
            Lang::Script | Lang::Python => join == "." && source.is(at + 1, "="),
            Lang::Braces if before == "fun" => join == ".",
            Lang::Braces if join == "::" && source.is(at + 1, "(") => {
                matches!(
                    source.text(source.after(at + 1)),
                    "{" | "const" | "noexcept" | "override" | ":"
                )
            }
            _ => false,
        };
        if there {
            self.declare(name, member);
        }
        // `setattr(Basket, …)`, `Object.assign(Basket.prototype, …)`.
        if before == "("
            && listed(
                "setattr assign defineProperty defineProperties mixin",
                source.before(i.wrapping_sub(1)),
            )
        {
            self.types.entry(name.to_string()).or_default().open = true;
        }
    }

    fn declare(&mut self, of: &str, name: &str) {
        if self.names.contains(name) {
            self.types
                .entry(of.to_string())
                .or_default()
                .declares
                .insert(name.to_string());
        }
    }

    /// The definition of `of`, or a part of it, with these braces or lines: its
    /// names, and what else stands between `from` and `to`.
    fn define(&mut self, reader: &Reader, of: &str, names: &[&str], from: usize, to: usize) {
        for name in names {
            self.declare(of, name);
        }
        let source = reader.source;
        let text = source.span(from, to);
        let bytes = text.as_bytes();
        let mut near = Vec::new();
        let mut at = 0;
        while let Some(start) = bytes[at..].iter().position(|b| is_word_byte(*b)).map(|i| at + i) {
            at = start
                + bytes[start..]
                    .iter()
                    .position(|b| !is_word_byte(*b))
                    .unwrap_or(bytes.len() - start);
            let word = squash(&bytes[start..at]);
            if self.squashed.contains(&word) && !is_of_another(&text[..start], of) {
                near.push(word);
            }
        }
        let t = self.types.entry(of.to_string()).or_default();
        t.defined = true;
        t.near.extend(near);
        t.rust |= source.lang == Lang::Rust;
        t.rough |= !source.whole || matches!(source.lang, Lang::Ruby | Lang::Braces);
    }

    /// Note the base `path` of the type `of`.
    fn base(&mut self, reader: &Reader, of: &str, path: &[&str]) {
        let (Some(root), Some(name)) = (path.first(), path.last()) else {
            return;
        };
        let t = self.types.entry(of.to_string()).or_default();
        match reader.is_foreign(root, path.len() > 1) {
            true => t.foreign.insert(name.to_string()),
            false => t.bases.insert(name.to_string()),
        };
    }

    /// The type `of` has what everybody knows as `base`.
    fn known_base(&mut self, of: &str, base: &str) {
        self.types
            .entry(of.to_string())
            .or_default()
            .foreign
            .insert(base.to_string());
    }

    fn open_if(&mut self, of: &str, open: bool) {
        if open {
            self.types.entry(of.to_string()).or_default().open = true;
        }
    }

    /// `class Basket<T> extends Base {`: the name of a type at `i`, behind its keyword.
    fn braces(&mut self, reader: &Reader, i: usize, name: &str) {
        let source = reader.source;
        let (attributes, derived, strange) = source.attributes(i - 1);
        self.open_if(name, strange || attributes.iter().any(|a| !listed(HARMLESS, a)));
        for derive in derived {
            self.known_base(name, derive);
        }
        let kind = source.before(i);
        match source.lang {
            Lang::Java => {
                self.known_base(name, "Object");
                self.known_base(name, if kind == "enum" { "Enum" } else { "Object" });
            }
            Lang::Script => {
                if kind == "class" {
                    self.known_base(name, "Function");
                }
                // `declare global {`, `declare module "x" {`: more of a type
                // that is defined elsewhere.
                let head = source.around(i).map_or(0, |open| open.wrapping_sub(1));
                let in_module = !source.string(head).is_empty() && source.before(head) == "module";
                self.open_if(name, in_module || source.is(head, "global"));
            }
            _ => {}
        }
        let mut names = Vec::new();
        // What a class promises (`implements`) it has to declare itself, but in
        // Java; and what stands behind `where` is about other types.
        let (mut skip, mut at) = (false, i + 1);
        let body = loop {
            if ends_at_lines(source.lang) && source.new_line(at) {
                break None;
            }
            match source.text(at) {
                "{" => break Some(at),
                "" | ";" | "}" => break None,
                "<" => match source.after_angles(at) {
                    Some(end) => at = end,
                    None => break None,
                },
                "(" => {
                    if kind == "record" {
                        names.extend(source.inside(at, Body::List).names);
                    }
                    let fields = (at..source.pair(at)).filter(|i| matches!(source.before(*i), "val" | "var"));
                    names.extend(fields.filter_map(|i| source.word(i)));
                    at = source.after(at);
                }
                "where" => (skip, at) = (true, at + 1),
                "implements" if source.lang == Lang::Script => (skip, at) = (true, at + 1),
                // `'static`
                "'" => at += 2,
                "for" if source.is(at + 1, "<") => at = source.after_angles(at + 1).unwrap_or(at + 1),
                "by" => {
                    self.open_if(name, true);
                    at += 1;
                }
                word if source.word(at).is_none() || listed(IN_HEADS, word) => at += 1,
                _ => {
                    let (path, end) = source.path(at);
                    if !skip {
                        self.base(reader, name, &path);
                        // `extends Shared(Base)`: a function makes the base.
                        self.open_if(name, source.lang == Lang::Script && source.is(end, "("));
                    }
                    at = end;
                }
            }
        };
        let mut end = at;
        if let Some(open) = body {
            let list = kind == "enum" || kind == "interface" || (source.lang == Lang::Rust && kind != "trait");
            let inside = source.inside(open, if list { Body::List } else { Body::Members });
            names.extend(inside.names);
            self.open_if(name, inside.open);
            end = source.after(open);
            if source.lang == Lang::Script {
                names.extend(own_fields(source, open));
            }
        }
        // An extension adds to a type that something else defines.
        let known = self.types.get(name).is_some_and(|t| t.defined);
        self.define(reader, name, &names, i, end);
        if kind == "extension" && !known {
            self.types.entry(name.to_string()).or_default().defined = false;
        }
    }

    /// `type Basket = {…}`, `const Basket = {…}`, `function Basket(`: more than
    /// its braces can be in it, and what stands in them is.
    fn script_value(&mut self, reader: &Reader, i: usize, name: &str) {
        let source = reader.source;
        let mut at = i + 1;
        if source.is(at, "<") {
            at = source.after_angles(at).unwrap_or(at);
        }
        let is_type = source.before(i) == "type";
        let defines = match source.before(i) {
            "type" => source.is(at, "="),
            "const" | "let" | "var" => matches!(source.text(at), "=" | ":"),
            "function" => source.is(at, "("),
            _ => false,
        };
        if !defines {
            return;
        }
        let only = is_type && source.is(at + 1, "{");
        let (mut names, mut open) = (Vec::new(), true);
        while at < source.tokens.len() && !source.is(at, ";") && !source.new_line(at) {
            match source.text(at) {
                "{" => {
                    // Else it is the body of a function.
                    let of_it = source.before(at) == "=" || (is_type && matches!(source.before(at), "&" | "|"));
                    let inside = source.inside(at, Body::List);
                    names.extend(inside.names.into_iter().filter(|_| of_it));
                    at = source.after(at);
                    let ends = source.is(at, ";") || source.new_line(at) || at >= source.tokens.len();
                    open = inside.open || !only || !ends;
                }
                "(" | "[" => at = source.after(at),
                "<" => at = source.after_angles(at).unwrap_or(at + 1),
                _ => at += 1,
            }
        }
        self.define(reader, name, &names, i, at);
        self.open_if(name, open);
    }

    /// `impl Basket {`, `impl Show for Basket {`.
    fn rust_block(&mut self, reader: &Reader, i: usize) {
        let source = reader.source;
        // Else it is the type of a value: `-> impl Iterator`.
        if !matches!(source.before(i), "" | ";" | "}" | "{" | "]" | "unsafe" | "default") {
            return;
        }
        let Some(head) = rust_impl(source, i).filter(|h| reader.ask.contains(h.of)) else {
            return;
        };
        let (attributes, _, _) = source.attributes(i);
        self.open_if(head.of, attributes.iter().any(|a| !listed(HARMLESS, a)));
        self.base(reader, head.of, &head.base);
        if source.is(head.end, "{") {
            let inside = source.inside(head.end, Body::Members);
            self.open_if(head.of, inside.open);
            let defined = self.types.get(head.of).is_some_and(|t| t.defined);
            self.define(reader, head.of, &inside.names, i, source.after(head.end));
            // The type itself may come from elsewhere.
            self.types.entry(head.of.to_string()).or_default().defined = defined;
        }
    }

    /// `bitflags! { struct Basket … }`, `impl_show!(Basket)`: a macro outside of
    /// functions can write anything for the types it names.
    fn rust_macro(&mut self, reader: &Reader, i: usize) {
        let source = reader.source;
        let named = source.word(i + 2).is_some();
        let open = if named { i + 3 } else { i + 2 };
        let top = matches!(source.before(i), "" | ";" | "}" | "]" | "{");
        if !top || !matches!(source.text(open), "(" | "[" | "{") || !reader.at_top(i) {
            return;
        }
        for at in open..source.pair(open).min(source.tokens.len()) {
            if reader.ask.contains(source.text(at)) {
                self.open_if(source.text(at), true);
            }
        }
    }

    /// `type Basket struct {`, also in `type ( … )`, and `func (b *Basket) Total(`.
    fn go(&mut self, reader: &Reader, i: usize, name: &str) {
        let source = reader.source;
        if name == "func" && source.is(i + 1, "(") && source.first(i) {
            let end = source.after(i + 1);
            let receiver = (i + 2..end).rfind(|i| reader.ask.contains(source.text(*i)));
            if let (Some(of), Some(method)) = (receiver, source.word(end)) {
                self.declare(source.text(of), method);
            }
            return;
        }
        if !reader.ask.contains(name) || !(source.before(i) == "type" || (source.first(i) && reader.in_types(i))) {
            return;
        }
        let mut at = i + 1;
        if source.is(at, "[") && source.word(at + 1).is_some() && !source.is(at + 2, "]") {
            at = source.after(at);
        }
        let mut names = Vec::new();
        let kind = source.text(at);
        if !matches!(kind, "struct" | "interface") || !source.is(at + 1, "{") {
            // Another type with its fields, or the very same one.
            let plain =
                "map chan func string bool byte rune error int int8 int16 int32 int64 uint uint8 uint16 uint32 \
                uint64 uintptr float32 float64 complex64 complex128 any";
            self.open_if(name, !listed(plain, kind) && kind != "[" && kind != "*");
            self.define(reader, name, &[], i, at + 1);
            return;
        }
        let (open, close) = (at + 1, source.pair(at + 1));
        at = open + 1;
        while at < close {
            // One line, or one part of it up to a `;`.
            let start = at;
            while at < close && (at == start || !source.first(at)) && !source.is(at, ";") {
                at = if matches!(source.text(at), "(" | "[" | "{") {
                    source.after(at)
                } else {
                    at + 1
                };
            }
            let from = if source.is(start, "*") { start + 1 } else { start };
            let (path, end) = source.path(from);
            let after = if source.is(end, "[") { source.after(end) } else { end };
            let alone = after >= at || matches!(source.text(after), "`" | "\"");
            if alone && !path.is_empty() {
                // An embedded type: its names are those of this one, and so is its own.
                self.base(reader, name, &path);
                names.extend(path.last());
            } else {
                names.extend(path.first());
                let more = (start + 1..at).take_while(|i| source.is(*i, ",") || source.before(*i) == ",");
                names.extend(more.filter_map(|i| source.word(i)));
            }
            at = at.max(start + 1);
            if source.is(at, ";") {
                at += 1;
            }
        }
        self.define(reader, name, &names, i, close);
    }

    /// `class Basket(Base):` and the lines that stand further in.
    fn indented(&mut self, reader: &Reader, i: usize, keyword: &str) {
        let source = reader.source;
        let Some(name) = source.word(i + 1).filter(|n| reader.ask.contains(n)) else {
            return;
        };
        let ruby = source.lang == Lang::Ruby;
        if !(keyword == "class" || (ruby && keyword == "module")) {
            return;
        }
        let indent = source.tokens[i].indent;
        let mut names = Vec::new();
        let mut at = i + 2;
        if source.is(at, "[") {
            at = source.after(at);
        }
        if ruby && source.is(at, "<") {
            let (path, _) = source.path(at + 1);
            self.base(reader, name, &path);
        }
        if source.is(at, "(") && !ruby {
            let close = source.pair(at);
            let mut from = at + 1;
            while from < close {
                let keyword = source.is(from + 1, "=").then(|| source.text(from));
                let (path, end) = source.path(if keyword.is_some() { from + 2 } else { from });
                if keyword.is_none_or(|k| k == "metaclass") {
                    self.base(reader, name, &path);
                    // `*bases`, `with_total(Base)`.
                    self.open_if(name, path.is_empty() || source.is(end, "("));
                }
                while from < close && !source.is(from, ",") {
                    from = if matches!(source.text(from), "(" | "[" | "{") {
                        source.after(from)
                    } else {
                        from + 1
                    };
                }
                from += 1;
            }
            at = source.after(at);
        }
        self.open_if(name, reader.decorated(i, indent));
        let (body, end) = (at, reader.block_end(at, indent));
        while at < end {
            let own = listed(OWN, source.before(at.wrapping_sub(1))) && source.before(at) == ".";
            if ruby && source.before(at) == "@" && source.is(at + 1, "=") {
                names.extend(source.word(at));
            }
            if let Some(member) = source.word(at).filter(|_| own) {
                let start = at.wrapping_sub(2);
                let set = source.is(at + 1, "=")
                    || (source.first(start) && matches!(source.text(at + 1), ":" | ","))
                    || matches!(source.before(start), "as" | "for");
                names.extend(set.then_some(member));
            }
            at += 1;
        }
        self.define(reader, name, &names, i, end);
        let (names, open) = reader.statements(body, end, indent);
        for member in names {
            self.declare(name, member);
        }
        self.open_if(name, open);
        if ruby {
            for at in (i..end).filter(|i| source.first(*i) && listed("include extend prepend", source.text(*i))) {
                let (path, _) = source.path(at + 1);
                self.base(reader, name, &path);
            }
        }
    }
}

/// True when the word after `text` stands on something else than the type `of`
/// itself: `other.total`, not `self.total`, `total` or `"total"`.
fn is_of_another(text: &str, of: &str) -> bool {
    let Some(rest) = ["::", "->", "?.", "."].iter().find_map(|join| text.strip_suffix(join)) else {
        return false;
    };
    let start = rest
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .map_or(0, |i| i + 1);
    let receiver = rest.get(start..).unwrap_or("");
    let of_a_value = rest.ends_with([')', ']', '?', '}']) && !rest.ends_with("super()");
    // After a string or a range nobody can tell.
    !(receiver == of || listed(OWN, receiver) || (receiver.is_empty() && !of_a_value))
}

/// `constructor(private total: number)` and `this.total = …` in a class of a script.
fn own_fields<'t>(source: &Source<'t>, open: usize) -> Vec<&'t str> {
    let inside = open..source.pair(open);
    let set = |i: &usize| match source.before(*i) {
        "." => source.before(i.wrapping_sub(1)) == "this" && source.is(i + 1, "="),
        word => listed("private public protected readonly", word) && matches!(source.text(i + 1), ":" | "?"),
    };
    inside.filter(set).filter_map(|i| source.word(i)).collect()
}

/// One file with what is looked for in it.
struct Reader<'s, 't> {
    source: &'s Source<'t>,
    ask: &'s HashSet<&'s str>,
    imports: Imports<'t>,
    own: &'s Own,
}

/// Which of `names` the file declares outside of its types and functions, or
/// hands on from another module.
pub(super) fn at_the_top<'n>(source: &Source, names: &HashSet<&'n str>) -> Vec<&'n str> {
    let mut out = Vec::new();
    let mut handed_on = 0;
    for i in 0..source.tokens.len() {
        let before = source.before(i);
        let hands_on = match source.lang {
            Lang::Rust => source.is(i, "use") && matches!(before, "pub" | ")"),
            Lang::Python => source.is(i, "from") || source.is(i, "import"),
            Lang::Script => source.is(i, "export") && (source.is(i + 1, "{") || source.is(i + 1, "*")),
            _ => false,
        };
        if hands_on && source.around(i).is_none() {
            handed_on = source.statement_end(i);
        }
        let Some(name) = names.get(source.text(i)) else {
            continue;
        };
        let top = match source.around(i) {
            None => true,
            // `const ( … )` of Go, `mod tests {` of Rust.
            Some(open) => {
                source.first(i) && source.is(open, "(") && matches!(source.before(open), "const" | "var" | "type")
                    || source.before(open.wrapping_sub(1)) == "mod"
            }
        };
        let defined = listed(DEFINES, before) || (before == "!" && source.before(i.wrapping_sub(1)) == "macro_rules");
        let set =
            source.lang == Lang::Python && source.tokens[i].indent == 0 && matches!(source.text(i + 1), "=" | ":");
        let level = !matches!(source.lang, Lang::Python | Lang::Ruby) || line_indent(source, i) == 0;
        let in_group = source.around(i).is_some_and(|open| source.is(open, "("));
        if i < handed_on || (top && level && (defined || set || in_group)) {
            out.push(*name);
        }
    }
    out
}

/// How far in the line of the token at `i` begins.
fn line_indent(source: &Source, mut i: usize) -> usize {
    while i > 0 && !source.first(i) {
        i -= 1;
    }
    source.tokens[i].indent
}

impl<'t> Reader<'_, 't> {
    /// True when a path that begins with `root` leads out of this version.
    /// `more` says that the path goes on after it.
    fn is_foreign(&self, root: &str, more: bool) -> bool {
        // Rust writes every path out: `serde::Serialize` needs no import.
        let out = more && self.source.lang == Lang::Rust && root.starts_with(|c: char| c.is_ascii_lowercase());
        if self.imports.renamed.contains(root) {
            // What follows a renamed module still has its own name.
            return !more;
        }
        self.imports.foreign.contains(root) || (out && !self.source.is_ours(root, self.own))
    }

    /// True outside of all braces but those of `mod tests {`.
    fn at_top(&self, i: usize) -> bool {
        let around = self.source.around(i);
        around.is_none_or(|open| self.source.before(open.wrapping_sub(1)) == "mod" && self.at_top(open))
    }

    /// True right inside `type ( … )` of Go.
    fn in_types(&self, i: usize) -> bool {
        let source = self.source;
        let around = source.around(i);
        around.is_some_and(|open| source.is(open, "(") && source.before(open) == "type")
    }

    /// The first token after `at` that stands no further in than `indent`.
    fn block_end(&self, mut at: usize, indent: usize) -> usize {
        let source = self.source;
        while at < source.tokens.len() && !(source.first(at) && source.tokens[at].indent <= indent) {
            at = if matches!(source.text(at), "(" | "[" | "{") {
                source.after(at)
            } else {
                at + 1
            };
        }
        at
    }

    /// The class at `i` has a decorator that may add something to it.
    fn decorated(&self, i: usize, indent: usize) -> bool {
        let source = self.source;
        let mut lines = (0..i)
            .rev()
            .filter(|i| source.first(*i) && source.tokens[*i].indent <= indent);
        loop {
            match lines.next() {
                // The end of `@name(\n…\n)`.
                Some(at) if source.is(at, ")") => {}
                Some(at) if source.is(at, "@") => {
                    let (path, _) = source.path(at + 1);
                    if path.last().is_none_or(|name| !listed(HARMLESS, name)) {
                        return true;
                    }
                }
                _ => return false,
            }
        }
    }

    /// The names that the lines of a class define right in it, also behind an
    /// `if`; and whether it answers to names that are not written down.
    fn statements(&self, from: usize, end: usize, indent: usize) -> (Vec<&'t str>, bool) {
        let source = self.source;
        let (mut names, mut open, mut at) = (Vec::new(), false, from);
        while at < end {
            if !source.first(at) || source.tokens[at].indent <= indent {
                at += 1;
                continue;
            }
            let start = if source.is(at, "async") { at + 1 } else { at };
            match source.text(start) {
                "def" | "class" | "module" => {
                    let own = source.is(start + 1, "self") && source.is(start + 2, ".");
                    let name = source.text(if own { start + 3 } else { start + 1 });
                    open |= listed("__getattr__ __getattribute__ method_missing", name);
                    names.push(name);
                    let next = if source.is(start + 2, "(") {
                        source.after(start + 2)
                    } else {
                        start + 2
                    };
                    at = self.block_end(next, source.tokens[at].indent);
                }
                "attr_accessor" | "attr_reader" | "attr_writer" => {
                    at += 1;
                    while at < end && !source.first(at) {
                        names.extend(source.word(at));
                        at += 1;
                    }
                }
                _ => {
                    if source.word(at).is_some() && matches!(source.text(at + 1), "=" | ":") {
                        names.push(source.text(at));
                    }
                    at += 1;
                    while at < end && !source.first(at) {
                        at = if matches!(source.text(at), "(" | "[" | "{") {
                            source.after(at)
                        } else {
                            at + 1
                        };
                    }
                }
            }
        }
        (names, open)
    }
}
