//! Small helpers over the syntax tree of a Go file.

use tree_sitter::Node;

/// The named children of a node without comments. Costs the number of the
/// children, where asking for one after the other by number would cost its square.
pub(super) fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| n.kind() != "comment")
        .collect()
}

pub(super) fn field<'t>(node: Node<'t>, name: &str) -> Option<Node<'t>> {
    node.child_by_field_name(name)
}

/// The children of a node that stand in one of its fields (`a, b` in `a, b := f()`).
pub(super) fn all_of_field<'t>(node: Node<'t>, name: &str) -> Vec<Node<'t>> {
    let mut cursor = node.walk();
    node.children_by_field_name(name, &mut cursor)
        .filter(|n| n.is_named())
        .collect()
}

/// The expressions of a list, or the one expression that stands without a list.
pub(super) fn expressions(list: Option<Node>) -> Vec<Node> {
    match list {
        Some(n) if n.kind() == "expression_list" => children(n),
        Some(n) => vec![n],
        None => Vec::new(),
    }
}

/// The expression inside parentheses and the wrapper node of a literal's element.
pub(super) fn unwrap(mut node: Node) -> Node {
    while matches!(
        node.kind(),
        "parenthesized_expression" | "literal_element" | "variadic_argument"
    ) {
        match children(node).first() {
            Some(inner) => node = *inner,
            None => break,
        }
    }
    node
}

pub(super) fn is_string(node: Node) -> bool {
    matches!(node.kind(), "interpreted_string_literal" | "raw_string_literal")
}

/// The text a string literal stands for.
pub(super) fn unquote(literal: &str) -> String {
    if let Some(raw) = literal.strip_prefix('`') {
        return raw.strip_suffix('`').unwrap_or(raw).replace('\r', "");
    }
    let inner = literal.strip_prefix('"').unwrap_or(literal);
    let inner = inner.strip_suffix('"').unwrap_or(inner);
    if !inner.contains('\\') {
        return inner.to_string();
    }
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('x') => push_code(&mut out, &mut chars, 2),
            Some('u') => push_code(&mut out, &mut chars, 4),
            Some('U') => push_code(&mut out, &mut chars, 8),
            // `\"`, `\\`, and the rare rest as it is.
            Some(other) => out.push(other),
            None => break,
        }
    }
    out
}

/// Reads `digits` hexadecimal digits and adds the character they name.
fn push_code(out: &mut String, chars: &mut std::str::Chars, digits: usize) {
    let code: String = chars.by_ref().take(digits).collect();
    if let Some(c) = u32::from_str_radix(&code, 16).ok().and_then(char::from_u32) {
        out.push(c);
    }
}

/// What a struct tag says under a key: `column:id` for `gorm` in
/// `json:"id" gorm:"column:id"`.
pub(super) fn tag_value(tag: &str, key: &str) -> Option<String> {
    let mut rest = tag.trim_start();
    while let Some(colon) = rest.find(':') {
        let name = rest[..colon].trim();
        let after = &rest[colon + 1..];
        if !after.starts_with('"') {
            return None;
        }
        let end = quoted_end(after)?;
        if name == key {
            return Some(unquote(&after[..end]));
        }
        rest = after[end..].trim_start();
    }
    None
}

/// The index after the string in double quotes that `text` starts with.
fn quoted_end(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return Some(i + 1),
            _ => {}
        }
    }
    None
}

/// A text with one space where it has any white space.
pub(super) fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_lose_their_quotes_and_escapes() {
        assert_eq!(unquote(r#""a\tb\"c\\""#), "a\tb\"c\\");
        assert_eq!(unquote(r#""\x41\u00e9\U0001F600""#), "A\u{e9}\u{1F600}");
        assert_eq!(unquote("`a\\n\"b\"`"), "a\\n\"b\"");
        assert_eq!(unquote(r#""\u12"#), "\u{12}");
        assert_eq!(unquote("\""), "");
    }

    #[test]
    fn a_tag_is_read_by_key() {
        let tag = r#"json:"id,omitempty" gorm:"column:id;default:\"x\"" db:"d""#;
        assert_eq!(tag_value(tag, "gorm").as_deref(), Some("column:id;default:\"x\""));
        assert_eq!(tag_value(tag, "db").as_deref(), Some("d"));
        assert_eq!(tag_value(tag, "bun"), None);
        assert_eq!(tag_value("gorm:", "gorm"), None);
        assert_eq!(tag_value("gorm:\"open", "gorm"), None);
        assert_eq!(tag_value("nonsense", "gorm"), None);
    }
}
