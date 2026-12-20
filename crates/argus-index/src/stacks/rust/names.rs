//! What the names of one file stand for: variables, constants, parameters,
//! `use` declarations, functions, the type of an `impl` block, attributes.

use super::tree::{last_segment, path_before, squeeze, At, Tree, NONE};
use std::collections::{HashMap, HashSet};

/// Crates this reader knows. A file belongs to a framework when it names the
/// framework's crate in a path, never because of what its functions are called.
const CRATES: &[&str] = &[
    "actix_web",
    "aide",
    "async_nats",
    "awc",
    "axum",
    "bb8_postgres",
    "deadpool_postgres",
    "diesel",
    "diesel_async",
    "duckdb",
    "http",
    "hyper",
    "lapin",
    "libsql",
    "mysql",
    "mysql_async",
    "nats",
    "poem",
    "postgres",
    "r2d2_sqlite",
    "rdkafka",
    "reqwest",
    "reqwest_middleware",
    "rocket",
    "rusqlite",
    "rusqlite_migration",
    "sea_orm",
    "sea_orm_migration",
    "sea_query",
    "sqlx",
    "tokio_postgres",
    "tokio_rusqlite",
    "ureq",
    "utoipa",
    "utoipa_axum",
    "warp",
];

/// How deep `use a::{b::{c::{...}}}` is followed.
const USE_DEPTH: usize = 16;

/// Names that hold from one place of the file to another.
pub(super) struct Scoped<T> {
    entries: Vec<Entry<T>>,
    by_name: HashMap<String, Vec<usize>>,
}

pub(super) struct Entry<T> {
    /// Where the name starts and stops to mean this.
    start: At,
    pub end: At,
    /// The entry of the same name around this one.
    outer: Option<usize>,
    pub value: T,
}

impl<T> Default for Scoped<T> {
    fn default() -> Self {
        Scoped {
            entries: Vec::new(),
            by_name: HashMap::new(),
        }
    }
}

impl<T> Scoped<T> {
    fn add(&mut self, name: &str, range: (At, At), value: T) {
        self.by_name
            .entry(name.to_string())
            .or_default()
            .push(self.entries.len());
        self.entries.push(Entry {
            start: range.0,
            end: range.1,
            outer: None,
            value,
        });
    }

    /// Sorts the entries of each name and links each to the one around it, so
    /// that a lookup passes over the entries of other functions in one step.
    fn finish(&mut self) {
        for ids in self.by_name.values_mut() {
            ids.sort_by_key(|id| (self.entries[*id].start, std::cmp::Reverse(self.entries[*id].end)));
            let mut open: Vec<usize> = Vec::new();
            for id in ids.iter() {
                while open
                    .last()
                    .is_some_and(|o| self.entries[*o].end <= self.entries[*id].start)
                {
                    open.pop();
                }
                self.entries[*id].outer = open.last().copied();
                open.push(*id);
            }
        }
    }

    /// The entry `name` means at `at`.
    pub fn find(&self, name: &str, at: At) -> Option<usize> {
        let ids = self.by_name.get(name)?;
        let before = ids.partition_point(|id| self.entries[*id].start <= at);
        let mut found = before.checked_sub(1).map(|i| ids[i]);
        while let Some(id) = found {
            if at < self.entries[id].end {
                return found;
            }
            found = self.entries[id].outer;
        }
        None
    }

