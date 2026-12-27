//! Vue, Svelte and Astro: a component in a file of its own, with a script and markup.
//!
//! No other parser is needed for them. The file is put onto a text of TypeScript that has
//! as many bytes and the same line ends: the scripts stay as they are, of the markup only
//! what is code comes back at its own place, and everything else becomes blanks. So the
//! reader of TypeScript reads it, with the right lines, and all that Argus knows about
//! TypeScript holds here too.
//!
//! `<li v-for="order in orders" @click="open(order)">{{ order.total }}</li>` is read as
//! `{  ;let order ;( orders)  ;(open(order));;( order.total );}`: a block, because an
//! element gives names to what is in it.
//!
//! Markup that is not understood stays blank and costs nothing but its own links.

mod astro;
mod code;
mod levels;
mod name;
mod svelte;
mod tags;
mod vue;

pub(crate) use code::is_word;
pub(crate) use name::pascal_case;

use crate::typescript::first_name;
use crate::within;
use argus_core::lang;
use code::{find, marks_of, trimmed, Mark};
use name::component_name;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tags::{Attribute, Tag, Value};
use tree_sitter::{Language, Node, Parser, Tree};

/// How many times something is looked for that never comes, before the rest of the markup
/// is left alone. Each time costs as long as the file is.
const MOST_MISSES: usize = 32;

/// A file with markup as the reader of TypeScript reads it.
pub(crate) struct Script {
    /// As many bytes as the file has, with its line ends.
    pub text: Vec<u8>,
    pub language: Language,
    /// It is written in TypeScript, whose compiler checks types.
    pub is_typed: bool,
    pub notes: Notes,
}

/// What the text of the script does not say.
#[derive(Debug, Default)]
pub(crate) struct Notes {
    /// The name of the component. None for a file that is none: a `.vue` file with styles.
    pub component: Option<String>,
    /// The scripts of the file. Everything else is markup.
    pub scripts: Vec<Part>,
    /// Where the names of components stand that the markup renders.
    pub tags: HashSet<usize>,
    /// Where the names of stores stand whose value is meant: `$cart` of Svelte.
    pub stores: HashSet<usize>,
    /// Where the comment stands that says what the component is, when it says so.
    pub described: Option<usize>,
    /// The actions of a page of SvelteKit that its forms are sent to, and where they are
    /// named: `create` of `action="?/create"`, `default` of a form that names none.
    pub actions: Vec<(usize, String)>,
}

/// A script of the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Part {
    pub range: Range<usize>,
    pub top: Top,
}

/// What the code at the top of a script is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Top {
    /// The top of the file: other files can import what it exports.
    Module,
    /// The inside of the component: `<script setup>`. A type in it, and what it exports,
    /// is at the top of the file.
    Component,
    /// The same in Svelte, where what it exports is what the component is given.
    Instance,
}

impl Notes {
    /// The script that a byte stands in; none for the markup.
    pub fn script(&self, at: usize) -> Option<&Part> {
        let before = self.scripts.partition_point(|part| part.range.start <= at);
        let last = self.scripts[..before].last();
        last.filter(|part| part.range.contains(&at))
    }

    /// Whether an expression starts with what a store holds: `$cart.items`.
    pub fn is_store(&self, expression: Node) -> bool {
        !self.stores.is_empty() && first_name(expression).is_some_and(|n| self.stores.contains(&n.start_byte()))
    }
}

/// Puts a file onto the text of its script. `None` for a language without markup.
pub(crate) fn script(path: &str, src: &[u8]) -> Option<Script> {
    match crate::lang_of(path)? {
        lang::VUE => Some(vue::script(path, src)),
        lang::SVELTE => Some(svelte::script(path, src)),
        lang::ASTRO => Some(astro::script(path, src)),
        _ => None,
    }
}

/// Reads the text, and once more without the markup in it that is no TypeScript.
fn finish(mut page: Page, language: Language, is_typed: bool) -> Script {
    let mut parser = Parser::new();
    if parser.set_language(&language).is_ok() {
        let is_whole = |tree: Option<Tree>| tree.is_some_and(|t| !t.root_node().has_error());
        if !is_whole(within::parse(&mut parser, &page.out)) {
            page.check(|piece| is_whole(within::parse(&mut parser, piece)));
        }
    }
    Script {
        text: page.out,
        language,
        is_typed,
        notes: page.notes,
    }
}

