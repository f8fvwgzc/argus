//! What the names of a file stand for: its imports, and the fields, constants
//! and variables whose text can be read here.

use super::syntax::{self, last_segment, slice, Type};
use crate::facts::{push_text, Piece};
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use tree_sitter::Node;

/// The package and the imports of a file.
#[derive(Debug, Default)]
pub(super) struct Imports<'a> {
    package: String,
    /// The name a thing has in this file, and its whole path.
    named: HashMap<&'a str, String>,
    /// `import a.b.*`
    wild: Vec<String>,
    /// The types this file declares: they hide those of a wildcard import.
    pub declared: HashSet<&'a str>,
}

impl<'a> Imports<'a> {
    pub fn of(root: Node<'a>, text: &'a str) -> Imports<'a> {
        let mut found = Imports::default();
        for node in syntax::children(root) {
            match node.kind() {
                "package_declaration" | "package_header" => {
                    found.package = syntax::children(node)
                        .iter()
                        .find(|c| c.kind().ends_with("identifier"))
                        .map_or(String::new(), |c| without_spaces(slice(*c, text)));
                }
                "import_declaration" | "import" => found.import(node, text),
                _ => {}
            }
        }
        found
    }

    fn import(&mut self, node: Node<'a>, text: &'a str) {
        let mut cursor = node.walk();
        let parts: Vec<Node<'a>> = node.children(&mut cursor).collect();
        let Some(path) = parts
            .iter()
            .find(|c| matches!(c.kind(), "scoped_identifier" | "qualified_identifier" | "identifier"))
        else {
            return;
        };
        let full = without_spaces(slice(*path, text));
        if parts.iter().any(|c| matches!(c.kind(), "asterisk" | "*")) {
            self.wild.push(full);
            return;
        }
        // `import a.B as C`
        let alias = parts
            .iter()
            .skip_while(|c| c.kind() != "as")
            .find(|c| c.kind() == "identifier")
            .map(|c| slice(*c, text));
        let last = syntax::children(*path).last().map_or("", |c| slice(*c, text));
        let local = alias.unwrap_or(if last.is_empty() { slice(*path, text) } else { last });
        self.named.insert(local, full);
    }

    /// The name of a type or function as it is called in its package, when
    /// `written` comes from one of `packages`: imported by name or with a
    /// wildcard, written with its package, or the file is in that package.
    pub fn from<'w>(&'w self, written: &'w str, packages: &[&str]) -> Option<&'w str> {
        if let Some((package, name)) = written.rsplit_once('.') {
            if packages.contains(&package) {
                return Some(name);
            }
            // `RequestMethod.GET`, `HttpRequest.Builder`: the outer type counts.
            return None;
        }
        if let Some(full) = self.named.get(written) {
            let (package, name) = full.rsplit_once('.')?;
            return packages.contains(&package).then_some(name);
        }
        if self.declared.contains(written) {
            return None;
        }
        let here =
            self.wild.iter().any(|w| packages.contains(&w.as_str())) || packages.contains(&self.package.as_str());
        here.then_some(written)
    }

    /// [`Imports::from`] for a family of packages (`org.jetbrains.exposed.*`).
    pub fn is_from(&self, written: &str, family: &str) -> bool {
        if let Some(full) = self.named.get(written) {
            return in_family(full, family);
        }
        if written.contains('.') {
            return in_family(written, family);
        }
        !self.declared.contains(written) && self.wild.iter().any(|w| in_family(w, family))
    }

    /// Whether the file uses anything of a package or of a package inside it.
    pub fn uses(&self, family: &str) -> bool {
        self.named.values().chain(&self.wild).any(|p| in_family(p, family)) || in_family(&self.package, family)
    }

    pub fn uses_any(&self, families: &[&str]) -> bool {
        families.iter().any(|f| self.uses(f))
    }

    /// The whole path of a name that is imported by name.
    pub fn path(&self, name: &str) -> Option<&str> {
        self.named.get(name).map(String::as_str)
    }

    /// True for a class that is imported by name from a library. What lies in the
    /// same family of packages as the file itself is of its own project: the
    /// samples of Spring are in `org.springframework.samples`.
    pub fn is_of_library(&self, name: &str) -> bool {
        let Some(path) = self.path(name) else { return false };
        let mut families = LIBRARIES.iter().filter(|family| in_family(path, family));
        families.any(|family| !in_family(&self.package, family))
    }
}

