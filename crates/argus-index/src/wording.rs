//! What a function says, word by word, so that two functions can be compared.
//!
//! [`wording`] reads the body of each function from the syntax tree of its file.
//! What a function calls its own parameters and variables is kept apart from the
//! names that mean something outside of it, because only those and the literals
//! tell whether two functions do the same. Beside the words it says what a
//! comparison has to know: whether the function uses the object it belongs to,
//! whether its name is its author's choice, and from where it can be called.
//!
//! Which variables are local is known for the languages of [`locals`]. In every
//! other one a variable stays a name, so two copies that only call their
//! variables otherwise look less alike than they are: never more.

mod components;
mod locals;

use crate::{generic, markup, typescript};
use argus_core::{kind, lang, SymbolRec};
use components::Component;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::{Language, Node, Parser, Point};

/// Deepest syntax nesting that is followed, as in the extractors.
const MAX_DEPTH: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Word {
    /// A parameter or a variable of the function itself, as it is called there.
    Local(String),
    /// The function's own name.
    Own,
    /// A name that means something outside of the function.
    Name(String),
    /// A text literal without its quotes. What is put in when the program runs
    /// stands as `{}`, and its words follow.
    Text(String),
    Number(String),
    /// An operator, a keyword or another sign.
    Sign(String),
    /// A sign that changes what the code does, but that nearly every function
    /// has: it says nothing about how alike two are, only whether they are the
    /// same.
    Quiet(&'static str),
}

/// From where a function can be called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reach {
    /// From its own file, or nothing more is known.
    File,
    /// From the files beside it too.
    Folder,
    /// From all code of its package.
    Package,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wording {
    /// The body.
    pub words: Vec<Word>,
    /// The words of each block of the body, as their first and the one after
    /// their last: what a condition or a loop holds. Python ends a block with
    /// nothing but less space, and braces are left out of `words`.
    pub blocks: Vec<(usize, usize)>,
    /// The decorators, annotations and attributes on it, as written.
    pub decorators: Vec<String>,
    /// Names of the parameters, in order, without the object it belongs to.
    pub parameters: Vec<String>,
    /// Literals among the parameters: their default values.
    pub defaults: Vec<String>,
    /// The types that the parameters and the result are written with.
    pub types: BTreeSet<String>,
    /// Components it renders (`Dialog` of `<Dialog>`).
    pub tags: BTreeSet<String>,
    /// Macros it uses: the calls of a file are known without them.
    pub macros: BTreeSet<String>,
    /// The comments in it and right above it.
    pub comments: String,
    /// It uses the object it belongs to, or what the component that it stands in holds.
    pub uses_self: bool,
    /// It is called on an object, as far as is known: no plain function, and not
    /// marked as one that belongs to its class.
    pub needs_object: bool,
    /// Its name is set by the language or a framework: a constructor, the method
    /// of a trait, an overridden one.
    pub named_by_others: bool,
    /// It is only there under a condition (`#[cfg(...)]`).
    pub conditional: bool,
    pub reach: Reach,
}

/// The wording of each of `functions`, symbols of the file `path` as
/// [`crate::parse_file`] gives them. `None` for one whose syntax was not found, and for
/// the component that a file is.
pub fn wording(path: &str, src: &[u8], functions: &[&SymbolRec]) -> Vec<Option<Wording>> {
    let nothing = || functions.iter().map(|_| None).collect();
    let script = markup::script(path, src);
    let found = match &script {
        Some(script) => Some((
            lang::TYPESCRIPT,
            script.language.clone(),
            Cow::Borrowed(script.text.as_slice()),
        )),
        None => grammar_of(path, src),
    };
    let Some((lang, language, read)) = found else {
        return nothing();
    };
    let mut parser = Parser::new();
    if parser.set_language(&language).is_err() {
        return nothing();
    }
    let Some(tree) = crate::within::parse(&mut parser, &read) else {
        return nothing();
    };
    // In the text of a component all that is no code is blank.
    let src = match script {
        Some(_) => &*read,
        None => generic::text_of_nodes(src, &read),
    };
    let text = String::from_utf8_lossy(src);
    let file = File {
        path,
        lang,
        src,
        root: tree.root_node(),
        functions: Functions::of(tree.root_node(), src),
        lines: text.lines().collect(),
        exported: match lang {
            lang::TYPESCRIPT | lang::JAVASCRIPT => exported_names(tree.root_node(), src),
            _ => HashSet::new(),
        },
        is_program: lang == lang::GO && text.lines().any(|l| l.trim_end() == "package main"),
        component: script
            .as_ref()
            .and_then(|s| Component::of(path, &s.notes, tree.root_node(), src)),
    };
    functions.iter().map(|f| file.read(f)).collect()
}

fn grammar_of<'s>(path: &str, src: &'s [u8]) -> Option<(&'static str, Language, Cow<'s, [u8]>)> {
    match crate::lang_of(path)? {
        lang::PYTHON => Some((lang::PYTHON, tree_sitter_python::LANGUAGE.into(), Cow::Borrowed(src))),
        lang @ (lang::TYPESCRIPT | lang::JAVASCRIPT) => Some((lang, typescript::grammar(path), Cow::Borrowed(src))),
        lang => generic::grammar_and_text(path, src, lang),
    }
}

