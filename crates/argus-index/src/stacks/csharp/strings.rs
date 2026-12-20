//! What a string expression says: literals of every kind, `$"..."`, `+`,
//! `nameof` and the constants of the file.

use super::syntax::{child_of_kind, children, hole_text, simple_name, Args};
use super::walk::Reader;
use crate::facts::{push_text, template_key, Piece};
use crate::stacks::Source;
use std::rc::Rc;
use tree_sitter::Node;

/// The most text that constants add to one expression. A constant made of many
/// others, each made of many others, would grow without end.
const LONGEST_CONSTANT: usize = 32 * 1024;

/// The longest name of a table or queue, and the longest route or URL. What is
/// longer is none, and would be copied into every fact it is a part of.
pub(super) const LONGEST_NAME: usize = 2_000;

/// How many constants may be made of each other.
const DEEPEST_CONSTANT: usize = 8;

/// A string-valued expression, taken apart.
#[derive(Debug, Clone, Default)]
pub(super) struct Text<'a> {
    pub pieces: Vec<Piece>,
    /// Some part of it is text.
    pub is_text: bool,
    /// Every part is written in this file and can have no other value.
    pub certain: bool,
    /// The nodes it was read from.
    pub nodes: Vec<usize>,
    /// How many lines below the node's first one the text starts.
    pub line_offset: i64,
    /// The expressions behind the holes, by their place in `pieces`.
    pub holes: Vec<(usize, Node<'a>)>,
    /// Bytes that came from constants.
    from_constants: usize,
    /// A variable that may get another value stays a hole.
    only_fixed: bool,
}

impl<'a> Text<'a> {
    /// The text with `${...}` where a part is not known.
    pub fn key(&self) -> String {
        template_key(&self.pieces)
    }

    /// The expression behind the hole at this place in `pieces`.
    pub fn hole(&self, piece: usize) -> Option<Node<'a>> {
        // They are in the order of the pieces.
        let at = self.holes.binary_search_by_key(&piece, |(at, _)| *at).ok()?;
        Some(self.holes[at].1)
    }

    /// The text when all of it is known.
    pub fn whole(&self) -> Option<String> {
        crate::facts::plain_text(&self.pieces).filter(|_| self.is_text)
    }
}

pub(super) fn is_string(node: Node) -> bool {
    matches!(
        node.kind(),
        "string_literal" | "verbatim_string_literal" | "raw_string_literal" | "interpolated_string_expression"
    )
}

pub(super) fn is_plus(node: Node) -> bool {
    node.kind() == "binary_expression" && node.child_by_field_name("operator").is_some_and(|o| o.kind() == "+")
}

