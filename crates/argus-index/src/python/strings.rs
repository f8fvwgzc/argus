//! String-valued expressions taken apart into literal text and interpolations.

use super::text;
use crate::facts::{push_text, Piece};
use std::collections::HashMap;
use tree_sitter::Node;

/// A string-valued expression, taken apart.
pub(super) struct Text<'t> {
    pub(super) pieces: Vec<Piece>,
    /// The expression behind a [`Piece::Hole`], by its place in `pieces`.
    pub(super) holes: HashMap<usize, Node<'t>>,
    /// A string literal (or adjacent literals) with no interpolation, formatting
    /// or `+`: what `FactSite::literal` asks for.
    pub(super) plain: bool,
    /// Ids of the nodes that were read, so they are not searched for SQL again.
    pub(super) nodes: Vec<usize>,
    /// Whether the placeholders of `%` and `.format` are holes too.
    is_filled: bool,
}

impl<'t> Text<'t> {
    fn new(is_filled: bool) -> Text<'t> {
        Text {
            pieces: Vec::new(),
            holes: HashMap::new(),
            plain: true,
            nodes: Vec::new(),
            is_filled,
        }
    }

    /// A hole for `expression`; `written` stands for one that is not known.
    fn hole(&mut self, expression: Option<Node<'t>>, written: &str, src: &[u8]) {
        let text = expression.map_or_else(|| written.to_string(), |e| expr_text(e, src));
        self.holes.extend(expression.map(|e| (self.pieces.len(), e)));
        self.pieces.push(Piece::Hole(text));
    }
}

/// Reads `node` as a string: a literal, an f-string, adjacent literals, a `+`
/// chain with at least one string in it, `"..." % args` or `"...".format(args)`.
pub(super) fn text_of<'t>(node: Node<'t>, src: &[u8]) -> Option<Text<'t>> {
    let mut t = Text::new(false);
    add_text(node, src, &mut t, 0).then_some(t)
}

/// [`text_of`] with a hole for each value that `%` or `.format` puts in, also
/// through what only gives the text another shape: `dedent("... {}").format(x)`.
pub(super) fn filled_text_of<'t>(node: Node<'t>, src: &[u8]) -> Option<Text<'t>> {
    let mut t = Text::new(true);
    add_text(node, src, &mut t, 0).then_some(t)
}

/// The text at `held` with the values that `format` puts in: the call in
/// `NAME.format(x)` or the operation in `NAME % x`, for what `NAME` holds.
pub(super) fn filled_with<'t>(held: Node<'t>, format: Node<'t>, src: &[u8]) -> Option<Text<'t>> {
    let mut t = Text::new(true);
    let is_added = match format.child_by_field_name("arguments") {
        Some(values) => add_filled(held, Some(values), &brace_placeholder, src, &mut t, 0),
        None => {
            let values = format.child_by_field_name("right");
            add_filled(held, values, &percent_placeholder, src, &mut t, 0)
        }
    };
    is_added.then_some(t)
}

/// Appends `node` to `t`. Returns false, with `t` untouched, when it is not a string.
fn add_text<'t>(node: Node<'t>, src: &[u8], t: &mut Text<'t>, depth: usize) -> bool {
    if depth > 16 {
        return false;
    }
    match node.kind() {
        "string" => string_pieces(node, src, t),
        "concatenated_string" => {
            let mut c = node.walk();
            for part in node.named_children(&mut c).filter(|p| p.kind() == "string") {
                string_pieces(part, src, t);
            }
        }
        "parenthesized_expression" => {
            let mut c = node.walk();
            let inner: Vec<Node> = node.named_children(&mut c).filter(|n| n.kind() != "comment").collect();
            if inner.len() != 1 || !add_text(inner[0], src, t, depth + 1) {
                return false;
            }
        }
        "binary_operator" => {
            let op = node.child_by_field_name("operator").map(|o| o.kind()).unwrap_or("");
            match op {
                "+" => {
                    let (operands, chain) = concat_operands(node);
                    if !operands
                        .iter()
                        .any(|o| matches!(o.kind(), "string" | "concatenated_string"))
                    {
                        return false;
                    }
                    for o in operands {
                        if !add_text(o, src, t, depth + 1) {
                            t.hole(Some(o), "", src);
                        }
                    }
                    t.nodes.extend(chain);
                }
                // `"... %s" % value`: the text is the left side.
                "%" => {
                    let Some(left) = node.child_by_field_name("left") else {
                        return false;
                    };
                    let values = node.child_by_field_name("right");
                    if !add_filled(left, values, &percent_placeholder, src, t, depth) {
                        return false;
                    }
                }
                _ => return false,
            }
            t.plain = false;
        }
        "call" => {
            if let Some(inner) = reshaped(node, src).filter(|_| t.is_filled) {
                return add_text(inner, src, t, depth + 1);
            }
            // `"...{}".format(value)`: the text is the receiver.
            let Some(f) = node.child_by_field_name("function").filter(|f| f.kind() == "attribute") else {
                return false;
            };
            let method = f.child_by_field_name("attribute").map_or("", |a| text(a, src));
            let Some(object) = f.child_by_field_name("object").filter(|_| method == "format") else {
                return false;
            };
            let values = node.child_by_field_name("arguments");
            if !add_filled(object, values, &brace_placeholder, src, t, depth) {
                return false;
            }
            t.plain = false;
        }
        _ => return false,
    }
    t.nodes.push(node.id());
    true
}

