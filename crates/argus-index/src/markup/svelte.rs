//! Svelte: scripts, and markup with blocks in it.
//!
//! `{#each notes as note (note.id)}<Row {note}/>{/each}` is read as
//! `{let $=notes ,  note ;note.id  ;;Row;{note};;}      `: each block has names of its own.

use super::code::{closing_brace, find, marks_of, trimmed, Mark, What};
use super::levels::Levels;
use super::tags::{behind_blanks, has, has_no_end, starts_tag, tag, text_of, Attribute, Reads, Tag, Value};
use super::{component_name, finish, is_line_end, is_word, words_of, Page, Part, Piece, Script, Top};
use std::collections::HashSet;
use std::ops::Range;
use tree_sitter::{Node, Parser};

/// What starts with `$` and is a word of Svelte: `$state(0)`.
const RUNES: [&[u8]; 7] = [
    b"bindable",
    b"derived",
    b"effect",
    b"host",
    b"inspect",
    b"props",
    b"state",
];

pub(super) fn script(path: &str, src: &[u8]) -> Script {
    let mut file = File {
        page: Page::new(src),
        levels: Levels::new(),
        is_typed: false,
        has_markup: false,
    };
    file.read();
    let File {
        mut page,
        is_typed,
        has_markup,
        ..
    } = file;
    for tag in std::mem::take(&mut page.tags) {
        page.component(&tag, &src[tag.clone()]);
    }
    let is_one = has_markup || !page.notes.scripts.is_empty();
    page.notes.component = is_one.then(|| component_name(path));
    let language = match is_typed {
        true => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        false => tree_sitter_javascript::LANGUAGE.into(),
    };
    let words = words_of(src, &page.notes.scripts);
    let mut script = finish(page, language, is_typed);
    name_stores(&mut script, &words);
    script
}

/// `$cart` is what the store `cart` holds. It loses its sign, so that it means what the
/// script calls so.
fn name_stores(script: &mut Script, words: &HashSet<&[u8]>) {
    let is_store = |written: &[u8]| {
        let name = written.strip_prefix(b"$").unwrap_or_default();
        !name.is_empty() && !name.starts_with(b"$") && words.contains(name) && !RUNES.contains(&name)
    };
    if !script.text.split(|b| !is_word(*b)).any(is_store) {
        return;
    }
    let mut parser = Parser::new();
    let tree = match parser.set_language(&script.language) {
        Ok(()) => crate::within::parse(&mut parser, &script.text),
        Err(_) => None,
    };
    let Some(tree) = tree else { return };
    let is_name = |node: Node| matches!(node.kind(), "identifier" | "shorthand_property_identifier");
    let mut stores = Vec::new();
    let mut cursor = tree.walk();
    loop {
        let node = cursor.node();
        if is_name(node) && is_store(&script.text[node.byte_range()]) {
            stores.push(node.start_byte());
        }
        if cursor.goto_first_child() || cursor.goto_next_sibling() {
            continue;
        }
        while cursor.goto_parent() && !cursor.goto_next_sibling() {}
        if cursor.node() == tree.root_node() {
            break;
        }
    }
    for at in stores {
        script.text[at] = b' ';
        script.notes.stores.insert(at + 1);
    }
}

/// The braces in a tag.
struct Braces<'f, 's> {
    page: &'f mut Page<'s>,
    end: usize,
}

impl Reads for Braces<'_, '_> {
    fn code(&mut self, at: usize) -> Option<usize> {
        let close = closing_brace(self.page.src, at, self.end);
        self.page.found(close)
    }
    const BRACES: bool = true;
    const IN_QUOTES: bool = true;
    const TEMPLATES: bool = false;
}

struct File<'s> {
    page: Page<'s>,
    levels: Levels<'s>,
    is_typed: bool,
    has_markup: bool,
}