/// Packages whose classes no repository of an application declares.
const LIBRARIES: &[&str] = &[
    "java",
    "javax",
    "jakarta",
    "kotlin",
    "io.ktor",
    "io.vertx",
    "org.apache",
    "org.hibernate",
    "org.jdbi",
    "org.jooq",
    "org.neo4j",
    "org.springframework",
];

fn in_family(path: &str, family: &str) -> bool {
    path.strip_prefix(family)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn without_spaces(text: &str) -> String {
    text.split_whitespace().collect()
}

/// A text of the program, as far as it can be read in this file.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Value {
    pub pieces: Vec<Piece>,
    /// False when it went through a variable that can have another value too.
    pub certain: bool,
    /// Where the text is written: first and last line.
    pub lines: (i64, i64),
}

impl Value {
    fn at(node: Node) -> Value {
        Value {
            pieces: Vec::new(),
            certain: true,
            lines: (node.start_position().row as i64 + 1, node.end_position().row as i64 + 1),
        }
    }

    /// Whether any of it is written text.
    pub fn has_text(&self) -> bool {
        self.pieces.iter().any(|p| matches!(p, Piece::Text(_)))
    }

    fn has_hole(&self) -> bool {
        self.pieces.iter().any(|p| matches!(p, Piece::Hole(_)))
    }

    /// The whole text is known, and known to be this one.
    pub fn literal(&self) -> bool {
        self.certain && !self.has_hole()
    }

    /// The text with a `${...}` for each part that is not known here.
    pub fn key(&self) -> String {
        let mut out = String::new();
        for p in &self.pieces {
            match p {
                Piece::Text(t) => out.push_str(t),
                Piece::Hole(e) => {
                    // A route is cut at these signs, so a hole must not have them.
                    let end = e.find(['/', '?', '#', '{', '}']).unwrap_or(e.len());
                    let name = e[..end].trim_end_matches(|c: char| !c.is_alphanumeric());
                    out.push_str("${");
                    out.push_str(name);
                    out.push('}');
                }
            }
        }
        out
    }

    /// The text when all of it is known.
    pub fn plain(&self) -> Option<String> {
        crate::facts::plain_text(&self.pieces)
    }

    fn len(&self) -> usize {
        self.pieces
            .iter()
            .map(|p| match p {
                Piece::Text(t) | Piece::Hole(t) => t.len(),
            })
            .sum()
    }

    pub fn append(&mut self, other: &Value) {
        for p in &other.pieces {
            match p {
                Piece::Text(t) => push_text(&mut self.pieces, t),
                hole => self.pieces.push(hole.clone()),
            }
        }
        self.certain &= other.certain;
    }

    pub fn push_str(&mut self, text: &str) {
        push_text(&mut self.pieces, text);
    }

    /// Makes holes of Spring's placeholders: `${api.base}` is a setting, and
    /// `#{...}` is computed when the program starts.
    pub fn with_placeholders(self) -> Value {
        let marked = |p: &Piece| matches!(p, Piece::Text(t) if t.contains("${") || t.contains("#{"));
        if !self.pieces.iter().any(marked) {
            return self;
        }
        let mut out = Value {
            pieces: Vec::new(),
            ..self
        };
        for piece in self.pieces {
            let Piece::Text(text) = piece else {
                out.pieces.push(piece);
                continue;
            };
            let mut rest = text.as_str();
            while let Some(start) = [rest.find("${"), rest.find("#{")].into_iter().flatten().min() {
                let Some(end) = closing_brace(&rest[start + 1..]).map(|e| start + 1 + e) else {
                    break;
                };
                push_text(&mut out.pieces, &rest[..start]);
                out.pieces.push(Piece::Hole(rest[start + 2..end].trim().to_string()));
                rest = &rest[end + 1..];
            }
            push_text(&mut out.pieces, rest);
        }
        out
    }
}