/// Operands of a left-nested `a + b + c` chain, in source order, and the ids of
/// the `+` nodes inside it. Iterative, because such chains can be very long.
fn concat_operands(node: Node) -> (Vec<Node>, Vec<usize>) {
    let mut operands = Vec::new();
    let mut chain = Vec::new();
    let mut cur = node;
    loop {
        let is_plus =
            cur.kind() == "binary_operator" && cur.child_by_field_name("operator").is_some_and(|o| o.kind() == "+");
        let (Some(left), Some(right), true) = (
            cur.child_by_field_name("left"),
            cur.child_by_field_name("right"),
            is_plus,
        ) else {
            break;
        };
        chain.push(cur.id());
        operands.push(right);
        cur = left;
    }
    operands.push(cur);
    operands.reverse();
    (operands, chain)
}

/// The text that a call gives back in another shape: `textwrap.dedent("...")`,
/// `sql.SQL("...")` of psycopg, `"...".strip()`.
fn reshaped<'t>(call: Node<'t>, src: &[u8]) -> Option<Node<'t>> {
    let callee = call.child_by_field_name("function")?;
    let name = match callee.kind() {
        "attribute" => callee.child_by_field_name("attribute")?,
        _ => callee,
    };
    match text(name, src) {
        "strip" | "lstrip" | "rstrip" => callee.child_by_field_name("object"),
        "dedent" | "cleandoc" | "text" | "SQL" => {
            let given = call.child_by_field_name("arguments")?;
            let mut c = given.walk();
            let first = given.named_children(&mut c).find(|n| n.kind() != "comment");
            first
        }
        _ => None,
    }
}

/// A placeholder that a text starts with: its name, "" for the next value in
/// line, and its length. One that is no placeholder but a sign written twice has
/// no name.
type Placeholder<'p> = (Option<&'p str>, usize);

/// `{}`, `{0}`, `{name}`, `{name:>8}`, `{{`.
fn brace_placeholder(rest: &str) -> Option<Placeholder<'_>> {
    if rest.starts_with("{{") || rest.starts_with("}}") {
        return Some((None, 2));
    }
    let inner = &rest[..rest.find('}')?];
    let inner = inner.strip_prefix('{')?;
    let name = inner.split(['!', ':']).next().unwrap_or("");
    Some((Some(name), inner.len() + 2))
}

/// `%s`, `%05d`, `%(name)s`, `%%`.
fn percent_placeholder(rest: &str) -> Option<Placeholder<'_>> {
    let behind = rest.strip_prefix('%')?;
    if behind.starts_with('%') {
        return Some((None, 2));
    }
    let name = match behind.strip_prefix('(') {
        Some(inner) => &inner[..inner.find(')')?],
        None => "",
    };
    let start = if name.is_empty() { 1 } else { name.len() + 3 };
    let flags = rest[start..].find(|c: char| !"0123456789.-+# ".contains(c))?;
    let is_value = rest[start + flags..].starts_with(|c: char| "srdiouxXeEfFgGca".contains(c));
    is_value.then_some((Some(name), start + flags + 1))
}