    pub fn get(&self, id: usize) -> &Entry<T> {
        &self.entries[id]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VarKind {
    /// `const` and `static`.
    Constant,
    Let,
    /// `x = value` after `let mut x`.
    Assigned,
    Parameter,
    /// A part of a pattern: its value is not known.
    Pattern,
}

#[derive(Debug, Clone)]
pub(super) struct Var {
    pub kind: VarKind,
    pub value: Option<At>,
    pub declared: Option<At>,
    /// Assigned in an inner block: what the variable was before may stand too.
    pub maybe: bool,
    /// What the variable was before the assignment.
    pub before: Option<usize>,
}

pub(super) struct Names {
    pub vars: Scoped<Var>,
    /// The path a name of a `use` declaration stands for.
    uses: Scoped<String>,
    /// `use a::b::*`, by the last part of the path before the star.
    globs: Scoped<String>,
    /// diesel's `use schema::users::dsl::*` makes `users` the table.
    dsl: Scoped<()>,
    /// Constants by the type or module they are written in: `Orders::TOPIC`.
    members: HashMap<(String, String), At>,
    /// The type of each field of the structs of the file; `None` when two
    /// structs disagree.
    fields: HashMap<String, Option<At>>,
    pub functions: HashMap<String, At>,
    /// The attributes written above an item.
    attributes: HashMap<At, Vec<At>>,
    crates: HashSet<&'static str>,
    /// The structs and enums of the file.
    pub types: HashMap<String, At>,
    /// The calls on which no further call is made.
    pub tops: Vec<At>,
}

impl Names {
    pub fn of(tree: &Tree) -> Names {
        let mut names = Names {
            vars: Scoped::default(),
            uses: Scoped::default(),
            globs: Scoped::default(),
            dsl: Scoped::default(),
            members: HashMap::new(),
            fields: HashMap::new(),
            functions: HashMap::new(),
            attributes: HashMap::new(),
            crates: HashSet::new(),
            types: HashMap::new(),
            tops: Vec::new(),
        };
        let mut assigned = Vec::new();
        let mut inner: HashSet<At> = HashSet::new();
        for at in 0..tree.len() {
            match tree.kind(at) {
                "identifier" => names.note_crate(tree, at),
                "use_declaration" => names.note_use(tree, at),
                "const_item" | "static_item" => names.note_constant(tree, at),
                "let_declaration" => names.note_let(tree, at),
                "parameter" => names.note_parameter(tree, at),
                "closure_parameters" => {
                    let closure = tree.parent(at);
                    names.note_pattern(tree, at, closure);
                }
                "for_expression" | "match_arm" => {
                    if let Some(pattern) = tree.child(at, "pattern") {
                        names.note_pattern(tree, pattern, at);
                    }
                }
                "let_condition" => names.note_condition(tree, at),
                "assignment_expression" => assigned.push(at),
                "field_declaration" => names.note_field(tree, at),
                "function_item" => {
                    if let Some(name) = tree.child(at, "name") {
                        names.functions.entry(tree.text(name).to_string()).or_insert(at);
                    }
                }
                "struct_item" | "enum_item" => {
                    if let Some(name) = tree.child(at, "name") {
                        names.types.entry(tree.text(name).to_string()).or_insert(at);
                    }
                }
                "attribute_item" => names.note_attribute(tree, at),
                "call_expression" => {
                    let value = tree
                        .callee(at)
                        .filter(|f| tree.kind(*f) == "field_expression")
                        .and_then(|f| tree.child(f, "value"));
                    if let Some(value) = value {
                        inner.insert(tree.strip(value));
                    }
                    if !inner.contains(&at) {
                        names.tops.push(at);
                    }
                }
                _ => {}
            }
        }
        names.vars.finish();
        names.note_assignments(tree, &assigned);
        names.uses.finish();
        names.globs.finish();
        names.dsl.finish();
        names
    }

    /// Whether the file names one of these crates.
    pub fn mentions(&self, crates: &[&str]) -> bool {
        crates.iter().any(|c| self.crates.contains(c))
    }

    fn note_crate(&mut self, tree: &Tree, at: At) {
        let Some(known) = CRATES.iter().find(|c| **c == tree.text(at)) else {
            return;
        };
        let parent = tree.parent(at);
        let in_path = matches!(
            tree.kind(parent),
            "use_declaration"
                | "use_list"
                | "scoped_use_list"
                | "use_wildcard"
                | "use_as_clause"
                | "scoped_identifier"
                | "scoped_type_identifier"
                | "extern_crate_declaration"
        );
        // Inside the arguments of a macro or an attribute: `sqlx::FromRow`.
        let next = tree.get(at).end;
        let in_tokens = tree.kind(parent) == "token_tree" && tree.kind(next) == "::" && tree.parent(next) == parent;
        if in_path || in_tokens {
            self.crates.insert(known);
        }
    }

    /// `use a::b::{c, d::{self, e as f}, g::*}`.
    fn note_use(&mut self, tree: &Tree, declaration: At) {
        let scope = tree.get(declaration).scope;
        let range = (scope, tree.get(scope).end);
        let Some(argument) = tree.child(declaration, "argument") else {
            return;
        };
        let mut open: Vec<(At, String, usize)> = vec![(argument, String::new(), 0)];
        while let Some((at, prefix, depth)) = open.pop() {
            let joined = |path: &str| {
                if prefix.is_empty() {
                    squeeze(path)
                } else {
                    format!("{prefix}::{}", squeeze(path))
                }
            };
            match tree.kind(at) {
                "use_list" if depth < USE_DEPTH => {
                    open.extend(tree.children(at).map(|c| (c, prefix.clone(), depth + 1)));
                }
                "scoped_use_list" if depth < USE_DEPTH => {
                    let path = tree.child(at, "path").map_or(prefix.clone(), |p| joined(tree.text(p)));
                    if let Some(list) = tree.child(at, "list") {
                        open.push((list, path, depth + 1));
                    }
                }
                "use_wildcard" => {
                    if let Some(path) = tree.children(at).next() {
                        let path = joined(tree.text(path));
                        if last_segment(&path) == "dsl" {
                            self.dsl.add(last_segment(path_before(&path)), range, ());
                        }
                        self.globs.add(last_segment(&path), range, path.clone());
                    }
                }
                "use_as_clause" => {
                    if let (Some(path), Some(alias)) = (tree.child(at, "path"), tree.child(at, "alias")) {
                        self.uses.add(tree.text(alias), range, joined(tree.text(path)));
                    }
                }
                "self" if !prefix.is_empty() => {
                    self.uses.add(last_segment(&prefix), range, prefix.clone());
                }
                "identifier" | "scoped_identifier" => {
                    let path = joined(tree.text(at));
                    self.uses.add(last_segment(&path), range, path.clone());
                }
                _ => {}
            }
        }
    }

    fn note_constant(&mut self, tree: &Tree, at: At) {
        let (Some(name), value) = (tree.child(at, "name"), tree.child(at, "value")) else {
            return;
        };
        let name = tree.text(name);
        let scope = tree.get(at).scope;
        let var = Var {
            kind: VarKind::Constant,
            value,
            declared: None,
            maybe: false,
            before: None,
        };
        let owner = tree.parent(scope);
        if matches!(tree.kind(owner), "impl_item" | "mod_item" | "trait_item") {
            let field = if tree.kind(owner) == "impl_item" {
                "type"
            } else {
                "name"
            };
            if let (Some(of), Some(value)) = (tree.child(owner, field), value) {
                let of = type_name(tree.text(of)).to_string();
                self.members.entry((of, name.to_string())).or_insert(value);
            }
            // A constant of a type is only reached through the type.
            if tree.kind(owner) != "mod_item" {
                return;
            }
        }
        self.vars.add(name, (scope, tree.get(scope).end), var);
    }

    fn note_let(&mut self, tree: &Tree, at: At) {
        let Some(pattern) = tree.child(at, "pattern") else {
            return;
        };
        let end = tree.get(tree.get(at).scope).end;
        if tree.kind(pattern) != "identifier" {
            self.note_names(tree, pattern, (tree.get(at).end, end), VarKind::Pattern, None);
            return;
        }
        let var = Var {
            kind: VarKind::Let,
            value: tree.child(at, "value"),
            declared: tree.child(at, "type"),
            maybe: false,
            before: None,
        };
        self.vars.add(tree.text(pattern), (tree.get(at).end, end), var);
    }

    fn note_parameter(&mut self, tree: &Tree, at: At) {
        let list = tree.parent(at);
        let holder = tree.parent(list);
        let Some(pattern) = tree.child(at, "pattern") else {
            return;
        };
        if matches!(tree.kind(holder), "function_item" | "closure_expression") {
            let range = (at, tree.get(holder).end);
            self.note_names(tree, pattern, range, VarKind::Parameter, tree.child(at, "type"));
        }
    }

    fn note_pattern(&mut self, tree: &Tree, pattern: At, holder: At) {
        if holder == NONE {
            return;
        }
        let kind = if tree.kind(pattern) == "closure_parameters" {
            VarKind::Parameter
        } else {
            VarKind::Pattern
        };
        self.note_names(tree, pattern, (pattern, tree.get(holder).end), kind, None);
    }

    /// `if let Some(x) = y`: holds in the whole `if`, the arm or the loop.
    fn note_condition(&mut self, tree: &Tree, at: At) {
        let Some(pattern) = tree.child(at, "pattern") else {
            return;
        };
        let mut holder = tree.parent(at);
        for _ in 0..8 {
            if matches!(tree.kind(holder), "if_expression" | "while_expression" | "match_arm") {
                break;
            }
            holder = tree.parent(holder);
        }
        let end = match tree.kind(holder) {
            "if_expression" | "while_expression" | "match_arm" => tree.get(holder).end,
            _ => tree.get(tree.get(at).scope).end,
        };
        self.note_names(tree, pattern, (tree.get(at).end, end), VarKind::Pattern, None);
    }

    /// Every variable of a pattern. The names of types in it (`Some`) come too,
    /// and harm nobody. A typed closure parameter is noted by [`Self::note_parameter`].
    fn note_names(&mut self, tree: &Tree, pattern: At, range: (At, At), kind: VarKind, declared: Option<At>) {
        let mut at = pattern;
        let end = tree.get(pattern).end;
        while at < end {
            if tree.kind(at) == "parameter" && kind == VarKind::Parameter && declared.is_none() {
                at = tree.get(at).end;
                continue;
            }
            if tree.kind(at) == "identifier" {
                let var = Var {
                    kind,
                    value: None,
                    declared,
                    maybe: false,
                    before: None,
                };
                self.vars.add(tree.text(at), range, var);
            }
            at += 1;
        }
    }

    /// `x = value` gives `x` another meaning from there to the end of its block.
    fn note_assignments(&mut self, tree: &Tree, assigned: &[At]) {
        // Only the entries of `let` are looked up here, so each assignment sees
        // the variable itself; which assignment came before is set below.
        let mut found = Vec::new();
        for at in assigned {
            let (Some(left), Some(right)) = (tree.child(*at, "left"), tree.child(*at, "right")) else {
                continue;
            };
            if tree.kind(left) != "identifier" {
                continue;
            }
            let Some(of) = self.vars.find(tree.text(left), *at) else {
                continue;
            };
            let entry = self.vars.get(of);
            if matches!(entry.value.kind, VarKind::Constant) {
                continue;
            }
            let declared = entry.value.declared;
            let same_block = tree.get(tree.get(*at).scope).end == entry.end;
            found.push((left, (tree.get(*at).end, entry.end), right, declared, !same_block));
        }
        let mut ids = Vec::new();
        for (left, range, value, declared, maybe) in found {
            ids.push((self.vars.entries.len(), left));
            let var = Var {
                kind: VarKind::Assigned,
                value: Some(value),
                declared,
                maybe,
                before: None,
            };
            self.vars.add(tree.text(left), range, var);
        }
        self.vars.finish();
        for (id, left) in ids {
            self.vars.entries[id].value.before = self.vars.find(tree.text(left), left);
        }
    }

    fn note_field(&mut self, tree: &Tree, at: At) {
        let (Some(name), Some(declared)) = (tree.child(at, "name"), tree.child(at, "type")) else {
            return;
        };
        self.fields
            .entry(tree.text(name).to_string())
            .and_modify(|known| {
                if known.is_some_and(|k| tree.text(k) != tree.text(declared)) {
                    *known = None;
                }
            })
            .or_insert(Some(declared));
    }

    /// Attributes are written as brothers in front of what they are about.
    fn note_attribute(&mut self, tree: &Tree, at: At) {
        let parent = tree.parent(at);
        let mut next = tree.get(at).end;
        let end = if parent == NONE {
            tree.len()
        } else {
            tree.get(parent).end
        };
        // Each attribute only looks at its direct successor.
        if next >= end {
            return;
        }
        if tree.kind(next) == "attribute_item" {
            // The last one of the row knows the item; this one is moved to it there.
            self.attributes.entry(next).or_default().push(at);
            return;
        }
        // Collect the row that ends here.
        let mut row = vec![at];
        next = at;
        while let Some(before) = self.attributes.remove(&next) {
            next = before[0];
            row.push(next);
        }
        row.reverse();
        self.attributes.insert(tree.get(at).end, row);
    }

    /// The attributes of an item: the path each names and its arguments.
    pub fn attributes<'t>(&self, tree: &Tree<'t>, item: At) -> Vec<Attribute<'t>> {
        let Some(row) = self.attributes.get(&item) else {
            return Vec::new();
        };
        row.iter()
            .filter_map(|at| {
                let attribute = tree.children(*at).next()?;
                let path = tree.children(attribute).next()?;
                Some(Attribute {
                    at: *at,
                    path: tree.text(path),
                    tokens: tree.child(attribute, "arguments"),
                    value: tree.child(attribute, "value"),
                })
            })
            .collect()
    }