/// The functions of a file, in the order they are written. They are looked for once: in a file
/// with many functions on each line, the smallest node over the lines of one is the whole file.
struct Functions<'t> {
    all: Vec<Node<'t>>,
    /// The places in `all` by the name each has where it is written; none for one without.
    by_name: HashMap<Option<String>, Vec<usize>>,
}

impl<'t> Functions<'t> {
    fn of(root: Node<'t>, src: &[u8]) -> Functions<'t> {
        let mut all = Vec::new();
        let mut by_name: HashMap<Option<String>, Vec<usize>> = HashMap::new();
        let mut cursor = root.walk();
        let mut above: Vec<Node<'t>> = Vec::new();
        'walk: loop {
            let node = cursor.node();
            let is_followed = node.is_named() && !is_decoration(node.kind());
            if is_followed && is_function(node) {
                by_name
                    .entry(name_of(node, above.last().copied(), src))
                    .or_default()
                    .push(all.len());
                all.push(node);
            }
            if is_followed && cursor.goto_first_child() {
                above.push(node);
                continue;
            }
            while !cursor.goto_next_sibling() {
                if !cursor.goto_parent() {
                    break 'walk;
                }
                above.pop();
            }
        }
        Functions { all, by_name }
    }

    /// The first in `outer` that is called `name`, or has no name.
    fn first(&self, outer: Node<'t>, name: &str, is_inside: &dyn Fn(Node) -> bool) -> Option<Node<'t>> {
        let first_of = |name: &Option<String>| {
            let places = self.by_name.get(name)?;
            let from = places.partition_point(|i| self.all[*i].start_byte() < outer.start_byte());
            let mut near = places[from..]
                .iter()
                .take_while(|i| self.all[**i].start_byte() <= outer.end_byte());
            near.find(|i| self.all[**i].end_byte() <= outer.end_byte() && is_inside(self.all[**i]))
                .copied()
        };
        let found = [first_of(&Some(name.to_string())), first_of(&None)];
        found.into_iter().flatten().min().map(|i| self.all[i])
    }
}

/// What a function is called where it is written, as far as that is known.
fn name_of(function: Node, holder: Option<Node>, src: &[u8]) -> Option<String> {
    let own = function.child_by_field_name("name").or_else(|| declared(function));
    let name = own.or_else(|| {
        let holder = holder?;
        holder
            .child_by_field_name("name")
            .or_else(|| holder.child_by_field_name("key"))
    })?;
    Some(name.utf8_text(src).unwrap_or("").trim_matches(['"', '\'']).to_string())
}

struct File<'a, 't> {
    path: &'a str,
    lang: &'static str,
    src: &'a [u8],
    root: Node<'t>,
    functions: Functions<'t>,
    lines: Vec<&'a str>,
    /// Names the file hands out (TypeScript and JavaScript).
    exported: HashSet<String>,
    /// A Go program: no other package can import it.
    is_program: bool,
    component: Option<Component>,
}

impl<'t> File<'_, 't> {
    fn text(&self, node: Node) -> &str {
        node.utf8_text(self.src).unwrap_or("")
    }