impl<'s> File<'s> {
    fn read(&mut self) {
        let (src, end) = (self.page.src, self.page.src.len());
        let mut at = 0;
        while let Some(next) = src[at..].iter().position(|b| matches!(b, b'<' | b'{')) {
            at += next;
            let rest = &src[at..];
            if !self.page.goes_on() {
                at = self.page.start_anew(at);
            } else if rest.starts_with(b"{") {
                at = self.braces(at);
            } else if rest.starts_with(b"<!--") {
                let close = find(src, b"-->", at + 4..end);
                match self.page.found(close) {
                    Some(close) => {
                        self.comment(at..close + 3);
                        at = close + 3;
                    }
                    None => at += 4,
                }
            } else if rest.starts_with(b"</") {
                let close = find(src, b">", at..self.page.limit(at));
                match self.page.found(close) {
                    Some(close) => {
                        self.end_tag(at..close + 1);
                        at = close + 1;
                    }
                    None => at += 2,
                }
            } else if starts_tag(src, at) {
                let end = self.page.limit(at);
                let page = &mut self.page;
                let tag = tag(src, at, end, &mut Braces { page, end });
                match self.page.found(tag) {
                    Some(tag) => at = self.start_tag(&tag),
                    None => at += 1,
                }
            } else {
                at += 1;
            }
        }
        self.start_over(end);
    }

    /// Leaves out what is still open at `at`, and begins anew.
    fn start_over(&mut self, at: usize) {
        if let Some(first) = self.levels.first_brace() {
            self.page.leave_out(first..at);
        }
        self.levels = Levels::new();
    }

    /// `<!-- @component A button. -->` says what the component is.
    fn comment(&mut self, range: Range<usize>) {
        let text = trimmed(self.page.src, range.start + 4..(range.end - 3).max(range.start + 4));
        let says_it = self.page.src[text.clone()].starts_with(b"@component");
        let is_first = !self.has_markup && self.page.notes.scripts.is_empty();
        if says_it && self.levels.depth() == 0 && self.page.notes.described.is_none() {
            self.page.opening_comment(range.clone());
            self.page.blank(text.start..text.start + b"@component".len());
            self.page.notes.described = Some(range.start);
        } else if is_first {
            self.page.opening_comment(range);
        }
    }

    fn end_tag(&mut self, place: Range<usize>) {
        let name = &self.page.src[place.start + 2..place.end - 1];
        let length = name.iter().take_while(|b| !b.is_ascii_whitespace()).count();
        if let Some(braces) = self.levels.end_element(&name[..length]) {
            self.page.close(&braces, place);
        }
    }

    /// Reads a start tag, and gives the place behind it.
    fn start_tag(&mut self, tag: &Tag) -> usize {
        let src = self.page.src;
        let name = &src[tag.name.clone()];
        if matches!(name, b"script" | b"style") {
            return self.raw(tag, name);
        }
        self.has_markup = true;
        let gives_names = |a: &Attribute| src[a.name.clone()].starts_with(b"let:");
        let is_block = tag.attributes.iter().any(gives_names);
        self.page.put(tag.start, if is_block { b'{' } else { b';' });
        self.page.put(tag.close, b';');
        if name.contains(&b'.') || name.first().is_some_and(u8::is_ascii_uppercase) {
            self.page.tags.push(tag.name.clone());
        }
        for attribute in &tag.attributes {
            self.attribute(attribute);
        }
        self.note_actions(tag, name);
        if tag.closes_itself || has_no_end(name) {
            if is_block {
                self.page.put(tag.close, b'}');
            }
        } else {
            self.levels.element(name, tag.start, is_block);
        }
        tag.end
    }