    /// The type a field of this name has, whatever struct it is in.
    pub fn field_type(&self, name: &str) -> Option<At> {
        self.fields.get(name).copied().flatten()
    }

    /// The type an `impl` block around `at` is for.
    pub fn own_type<'t>(&self, tree: &Tree<'t>, at: At) -> Option<&'t str> {
        let mut scope = tree.get(at).scope;
        for _ in 0..32 {
            let holder = tree.parent(scope);
            if tree.kind(holder) == "impl_item" {
                return tree.child(holder, "type").map(|t| type_name(tree.text(t)));
            }
            if scope == 0 || holder == NONE {
                return None;
            }
            scope = tree.get(scope).scope;
        }
        None
    }

    /// The path as the `use` declarations of the file spell it out: `o::list`
    /// after `use crate::orders as o` is `crate::orders::list`.
    pub fn expand(&self, tree: &Tree, path: &str, at: At) -> String {
        let path = strip_type_arguments(path);
        let (first, rest) = match path.split_once("::") {
            Some((first, rest)) => (first, Some(rest)),
            None => (path.as_str(), None),
        };
        let known = if first == "Self" {
            self.own_type(tree, at).map(str::to_string)
        } else {
            self.uses.find(first, at).map(|id| self.uses.get(id).value.clone())
        };
        match (known, rest) {
            (Some(known), Some(rest)) => format!("{known}::{rest}"),
            (Some(known), None) => known,
            (None, _) => path,
        }
    }

    /// Whether a `use` declaration brings this name in.
    pub fn is_used(&self, name: &str, at: At) -> bool {
        self.uses.find(name, at).is_some()
    }

    /// The path of a star import whose last part is `name`, seen at `at`.
    pub fn glob(&self, name: &str, at: At) -> Option<&str> {
        self.globs.find(name, at).map(|id| self.globs.get(id).value.as_str())
    }

    /// Whether `use schema::users::dsl::*` brings the table `name` in.
    pub fn dsl(&self, name: &str, at: At) -> bool {
        self.dsl.find(name, at).is_some()
    }

    /// A constant written as `Type::NAME`, `Self::NAME` or `module::NAME`.
    pub fn member(&self, tree: &Tree, path: &str, at: At) -> Option<At> {
        let (before, name) = path.rsplit_once("::")?;
        let of = match before {
            "Self" => self.own_type(tree, at)?,
            other => last_segment(other),
        };
        self.members.get(&(of.to_string(), name.to_string())).copied()
    }
}

pub(super) struct Attribute<'t> {
    pub at: At,
    pub path: &'t str,
    pub tokens: Option<At>,
    /// The expression behind `#[name = value]`.
    pub value: Option<At>,
}

/// `model::Cart<'a, T>` is `Cart`.
pub(super) fn type_name(written: &str) -> &str {
    let end = written.find('<').unwrap_or(written.len());
    last_segment(written[..end].trim().trim_start_matches(['&', '*']).trim())
}

/// `Router::<S>::new` is `Router::new`, `list::<A>` is `list`.
pub(super) fn strip_type_arguments(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut depth = 0usize;
    for c in path.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth > 0 || c.is_whitespace() => {}
            _ => out.push(c),
        }
    }
    let mut out = out.replace("::::", "::");
    while out.ends_with("::") {
        out.truncate(out.len() - 2);
    }
    out.trim_start_matches("::").to_string()
}