    fn read(&self, f: &SymbolRec) -> Option<Wording> {
        if self.component.as_ref().is_some_and(|c| c.is(f)) {
            return None;
        }
        let component = self.component.as_ref().filter(|c| c.has(f));
        let (outer, function) = self.node_of(f)?;
        let body = body_of(function);
        let mut reader = Reader {
            file: self,
            own: &f.name,
            itself: self.receiver(function),
            locals: locals::of(function, self.lang, self.src),
            implicit: f.kind == kind::METHOD && has_implicit_self(self.lang),
            component,
            out: Wording {
                words: Vec::new(),
                blocks: Vec::new(),
                decorators: self.decorators(outer, function),
                parameters: Vec::new(),
                defaults: Vec::new(),
                types: BTreeSet::new(),
                tags: BTreeSet::new(),
                macros: BTreeSet::new(),
                comments: self.comments_above(f),
                uses_self: false,
                needs_object: false,
                named_by_others: false,
                conditional: is_conditional(outer, self.src),
                reach: Reach::File,
            },
            too_deep: false,
        };
        if body != function {
            reader.header(function, body);
            // Python has a comment before the first statement beside the body.
            let mut cursor = function.walk();
            for comment in function.children(&mut cursor).filter(|c| c.kind().contains("comment")) {
                reader.note(self.text(comment));
            }
        }
        reader.words(body, 0);
        if reader.too_deep {
            return None;
        }
        let mut out = reader.out;
        let before = self.written_before(outer, function, f);
        let modifiers: HashSet<&str> = before
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|w| !w.is_empty())
            .collect();
        // A static function has no object: the bare names are those of its class.
        out.uses_self &= !(has_implicit_self(self.lang) && modifiers.contains("static"));
        let of_class = ["static", "staticmethod", "classmethod"]
            .iter()
            .any(|m| modifiers.contains(m));
        out.needs_object = match self.lang {
            lang::RUST => function.child_by_field_name("parameters").is_some_and(|p| {
                let mut cursor = p.walk();
                let takes_self = p.named_children(&mut cursor).any(|c| c.kind() == "self_parameter");
                takes_self
            }),
            _ => f.kind == kind::METHOD && !of_class,
        };
        out.named_by_others = is_named_by_others(function, f, &modifiers, self.src)
            || component.is_some_and(|c| c.is_called_by_vue(f, function, self.src));
        out.reach = match component {
            Some(_) => Reach::File,
            None => self.reach(outer, f, &before, &modifiers),
        };
        Some(out)
    }

    /// The declaration of `f` with what belongs to it (`export`, decorators), and
    /// the function in it.
    fn node_of(&self, f: &SymbolRec) -> Option<(Node<'t>, Node<'t>)> {
        let first = usize::try_from(f.start_line - 1).ok()?;
        let last = usize::try_from(f.end_line - 1).ok()?;
        let from = self.lines.get(first)?;
        let to = self.lines.get(last)?.trim_end().trim_end_matches([';', ',']);
        let start = Point::new(first, from.len() - from.trim_start().len());
        let end = Point::new(last, to.len().max(usize::from(first == last) * (start.column + 1)));
        let outer = self.root.descendant_for_point_range(start, end)?;
        let is_inside = |n: Node| n.start_position().row >= first && n.end_position().row <= last;
        if let Some(function) = self.functions.first(outer, &f.name, &is_inside) {
            return Some((if is_inside(outer) { outer } else { function }, function));
        }
        // A language whose functions are not known by the kind of their node.
        is_inside(outer).then_some((outer, outer))
    }

    /// What Go calls the object a method belongs to.
    fn receiver(&self, function: Node) -> Option<String> {
        let list = function.child_by_field_name("receiver")?;
        let name = list.named_child(0)?.child_by_field_name("name")?;
        Some(self.text(name).to_string())
    }

    /// What is written on the function to change it: `@admin_only`, `#[inline]`,
    /// `[Authorize]`. A modifier that is a word (`public`) is not.
    fn decorators(&self, outer: Node, function: Node) -> Vec<String> {
        let mut found = Vec::new();
        let mut take = |node: Node, depth: usize| self.take_decorators(node, depth, &mut found);
        let mut around = vec![function, outer];
        // Python's decorators stand around the function, Rust's before it.
        let mut up = function.parent();
        while let Some(wrapper) = up.filter(|p| p.kind() == "decorated_definition") {
            around.push(wrapper);
            up = wrapper.parent();
        }
        for node in [function, outer] {
            let mut before = node.prev_named_sibling();
            let is_on_it = |b: &Node| is_decoration(b.kind()) || b.kind() == "attribute_item" || is_comment(b.kind());
            while let Some(b) = before.filter(is_on_it) {
                take(b, 0);
                before = b.prev_named_sibling();
            }
        }
        around.dedup();
        for node in around {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                take(child, 0);
            }
        }
        found.sort();
        found.dedup();
        found
    }

    fn take_decorators(&self, node: Node, depth: usize, found: &mut Vec<String>) {
        let kind = node.kind();
        let is_written_on = is_decoration(kind) || ["attribute_item", "marker_annotation"].contains(&kind);
        if depth > 2 || !is_written_on {
            return;
        }
        if kind == "modifiers" || kind == "attribute_list" && node.named_child_count() > 1 {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                self.take_decorators(child, depth + 1, found);
            }
            return;
        }
        let text: String = self.text(node).split_whitespace().collect();
        found.push(text);
    }

    fn comments_above(&self, f: &SymbolRec) -> String {
        let start = (f.start_line - 1).max(0) as usize;
        let first = crate::leading_start(self.path, &self.lines, start);
        self.lines[first.min(start)..start.min(self.lines.len())].join("\n")
    }

    /// The source from the start of the declaration up to the name.
    fn written_before(&self, outer: Node, function: Node, f: &SymbolRec) -> String {
        let written =
            String::from_utf8_lossy(&self.src[outer.start_byte()..function.end_byte().max(outer.start_byte())]);
        let name = function
            .child_by_field_name("name")
            .or_else(|| declared(function))
            .map(|n| n.start_byte().saturating_sub(outer.start_byte()))
            .or_else(|| written.find(f.name.as_str()));
        written.get(..name.unwrap_or(0)).unwrap_or("").to_string()
    }

    fn reach(&self, outer: Node, f: &SymbolRec, before: &str, modifiers: &HashSet<&str>) -> Reach {
        let has = |word: &str| modifiers.contains(word);
        let package_unless = |hidden: bool| if hidden { Reach::File } else { Reach::Package };
        match self.lang {
            lang::RUST => package_unless(!has("pub") || before.contains("pub(") && !before.contains("pub(crate)")),
            lang::TYPESCRIPT | lang::JAVASCRIPT if f.kind == kind::METHOD => {
                let class = class_around(outer).and_then(|c| c.child_by_field_name("name"));
                let handed_out = class.is_some_and(|c| self.exported.contains(self.text(c)));
                package_unless(!handed_out || has("private") || has("protected") || f.name.starts_with('#'))
            }
            lang::TYPESCRIPT | lang::JAVASCRIPT => package_unless(!self.exported.contains(&f.name)),
            lang::PYTHON => package_unless(f.name.starts_with('_')),
            lang::GO if self.is_program || !f.name.starts_with(char::is_uppercase) => Reach::Folder,
            lang::GO => Reach::Package,
            lang::JAVA | lang::GROOVY if has("private") => Reach::File,
            lang::JAVA | lang::GROOVY if has("public") => Reach::Package,
            lang::JAVA | lang::GROOVY => Reach::Folder,
            lang::CSHARP => package_unless(!has("public") && !has("internal")),
            lang::KOTLIN | lang::SCALA | lang::PHP => package_unless(has("private") || has("protected")),
            lang::SWIFT => package_unless(has("private") || has("fileprivate")),
            lang::DART => package_unless(f.name.starts_with('_')),
            _ => Reach::File,
        }
    }
}

