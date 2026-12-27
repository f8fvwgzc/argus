//! The grammar keeps the arguments of a macro as loose tokens. For the macros
//! that take ordinary expressions the file is parsed once more without their
//! `!`: `assert_eq!(a, b)` is then a call and `vec![a, b]` an array, and every
//! byte stays where it was.

use super::tree::{last_segment, Tree};
use crate::stacks::Source;
use tree_sitter::Parser;

/// Macros whose arguments are expressions with commas between them.
const PLAIN: &[&str] = &[
    "assert",
    "assert_eq",
    "assert_ne",
    "debug_assert",
    "debug_assert_eq",
    "debug_assert_ne",
    "ensure",
    "dbg",
    "join",
    "try_join",
];

/// The text without the signs, and its tree; `None` when there is nothing to
/// open or the text is not better understood that way.
pub(super) fn open(src: &Source, tree: &Tree) -> Option<(String, tree_sitter::Tree)> {
    let mut text: Option<Vec<u8>> = None;
    for at in 0..tree.len() {
        if tree.kind(at) != "token_tree" {
            continue;
        }
        let parent = tree.parent(at);
        let list = tree.get(at).bytes.0;
        // The bytes of the name, and of the sign behind it.
        let (name, sign) = match tree.kind(parent) {
            "macro_invocation" => {
                let Some(name) = tree.child(parent, "macro") else {
                    continue;
                };
                let after = tree.get(name).bytes.1;
                let Some(sign) = src.text.get(after..list).and_then(|t| t.find('!')) else {
                    continue;
                };
                (tree.get(name).bytes, after + sign)
            }
            // `name ! ( )` inside the arguments of another macro.
            "token_tree" if at >= 2 && tree.kind(at - 1) == "!" && tree.kind(at - 2) == "identifier" => {
                (tree.get(at - 2).bytes, tree.get(at - 1).bytes.0)
            }
            _ => continue,
        };
        let written = src.text.get(name.0..name.1).unwrap_or("");
        let blank = match src.text.as_bytes().get(list) {
            Some(b'(') if PLAIN.contains(&last_segment(written)) => sign..sign + 1,
            Some(b'[') if written == "vec" => name.0..sign + 1,
            _ => continue,
        };
        let bytes = text.get_or_insert_with(|| src.text.as_bytes().to_vec());
        for byte in &mut bytes[blank] {
            *byte = b' ';
        }
    }
    let text = String::from_utf8(text?).ok()?;
    let mut parser = Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into()).ok()?;
    let parsed = crate::within::parse(&mut parser, text.as_bytes())?;
    if parsed.root_node().has_error() && !src.root.has_error() {
        return None;
    }
    Some((text, parsed))
}
