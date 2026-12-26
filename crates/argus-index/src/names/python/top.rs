//! What the names at the top of a file are, for the files that take them from there
//! (`from shop import checkout`).

use super::super::{Bound, Frame, Given, Part, Scopes, Top, TopName, MOST_NAMES};
use super::types::{dotted, first_name, only_class};

/// Reads what the module binds. From here on a name that is only another one for what an
/// import brings in is an import too: `run = tasks.run`, `Db = Annotated[Session, Depends(get_db)]`.
pub(super) fn read<'s, 't>(module: &mut Frame<'s, 't>, scopes: &Scopes<'s, 't>) -> Top {
    let mut top = Top::default();
    let mut imported = Vec::new();
    for (name, bound) in &module.names {
        let what = match bound {
            Bound::Function(_) | Bound::Class(_) | Bound::Import(..) => TopName::Said,
            Bound::Value | Bound::OfPromise => TopName::Value,
            Bound::Several => TopName::Several,
            Bound::Given(given) => {
                let mut rests_on = Vec::new();
                match other_name(*given, module, scopes, &mut rests_on) {
                    Some((written, is_imported)) => {
                        if is_imported {
                            imported.push((*name, given.name));
                        }
                        TopName::Also {
                            written: written.to_string(),
                            line: given.name.start_position().row as i64 + 1,
                            rests_on,
                        }
                    }
                    None => TopName::Value,
                }
            }
        };
        top.names.insert(name.to_string(), what);
    }
    for (name, node) in imported {
        module.names.insert(name, Bound::Import(node, name));
    }
    top
}

/// `Provider` of `Config = Provider`, `tasks.run` of `run = tasks.run` and `Session` of
/// `Db = Annotated[Session, Depends(get_db)]`, and whether that is what an import brings in.
/// Not for a part of a class or an object, which no other file can name. `rests_on` takes the
/// nodes that bind the names on the way.
fn other_name<'s, 't>(
    given: Given<'s, 't>,
    module: &Frame<'s, 't>,
    scopes: &Scopes<'s, 't>,
    rests_on: &mut Vec<usize>,
) -> Option<(&'s str, bool)> {
    if given.part != Part::Whole || rests_on.len() > MOST_NAMES || has_type(given, scopes) {
        return None;
    }
    let (root, written) = match given.value.kind() {
        "subscript" | "binary_operator" => only_class(scopes.text(given.value)).map(|name| (first_name(name), name))?,
        _ => dotted(given.value, scopes)?,
    };
    let bound = *module.names.get(root)?;
    rests_on.push(given.name.id());
    rests_on.extend(bound.node().map(|n| n.id()));
    let is_imported = match bound {
        Bound::Import(..) => true,
        _ if root != written => return None,
        Bound::Function(_) | Bound::Class(_) => false,
        Bound::Given(next) => other_name(next, module, scopes, rests_on)?.1,
        Bound::Value | Bound::OfPromise | Bound::Several => return None,
    };
    Some((written, is_imported))
}

/// `store: Store = shop.store` says what type it has, and that is what counts.
fn has_type(given: Given, scopes: &Scopes) -> bool {
    let written = given.name.parent().and_then(|p| p.child_by_field_name("type"));
    written.is_some_and(|t| !scopes.text(t).ends_with("TypeAlias"))
}