impl<'a> Reader<'_, 'a> {
    /// What `node` says as a string. A part that is not known is a hole.
    pub(super) fn text_of(&self, node: Node<'a>) -> Text<'a> {
        let mut text = Text {
            certain: true,
            ..Text::default()
        };
        self.add_text(node, &mut text, 0);
        text
    }

    /// [`Reader::text_of`], with a hole also for a variable whose value can
    /// change: in SQL only a hole where a table stands matters.
    pub(super) fn fixed_text_of(&self, node: Node<'a>) -> Text<'a> {
        let mut text = Text {
            certain: true,
            only_fixed: true,
            ..Text::default()
        };
        self.add_text(node, &mut text, 0);
        text
    }

    /// A name or path in `node`, and whether it is certain; `None` when nothing
    /// of it is known.
    pub(super) fn written(&self, node: Node<'a>) -> Option<(String, bool)> {
        let text = self.text_of(node);
        let key = text.is_text.then(|| text.key())?;
        (key.len() <= LONGEST_NAME).then_some((key, text.certain))
    }

    /// A name in an attribute or an argument, `${...}` where it is not known.
    pub(super) fn name_in(&self, node: Node<'a>) -> (String, bool) {
        let text = self.text_of(node);
        let key = text.key();
        if key.len() > LONGEST_NAME {
            return (format!("${{{}}}", hole_text(self.src.text(node))), false);
        }
        (key, text.certain)
    }

    fn add_text(&self, node: Node<'a>, out: &mut Text<'a>, depth: usize) {
        // The operands of `a + b + c` hang to the left, and there can be many.
        let mut operands = vec![node];
        while let Some(operand) = operands.pop() {
            out.nodes.push(operand.id());
            if is_plus(operand) {
                operands.extend(operand.child_by_field_name("right"));
                operands.extend(operand.child_by_field_name("left"));
                continue;
            }
            match operand.kind() {
                "parenthesized_expression" | "postfix_unary_expression" | "checked_expression" => {
                    operands.extend(children(operand).first());
                }
                "cast_expression" => operands.extend(operand.child_by_field_name("value")),
                _ => self.add_operand(operand, out, depth),
            }
        }
    }

    fn add_operand(&self, node: Node<'a>, out: &mut Text<'a>, depth: usize) {
        let src = self.src;
        match node.kind() {
            "string_literal" => {
                out.is_text = true;
                for part in children(node) {
                    match part.kind() {
                        "string_literal_content" => push_text(&mut out.pieces, src.text(part)),
                        "escape_sequence" => push_text(&mut out.pieces, &unescaped(src.text(part))),
                        _ => {}
                    }
                }
            }
            "verbatim_string_literal" => {
                out.is_text = true;
                let inner = src.text(node).trim_end_matches("u8");
                let inner = inner.strip_prefix("@\"").unwrap_or(inner);
                let inner = inner.strip_suffix('"').unwrap_or(inner);
                push_text(&mut out.pieces, &inner.replace("\"\"", "\""));
            }
            "raw_string_literal" => {
                out.is_text = true;
                let content = child_of_kind(node, "raw_string_content").map_or("", |c| src.text(c));
                let (content, skipped) = without_indent(content);
                if out.pieces.is_empty() {
                    out.line_offset = skipped;
                }
                push_text(&mut out.pieces, &content);
            }
            "interpolated_string_expression" => {
                out.is_text = true;
                self.add_interpolated(node, out, depth);
            }
            "invocation_expression" => match self.known_call(node, depth) {
                Some(known) => merge(out, &known),
                None => self.add_hole(node, out),
            },
            "identifier" | "member_access_expression" if out.from_constants < LONGEST_CONSTANT => {
                match self.constant_text(node, depth) {
                    Some(known) if known.certain || !out.only_fixed => merge(out, &known),
                    _ => self.add_hole(node, out),
                }
            }
            _ => self.add_hole(node, out),
        }
    }

    fn add_hole(&self, node: Node<'a>, out: &mut Text<'a>) {
        out.certain = false;
        out.holes.push((out.pieces.len(), node));
        out.pieces.push(Piece::Hole(hole_text(self.src.text(node))));
    }

    fn add_interpolated(&self, node: Node<'a>, out: &mut Text<'a>, depth: usize) {
        let src = self.src;
        let start = child_of_kind(node, "interpolation_start").map_or("$", |s| src.text(s));
        let verbatim = start.contains('@');
        // `"""` strings have no escapes.
        let raw = child_of_kind(node, "interpolation_quote").is_some_and(|q| src.text(q).len() > 1);
        for part in children(node) {
            match part.kind() {
                "string_content" => {
                    let written = src.text(part);
                    if raw {
                        push_text(&mut out.pieces, written);
                        continue;
                    }
                    let mut plain = written.replace("{{", "{").replace("}}", "}");
                    if verbatim {
                        plain = plain.replace("\"\"", "\"");
                    }
                    push_text(&mut out.pieces, &plain);
                }
                "escape_sequence" => push_text(&mut out.pieces, &unescaped(src.text(part))),
                "interpolation" => {
                    let inner = children(part).into_iter().find(|n| {
                        !matches!(
                            n.kind(),
                            "interpolation_brace" | "interpolation_format_clause" | "interpolation_alignment_clause"
                        )
                    });
                    let known = inner.filter(|_| depth < DEEPEST_CONSTANT);
                    match known {
                        Some(inner) if matches!(inner.kind(), "identifier" | "member_access_expression") => {
                            self.add_operand(inner, out, depth + 1);
                        }
                        Some(inner) if inner.kind() == "invocation_expression" => {
                            self.add_operand(inner, out, depth + 1);
                        }
                        Some(inner) if is_string(inner) => self.add_text(inner, out, depth + 1),
                        Some(inner) => self.add_hole(inner, out),
                        None => {
                            out.certain = false;
                            out.pieces.push(Piece::Hole(String::new()));
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// `nameof(Order.Id)` and `string.Format("a/{0}", id)`.
    fn known_call(&self, call: Node<'a>, depth: usize) -> Option<Text<'a>> {
        let src = self.src;
        let function = call.child_by_field_name("function")?;
        let args = Args::of(src, call.child_by_field_name("arguments")?);
        match src.text(function) {
            "nameof" => {
                let named = src.text(args.get("", 0)?);
                let last = named.rsplit('.').next().unwrap_or(named).trim();
                let last = last.split('<').next().unwrap_or(last);
                Some(Text {
                    pieces: vec![Piece::Text(last.to_string())],
                    is_text: true,
                    certain: true,
                    ..Text::default()
                })
            }
            "string.Format" | "String.Format" if depth < DEEPEST_CONSTANT => {
                let mut format = Text {
                    certain: true,
                    ..Text::default()
                };
                self.add_text(args.get("format", 0)?, &mut format, depth + 1);
                let pattern = format.whole()?;
                let mut pieces = Vec::new();
                let mut rest = pattern.as_str();
                while let Some((before, after)) = rest.split_once('{') {
                    push_text(&mut pieces, before);
                    let (number, after) = after.split_once('}')?;
                    let value = number
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| args.0.get(n + 1))
                        .map(|(_, v)| *v);
                    pieces.push(Piece::Hole(value.map_or_else(String::new, |v| hole_text(src.text(v)))));
                    rest = after;
                }
                push_text(&mut pieces, rest);
                Some(Text {
                    pieces,
                    is_text: true,
                    certain: false,
                    ..Text::default()
                })
            }
            _ => None,
        }
    }

    /// The value of a name that is a constant or a variable with a written text.
    pub(super) fn constant_text(&self, node: Node<'a>, depth: usize) -> Option<Rc<Text<'a>>> {
        if depth >= DEEPEST_CONSTANT {
            return None;
        }
        let (class, name) = name_and_class(self.src, node)?;
        if matches!((class, name), (Some("string" | "String"), "Empty")) {
            return Some(Rc::new(Text {
                is_text: true,
                certain: true,
                ..Text::default()
            }));
        }
        let (value, fixed) = self.value_of_name(class, name)?;
        if let Some(known) = self.constant_texts.borrow().get(&value.id()) {
            return known.clone();
        }
        // Until it is known it says nothing: `const A = B; const B = A;`.
        self.constant_texts.borrow_mut().insert(value.id(), None);
        let mut text = Text {
            certain: fixed,
            ..Text::default()
        };
        self.add_text(value, &mut text, depth + 1);
        text.nodes.clear();
        let length: usize = text.pieces.iter().map(piece_length).sum();
        let text = (text.is_text && length <= LONGEST_CONSTANT).then(|| Rc::new(text));
        self.constant_texts.borrow_mut().insert(value.id(), text.clone());
        text
    }

    /// The expression a name stands for, and whether it always does.
    pub(super) fn value_of_name(&self, class: Option<&str>, name: &str) -> Option<(Node<'a>, bool)> {
        let local = class.is_none().then(|| self.variable(name)).flatten();
        if let Some(local) = local {
            if let Some(value) = local.value {
                return Some((value, local.fixed));
            }
            // A local variable without a value hides the constant of that name.
            if !local.member {
                return None;
            }
        }
        let constant = self.names.constant(self.frame().class, class, name)?;
        Some((constant.value, constant.fixed))
    }
}

fn piece_length(piece: &Piece) -> usize {
    match piece {
        Piece::Text(t) | Piece::Hole(t) => t.len(),
    }
}

/// `Name`, `this.Name` or `Class.Name`.
pub(super) fn name_and_class<'a>(src: &Source<'a>, node: Node<'a>) -> Option<(Option<&'a str>, &'a str)> {
    match node.kind() {
        "identifier" => Some((None, src.text(node))),
        "member_access_expression" => {
            let name = node.child_by_field_name("name")?;
            let on = node.child_by_field_name("expression")?;
            let class = match on.kind() {
                "member_access_expression" | "qualified_name" => on.child_by_field_name("name").map(|n| src.text(n)),
                _ => simple_name(src, on),
            };
            Some((Some(class?), src.text(name))).map(|(c, n)| (c.filter(|c| *c != "this"), n))
        }
        _ => None,
    }
}

fn merge<'a>(out: &mut Text<'a>, known: &Text<'a>) {
    out.is_text |= known.is_text;
    out.certain &= known.certain;
    for (i, piece) in known.pieces.iter().enumerate() {
        out.from_constants += piece_length(piece);
        match piece {
            Piece::Text(t) => push_text(&mut out.pieces, t),
            hole => {
                let node = known.hole(i);
                out.holes.extend(node.map(|n| (out.pieces.len(), n)));
                out.pieces.push(hole.clone());
            }
        }
    }
}

/// The character an escape sequence stands for. Unknown ones stay as written.
fn unescaped(raw: &str) -> String {
    match raw {
        "\\n" => "\n",
        "\\r" => "\r",
        "\\t" => "\t",
        "\\\"" => "\"",
        "\\'" => "'",
        "\\\\" => "\\",
        "\\0" => "\0",
        _ => raw,
    }
    .to_string()
}

/// The content of a `"""` string without its first line break and without the
/// indent of its last line, and the number of lines left out at the start.
fn without_indent(content: &str) -> (String, i64) {
    let Some((first, rest)) = content.split_once('\n') else {
        return (content.to_string(), 0);
    };
    if !first.trim().is_empty() {
        return (content.to_string(), 0);
    }
    let (body, indent) = rest.rsplit_once('\n').unwrap_or((rest, ""));
    if !indent.trim().is_empty() {
        return (rest.to_string(), 1);
    }
    let lines = body.split('\n').map(|l| l.strip_prefix(indent).unwrap_or(l));
    (lines.collect::<Vec<_>>().join("\n"), 1)
}