/// Walks one function.
struct Reader<'f, 'a, 't> {
    file: &'f File<'a, 't>,
    own: &'f str,
    /// What stands for the object it belongs to, where the language lets the
    /// author choose (Go).
    itself: Option<String>,
    locals: HashSet<String>,
    /// A bare name can be a member of the object.
    implicit: bool,
    /// The component whose names it sees.
    component: Option<&'f Component>,
    out: Wording,
    too_deep: bool,
}

impl Reader<'_, '_, '_> {
    /// Parameters and types: everything of `function` before its body.
    fn header(&mut self, function: Node, body: Node) {
        let mut cursor = function.walk();
        if !cursor.goto_first_child() {
            return;
        }
        loop {
            let part = cursor.node();
            let field = cursor.field_name().unwrap_or("");
            let is_name = field == "name" || field == "receiver";
            if part != body && part.start_byte() < body.start_byte() && !is_name && !is_decoration(part.kind()) {
                self.signature(part, is_type(part.kind(), field), 0);
            }
            if !cursor.goto_next_sibling() {
                return;
            }
        }
    }

    /// `typed`: inside of a type.
    fn signature(&mut self, node: Node, typed: bool, depth: usize) {
        if depth > MAX_DEPTH || is_comment(node.kind()) {
            return;
        }
        let text = self.file.text(node);
        if is_text(node) || is_number(node) {
            self.out.defaults.push(text.to_string());
            return;
        }
        // The `$` of PHP is a part of the name.
        if node.child_count() == 0 || matches!(node.kind(), "predefined_type" | "variable_name") {
            let is_name = node.is_named() && is_name_kind(node.kind());
            // `providers.Status` and `anyhow::Result` are the types `Status` and
            // `Result`: the package in front names no type.
            let qualifies = node.next_sibling().is_some_and(|s| matches!(s.kind(), "." | "::"));
            if (typed && is_name || node.kind() == "type_identifier") && !qualifies {
                self.out.types.insert(text.to_string());
            } else if is_name && self.locals.contains(text) && !is_itself(text) {
                let parameters = &mut self.out.parameters;
                let is_known = parameters.iter().any(|p| p == text);
                parameters.extend((!is_known).then(|| text.to_string()));
            }
            return;
        }
        let mut cursor = node.walk();
        if !cursor.goto_first_child() {
            return;
        }
        loop {
            let part = cursor.node();
            let typed = typed || is_type(part.kind(), cursor.field_name().unwrap_or(""));
            self.signature(part, typed, depth + 1);
            if !cursor.goto_next_sibling() {
                return;
            }
        }
    }

    fn words(&mut self, node: Node, depth: usize) {
        if depth > MAX_DEPTH {
            self.too_deep = true;
            return;
        }
        let kind = node.kind();
        if is_comment(kind) {
            let comment = self.file.text(node).to_string();
            self.note(&comment);
            return;
        }
        if is_text(node) {
            return self.literal(node, depth);
        }
        if is_number(node) {
            let number = number(self.file.text(node));
            return self.out.words.push(Word::Number(number));
        }
        if kind == "expression_statement" && node.child_count() == 1 && node.child(0).is_some_and(is_text) {
            // What a Python function says about itself.
            let doc = self.file.text(node).to_string();
            self.note(&doc);
            return;
        }
        if node.child_count() == 0 || matches!(kind, "predefined_type" | "variable_name" | "lifetime") {
            return self.leaf(node);
        }
        match kind {
            "macro_invocation" => {
                if let Some(name) = node.child_by_field_name("macro") {
                    let name = self.file.text(name).rsplit("::").next().unwrap_or("").to_string();
                    self.out.macros.insert(name);
                }
            }
            "jsx_opening_element" | "jsx_self_closing_element" => {
                if let Some(name) = node.child_by_field_name("name") {
                    let name = self.file.text(name);
                    if name.starts_with(char::is_uppercase) {
                        let name = name.to_string();
                        self.out.tags.insert(name);
                    }
                }
            }
            // Dropped with all other brackets, `(a + b) * c` would read as
            // `a + b * c` does.
            _ if kind.contains("parenthesized") => self.out.words.push(Word::Quiet("(")),
            _ => {}
        }
        let mut cursor = node.walk();
        if !cursor.goto_first_child() {
            return;
        }
        loop {
            let is_block = matches!(cursor.field_name(), Some("body" | "consequence" | "alternative"));
            let from = self.out.words.len();
            self.words(cursor.node(), depth + 1);
            if is_block {
                self.out.blocks.push((from, self.out.words.len()));
            }
            if !cursor.goto_next_sibling() {
                return;
            }
        }
    }

    fn note(&mut self, comment: &str) {
        self.out.comments.push('\n');
        self.out.comments.push_str(comment);
    }

    fn literal(&mut self, node: Node, depth: usize) {
        let mut cursor = node.walk();
        let holes: Vec<Node> = node.named_children(&mut cursor).filter(|c| is_hole(c.kind())).collect();
        let mut text = String::new();
        let mut at = node.start_byte();
        for hole in &holes {
            text.push_str(&String::from_utf8_lossy(&self.file.src[at..hole.start_byte()]));
            text.push_str("{}");
            at = hole.end_byte();
        }
        text.push_str(&String::from_utf8_lossy(&self.file.src[at..node.end_byte()]));
        let text = match node.kind() {
            // The text between two tags is written over several lines as it fits.
            "jsx_text" => text.split_whitespace().collect::<Vec<_>>().join(" "),
            _ => unquoted(&text).to_string(),
        };
        if node.kind() != "jsx_text" || !text.is_empty() {
            self.out.words.push(Word::Text(text));
        }
        for hole in holes {
            self.words(hole, depth + 1);
        }
    }

    fn leaf(&mut self, node: Node) {
        let text = self.file.text(node).trim();
        if text.is_empty() || is_formatting(text) || node.kind() == "lifetime" {
            return;
        }
        if let Some(quiet) = ["&", "await", "?", "return", "async"].into_iter().find(|q| *q == text) {
            return self.out.words.push(Word::Quiet(quiet));
        }
        if is_itself(text) || self.itself.as_deref() == Some(text) {
            self.out.uses_self = true;
            return self.out.words.push(Word::Sign("self".to_string()));
        }
        if !node.is_named() || !is_name_kind(node.kind()) || is_keyword(text) {
            return self.out.words.push(Word::Sign(text.to_string()));
        }
        // A field or a type is not the variable that is called like it.
        let can_be_local = matches!(
            node.kind(),
            "identifier"
                | "simple_identifier"
                | "variable_name"
                | "variable"
                | "name"
                | "scalar"
                | "shorthand_property_identifier"
        ) && !is_member(node);
        let word = if can_be_local && self.locals.contains(text) {
            Word::Local(text.to_string())
        } else if text == self.own {
            Word::Own
        } else {
            self.out.uses_self |= self.implicit && is_bare_member(node, text, self.file.lang)
                || can_be_local && self.component.is_some_and(|c| c.holds(text));
            Word::Name(text.to_string())
        };
        self.out.words.push(word);
    }
}