/// Where the brace that opens `text` is closed.
fn closing_brace(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// A field, a constant, a parameter or a local variable.
#[derive(Debug, Clone, Default)]
pub(super) struct Var {
    /// Its type, as far as it is written; "" otherwise.
    pub ty: String,
    /// The texts it can hold. More than one after an assignment in a branch.
    pub values: Vec<Rc<Value>>,
    /// The address an HTTP client in it was built with.
    pub base: Option<Rc<Value>>,
    /// The block it is declared in.
    pub block: usize,
}

/// The names of a file, a class or a function.
#[derive(Debug, Default)]
pub(super) struct Frame<'a> {
    pub vars: HashMap<&'a str, Var>,
    /// The frame around it.
    pub parent: Option<usize>,
}

/// The most texts a variable is followed through.
const VALUES: usize = 8;
/// How many frames a name is looked up through.
const FRAMES: usize = 32;

/// The names of a file, and what their texts are.
#[derive(Debug, Default)]
pub(super) struct Scope<'a> {
    pub text: &'a str,
    pub kotlin: bool,
    pub frames: Vec<Frame<'a>>,
    /// The frame of each class of the file, by name. `None` for two of a name.
    pub classes: HashMap<&'a str, Option<usize>>,
    /// How much text may still be copied out of variables. It keeps a file that
    /// names one long text a thousand times from taking a thousand times as long.
    budget: Cell<usize>,
}