    /// A script or a style: their text is no markup. A script is one of the component when
    /// it stands in no element. In markup that is broken it is one when it starts a line.
    fn raw(&mut self, tag: &Tag, name: &'s [u8]) -> usize {
        let (src, end) = (self.page.src, self.page.src.len());
        let is_own = name == b"script"
            && (self.levels.depth() == 0
                || (self.page.starts.binary_search(&tag.start).is_ok() && !self.levels.is_in(b"svelte:head")));
        if tag.closes_itself {
            return tag.end;
        }
        let close = self.page.end_of_raw(name, tag.end);
        if !is_own {
            return self.page.found(close).map_or(tag.end, |(_, behind)| behind);
        }
        self.start_over(tag.start);
        self.page.source_of_script(tag);
        let lang = text_of(src, tag, b"lang").or_else(|| text_of(src, tag, b"type"));
        self.is_typed |= matches!(lang, Some(b"ts" | b"typescript" | b"text/typescript"));
        let is_module = has(src, tag, b"module") || text_of(src, tag, b"context") == Some(b"module");
        let (close, behind) = close.unwrap_or((end, end));
        self.page.script(Part {
            range: tag.end..close,
            top: if is_module { Top::Module } else { Top::Instance },
        });
        behind
    }

    /// `<form method="POST" action="?/create">` and `<button formaction="?/remove">`.
    fn note_actions(&mut self, tag: &Tag, name: &[u8]) {
        let src = self.page.src;
        let is_form = name == b"form";
        let of = |a: &&Attribute| match &src[a.name.clone()] {
            b"formaction" => true,
            name => is_form && name == b"action",
        };
        let is_sign = |b: &u8| b.is_ascii_whitespace() || matches!(b, b'=' | b'"' | b'\'' | b'{' | b'`');
        for a in tag.attributes.iter().filter(of) {
            let written = &src[a.name.end..tag.end];
            let written = &written[written.iter().take_while(|b| is_sign(b)).count()..];
            let name = written.strip_prefix(b"?/").unwrap_or_default();
            // `?/remove&id={note.id}`
            let is_of_name = |b: &u8| is_word(*b) || *b == b'-';
            let name = &name[..name.iter().take_while(|b| is_of_name(b)).count()];
            if let Some(name) = std::str::from_utf8(name).ok().filter(|name| !name.is_empty()) {
                self.page.notes.actions.push((a.name.start, name.to_string()));
            }
        }
        let is_sent = text_of(src, tag, b"method").is_some_and(|m| m.eq_ignore_ascii_case(b"post"));
        if is_form && is_sent && !has(src, tag, b"action") {
            self.page.notes.actions.push((tag.start, "default".to_string()));
        }
    }

    fn attribute(&mut self, a: &Attribute) {
        let src = self.page.src;
        let name = &src[a.name.clone()];
        let kind = name.split(|b| *b == b':').next().unwrap_or(name);
        // `fade` of `transition:fade|global`
        let start = a.name.start + kind.len() + 1;
        let named = src.get(start..a.name.end).unwrap_or_default();
        let argument = start..start + named.iter().take_while(|b| **b != b'|').count();
        match kind {
            b"let" => return self.given(a, argument),
            b"animate" | b"in" | b"out" | b"transition" | b"use" => self.named(argument),
            _ => {}
        }
        match &a.value {
            Value::Code(inside) if name.is_empty() => self.block(inside),
            Value::Code(inside) => {
                if self.page.value(&(a.name.start..inside.end + 1), inside) {
                    self.page.piece(inside.start - 1..inside.end + 1);
                }
            }
            Value::Mixed(parts) => parts.iter().for_each(|inside| self.block(inside)),
            _ => {}
        }
    }

    /// The function that an attribute names itself: `tooltip` of `use:tooltip={text}`.
    fn named(&mut self, name: Range<usize>) {
        let is_of_name = |b: &u8| is_word(*b) || *b == b'.';
        if !name.is_empty() && self.page.src[name.clone()].iter().all(is_of_name) {
            self.page.keep(name.clone());
            self.page.put(name.start - 1, b';');
            self.page.end_statement(name.end);
            self.page.piece(name);
        }
    }