/// The languages in which a method names the members of its object without
/// saying so.
fn has_implicit_self(lang: &str) -> bool {
    matches!(
        lang,
        lang::JAVA
            | lang::CSHARP
            | lang::KOTLIN
            | lang::SCALA
            | lang::SWIFT
            | lang::CPP
            | lang::CUDA
            | lang::GROOVY
            | lang::DART
            | lang::RUBY
            | lang::SOLIDITY
    )
}

/// `total` in `total + 1` or in `total()`, not in `cart.total`. Names of types
/// are written with a capital; in C# the methods are too.
fn is_bare_member(node: Node, text: &str, lang: &str) -> bool {
    let is_called = node
        .parent()
        .is_some_and(|p| p.kind() == "invocation_expression" && p.child(0) == Some(node));
    let is_like_a_member = !text.starts_with(char::is_uppercase) || lang == lang::CSHARP && is_called;
    node.kind() != "type_identifier" && is_like_a_member && !is_member(node)
}

/// What stands behind a dot.
fn is_member(node: Node) -> bool {
    node.prev_sibling()
        .is_some_and(|before| matches!(before.kind(), "." | "?." | "::" | "->" | "!!." | "&."))
}

fn is_itself(text: &str) -> bool {
    matches!(text, "self" | "this" | "cls" | "Self" | "$this" | "super")
}