/// Appends the text at `node`, with a hole for each placeholder that one of the
/// `values` takes the place of. A text whose placeholders nobody asks for is
/// appended as it is written.
fn add_filled<'t>(
    node: Node<'t>,
    values: Option<Node<'t>>,
    placeholder: &dyn Fn(&str) -> Option<Placeholder>,
    src: &[u8],
    t: &mut Text<'t>,
    depth: usize,
) -> bool {
    if !t.is_filled {
        return add_text(node, src, t, depth + 1);
    }
    let mut own = Text::new(true);
    if !add_text(node, src, &mut own, depth + 1) {
        return false;
    }
    t.nodes.append(&mut own.nodes);
    let values = values.map(|v| Values::of(v, src)).unwrap_or_default();
    let mut next = 0;
    for (i, piece) in own.pieces.into_iter().enumerate() {
        let written = match piece {
            Piece::Text(written) => written,
            Piece::Hole(written) => {
                t.hole(own.holes.get(&i).copied(), &written, src);
                continue;
            }
        };
        let mut rest = written.as_str();
        while let Some(at) = rest.find(['{', '}', '%']) {
            push_text(&mut t.pieces, &rest[..at]);
            rest = &rest[at..];
            let (name, length) = placeholder(rest).unwrap_or((None, 1));
            match name {
                // One of the two signs, or a sign that stands for itself.
                None => push_text(&mut t.pieces, &rest[..1]),
                Some(name) => {
                    let value = match name.parse::<usize>() {
                        Ok(place) => values.in_line.get(place).copied(),
                        Err(_) if name.is_empty() => {
                            next += 1;
                            values.in_line.get(next - 1).copied()
                        }
                        Err(_) => values.named.get(name).copied(),
                    };
                    t.hole(value, name, src);
                }
            }
            rest = &rest[length..];
        }
        push_text(&mut t.pieces, rest);
    }
    true
}

/// What `%` or `.format` puts into a text.
#[derive(Default)]
struct Values<'t, 's> {
    in_line: Vec<Node<'t>>,
    named: HashMap<&'s str, Node<'t>>,
}

impl<'t, 's> Values<'t, 's> {
    fn of(given: Node<'t>, src: &'s [u8]) -> Values<'t, 's> {
        let mut values = Values::default();
        if !matches!(given.kind(), "argument_list" | "tuple" | "dictionary") {
            // `"... %s" % name`
            values.in_line.push(given);
            return values;
        }
        let mut c = given.walk();
        for value in given.named_children(&mut c) {
            let (name, named) = match value.kind() {
                "keyword_argument" => (value.child_by_field_name("name"), value.child_by_field_name("value")),
                "pair" => (value.child_by_field_name("key"), value.child_by_field_name("value")),
                "comment" | "dictionary_splat" => continue,
                // How many values `*names` gives is not written.
                "list_splat" => break,
                _ => {
                    values.in_line.push(value);
                    continue;
                }
            };
            if let (Some(name), Some(named)) = (name, named) {
                values.named.insert(text(name, src).trim_matches(['"', '\'']), named);
            }
        }
        values
    }
}

fn string_pieces<'t>(string: Node<'t>, src: &[u8], t: &mut Text<'t>) {
    let mut c = string.walk();
    for part in string.children(&mut c) {
        match part.kind() {
            "string_content" => push_text(&mut t.pieces, &content_text(part, src)),
            "interpolation" => {
                t.hole(part.child_by_field_name("expression"), "", src);
                t.plain = false;
            }
            _ => {}
        }
    }
    t.nodes.push(string.id());
}

/// Text of a `string_content` node with the common escapes decoded, so that
/// `"SELECT *\nFROM t"` reads as two words around the line break.
fn content_text(content: Node, src: &[u8]) -> String {
    let mut out = String::new();
    let mut pos = content.start_byte();
    let mut c = content.walk();
    for esc in content.children(&mut c) {
        out.push_str(&String::from_utf8_lossy(&src[pos..esc.start_byte()]));
        let raw = text(esc, src);
        match raw {
            "\\n" => out.push('\n'),
            "\\t" => out.push('\t'),
            "\\r" => out.push('\r'),
            "\\\\" => out.push('\\'),
            "\\'" => out.push('\''),
            "\\\"" => out.push('"'),
            "{{" => out.push('{'),
            "}}" => out.push('}'),
            // A backslash at the end of a line continues the string.
            "\\\n" | "\\\r\n" => {}
            _ => out.push_str(raw),
        }
        pos = esc.end_byte();
    }
    out.push_str(&String::from_utf8_lossy(&src[pos..content.end_byte()]));
    out
}

/// Source text of an expression on one line, cut at 80 chars.
pub(super) fn expr_text(node: Node, src: &[u8]) -> String {
    text(node, src)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .collect()
}

/// `a`, `a.b`, `a.b.c`: a name written with dots, or `None` for anything else.
pub(super) fn dotted(node: Node, src: &[u8]) -> Option<String> {
    let mut parts = Vec::new();
    let mut cur = node;
    loop {
        match cur.kind() {
            "identifier" => {
                parts.push(text(cur, src));
                break;
            }
            "attribute" => {
                parts.push(text(cur.child_by_field_name("attribute")?, src));
                cur = cur.child_by_field_name("object")?;
            }
            _ => return None,
        }
    }
    parts.reverse();
    Some(parts.join("."))
}