    /// `let:item` and `let:item={row}` as `let item;` and `let      row ;`: what a component
    /// gives to its content.
    fn given(&mut self, a: &Attribute, argument: Range<usize>) {
        let (names, end) = match &a.value {
            Value::Code(inside) => (trimmed(self.page.src, inside.clone()), inside.end),
            _ => (argument, a.name.end),
        };
        if !names.is_empty() {
            self.page.end_statement(a.name.start - 1);
            self.page.write(a.name.start, b"let ");
            self.page.keep(names);
            self.page.put(end, b';');
            self.page.piece(a.name.start..end + 1);
        }
    }

    /// Reads what stands in braces, and gives the place behind it.
    fn braces(&mut self, at: usize) -> usize {
        let (src, limit) = (self.page.src, self.page.limit(at));
        let first = behind_blanks(src, at + 1, limit);
        let sign = src.get(first).copied().unwrap_or(b' ');
        let is_end = sign == b'/' && !matches!(src.get(first + 1), Some(b'/' | b'*'));
        let close = match is_end {
            // `{/if}</b>` would be read as a regular expression.
            true => find(src, b"}", first..limit),
            false => closing_brace(src, at + 1, limit),
        };
        let Some(close) = self.page.found(close) else {
            return at + 1;
        };
        self.has_markup = true;
        let place = at..close + 1;
        let word_at = |from: usize| {
            let letters = src[from.min(close)..close].iter();
            from..from + letters.take_while(|b| b.is_ascii_alphabetic()).count()
        };
        let word = word_at(first + 1);
        let declares = |word: &Range<usize>| {
            let is_followed = src[word.end.min(close)].is_ascii_whitespace();
            is_followed && matches!(src.get(word.clone()), Some(b"const" | b"let"))
        };
        match sign {
            b'/' if is_end => {
                if let Some(braces) = self.levels.end_block() {
                    self.page.close(&braces, place);
                }
            }
            b'#' => self.open(place, word),
            b':' => self.branch(place, word),
            // `{@const total = note.a + note.b}`
            b'@' if declares(&word) => self.declare(place, word.start),
            _ if declares(&word_at(first)) => self.declare(place, first),
            _ => self.block(&(at + 1..close)),
        }
        close + 1
    }

    /// Code that stands alone in braces, as a block: `{note.title}`, `{...rest}`,
    /// `{@render children()}`.
    fn block(&mut self, inside: &Range<usize>) {
        let src = self.page.src;
        let mut code = trimmed(src, inside.clone());
        if src[code.clone()].starts_with(b"...") {
            code.start += 3;
        } else if src[code.clone()].starts_with(b"@") {
            let word = src[code.start + 1..code.end].iter();
            code.start += 1 + word.take_while(|b| b.is_ascii_alphabetic()).count();
        }
        if !code.is_empty() {
            // `a={b} c="d {e}"`: the value before is a statement without an end.
            self.page.end_statement(inside.start.saturating_sub(2));
            self.page.keep(code);
            self.page.put(inside.start - 1, b'{');
            self.page.put(inside.end, b'}');
            self.page.piece(inside.start - 1..inside.end + 1);
        }
    }

    /// What is named in an element is known only there, so the element becomes a block.
    fn name_something(&mut self) {
        if let Some(start) = self.levels.open_element() {
            self.page.put(start, b'{');
        }
    }

    /// `{@const total = a + b}` as `; const total = a + b;`
    fn declare(&mut self, place: Range<usize>, from: usize) {
        self.name_something();
        self.page.keep(from..place.end - 1);
        self.page.put(place.start, b';');
        self.page.put(place.end - 1, b';');
        self.page.piece(place);
    }

