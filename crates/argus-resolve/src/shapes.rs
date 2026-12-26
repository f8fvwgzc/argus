//! `type Host = { read(): string }` of TypeScript: a type that has members of its own, like
//! an interface, and is no other name of another type.

use argus_core::{kind, lang, SymbolRec};

/// How much is known of the members of such a type.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Shape {
    /// All that it has is written between its braces.
    Whole,
    /// It has others: `{ [K in Name]: Store[K] }`, `{ [key: string]: Order }`, or the end of
    /// it was not kept.
    Part,
}

/// The shape that a type alias of TypeScript is written with. `None` when it is anything else:
/// another name, a union, a part of another type.
pub(crate) fn shape_of(s: &SymbolRec, lang: &str) -> Option<Shape> {
    if s.kind != kind::TYPE || !lang::is_script(lang) {
        return None;
    }
    let (_, declared) = s.body.split_once("type ")?;
    let behind = declared.trim_start().strip_prefix(s.name.as_str())?;
    let value = without_parameters(behind.trim_start())?.trim_start();
    let value = value.strip_prefix('=')?.trim_start();
    let inside = value.strip_prefix('{')?;
    match end_of(inside) {
        None => Some(Shape::Part),
        Some((end, is_open)) => {
            // `{ id: string } & Store`
            let rest = inside[end..].trim_start();
            let is_all = rest.is_empty() || rest.starts_with(';');
            is_all.then_some(if is_open { Shape::Part } else { Shape::Whole })
        }
    }
}

/// What stands behind `<T, U = Order>`, or the same text when there is nothing like it.
fn without_parameters(text: &str) -> Option<&str> {
    if !text.starts_with('<') {
        return Some(text);
    }
    let mut depth = 0usize;
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        match c {
            '<' => depth += 1,
            // `() => void`
            '>' if before != '=' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return Some(&text[at + 1..]);
        }
        before = c;
    }
    None
}

/// Where the text behind an opening brace has its closing one, and whether a member in it stands
/// for any name. `None` when the text ends before.
fn end_of(text: &str) -> Option<(usize, bool)> {
    let bytes = text.as_bytes();
    let mut depth = 1usize;
    let mut is_open = false;
    // `[K in Name]: ...` stands where a member begins, and the `[]` of `Order[]` does not.
    let mut begins = true;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'/' if bytes.get(at + 1) == Some(&b'/') => {
                at += text[at..].find('\n')?;
                continue;
            }
            b'/' if bytes.get(at + 1) == Some(&b'*') => {
                at += text[at..].find("*/")? + 2;
                continue;
            }
            quote @ (b'"' | b'\'' | b'`') => {
                at += 1;
                while *bytes.get(at)? != quote {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                begins = false;
            }
            b'[' if depth == 1 && begins => {
                is_open = true;
                depth += 1;
            }
            b'{' | b'(' | b'[' => {
                depth += 1;
                begins = false;
            }
            b'}' | b')' | b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((at + 1, is_open));
                }
                begins = false;
            }
            b';' | b',' | b'\n' if depth == 1 => begins = true,
            // `readonly [K in Name]`, `-readonly [K in Name]`
            b'r' if begins && text[at..].starts_with("readonly ") => {
                at += "readonly ".len();
                continue;
            }
            b'+' | b'-' => {}
            c if c.is_ascii_whitespace() => {}
            _ => begins = false,
        }
        at += 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::lang::{GO, TYPESCRIPT};

    fn shape(text: &str) -> Option<Shape> {
        let symbol = SymbolRec {
            name: "Host".to_string(),
            kind: kind::TYPE.to_string(),
            body: text.to_string(),
            ..SymbolRec::default()
        };
        assert_eq!(shape_of(&symbol, GO), None);
        shape_of(&symbol, TYPESCRIPT)
    }

    #[test]
    fn a_type_with_members_of_its_own_is_a_shape() {
        for text in [
            "type Host = {}",
            "export type Host = { read(): string; rows: Order[] };",
            "export declare type Host<T = {}, F extends () => void = () => void> = {\n  row: T;\n};",
            "type Host = {\n  // It's one }\n  name: 'a}' | \"[\";\n  at: { [key: string]: number };\n  list:\n    Order[]\n}",
        ] {
            assert_eq!(shape(text), Some(Shape::Whole), "{text}");
        }
    }

    #[test]
    fn one_that_has_more_than_what_is_written_is_a_part() {
        for text in [
            "type Host = { [K in Name]: Store[K] }",
            "type Host = {\n  id: string;\n  readonly [key: string]: string;\n};",
            "type Host = {\n  -readonly [K in Name]?: Store[K];\n}",
            "type Host = {\n  read(): string;\n  write(text: str",
        ] {
            assert_eq!(shape(text), Some(Shape::Part), "{text}");
        }
    }

    #[test]
    fn another_name_and_a_mixture_are_none() {
        for text in [
            "type Host = Store;",
            "type Host = { id: string } & Store;",
            "type Host = { id: string } | { name: string };",
            "type Host = { id: string }[];",
            "type Host = { id: string }\n  & Store;",
            "type Host = Pick<Store, 'read'>;",
            "type Host = () => { id: string };",
            "type Hosts = { id: string };",
        ] {
            assert_eq!(shape(text), None, "{text}");
        }
    }
}