/// What is left to read of an expression.
enum Item<'a> {
    Node(Node<'a>),
    Name(&'a str),
    Text(String),
}

impl<'a> Scope<'a> {
    pub fn new(text: &'a str, kotlin: bool) -> Scope<'a> {
        Scope {
            text,
            kotlin,
            frames: vec![Frame::default()],
            classes: HashMap::new(),
            budget: Cell::new(16 * text.len() + 100_000),
        }
    }

    pub fn add_frame(&mut self, parent: usize) -> usize {
        self.frames.push(Frame {
            vars: HashMap::new(),
            parent: Some(parent),
        });
        self.frames.len() - 1
    }

    pub fn declare(&mut self, frame: usize, name: &'a str, var: Var) {
        if let Some(f) = self.frames.get_mut(frame) {
            f.vars.insert(name, var);
        }
    }

    /// The frame a name is declared in, seen from `frame`.
    fn home(&self, name: &str, frame: usize) -> Option<usize> {
        let mut at = Some(frame);
        for _ in 0..FRAMES {
            let i = at?;
            let f = self.frames.get(i)?;
            if f.vars.contains_key(name) {
                return Some(i);
            }
            at = f.parent;
        }
        None
    }

    /// What `X`, `this.X` or `Paths.X` stands for, when it is of this file.
    pub fn lookup(&self, path: &str, frame: usize) -> Option<&Var> {
        let path = path.trim();
        let path = path.strip_prefix("this.").unwrap_or(path);
        let Some((owner, name)) = path.rsplit_once('.') else {
            return self.frames.get(self.home(path, frame)?)?.vars.get(path);
        };
        let class = last_segment(owner);
        // `orders.name` of a variable `orders` is no constant of a class.
        if !class.starts_with(char::is_uppercase) {
            return None;
        }
        let home = (*self.classes.get(class)?)?;
        self.frames.get(home)?.vars.get(name)
    }

    /// The declared type of a variable.
    pub fn type_of(&self, path: &str, frame: usize) -> Option<&str> {
        self.lookup(path, frame)
            .map(|v| v.ty.as_str())
            .filter(|t| !t.is_empty())
    }

    /// Follows an assignment to a variable. In the block of its declaration it
    /// replaces the text; behind a condition it adds another possible one.
    pub fn assign(&mut self, path: &str, frame: usize, block: usize, value: Option<Value>, appends: bool) {
        let path = path.trim();
        let name = path.strip_prefix("this.").unwrap_or(path);
        let Some(home) = self.home(name, frame) else { return };
        let Some(var) = self.frames[home].vars.get_mut(name) else {
            return;
        };
        let value = value.unwrap_or_else(|| Value {
            pieces: vec![Piece::Hole(name.to_string())],
            ..Value::default()
        });
        let here = var.block == block;
        if appends {
            for old in &mut var.values {
                let mut text = (**old).clone();
                // Text that is joined in a loop or a branch may not be there.
                text.append(&value);
                text.certain &= here;
                let grown = text.len();
                let left = self.budget.get();
                if grown > left {
                    return;
                }
                self.budget.set(left - grown);
                *old = Rc::new(text);
            }
            return;
        }
        if here {
            var.values.clear();
        }
        if var.values.len() < VALUES {
            var.values.push(Rc::new(value));
        }
    }

    /// Every text an expression can be: one, the two of a condition, or what a
    /// variable was assigned in several places.
    pub fn texts(&self, node: Node<'a>, frame: usize) -> Vec<Value> {
        if let Some(branches) = branches(node) {
            let unsure = |n: &Node<'a>| Value {
                certain: false,
                ..self.eval(*n, frame)
            };
            return branches.iter().map(unsure).collect();
        }
        let mut inner = node;
        // `sql.toString()`, `(sql)`
        for _ in 0..4 {
            match self.pass_through(inner) {
                Some(next) => inner = next,
                None => break,
            }
        }
        let is_name = matches!(inner.kind(), "identifier" | "field_access" | "navigation_expression");
        let var = is_name.then(|| self.lookup(slice(inner, self.text), frame)).flatten();
        match var {
            Some(v) if v.values.len() > 1 => v
                .values
                .iter()
                .filter(|v| self.take(v.len()))
                .map(|v| Value {
                    certain: false,
                    ..(**v).clone()
                })
                .collect(),
            _ => vec![self.eval(node, frame)],
        }
    }

    /// The expression whose text this one has too.
    fn pass_through(&self, node: Node<'a>) -> Option<Node<'a>> {
        match node.kind() {
            "parenthesized_expression" => syntax::children(node).first().copied(),
            "method_invocation" | "call_expression" => {
                let (receiver, name, _) = self.last_call(node)?;
                matches!(
                    name,
                    "toString" | "trimIndent" | "trimMargin" | "stripIndent" | "strip" | "trim" | "intern"
                )
                .then_some(receiver)
                .flatten()
            }
            _ => None,
        }
    }

    /// The receiver, name and arguments of a call.
    fn last_call(&self, node: Node<'a>) -> Option<(Option<Node<'a>>, &'a str, Vec<Node<'a>>)> {
        let values = |list: Option<Node<'a>>| {
            list.map_or(Vec::new(), |l| {
                syntax::arguments(l, self.text).into_iter().map(|a| a.value).collect()
            })
        };
        if node.kind() == "method_invocation" {
            let name = slice(node.child_by_field_name("name")?, self.text);
            let args = values(node.child_by_field_name("arguments"));
            return Some((node.child_by_field_name("object"), name, args));
        }
        let callee = syntax::children(node).first().copied()?;
        let args = values(syntax::child_of_kind(node, "value_arguments"));
        match callee.kind() {
            "identifier" => Some((None, slice(callee, self.text), args)),
            "navigation_expression" => {
                let parts = syntax::children(callee);
                let (object, name) = (parts.first()?, parts.last().filter(|_| parts.len() > 1)?);
                Some((Some(*object), slice(*name, self.text), args))
            }
            _ => None,
        }
    }

    fn take(&self, amount: usize) -> bool {
        let left = self.budget.get();
        if amount > left {
            return false;
        }
        self.budget.set(left - amount);
        true
    }

    /// The text of an expression: strings joined with `+`, templates, constants
    /// and variables of this file. What is not known is a hole.
    pub fn eval(&self, node: Node<'a>, frame: usize) -> Value {
        self.eval_to(node, frame, 0)
    }

    fn eval_to(&self, node: Node<'a>, frame: usize, depth: u8) -> Value {
        let mut out = Value::at(node);
        let mut left = vec![Item::Node(node)];
        while let Some(item) = left.pop() {
            match item {
                Item::Text(t) => push_text(&mut out.pieces, &t),
                Item::Name(name) => self.splice(&mut out, name, frame),
                Item::Node(n) => self.eval_node(n, frame, depth, &mut out, &mut left),
            }
        }
        out
    }

    fn eval_node(&self, n: Node<'a>, frame: usize, depth: u8, out: &mut Value, left: &mut Vec<Item<'a>>) {
        let hole = |out: &mut Value| out.pieces.push(Piece::Hole(short(slice(n, self.text))));
        match n.kind() {
            "string_literal" | "multiline_string_literal" if self.kotlin => {
                let mut parts = kotlin_string(n, self.text);
                parts.reverse();
                left.extend(parts);
            }
            "string_literal" => push_text(&mut out.pieces, &java_string(slice(n, self.text))),
            "character_literal" => {
                let raw = slice(n, self.text);
                let inner = raw.get(1..raw.len().saturating_sub(1)).unwrap_or("");
                push_text(&mut out.pieces, &unescape(inner));
            }
            "binary_expression" if self.is_plus(n) => {
                let (a, b) = (n.child_by_field_name("left"), n.child_by_field_name("right"));
                left.extend([b, a].into_iter().flatten().map(Item::Node));
            }
            "identifier" | "field_access" | "navigation_expression" => self.splice(out, slice(n, self.text), frame),
            "parenthesized_expression" | "cast_expression" | "as_expression" => {
                let inner = n
                    .child_by_field_name("value")
                    .or_else(|| syntax::children(n).first().copied());
                left.extend(inner.map(Item::Node));
            }
            "method_invocation" | "call_expression" => {
                if let Some(same) = self.pass_through(n) {
                    left.push(Item::Node(same));
                } else if let Some(text) = self.formatted(n, frame, depth) {
                    out.append(&text);
                } else {
                    hole(out);
                }
            }
            // `new StringBuilder("SELECT ...")`
            "object_creation_expression" if depth == 0 => {
                let ty = n.child_by_field_name("type").map_or("", |t| slice(t, self.text));
                let first = n
                    .child_by_field_name("arguments")
                    .and_then(|a| syntax::children(a).first().copied());
                match first {
                    _ if !matches!(ty, "StringBuilder" | "StringBuffer" | "String") => hole(out),
                    Some(text) => left.push(Item::Node(text)),
                    None => {}
                }
            }
            _ => hole(out),
        }
    }

    fn is_plus(&self, n: Node) -> bool {
        n.child_by_field_name("operator")
            .is_some_and(|o| slice(o, self.text) == "+")
    }

    /// Adds what a name stands for.
    fn splice(&self, out: &mut Value, name: &str, frame: usize) {
        let var = self.lookup(name, frame);
        if let Some(value) = var.and_then(|v| v.values.first()) {
            if self.take(value.len()) {
                let only = var.is_some_and(|v| v.values.len() == 1);
                out.append(value);
                out.certain &= only;
                return;
            }
        }
        let name = name.strip_prefix("this.").unwrap_or(name);
        out.pieces.push(Piece::Hole(short(name)));
    }

    /// `String.format("/orders/%s", id)`, `"...".formatted(id)`, `"...".format(id)`.
    fn formatted(&self, call: Node<'a>, frame: usize, depth: u8) -> Option<Value> {
        let (receiver, name, args) = self.last_call(call)?;
        if depth > 3 || !matches!(name, "format" | "formatted") {
            return None;
        }
        let receiver = receiver?;
        let (pattern, args) = if slice(receiver, self.text) == "String" {
            args.split_first()?
        } else {
            (&receiver, args.as_slice())
        };
        let pattern = self.eval_to(*pattern, frame, depth + 1);
        if !pattern.has_text() {
            return None;
        }
        let mut out = Value {
            pieces: Vec::new(),
            ..pattern
        };
        let mut next = 0;
        for piece in pattern.pieces {
            let Piece::Text(text) = piece else {
                out.pieces.push(piece);
                continue;
            };
            for part in format_parts(&text) {
                match part {
                    Format::Text(t) => push_text(&mut out.pieces, t),
                    Format::Argument(at) => {
                        let at = at.unwrap_or_else(|| {
                            next += 1;
                            next - 1
                        });
                        match args.get(at) {
                            Some(arg) if is_stringlike(*arg) => out.append(&self.eval_to(*arg, frame, depth + 1)),
                            Some(arg) => out.pieces.push(Piece::Hole(short(slice(*arg, self.text)))),
                            None => out.pieces.push(Piece::Hole("argument".to_string())),
                        }
                    }
                }
            }
        }
        Some(out)
    }
}

/// The two texts of `open ? "..." : "..."`, and of Kotlin's `if (open) "..." else "..."`.
fn branches(node: Node<'_>) -> Option<[Node<'_>; 2]> {
    if !matches!(node.kind(), "ternary_expression" | "if_expression") {
        return None;
    }
    match syntax::children(node).as_slice() {
        [_, yes, no] if is_one_text(*yes) && is_one_text(*no) => Some([*yes, *no]),
        _ => None,
    }
}

/// Whether an expression can be a text whose parts are worth a look: not a
/// number, a lambda or a class.
pub(super) fn is_stringlike(node: Node) -> bool {
    is_one_text(node) || branches(node).is_some()
}

fn is_one_text(node: Node) -> bool {
    matches!(
        node.kind(),
        "string_literal"
            | "multiline_string_literal"
            | "binary_expression"
            | "identifier"
            | "field_access"
            | "navigation_expression"
            | "parenthesized_expression"
            | "method_invocation"
            | "call_expression"
    )
}

/// The most of an expression that stands for it in a hole.
const HOLE: usize = 60;

/// An expression on one line, cut.
fn short(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().take(HOLE));
        if out.len() > HOLE {
            break;
        }
    }
    out.chars().take(HOLE).collect()
}