    /// `{#if}`, `{#each}`, `{#await}`, `{#key}` and `{#snippet}`.
    fn open(&mut self, place: Range<usize>, word: Range<usize>) {
        let src = self.page.src;
        let close = place.end - 1;
        let code = trimmed(src, word.end..close);
        if &src[word.clone()] == b"snippet" {
            // `;function row(note){`
            self.name_something();
            self.page.put(place.start, b';');
            self.page.write(word.start - 1, b"function");
            self.page.keep(code);
            self.page.put(close, b'{');
            self.page.heads.insert(close, place.start);
            self.page.pieces.push(Piece {
                range: place.start..close,
                is_head: true,
            });
            self.levels.block(close);
            return;
        }
        match &src[word.clone()] {
            b"each" => self.each(word.start - 1, code),
            b"await" => self.wait(code),
            _ => self.page.keep(code),
        }
        self.page.put(place.start, b'{');
        self.page.put(close, b';');
        self.page.piece(place.start + 1..place.end);
        self.levels.block(place.start);
    }

    /// `#each notes as note, i (note.id)` as `let $=notes ,  note, i ;note.id `.
    fn each(&mut self, start: usize, code: Range<usize>) {
        let src = self.page.src;
        let equals = (start + 5..code.start).rev().find(|at| !is_line_end(src[*at]));
        let (Some(equals), Some(marks)) = (equals, marks_of(src, code.clone())) else {
            return;
        };
        self.page.write(start, b"let $");
        self.page.put(equals, b'=');
        self.page.keep(code.clone());
        // `notes as Note[] as note`: the last one names the note.
        let is_joint = |m: &&Mark| m.what == What::As;
        let Some(joint) = marks.iter().rev().find(is_joint).map(|m| m.at) else {
            return;
        };
        self.page.write(joint, b", ");
        let key = marks.iter().find(|m| m.what == What::Opens && m.at > joint);
        if let Some(key) = key.filter(|_| src[code.end - 1] == b')') {
            self.page.put(key.at, b';');
            self.page.put(code.end - 1, b' ');
        }
    }

    /// `load() then notes` as `load() ;let notes`.
    fn wait(&mut self, code: Range<usize>) {
        let src = self.page.src;
        self.page.keep(code.clone());
        let marks = marks_of(src, code.clone()).unwrap_or_default();
        let is_joint = |m: &&Mark| matches!(m.what, What::Then | What::Catch) && m.at > code.start;
        let Some(joint) = marks.iter().find(is_joint) else {
            return;
        };
        let (word, names): (&[u8], &[u8]) = match joint.what {
            What::Then => (b";   ", b";let"),
            _ => (b";    ", b";let "),
        };
        let has_names = joint.at + word.len() < code.end;
        self.page.write(joint.at, if has_names { names } else { word });
    }

    /// `{:else if x}` as `}{       x;`, and `{:then notes}` as `}{ let notes;`.
    fn branch(&mut self, place: Range<usize>, word: Range<usize>) {
        let src = self.page.src;
        let Some(mut braces) = self.levels.end_block() else {
            return;
        };
        let mut code = trimmed(src, word.end..place.end - 1);
        let gives_names = matches!(&src[word.clone()], b"then" | b"catch") && !code.is_empty();
        if src[code.clone()].starts_with(b"if") && src.get(code.start + 2).is_some_and(|b| !is_word(*b)) {
            code = trimmed(src, code.start + 2..code.end);
        }
        let room = if gives_names { code.start - 4 } else { word.end };
        let free: Vec<usize> = (place.start..room).filter(|at| !is_line_end(src[*at])).collect();
        if free.len() <= braces.len() {
            self.page.leave_out(braces[braces.len() - 1]..place.start);
            braces.clear();
        }
        let Some(brace) = free.get(braces.len()).copied() else {
            return;
        };
        free[..braces.len()].iter().for_each(|at| self.page.put(*at, b'}'));
        self.page.put(brace, b'{');
        self.levels.block(brace);
        if !gives_names || self.page.write(code.start - 4, b"let ") {
            self.page.keep(code);
        }
        self.page.put(place.end - 1, b';');
        self.page.piece(brace + 1..place.end);
    }
}
