//! The constants at the top of a file: `MAX_ORDERS = 50`, `WRITERS = {"csv": to_csv}`.
//!
//! Every variable there can be imported by another file. One in capitals says that it is
//! made for that and keeps its value, so it has a symbol, as a function has one: what makes
//! its value is its own, and who reads it uses it.

use super::strings::dotted;
use super::{lines, text, Ctx, Scope};
use crate::cap_body;
use crate::withheld::constants::Secrets;
use argus_core::{kind, symbol_id, SymbolRec};
use tree_sitter::Node;

/// Longest signature of a constant, in chars: its value can be a whole table.
const SIGNATURE_CHARS: usize = 100;

/// Calls that make no value which files share: another name or a parameter of a type, and
/// the log that nearly every function of a file writes to.
const MAKES_NO_VALUE: [&str; 6] = [
    "NewType",
    "ParamSpec",
    "TypeVar",
    "TypeVarTuple",
    "getLogger",
    "get_logger",
];

/// Types of Python with small letters: `dict` of `JSON = dict[str, Any]`.
const SMALL_TYPES: [&str; 12] = [
    "bool",
    "bytes",
    "dict",
    "float",
    "frozenset",
    "int",
    "list",
    "object",
    "set",
    "str",
    "tuple",
    "type",
];

/// The names of the constants of a file, where they are written. `given` are the variables
/// at its top that are given one value.
pub(super) fn of_file<'t>(given: &[(Node<'t>, Node<'t>)], src: &[u8]) -> Vec<Node<'t>> {
    let is_constant = |name: Node, value: Node| is_in_capitals(text(name, src)) && is_value(value, src);
    let constants = given.iter().filter(|(name, value)| is_constant(*name, *value));
    constants.map(|(name, _)| *name).collect()
}

/// `MAX_ORDERS`, `API_V2`. Not `_LIMIT`, which is of its file only, and not `T`.
fn is_in_capitals(name: &str) -> bool {
    let is_part = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_';
    name.len() > 1 && name.starts_with(|c: char| c.is_ascii_uppercase()) && name.bytes().all(is_part)
}

/// Whether it is a value, and no type that only gets a short name: `JSON = dict[str, Any]`,
/// `ID = int | str`.
fn is_value(value: Node, src: &[u8]) -> bool {
    let mut parts = vec![value];
    while let Some(part) = parts.pop() {
        let operator = part.child_by_field_name("operator").map_or("", |o| text(o, src));
        match part.kind() {
            "call" => {
                let made_by = part.child_by_field_name("function").and_then(|f| dotted(f, src));
                let made_by = made_by.unwrap_or_default();
                return !MAKES_NO_VALUE.contains(&last(&made_by));
            }
            "binary_operator" if operator == "|" => {
                let sides = [part.child_by_field_name("left"), part.child_by_field_name("right")];
                parts.extend(sides.into_iter().flatten());
            }
            "subscript" => {
                let of = part.child_by_field_name("value").and_then(|of| dotted(of, src));
                if of.is_some_and(|of| is_type(last(&of))) {
                    return false;
                }
            }
            "none" if part != value => return false,
            // One operand of `int | str`. Alone it would be another name of a type.
            "identifier" | "attribute" if is_type(last(text(part, src))) => return false,
            _ => {}
        }
    }
    true
}

fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// `Order`, `dict`. Not `STATUS` or `environ`.
fn is_type(name: &str) -> bool {
    let is_class = name.starts_with(char::is_uppercase) && name.contains(char::is_lowercase);
    is_class || SMALL_TYPES.contains(&name)
}

/// Records the symbol when `assignment` makes a constant, and returns its id.
pub(super) fn define(assignment: Node, ctx: &mut Ctx, scope: &Scope) -> Option<String> {
    let of = assignment
        .child_by_field_name("left")
        .filter(|name| ctx.constants.contains(&name.id()))?;
    let name = text(of, ctx.src);
    let qualified_name = format!("{}.{name}", scope.qn);
    let id = symbol_id(ctx.path, &qualified_name, kind::CONSTANT);
    let secrets = Secrets::of(&[name], assignment, ctx.src);
    let body = cap_body(&secrets.left_out(assignment.start_byte(), assignment.end_byte(), ctx.src));
    let (start_line, end_line) = lines(assignment);
    ctx.defined.insert(of.id(), id.clone());
    ctx.out.symbols.push(SymbolRec {
        id: id.clone(),
        name: name.to_string(),
        qualified_name,
        kind: kind::CONSTANT.into(),
        signature: on_one_line(&body),
        body,
        file_path: ctx.path.to_string(),
        service: ctx.service.to_string(),
        start_line,
        end_line,
        is_test: ctx.file_is_test,
        ..SymbolRec::default()
    });
    Some(id)
}

/// `NAME = value`, as much of it as fits.
fn on_one_line(source: &str) -> String {
    let words: Vec<&str> = source.split_whitespace().collect();
    let line = words.join(" ");
    if line.chars().count() <= SIGNATURE_CHARS {
        return line;
    }
    let more = " ...";
    let start: String = line.chars().take(SIGNATURE_CHARS - more.len()).collect();
    format!("{}{more}", start.trim_end())
}