fn is_keyword(text: &str) -> bool {
    matches!(
        text,
        "true" | "false" | "True" | "False" | "null" | "nil" | "None" | "undefined" | "none"
    )
}

/// A literal without its quotes, one pair of them only: `"'"` is a quote and
/// no empty text. One with something before its quotes (`f"..."`, `b"..."`,
/// `r#"..."#`) stays as it is written: that changes what it is.
fn unquoted(text: &str) -> &str {
    let text = text.trim();
    if !text.starts_with(['"', '\'', '`']) {
        return text;
    }
    let is_triple = text.len() >= 6 && (text.starts_with("\"\"\"") || text.starts_with("\'\'\'"));
    let quote = &text[..if is_triple { 3 } else { 1 }];
    let inner = &text[quote.len()..];
    inner.strip_suffix(quote).unwrap_or(inner)
}

/// Signs that say how code is laid out, or how a variable is made, and not what
/// it does.
fn is_formatting(text: &str) -> bool {
    matches!(
        text,
        "," | ";"
            | "("
            | ")"
            | "{"
            | "}"
            | "let"
            | "const"
            | "var"
            | "val"
            | "mut"
            | "final"
            | "pub"
            | "export"
            | "function"
            | "=>"
    )
}

fn is_comment(kind: &str) -> bool {
    kind.contains("comment")
}