enum Format<'t> {
    Text(&'t str),
    /// The number of the argument when it is written (`%2$s`), from 0.
    Argument(Option<usize>),
}

/// Takes a format string apart.
fn format_parts(text: &str) -> Vec<Format<'_>> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        out.push(Format::Text(&rest[..at]));
        let spec = &rest[at + 1..];
        let flags = spec
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '$' | '-' | '+' | ' ' | ',' | '.' | '#' | '(')))
            .unwrap_or(spec.len());
        let Some(letter) = spec[flags..].chars().next() else {
            out.push(Format::Text(&rest[at..]));
            return out;
        };
        match letter {
            '%' => out.push(Format::Text("%")),
            'n' => out.push(Format::Text("\n")),
            c if c.is_ascii_alphabetic() => {
                let number = spec[..flags].split_once('$').and_then(|(n, _)| n.parse::<usize>().ok());
                out.push(Format::Argument(number.and_then(|n| n.checked_sub(1))));
            }
            _ => out.push(Format::Text(&rest[at..at + 1 + flags + letter.len_utf8()])),
        }
        rest = &spec[flags + letter.len_utf8()..];
    }
    out.push(Format::Text(rest));
    out
}

/// The text of a Java string or text block.
fn java_string(raw: &str) -> String {
    let inner = raw
        .strip_prefix("\"\"\"")
        .and_then(|r| r.strip_suffix("\"\"\""))
        .or_else(|| raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')))
        .unwrap_or("");
    unescape(inner)
}

/// The parts of a Kotlin string. The grammar gives `$name` in a plain string
/// as text, so names are looked for in the text between the templates.
fn kotlin_string<'a>(node: Node<'a>, text: &'a str) -> Vec<Item<'a>> {
    let raw = node.kind() == "multiline_string_literal";
    let quotes = if raw { 3 } else { 1 };
    let (start, end) = (node.start_byte() + quotes, node.end_byte().saturating_sub(quotes));
    let mut out = Vec::new();
    let mut from = start;
    for part in syntax::children(node) {
        if part.kind() != "interpolation" || part.start_byte() < from || part.end_byte() > end {
            continue;
        }
        kotlin_text(text.get(from..part.start_byte()).unwrap_or(""), raw, &mut out);
        match syntax::children(part).first() {
            Some(inner) => out.push(Item::Node(*inner)),
            None => out.push(Item::Name("")),
        }
        from = part.end_byte();
    }
    kotlin_text(text.get(from..end).unwrap_or(""), raw, &mut out);
    out
}

fn kotlin_text<'a>(text: &'a str, raw: bool, out: &mut Vec<Item<'a>>) {
    let decode = |t: &str| if raw { t.to_string() } else { unescape(t) };
    let mut from = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if c == '\\' && !raw {
            chars.next();
            continue;
        }
        let name_starts = chars.peek().is_some_and(|(_, n)| n.is_alphabetic() || *n == '_');
        if c != '$' || !name_starts {
            continue;
        }
        let rest = &text[i + 1..];
        let len = rest
            .find(|n: char| !(n.is_alphanumeric() || n == '_'))
            .unwrap_or(rest.len());
        out.push(Item::Text(decode(&text[from..i])));
        out.push(Item::Name(&rest[..len]));
        from = i + 1 + len;
        while chars.peek().is_some_and(|(at, _)| *at < from) {
            chars.next();
        }
    }
    out.push(Item::Text(decode(&text[from..])));
}

