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
    "kuzu",
    "lapin",
    "lbug",
    "libsql",
    "mysql",
    "mysql_async",
    "nats",
    "neo4rs",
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
    /// The list a loop takes it from, and its place in each thing of the list
    /// when that is a tuple: `for (table, key) in [("books", "id")]`.
    pub each: Option<(At, Option<usize>)>,
}

impl Var {
    fn new(kind: VarKind, value: Option<At>, declared: Option<At>) -> Var {
        Var {
            kind,
            value,
            declared,
            maybe: false,
            before: None,
            each: None,
        }
    }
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
    /// What each field of a struct (its name and that of the field) is given
    /// where the program makes one; `None` when that is not one expression alone.
    field_values: HashMap<(String, String), Option<At>>,
    /// The fields that are changed somewhere, of whatever struct.
    changed_fields: HashSet<String>,
    pub functions: HashMap<String, At>,
    /// The functions that a name alone can mean, by the block or module they are
    /// written in; `None` for two of one name (`#[cfg(...)]`).
    free: HashMap<(At, String), Option<At>>,
    /// The functions in the `impl` blocks of the file, by type and name.
    methods: HashMap<(String, String), Option<At>>,
    /// What a macro of the file stands for, when it has one rule; `None` when it
    /// has more, or when there are two of its name.
    macros: HashMap<String, Option<At>>,
    /// The modules the file declares.
    modules: HashSet<String>,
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
            field_values: HashMap::new(),
            changed_fields: HashSet::new(),
            functions: HashMap::new(),
            free: HashMap::new(),
            methods: HashMap::new(),
            macros: HashMap::new(),
            modules: HashSet::new(),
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
                "for_expression" => names.note_loop(tree, at),
                "match_arm" => {
                    if let Some(pattern) = tree.child(at, "pattern") {
                        names.note_pattern(tree, pattern, at);
                    }
                }
                "let_condition" => names.note_condition(tree, at),
                "assignment_expression" => assigned.push(at),
                "field_declaration" => names.note_field(tree, at),
                "field_initializer" => {
                    names.note_field_value(tree, at, tree.child(at, "field"), tree.child(at, "value"));
                }
                // `Store { table }`: what the variable holds is not looked at.
                "shorthand_field_initializer" => names.note_field_value(tree, at, tree.children(at).next(), None),
                "function_item" => names.note_function(tree, at),
                "macro_definition" => names.note_macro(tree, at),
                "mod_item" => {
                    if let Some(name) = tree.child(at, "name") {
                        names.modules.insert(tree.text(name).to_string());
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
        let var = Var::new(VarKind::Constant, value, None);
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
        let range = (tree.get(at).end, tree.get(tree.get(at).scope).end);
        let value = tree.child(at, "value");
        if tree.kind(pattern) == "identifier" {
            let var = Var::new(VarKind::Let, value, tree.child(at, "type"));
            self.vars.add(tree.text(pattern), range, var);
            return;
        }
        let parts: Vec<At> = match tree.kind(pattern) {
            "tuple_pattern" => tree.children(pattern).collect(),
            _ => Vec::new(),
        };
        let values = value.map_or(Vec::new(), |v| tuple_values(tree, v, parts.len()));
        if values.is_empty() {
            self.note_names(tree, pattern, range, VarKind::Pattern, None);
            return;
        }
        for (part, value) in parts.into_iter().zip(values) {
            match (plain_name(tree, part), value) {
                (Some(name), Some(value)) => {
                    let var = Var::new(VarKind::Let, Some(value), None);
                    self.vars.add(tree.text(name), range, var);
                }
                _ => self.note_names(tree, part, range, VarKind::Pattern, None),
            }
        }
    }

    /// `for table in ["books", "loans"]` and `for (table, key) in [("books", "id")]`.
    fn note_loop(&mut self, tree: &Tree, at: At) {
        let Some(pattern) = tree.child(at, "pattern") else {
            return;
        };
        let range = (pattern, tree.get(at).end);
        let parts: Vec<(At, Option<usize>)> = match tree.kind(pattern) {
            "tuple_pattern" => tree.children(pattern).enumerate().map(|(i, p)| (p, Some(i))).collect(),
            _ => vec![(pattern, None)],
        };
        for (part, place) in parts {
            match (plain_name(tree, part), tree.child(at, "value")) {
                (Some(name), Some(list)) => {
                    let mut var = Var::new(VarKind::Pattern, None, None);
                    var.each = Some((list, place));
                    self.vars.add(tree.text(name), range, var);
                }
                _ => self.note_names(tree, part, range, VarKind::Pattern, None),
            }
        }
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
                self.vars.add(tree.text(at), range, Var::new(kind, None, declared));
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
                if let Some(field) = tree.child(left, "field") {
                    self.changed_fields.insert(tree.text(field).to_string());
                }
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
            let mut var = Var::new(VarKind::Assigned, Some(value), declared);
            var.maybe = maybe;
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

    /// `Store { table: "books" }`. What a test puts in says nothing about the program.
    fn note_field_value(&mut self, tree: &Tree, at: At, name: Option<At>, value: Option<At>) {
        let made = tree.child(tree.parent(tree.parent(at)), "name");
        let (Some(name), Some(made)) = (name, made) else { return };
        let of = match tree.text(made) {
            "Self" => self.own_type(tree, at),
            written => Some(type_name(written)),
        };
        let Some(of) = of.filter(|_| !self.is_in_test(tree, at)) else {
            return;
        };
        self.field_values
            .entry((of.to_string(), tree.text(name).to_string()))
            .and_modify(|known| *known = None)
            .or_insert(value);
    }

    fn note_function(&mut self, tree: &Tree, at: At) {
        let Some(name) = tree.child(at, "name") else { return };
        let name = tree.text(name).to_string();
        self.functions.entry(name.clone()).or_insert(at);
        let place = tree.get(at).scope;
        let holder = tree.parent(place);
        match tree.kind(holder) {
            "impl_item" => {
                let of = tree.child(holder, "type").map_or("", |t| type_name(tree.text(t)));
                let known = self.methods.entry((of.to_string(), name));
                known.and_modify(|known| *known = None).or_insert(Some(at));
            }
            // Each type can have its own in place of it.
            "trait_item" => {}
            _ => {
                let known = self.free.entry((place, name));
                known.and_modify(|known| *known = None).or_insert(Some(at));
            }
        }
    }

    fn note_macro(&mut self, tree: &Tree, at: At) {
        let Some(name) = tree.child(at, "name") else { return };
        let mut rules = tree.children(at).filter(|c| tree.kind(*c) == "macro_rule");
        let body = match (rules.next(), rules.next()) {
            (Some(only), None) => tree.child(only, "right"),
            _ => None,
        };
        let known = self.macros.entry(tree.text(name).to_string());
        known.and_modify(|known| *known = None).or_insert(body);
    }

    /// What a macro of the file puts in its place, whatever it is given.
    pub fn macro_body(&self, name: &str) -> Option<At> {
        self.macros.get(name).copied().flatten()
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

    /// The type of the value that `self`, `store` or `self.store` stands for at `at`.
    fn type_of<'t>(&self, tree: &Tree<'t>, value: &str, at: At) -> Option<&'t str> {
        match value.trim() {
            "self" | "Self" => self.own_type(tree, at),
            value => match self.declared(tree, value, at) {
                Some(declared) => Some(type_name(tree.text(declared))),
                None => self.made_type(tree, value, at),
            },
        }
    }

    /// The type of `let store = Store::open(path)?`, when a function of this file
    /// with that name returns one, and of `let menu = Menu { .. }`.
    fn made_type<'t>(&self, tree: &Tree<'t>, name: &str, at: At) -> Option<&'t str> {
        let var = &self.vars.get(self.vars.find(name, at)?).value;
        let value = tree.strip(var.value.filter(|_| !var.maybe)?);
        let named = |written: &'t str| match type_name(written) {
            "Self" => self.own_type(tree, value),
            name => Some(name),
        };
        if tree.kind(value) == "struct_expression" {
            return named(tree.text(tree.child(value, "name")?));
        }
        let (of, function) = tree.text(tree.called_path(value)?).rsplit_once("::")?;
        let of = named(of)?;
        let made = (*self.methods.get(&(of.to_string(), function.to_string()))?)?;
        let returned = tree.text(tree.child(made, "return_type")?);
        let returned = what_is_in_a_result(returned);
        (returned == "Self" || type_name(returned) == of).then_some(of)
    }

    /// The type that is written for a variable or a field: `store`, `self.store`.
    pub fn declared(&self, tree: &Tree, value: &str, at: At) -> Option<At> {
        let mut declared = match value.rsplit_once('.') {
            Some((_, field)) => self.field_type(field.trim())?,
            None => self.vars.get(self.vars.find(value, at)?).value.declared?,
        };
        while tree.kind(declared) == "reference_type" {
            declared = tree.child(declared, "type")?;
        }
        Some(declared)
    }

    /// What the field `self.table` or `store.table` is given, when one place of
    /// the file alone says it.
    pub fn field_value(&self, tree: &Tree, written: &str, at: At) -> Option<At> {
        let (value, field) = written.rsplit_once('.')?;
        let key = (self.type_of(tree, value, at)?.to_string(), field.trim().to_string());
        let given = *self.field_values.get(&key)?;
        given.filter(|_| !self.changed_fields.contains(&key.1))
    }

    /// The function of this file that is called at `at` as `select`,
    /// `self.select`, `Self::select` or `Store::select`. `None` when it can be
    /// one of another file, or one of several.
    pub fn function_called(&self, tree: &Tree, written: &str, at: At) -> Option<At> {
        let of_type = |of: &str, name: &str| {
            let key = (of.to_string(), name.trim().to_string());
            self.methods.get(&key).copied().flatten()
        };
        if let Some((value, name)) = written.rsplit_once('.') {
            return of_type(self.type_of(tree, value, at)?, name);
        }
        if let Some((of, name)) = written.rsplit_once("::") {
            let own = || self.own_type(tree, at);
            return of_type(if of == "Self" { own()? } else { of }, name);
        }
        if self.vars.find(written, at).is_some() {
            return None;
        }
        let module = self.module_around(tree, tree.get(at).scope);
        // A module has the functions of the one around it by a `use` alone.
        let outside = || match module {
            0 => None,
            module => self.free_in(tree, tree.get(tree.parent(module)).scope, written),
        };
        match self.uses.find(written, at).map(|id| &self.uses.get(id).value) {
            Some(path) if *path == format!("super::{written}") => outside()?,
            Some(_) => None,
            None => {
                let inside = self.free_in(tree, tree.get(at).scope, written);
                inside.or_else(|| outside().filter(|_| self.glob("super", at).is_some()))?
            }
        }
    }

    /// The body of the module around a block, or the whole file.
    fn module_around(&self, tree: &Tree, mut place: At) -> At {
        while place != 0 && tree.kind(tree.parent(place)) != "mod_item" {
            place = tree.get(place).scope;
        }
        place
    }

    /// What a name means as that of a function, from a block out to its module.
    fn free_in(&self, tree: &Tree, mut place: At, name: &str) -> Option<Option<At>> {
        let module = self.module_around(tree, place);
        loop {
            match self.free.get(&(place, name.to_string())) {
                None if place != module => place = tree.get(place).scope,
                found => return found.copied(),
            }
        }
    }

    /// Whether the file declares a module of this name.
    pub fn has_module(&self, name: &str) -> bool {
        self.modules.contains(name)
    }

    /// Whether it is written in a test, or in a module for tests.
    fn is_in_test(&self, tree: &Tree, at: At) -> bool {
        let of_test = |a: &Attribute| match a.path {
            "cfg" => a.tokens.is_some_and(|t| tree.flag(t, "test")),
            path => last_segment(path) == "test",
        };
        let mut holder = at;
        while holder != NONE {
            if self.attributes(tree, holder).iter().any(of_test) {
                return true;
            }
            holder = tree.parent(holder);
        }
        false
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

/// What each name of `let (a, b) = ...` is given; empty when that is not written.
fn tuple_values(tree: &Tree, value: At, parts: usize) -> Vec<Option<At>> {
    let value = tree.strip(value);
    if tree.kind(value) == "tuple_expression" {
        let values: Vec<Option<At>> = tree.children(value).map(Some).collect();
        return if values.len() == parts { values } else { Vec::new() };
    }
    // utoipa-axum: `let (router, api) = OpenApiRouter::new()...split_for_parts()`,
    // where the first is still the router.
    let method = tree.callee(value).and_then(|f| tree.child(f, "field"));
    if parts == 2 && method.is_some_and(|m| tree.text(m) == "split_for_parts") {
        return vec![Some(value), None];
    }
    Vec::new()
}

/// The name of a pattern that is nothing but a name: `x`, `mut x`, `&x`.
fn plain_name(tree: &Tree, pattern: At) -> Option<At> {
    let mut at = pattern;
    while matches!(tree.kind(at), "mut_pattern" | "ref_pattern" | "reference_pattern") {
        at = tree.children(at).find(|c| tree.kind(*c) != "mutable_specifier")?;
    }
    (tree.kind(at) == "identifier").then_some(at)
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

/// `Store` of `Result<Store, Error>` and `Option<Store>`, which `?` takes out.
fn what_is_in_a_result(returned: &str) -> &str {
    let inner = ["Result<", "Option<"].iter().find_map(|holder| {
        let (before, inner) = returned.split_once(holder)?;
        (before.is_empty() || before.ends_with("::")).then_some(inner)
    });
    let Some(inner) = inner else { return returned.trim() };
    inner.split([',', '<', '>']).next().unwrap_or(inner).trim()
}