fn is_text(node: Node) -> bool {
    let kind = node.kind();
    node.is_named()
        && kind != "concatenated_string"
        && (kind.contains("string") && !kind.contains("type")
            || matches!(
                kind,
                "char_literal"
                    | "character_literal"
                    | "rune_literal"
                    | "char"
                    | "charlist"
                    | "regex"
                    | "regex_literal"
                    | "jsx_text"
                    | "heredoc"
                    | "text_block"
            ))
}

/// A place in a text that is filled in when the program runs.
fn is_hole(kind: &str) -> bool {
    let is_written = [
        "string",
        "content",
        "fragment",
        "escape",
        "start",
        "end",
        "text",
        "char",
        "quote",
        "indicator",
    ];
    !is_written.iter().any(|w| kind.contains(w))
        || kind.contains("interpolat") && !kind.contains("quote")
        || kind.contains("substitution")
}

fn is_number(node: Node) -> bool {
    let kind = node.kind();
    node.is_named()
        && (kind == "int"
            || [
                "integer",
                "float",
                "number",
                "numeric",
                "decimal",
                "int_literal",
                "real_literal",
                "num_lit",
                "long_literal",
            ]
            .iter()
            .any(|w| kind.contains(w)))
        && !kind.contains("type")
        && node.child_count() == 0
}

/// `1_000u32` is `1000`.
fn number(text: &str) -> String {
    let plain = text.replace('_', "");
    let is_hex = plain.starts_with("0x") || plain.starts_with("0X");
    let end = match is_hex {
        true => None,
        false => plain.find(['u', 'i', 'f', 'L', 'l', 'n', 'F', 'U']),
    };
    match end {
        Some(end) if end > 0 => plain[..end].to_string(),
        _ => plain,
    }
}

fn is_name_kind(kind: &str) -> bool {
    // In Scala `+` is the name of a method. It is read as the sign it looks like.
    kind.contains("identifier") && kind != "operator_identifier"
        || matches!(
            kind,
            "name"
                | "variable_name"
                | "variable"
                | "constant"
                | "word"
                | "atom"
                | "scalar"
                | "property_name"
                | "alias"
                | "primitive_type"
                | "predefined_type"
                | "command_name"
                | "symbol"
                | "sym_lit"
        )
}

fn is_type(kind: &str, field: &str) -> bool {
    matches!(field, "type" | "return_type" | "returns" | "result")
        || (kind.contains("type") && !kind.contains("typed_"))
}

/// What stands around a function without being part of it.
fn is_decoration(kind: &str) -> bool {
    ["decorator", "annotation", "attribute", "modifiers"]
        .iter()
        .any(|w| kind.starts_with(w))
        || kind == "attribute_list"
}

fn is_function(node: Node) -> bool {
    let kind = node.kind();
    let is_called_so = [
        "func",
        "method",
        "lambda",
        "arrow",
        "constructor",
        "closure",
        "procedure",
        "subroutine",
    ]
    .iter()
    .any(|w| kind.contains(w));
    is_called_so && body_of(node) != node
}

/// The body of a function; the function itself when it has none of its own.
fn body_of(function: Node) -> Node {
    if let Some(body) = function.child_by_field_name("body") {
        return body;
    }
    let mut cursor = function.walk();
    let body = function
        .named_children(&mut cursor)
        .find(|c| c.kind().ends_with("body") || c.kind().ends_with("block"));
    body.unwrap_or(function)
}