/// The text while it is written.
struct Page<'s> {
    src: &'s [u8],
    out: Vec<u8>,
    /// Each piece of code that was taken out of the markup.
    pieces: Vec<Piece>,
    /// The names of the tags that can be components.
    tags: Vec<Range<usize>>,
    /// The brace of a block -> where the code starts that stands in front of it.
    heads: HashMap<usize, usize>,
    /// What was left out, so that nothing is blanked twice.
    left_out: Vec<Range<usize>>,
    /// Where a script or a style starts a line. No markup goes over that, however broken it is.
    starts: Vec<usize>,
    /// The names of the elements without an end tag in the rest of the file whose content is
    /// no markup.
    endless: Vec<&'s [u8]>,
    notes: Notes,
    misses: usize,
}

/// A piece of code that can be read alone.
struct Piece {
    range: Range<usize>,
    /// It needs the block behind it: `function row(note)`.
    is_head: bool,
}

impl<'s> Page<'s> {
    fn new(src: &'s [u8]) -> Page<'s> {
        let blank = |b: &u8| if is_line_end(*b) { *b } else { b' ' };
        Page {
            src,
            out: src.iter().map(blank).collect(),
            pieces: Vec::new(),
            tags: Vec::new(),
            heads: HashMap::new(),
            left_out: Vec::new(),
            starts: starts_of_blocks(src),
            endless: Vec::new(),
            notes: Notes::default(),
            misses: 0,
        }
    }

    /// Whether it still pays to look for what closes something.
    fn goes_on(&self) -> bool {
        self.misses < MOST_MISSES
    }

    /// Where markup that starts at `at` has to be over.
    fn limit(&self, at: usize) -> usize {
        let next = self.starts.partition_point(|start| *start <= at);
        self.starts.get(next).copied().unwrap_or(self.src.len())
    }

    /// Leaves markup alone in which nothing ends: gives the next script or style.
    fn start_anew(&mut self, at: usize) -> usize {
        self.misses = 0;
        let next = self.starts.partition_point(|start| *start < at);
        self.starts.get(next).copied().unwrap_or(self.src.len())
    }

    /// Where the content of a script or a style ends, and what is behind its end tag. That
    /// there is none is found out once, because it takes as long as the file is.
    fn end_of_raw(&mut self, name: &'s [u8], at: usize) -> Option<(usize, usize)> {
        if self.endless.len() > MOST_MISSES || self.endless.contains(&name) {
            return None;
        }
        let end = tags::end_of_raw(self.src, name, at, self.src.len());
        if end.is_none() {
            self.endless.push(name);
        }
        end
    }

    /// Counts a search that came to the end of the file.
    fn found<T>(&mut self, what: Option<T>) -> Option<T> {
        self.misses += usize::from(what.is_none());
        what
    }

    /// Takes a part of the file as it is.
    fn keep(&mut self, range: Range<usize>) {
        self.out[range.clone()].copy_from_slice(&self.src[range]);
    }

    fn blank(&mut self, range: Range<usize>) {
        for b in &mut self.out[range] {
            if !is_line_end(*b) {
                *b = b' ';
            }
        }
    }

    /// Puts a sign where the file has something else than the end of a line.
    fn put(&mut self, at: usize, sign: u8) {
        if let Some(b) = self.out.get_mut(at).filter(|b| !is_line_end(**b)) {
            *b = sign;
        }
    }

    /// Ends the statement before, where nothing stands yet.
    fn end_statement(&mut self, at: usize) {
        if self.out.get(at) == Some(&b' ') {
            self.out[at] = b';';
        }
    }

    /// Writes words there. False when a line ends in one of them.
    fn write(&mut self, at: usize, words: &[u8]) -> bool {
        let place = &mut self.out[at..at + words.len()];
        let fits = place.iter().zip(words).all(|(b, new)| !is_line_end(*b) || *new == b' ');
        if fits {
            for (b, new) in place.iter_mut().zip(words) {
                if !is_line_end(*b) {
                    *b = *new;
                }
            }
        }
        fits
    }

    fn piece(&mut self, range: Range<usize>) {
        let is_head = false;
        self.pieces.push(Piece { range, is_head });
    }

    /// Leaves out the end of what was read, from the brace of a block on.
    fn leave_out(&mut self, range: Range<usize>) {
        let start = self.heads.get(&range.start).copied().unwrap_or(range.start);
        self.tags.truncate(self.tags.partition_point(|tag| tag.start < start));
        let mut end = range.end;
        while let Some(inside) = self.left_out.pop_if(|r| r.start >= start) {
            self.blank(inside.end..end);
            end = inside.start;
        }
        self.blank(start..end);
        self.left_out.push(start..range.end);
    }

    /// Closes the blocks whose braces are given, the outermost last, in the place of the
    /// end tag that stands there.
    fn close(&mut self, braces: &[usize], place: Range<usize>) {
        let free: Vec<usize> = place.clone().filter(|at| !is_line_end(self.out[*at])).collect();
        match (free.get(..braces.len()), braces.last()) {
            (Some(free), _) => free.iter().for_each(|at| self.out[*at] = b'}'),
            (None, Some(outermost)) => self.leave_out(*outermost..place.end),
            (None, None) => {}
        }
    }

    /// The code between two quotes or braces, in parentheses: `:a="x"`, `a={x}`. Gives its
    /// marks when it can be code.
    fn expression(&mut self, inside: &Range<usize>) -> Option<Vec<Mark>> {
        if trimmed(self.src, inside.clone()).is_empty() {
            return None;
        }
        let marks = marks_of(self.src, inside.clone())?;
        self.keep(inside.clone());
        self.put(inside.start - 1, b'(');
        self.put(inside.end, b')');
        Some(marks)
    }

    /// The value of an attribute as a statement of its own. The name of the attribute, which
    /// stands there no more, has room for what ends the one before.
    fn value(&mut self, whole: &Range<usize>, inside: &Range<usize>) -> bool {
        let is_read = self.expression(inside).is_some();
        if is_read {
            self.end_before(whole.start..inside.start - 1);
        }
        is_read
    }

    /// The same for a value of several statements: `a(); b()`.
    fn statements(&mut self, whole: &Range<usize>, inside: &Range<usize>) -> bool {
        self.keep(inside.clone());
        self.put(inside.start - 1, b'{');
        self.put(inside.end, b'}');
        self.end_before(whole.start..inside.start - 1);
        true
    }

    fn end_before(&mut self, place: Range<usize>) {
        if let Some(at) = place.rev().find(|at| self.out[*at] == b' ') {
            self.out[at] = b';';
        }
    }

    /// Takes a script of the file.
    fn script(&mut self, part: Part) {
        let range = part.range.clone();
        self.keep(range.clone());
        self.end_statement(range.start - 1);
        // A last line without a `;` would take one from here, and its symbol this line.
        let behind = trimmed(self.src, range.clone()).end;
        match self.src[behind..range.end].contains(&b'\n') && range.end + 1 < self.out.len() {
            true => _ = self.write(range.end, b"{}"),
            false => self.end_statement(range.end),
        }
        self.notes.scripts.push(part);
    }

    /// `<script src="./order.ts">` runs what stands in another file.
    fn source_of_script(&mut self, tag: &Tag) {
        let is_it = |a: &&Attribute| &self.src[a.name.clone()] == b"src";
        let source = tag.attributes.iter().find(is_it).map(|a| a.value.clone());
        if let Some(Value::Quoted(source)) = source {
            self.write(tag.start, b"import ");
            self.keep(source.start - 1..source.end + 1);
            self.end_statement(source.end + 1);
            self.piece(tag.start..source.end + 1);
        }
    }

    /// The comment that opens the file says what the component is, as one of TypeScript.
    fn opening_comment(&mut self, range: Range<usize>) {
        let inside = range.start + 4..range.end - 3;
        if inside.start <= inside.end && find(self.src, b"*/", inside.clone()).is_none() {
            self.keep(inside);
            self.write(range.start, b"/*");
            self.write(range.end - 2, b"*/");
        }
    }

    /// The name of a component that is rendered, as the script knows it: `OrderCard` for
    /// `<order-card>`.
    fn component(&mut self, tag: &Range<usize>, name: &[u8]) {
        if name.len() > tag.len() || !name.iter().all(|b| is_word(*b) || *b == b'.') {
            return;
        }
        self.write(tag.start, name);
        self.end_statement(tag.end);
        self.piece(tag.clone());
        self.notes.tags.insert(tag.start);
    }

    /// Takes out what is no TypeScript by itself.
    fn check(&mut self, mut is_whole: impl FnMut(&[u8]) -> bool) {
        for piece in std::mem::take(&mut self.pieces) {
            let mut alone = self.out[piece.range.clone()].to_vec();
            if piece.is_head {
                alone.extend(b"{}");
            }
            if !is_whole(&alone) {
                self.blank(piece.range);
            }
        }
    }
}

/// The names and the other words of the scripts.
fn words_of<'s>(src: &'s [u8], scripts: &[Part]) -> HashSet<&'s [u8]> {
    let code = scripts.iter().map(|part| &src[part.range.clone()]);
    code.flat_map(|code| code.split(|b| !is_word(*b))).collect()
}

/// Where a line starts with `<script` or `<style`.
fn starts_of_blocks(src: &[u8]) -> Vec<usize> {
    let ends = src.iter().enumerate().filter(|(_, b)| **b == b'\n');
    let is_block = |at: &usize| src[*at..].starts_with(b"<script") || src[*at..].starts_with(b"<style");
    ends.map(|(at, _)| at + 1).filter(is_block).collect()
}

fn is_line_end(b: u8) -> bool {
    b == b'\n' || b == b'\r'
}

#[cfg(test)]
mod tests;