/// Replaces the escapes of a string.
fn unescape(text: &str) -> String {
    if !text.contains('\\') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('b' | 'f' | '0') => out.push(' '),
            Some('s') => out.push(' '),
            // A line that goes on in a text block.
            Some('\n') => {}
            Some('u') => {
                while chars.peek() == Some(&'u') {
                    chars.next();
                }
                let digits: String = (0..4).filter_map(|_| chars.next()).collect();
                out.extend(u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// The type an initial value shows: `new JdbcTemplate(ds)`, Kotlin's
/// `JdbcTemplate(ds)`, `WebClient.create(...)`.
pub(super) fn made_type<'a>(value: Node<'a>, text: &'a str) -> Option<String> {
    match value.kind() {
        "object_creation_expression" => {
            let ty: Type = syntax::type_of(value.child_by_field_name("type")?, text)?;
            Some(ty.name)
        }
        "method_invocation" | "call_expression" => {
            let chain = syntax::chain(value, text);
            let first = chain.links.first().filter(|_| chain.root.is_none())?;
            let is_type = first.name.starts_with(char::is_uppercase);
            let makes = first.is_call && chain.links.len() == 1;
            let factory = !first.is_call && matches!(first.name, "WebClient" | "RestClient" | "RestTemplate");
            (is_type && (makes || factory)).then(|| first.name.to_string())
        }
        _ => None,
    }
}