/// The name in the declarator of a C function: `total` of `int *total(void)`.
fn declared(function: Node) -> Option<Node> {
    let mut node = function.child_by_field_name("declarator")?;
    while let Some(inner) = node.child_by_field_name("declarator") {
        node = inner;
    }
    // `Cart::total`
    Some(node.child_by_field_name("name").unwrap_or(node))
}

fn class_around(node: Node) -> Option<Node> {
    let mut around = node.parent();
    while let Some(n) = around {
        if n.kind().contains("class") && n.child_by_field_name("name").is_some() {
            return Some(n);
        }
        around = n.parent();
    }
    None
}

/// Where the name does not come from the author, the same name in two places is
/// no choice, and neither function can stand in for the other.
fn is_named_by_others(function: Node, f: &SymbolRec, modifiers: &HashSet<&str>, src: &[u8]) -> bool {
    let name = f.name.as_str();
    let is_special = name.len() > 4 && name.starts_with("__") && name.ends_with("__");
    let is_route = matches!(name, "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS");
    let owner = class_around(function).and_then(|c| c.child_by_field_name("name"));
    let is_constructor = function.kind().contains("constructor")
        || function.kind().contains("destructor")
        || name == "constructor"
        || f.kind == kind::METHOD && owner.is_some_and(|o| o.utf8_text(src) == Ok(name));
    let mut around = function.parent();
    let mut of_trait = false;
    while let Some(n) = around {
        of_trait |= n.kind() == "impl_item" && n.child_by_field_name("trait").is_some();
        around = n.parent();
    }
    is_special
        || is_route
        || is_constructor
        || of_trait
        || matches!(name, "main" | "init")
        || modifiers.contains("override")
        || modifiers.contains("Override")
}

/// Behind a `#[cfg(...)]` of its own or of what it stands in, or between `#if`
/// and `#endif`: both versions are never there together.
fn is_conditional(outer: Node, src: &[u8]) -> bool {
    let mut node = Some(outer);
    while let Some(n) = node {
        let mut before = n.prev_sibling();
        while let Some(b) = before.filter(|b| b.kind() == "attribute_item" || is_comment(b.kind())) {
            if b.utf8_text(src).is_ok_and(|t| t.trim_start().starts_with("#[cfg(")) {
                return true;
            }
            before = b.prev_sibling();
        }
        node = n.parent();
        if node.is_some_and(|p| p.kind().starts_with("preproc_if") || p.kind().starts_with("preproc_el")) {
            return true;
        }
    }
    false
}

/// The names a TypeScript or JavaScript file hands out.
fn exported_names(root: Node, src: &[u8]) -> HashSet<String> {
    fn names(node: Node, src: &[u8], out: &mut HashSet<String>) {
        // A generated file can hold an expression that is thousands of levels deep.
        let mut open = vec![node];
        while let Some(node) = open.pop() {
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                match child.kind() {
                    "identifier" | "shorthand_property_identifier" | "property_identifier" | "type_identifier" => {
                        out.insert(child.utf8_text(src).unwrap_or("").to_string());
                    }
                    _ => open.push(child),
                }
            }
        }
    }
    let mut out = HashSet::new();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let written = statement.utf8_text(src).unwrap_or("");
        if statement.kind() == "export_statement" {
            let declaration = statement.child_by_field_name("declaration");
            match declaration {
                Some(d) if d.child_by_field_name("name").is_some() => {
                    let name = d.child_by_field_name("name").and_then(|n| n.utf8_text(src).ok());
                    out.extend(name.map(str::to_string));
                }
                // `export const a = ..., b = ...`
                Some(d) => {
                    let mut inner = d.walk();
                    let made = d
                        .named_children(&mut inner)
                        .filter_map(|v| v.child_by_field_name("name"));
                    out.extend(made.filter_map(|n| n.utf8_text(src).ok()).map(str::to_string));
                }
                // `export { a, b as c }`, `export default a`
                None => names(statement, src, &mut out),
            }
        } else if written.starts_with("module.exports") || written.starts_with("exports.") {
            if let Some(given) = statement.named_child(0) {
                let left = given.child_by_field_name("left");
                let right = given.child_by_field_name("right");
                for side in [left, right].into_iter().flatten().filter(|s| !is_function(*s)) {
                    names(side, src, &mut out);
                    if side.kind() == "identifier" {
                        out.insert(side.utf8_text(src).unwrap_or("").to_string());
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
