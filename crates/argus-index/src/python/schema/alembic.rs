//! Alembic: what `upgrade()` of a revision does, in the order it does it.
//!
//! The function is followed, not run: the functions of the file it calls, loops
//! over lists the file spells out, and constants. What stands behind any other
//! condition is kept and marked as not certain.

use super::values::{Names, Value};
use super::{last, lines, text, Reader};
use crate::sites::{foreign, key, on_delete, unread, without_unknown_schema};
use argus_core::schema::{KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::HashMap;
use tree_sitter::Node;

/// Most functions inside each other that are followed.
const MAX_CALLS: usize = 12;

/// Most statements followed in one file: a loop in a loop in a loop ends here.
const MAX_STATEMENTS: usize = 20_000;

/// How statements are followed at one place.
#[derive(Clone, Copy)]
struct Way {
    certain: bool,
    depth: usize,
}

impl Way {
    fn maybe(self) -> Way {
        Way { certain: false, ..self }
    }
}

/// What a migration has done so far.
struct Run {
    statements: usize,
}

impl<'t, 'a> Reader<'t, 'a> {
    /// A revision: it has an `upgrade`, and names itself or uses `alembic.op`.
    pub(super) fn is_alembic(&self) -> bool {
        let uses_op = self
            .imports
            .values()
            .any(|m| m == "alembic" || m.starts_with("alembic.op"));
        let revision = self.values.contains_key("revision") && self.values.contains_key("down_revision");
        self.functions.contains_key("upgrade") && (uses_op || revision)
    }

    pub(super) fn alembic(&mut self) {
        let names = Names::default();
        let of = |name: &str| self.values.get(name).map(|n| self.value(*n, &names));
        let step = of("revision").and_then(|v| v.plain()).unwrap_or_default();
        let mut after = Vec::new();
        for value in ["down_revision", "depends_on"].iter().filter_map(|n| of(n)) {
            after.extend(value.plain());
            after.extend(value.items().iter().filter_map(|v| v.plain()));
        }
        self.sites.step = step;
        self.sites.after = after;
        let Some(upgrade) = self.functions.get("upgrade").copied() else {
            return;
        };
        let way = Way {
            certain: true,
            depth: 0,
        };
        let mut run = Run { statements: 0 };
        self.function(upgrade, names, way, &mut run);
        if self.sites.is_empty() {
            // The step stays in the chain, although it says nothing.
            self.sites
                .add(lines(upgrade), SchemaSource::Migration, true, SchemaOp::default());
        }
    }

    fn function(&mut self, function: Node<'t>, names: Names<'t>, way: Way, run: &mut Run) {
        let mut names = names;
        if let Some(body) = function.child_by_field_name("body") {
            self.block(body, &mut names, way, run);
        }
    }

    /// Follows the statements of a block. False when it may have ended early:
    /// what comes after it is not certain.
    fn block(&mut self, block: Node<'t>, names: &mut Names<'t>, way: Way, run: &mut Run) -> bool {
        let mut way = way;
        let mut cursor = block.walk();
        let statements: Vec<Node> = block.named_children(&mut cursor).collect();
        for statement in statements {
            run.statements += 1;
            if run.statements > MAX_STATEMENTS || way.depth > MAX_CALLS * 4 {
                return false;
            }
            let deeper = Way {
                depth: way.depth + 1,
                ..way
            };
            match statement.kind() {
                "expression_statement" => {
                    if let Some(inner) = statement.named_child(0) {
                        if inner.kind() == "assignment" {
                            self.assign(inner, names, way, run);
                        } else {
                            self.expression(inner, names, way, run);
                        }
                    }
                }
                "return_statement" => {
                    if let Some(inner) = statement.named_child(0) {
                        self.expression(inner, names, way, run);
                    }
                    return true;
                }
                "raise_statement" => return true,
                "if_statement" => {
                    if !self.condition(statement, names, deeper, run) {
                        way.certain = false;
                    }
                }
                "for_statement" => self.repeat(statement, names, deeper, run),
                "while_statement" => {
                    if let Some(body) = statement.child_by_field_name("body") {
                        self.block(body, names, deeper.maybe(), run);
                    }
                }
                "with_statement" => self.with(statement, names, deeper, run),
                "try_statement" => {
                    let mut c = statement.walk();
                    let parts: Vec<Node> = statement.named_children(&mut c).collect();
                    for part in parts {
                        // What the handler does instead is left away.
                        let body = match part.kind() {
                            "block" => Some(part),
                            "finally_clause" | "else_clause" => super::child_block(part),
                            _ => None,
                        };
                        if let Some(body) = body {
                            self.block(body, names, deeper.maybe(), run);
                        }
                    }
                }
                "function_definition" => {
                    if let Some(name) = statement.child_by_field_name("name") {
                        names.set(text(name, self.src), Value::Node(statement));
                    }
                }
                _ => {}
            }
        }
        true
    }

    fn assign(&mut self, assignment: Node<'t>, names: &mut Names<'t>, way: Way, run: &mut Run) {
        let (Some(left), Some(right)) = (
            assignment.child_by_field_name("left"),
            assignment.child_by_field_name("right"),
        ) else {
            return;
        };
        self.expression(right, names, way, run);
        let value = self.value(right, names);
        self.bind(left, value, names);
    }

    /// Gives the names of a target their values: `table`, or `table, column`.
    fn bind(&self, target: Node<'t>, value: Value<'t>, names: &mut Names<'t>) {
        if target.kind() == "identifier" {
            names.set(text(target, self.src), value);
            return;
        }
        if !matches!(target.kind(), "pattern_list" | "tuple_pattern" | "list_pattern") {
            return;
        }
        let mut c = target.walk();
        for (i, part) in target.named_children(&mut c).enumerate() {
            let item = value.items().get(i).cloned().unwrap_or(Value::Node(part));
            if part.kind() == "identifier" {
                names.set(text(part, self.src), item);
            }
        }
    }

    /// Follows an `if`. False when a branch ends the function: what comes after
    /// is then not certain.
    fn condition(&mut self, statement: Node<'t>, names: &mut Names<'t>, way: Way, run: &mut Run) -> bool {
        let mut branches: Vec<(Option<Node>, Option<Node>)> = vec![(
            statement.child_by_field_name("condition"),
            statement.child_by_field_name("consequence"),
        )];
        let mut c = statement.walk();
        for other in statement.children_by_field_name("alternative", &mut c) {
            let body = other
                .child_by_field_name("consequence")
                .or_else(|| other.child_by_field_name("body"));
            branches.push((other.child_by_field_name("condition"), body));
        }
        let mut goes_on = true;
        for (test, body) in branches {
            let on_postgres = test.and_then(|t| self.holds_on_postgres(t, names, 0));
            if on_postgres == Some(false) {
                continue;
            }
            if let Some(body) = body {
                goes_on &= !ends(body);
                self.block(body, names, way.maybe(), run);
            }
            // The branches after it are for other databases.
            if on_postgres == Some(true) {
                break;
            }
        }
        goes_on
    }

    /// Whether a test of the database product holds on PostgreSQL: that branch
    /// is the one that is read. `None` for any other test.
    fn holds_on_postgres(&self, test: Node<'t>, names: &Names<'t>, depth: usize) -> Option<bool> {
        if depth > 8 {
            return None;
        }
        match test.kind() {
            "not_operator" => {
                let inner = test.child_by_field_name("argument")?;
                self.holds_on_postgres(inner, names, depth + 1).map(|holds| !holds)
            }
            "parenthesized_expression" => self.holds_on_postgres(test.named_child(0)?, names, depth + 1),
            "identifier" => match self.value(test, names) {
                Value::Node(n) if n.id() != test.id() => self.holds_on_postgres(n, names, depth + 1),
                _ => None,
            },
            "comparison_operator" => {
                let mut c = test.walk();
                let sides: Vec<Node> = test.named_children(&mut c).collect();
                let [left, right] = sides.as_slice() else { return None };
                let subject = match self.value(*left, names) {
                    Value::Node(n) => text(n, self.src).to_ascii_lowercase(),
                    _ => return None,
                };
                if !subject.contains("dialect") && !subject.contains("drivername") {
                    return None;
                }
                let right = self.value(*right, names);
                let products: Vec<String> = match &right {
                    Value::List(items) => items.iter().filter_map(|v| v.plain()).collect(),
                    value => value.plain().into_iter().collect(),
                };
                if products.is_empty() {
                    return None;
                }
                let postgres = products.iter().any(|p| is_postgres(p));
                let mut c = test.walk();
                let operator = test.children_by_field_name("operators", &mut c).next()?;
                match operator.kind() {
                    "==" | "in" => Some(postgres),
                    "!=" | "not in" => Some(!postgres),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// A loop over a list the file spells out is followed item by item; the
    /// body of any other is followed once, with what it goes over not known.
    fn repeat(&mut self, statement: Node<'t>, names: &mut Names<'t>, way: Way, run: &mut Run) {
        let (Some(target), Some(over), Some(body)) = (
            statement.child_by_field_name("left"),
            statement.child_by_field_name("right"),
            statement.child_by_field_name("body"),
        ) else {
            return;
        };
        match self.value(over, names) {
            Value::List(items) => {
                for item in items.iter() {
                    self.bind(target, item.clone(), names);
                    self.block(body, names, way, run);
                }
            }
            other => {
                self.bind(target, other, names);
                if target.kind() == "identifier" {
                    names.set(text(target, self.src), Value::Node(target));
                }
                self.block(body, names, way.maybe(), run);
            }
        }
    }

    /// `with op.batch_alter_table("orders") as batch_op:`
    fn with(&mut self, statement: Node<'t>, names: &mut Names<'t>, way: Way, run: &mut Run) {
        let mut stack: Vec<Node> = Vec::new();
        let mut c = statement.walk();
        stack.extend(statement.named_children(&mut c).filter(|n| n.kind() == "with_clause"));
        while let Some(n) = stack.pop() {
            if n.kind() != "as_pattern" {
                let mut c = n.walk();
                stack.extend(
                    n.named_children(&mut c)
                        .filter(|k| matches!(k.kind(), "with_item" | "as_pattern")),
                );
                continue;
            }
            let alias = n.child_by_field_name("alias").and_then(|a| a.named_child(0));
            let (Some(call), Some(alias)) = (n.named_child(0), alias.filter(|a| a.kind() == "identifier")) else {
                continue;
            };
            let is_batch = self
                .callee(call)
                .is_some_and(|full| full.starts_with("alembic.") && last(&full) == "batch_alter_table");
            if !is_batch {
                names.set(text(alias, self.src), Value::Node(call));
                continue;
            }
            let args = self.args(call);
            let table = args.get(0, "table_name").and_then(|t| self.value(t, names).word());
            let (table, whole) = table.unwrap_or_default();
            let table = self.with_schema(&table, args.keyword("schema"), names);
            let batch = Value::Batch(std::rc::Rc::new((table, whole)));
            names.set(text(alias, self.src), batch);
        }
        if let Some(body) = statement.child_by_field_name("body") {
            self.block(body, names, way, run);
        }
    }

    /// Follows an expression: a call of `op`, of the batch of a table, of a
    /// function of this file, or one that runs SQL.
    fn expression(&mut self, node: Node<'t>, names: &mut Names<'t>, way: Way, run: &mut Run) {
        let mut node = node;
        // `conn.execute(...).fetchall()`, `op.get_bind().execute(...)`
        for _ in 0..64 {
            if node.kind() == "await" || node.kind() == "parenthesized_expression" {
                match node.named_child(0) {
                    Some(inner) => node = inner,
                    None => return,
                }
                continue;
            }
            if node.kind() == "conditional_expression" {
                let mut c = node.walk();
                let parts: Vec<Node> = node.named_children(&mut c).collect();
                for part in [parts.first(), parts.get(2)].into_iter().flatten() {
                    if part.kind() == "call" {
                        self.call(*part, names, way.maybe(), run);
                    }
                }
                return;
            }
            if node.kind() != "call" || self.call(node, names, way, run) {
                return;
            }
            let object = node
                .child_by_field_name("function")
                .and_then(|f| f.child_by_field_name("object"));
            match object {
                Some(object) => node = object,
                None => return,
            }
        }
    }

    /// True when the call was one that says something, or calls a function.
    fn call(&mut self, call: Node<'t>, names: &mut Names<'t>, way: Way, run: &mut Run) -> bool {
        let Some(callee) = call.child_by_field_name("function") else {
            return true;
        };
        let method = match callee.kind() {
            "attribute" => callee.child_by_field_name("attribute").map(|a| text(a, self.src)),
            _ => None,
        };
        if let Some(full) = self.full_name(callee) {
            if let Some(operation) = full.strip_prefix("alembic.op.") {
                let operation = operation.to_string();
                if operation.contains('.') {
                    return false;
                }
                return self.operation(call, &operation, None, names, way);
            }
        }
        let object = callee.child_by_field_name("object");
        let batch = object
            .filter(|o| o.kind() == "identifier")
            .and_then(|o| match names.get(text(o, self.src)) {
                Some(Value::Batch(batch)) => Some(batch.clone()),
                _ => None,
            });
        if let (Some(batch), Some(method)) = (batch, method) {
            return self.operation(call, method, Some(&batch), names, way);
        }
        match (method, object) {
            (Some("execute" | "exec_driver_sql"), _) => {
                self.execute(call, names, way, false);
                return true;
            }
            (Some(method @ ("create" | "drop")), Some(object)) => {
                return self.enumeration(call, object, method == "create", names, way);
            }
            _ => {}
        }
        if callee.kind() != "identifier" {
            return false;
        }
        let name = text(callee, self.src);
        let function = match names.get(name) {
            Some(Value::Node(n)) if n.kind() == "function_definition" => Some(*n),
            Some(_) => None,
            None => self.functions.get(name).copied(),
        };
        match function {
            Some(function) => self.call_function(function, call, names, way, run),
            None => self.hand_over(call, names, way, run),
        }
        true
    }

    /// Follows a function of this file with what it is called with.
    fn call_function(&mut self, function: Node<'t>, call: Node<'t>, names: &Names<'t>, way: Way, run: &mut Run) {
        if way.depth >= MAX_CALLS {
            return;
        }
        let (given, _) = self.positional(call, names);
        let args = self.args(call);
        let mut inside = Names::default();
        if let Some(parameters) = function.child_by_field_name("parameters") {
            let mut c = parameters.walk();
            let mut given = given.into_iter();
            for p in parameters.named_children(&mut c) {
                let (name, default) = match p.kind() {
                    "identifier" => (Some(p), None),
                    "typed_parameter" => (p.named_child(0), None),
                    "default_parameter" | "typed_default_parameter" => {
                        (p.child_by_field_name("name"), p.child_by_field_name("value"))
                    }
                    _ => (None, None),
                };
                let Some(name) = name.filter(|n| n.kind() == "identifier") else {
                    continue;
                };
                let written = text(name, self.src);
                let value = given
                    .next()
                    .or_else(|| args.keyword(written).map(|n| self.value(n, names)))
                    .or_else(|| default.map(|n| self.value(n, &Names::default())));
                inside.set(written, value.unwrap_or(Value::Node(name)));
            }
        }
        let way = Way {
            depth: way.depth + 1,
            ..way
        };
        self.function(function, inside, way, run);
    }

    /// `run_for_dialect(pg=_pg_upgrade, oracle=_oracle_upgrade)`: functions of
    /// this file handed to one that cannot be seen. When they are handed over by
    /// the name of a database product, the one for PostgreSQL is followed.
    fn hand_over(&mut self, call: Node<'t>, names: &mut Names<'t>, way: Way, run: &mut Run) {
        if way.depth >= MAX_CALLS {
            return;
        }
        let args = self.args(call);
        let function = |n: &Node<'t>| -> Option<Node<'t>> {
            let name = (n.kind() == "identifier").then(|| text(*n, self.src))?;
            self.functions.get(name).copied()
        };
        let by_product: Vec<(&str, Node)> = args
            .keyword
            .iter()
            .filter(|(k, _)| is_product(k))
            .filter_map(|(k, v)| Some((*k, function(v)?)))
            .collect();
        let followed: Vec<Node> = match by_product.iter().find(|(k, _)| is_postgres(k)).or(by_product.first()) {
            Some((_, one)) => vec![*one],
            None => args.values().filter_map(|n| function(&n)).collect(),
        };
        let way = Way {
            depth: way.depth + 1,
            certain: false,
        };
        for function in followed {
            self.function(function, Names::default(), way, run);
        }
        // `_run(op, "ALTER TABLE ...")`: SQL handed to a helper of the project.
        let (given, _) = self.positional(call, names);
        for value in given {
            if let Value::Text(pieces, at) = value {
                self.sites.add_sql(&pieces, at, false);
            }
        }
    }

    /// `op.execute(...)`, `connection.execute(sa.text(...))`.
    fn execute(&mut self, call: Node<'t>, names: &Names<'t>, way: Way, by_op: bool) {
        let args = self.args(call);
        let Some(written) = args.get(0, "sqltext") else { return };
        match self.value(written, names) {
            Value::Text(pieces, at) => {
                self.sites.add_sql(&pieces, at, way.certain);
            }
            // A file that is read, or a name nothing is known of. Statements
            // built from objects (`table.update()`) change rows, not tables.
            Value::Node(n) if by_op => {
                let source = text(n, self.src);
                let is_text = n.kind() == "identifier" || source.contains("read(") || source.contains("read_text(");
                if is_text {
                    let op = unread("", "SQL this file does not spell out");
                    self.sites.add(lines(call), SchemaSource::Migration, false, op);
                }
            }
            _ => {}
        }
    }

    /// `sa.Enum("a", "b", name="status").create(op.get_bind())`
    fn enumeration(&mut self, call: Node<'t>, object: Node<'t>, create: bool, names: &Names<'t>, way: Way) -> bool {
        let Some(maker) = self.value(object, names).node() else {
            return false;
        };
        if !matches!(self.alchemy_callee(maker).as_deref(), Some("Enum" | "ENUM")) {
            return false;
        }
        let args = self.args(maker);
        let name = args.keyword("name").and_then(|n| self.value(n, names).plain());
        let Some(name) = name else { return true };
        let (values, complete) = self.positional(maker, names);
        let written: Vec<String> = values.iter().filter_map(|v| v.plain()).collect();
        let whole = complete && written.len() == values.len();
        let name = self.with_schema(&name, args.keyword("schema"), names);
        let op = match create {
            true => SchemaOp::CreateEnum { name, values: written },
            false => SchemaOp::DropEnum { name },
        };
        self.sites.add(
            lines(call),
            SchemaSource::Migration,
            way.certain && (whole || !create),
            op,
        );
        true
    }

    /// One operation of `op`, or of the batch of a table, which then has no
    /// table among its arguments.
    fn operation(
        &mut self,
        call: Node<'t>,
        operation: &str,
        batch: Option<&(String, bool)>,
        names: &Names<'t>,
        way: Way,
    ) -> bool {
        match operation {
            "execute" => {
                self.execute(call, names, way, true);
                return true;
            }
            // Rows, settings and names: nothing about the schema.
            "bulk_insert" | "f" | "inline_literal" | "get_context" | "batch_alter_table" | "run_async"
            | "implementation_for" => return true,
            "get_bind" => return false,
            _ => {}
        }
        let args = self.args(call);
        let (positional, complete) = self.positional(call, names);
        let given = |at: usize, keyword: &str| -> Option<Value<'t>> {
            let written = args.keyword(keyword).map(|n| self.value(n, names));
            written.or_else(|| positional.get(at).cloned())
        };
        let word = |at: usize, keyword: &str| given(at, keyword).and_then(|v| v.word());
        let list = |at: usize, keyword: &str| -> Option<(Vec<String>, bool)> {
            let value = given(at, keyword)?;
            let none = HashMap::new();
            let Value::List(items) = &value else { return None };
            let columns: Vec<String> = items.iter().map(|v| self.key_column(v, &none)).collect();
            let whole = items.iter().all(|v| v.word().is_none_or(|(_, whole)| whole));
            Some((columns, whole))
        };
        // Where the arguments behind the table start, and where the table stands.
        let after_table = usize::from(batch.is_none());
        let table_at = match operation {
            "create_index"
            | "create_foreign_key"
            | "create_unique_constraint"
            | "create_primary_key"
            | "create_check_constraint"
            | "create_exclude_constraint"
            | "drop_constraint"
            | "drop_index" => 1,
            _ => 0,
        };
        let keyword = match operation {
            "create_foreign_key" => "source_table",
            "rename_table" => "old_table_name",
            _ => "table_name",
        };
        let table = match batch {
            Some(batch) => Some(batch.clone()).filter(|(name, _)| !name.is_empty()),
            None => word(table_at, keyword).map(|(name, whole)| {
                let schema = args.keyword("schema").or_else(|| args.keyword("source_schema"));
                (self.with_schema(&name, schema, names), whole)
            }),
        };
        let mut found: Vec<(SchemaOp, bool)> = Vec::new();
        let Some((table, whole)) = table.or_else(|| (operation == "drop_index").then(|| (String::new(), true))) else {
            let op = unread("", format!("op.{operation} on a table this file does not name"));
            self.sites.add(lines(call), SchemaSource::Migration, false, op);
            return true;
        };
        let sure = way.certain && whole;
        let not_read = || (unread(&table, format!("op.{operation}")), false);
        let t = || table.clone();
        // The name of a constraint comes first, with or without a batch.
        let name = || word(0, "constraint_name").or_else(|| word(0, "index_name"));
        match operation {
            "create_table" => {
                let parts = self.table_parts(positional.get(1..).unwrap_or(&[]), complete, names);
                let whole = parts.complete;
                let (columns, keys) = parts.settle();
                let if_missing = args
                    .keyword("if_not_exists")
                    .is_some_and(|n| super::is_true(n, self.src));
                let comment = args.keyword("comment").and_then(|n| self.value(n, names).plain());
                let made = TableDef {
                    name: t(),
                    columns,
                    keys,
                    if_missing,
                    comment: comment.unwrap_or_default(),
                    ..TableDef::default()
                };
                found.push((SchemaOp::CreateTable(made), sure && whole));
            }
            "drop_table" => found.push((SchemaOp::DropTable { table: t() }, sure)),
            "rename_table" => match word(1, "new_table_name") {
                Some((to, known)) => {
                    let to = self.with_schema(&to, args.keyword("schema"), names);
                    found.push((SchemaOp::RenameTable { table: t(), to }, sure && known));
                }
                None => found.push(not_read()),
            },
            "add_column" => {
                let column = given(after_table, "column").and_then(|v| v.node());
                match column.filter(|c| self.alchemy_callee(*c).as_deref() == Some("Column")) {
                    Some(column) => {
                        let read = self.column(column, names, None);
                        if read.column.name.is_empty() {
                            found.push(not_read());
                        } else {
                            let primary = read.primary.then(|| vec![read.column.name.clone()]);
                            let added = SchemaOp::AddColumn {
                                table: t(),
                                column: read.column,
                            };
                            found.push((added, sure));
                            let primary = primary.map(|columns| key(KeyKind::Primary, "", columns));
                            for key in primary.into_iter().chain(read.keys) {
                                found.push((SchemaOp::AddKey { table: t(), key }, sure));
                            }
                        }
                    }
                    None => found.push(not_read()),
                }
            }
            "drop_column" => match word(after_table, "column_name") {
                Some((column, known)) => found.push((SchemaOp::DropColumn { table: t(), column }, sure && known)),
                None => found.push(not_read()),
            },
            "alter_column" => match word(after_table, "column_name") {
                Some((column, known)) => {
                    self.alter_column(call, &table, &column, names, &mut found);
                    for (_, certain) in &mut found {
                        *certain &= sure && known;
                    }
                }
                None => found.push(not_read()),
            },
            "create_index"
            | "create_unique_constraint"
            | "create_primary_key"
            | "create_check_constraint"
            | "create_foreign_key" => {
                let keyword = match operation {
                    "create_foreign_key" => "local_cols",
                    _ => "columns",
                };
                // `op` has the table in front of the columns, and a foreign key
                // the table it points at too.
                let at = 1 + after_table + usize::from(operation == "create_foreign_key");
                let (name, named) = name().unwrap_or_default();
                let named = named || name.is_empty();
                if operation == "create_check_constraint" {
                    let mut k = key(KeyKind::Check, &name, Vec::new());
                    k.condition = match given(at, "condition") {
                        Some(value) => value
                            .word()
                            .map_or_else(|| value.node().map(|n| self.source(n)).unwrap_or_default(), |w| w.0),
                        None => String::new(),
                    };
                    found.push((SchemaOp::AddKey { table: t(), key: k }, sure && named));
                    self.add_all(call, found);
                    return true;
                }
                let Some((columns, known)) = list(at, keyword) else {
                    found.push(not_read());
                    self.add_all(call, found);
                    return true;
                };
                let unique = given(usize::MAX, "unique").and_then(|v| v.node());
                let unique = unique.is_some_and(|n| super::is_true(n, self.src));
                let kind = match operation {
                    "create_primary_key" => KeyKind::Primary,
                    "create_unique_constraint" => KeyKind::Unique,
                    _ if unique => KeyKind::Unique,
                    _ => KeyKind::Index,
                };
                let mut k = key(kind, &name, columns);
                k.condition = self.partial(&args.keyword, names);
                if operation == "create_index" {
                    self.index_details(&mut k, &args.keyword, names, &HashMap::new());
                }
                let mut sure = sure && named && known;
                if operation == "create_foreign_key" {
                    let to = word(1 + after_table, "referent_table");
                    let Some((to, to_known)) = to else {
                        found.push(not_read());
                        self.add_all(call, found);
                        return true;
                    };
                    let rule = args.keyword("ondelete").and_then(|n| self.value(n, names).plain());
                    let (target, target_known) = list(at + 1, "remote_cols").unwrap_or_default();
                    sure &= to_known && target_known;
                    let to = Reference {
                        table: self.with_schema(&to, args.keyword("referent_schema"), names),
                        columns: target,
                        on_delete: rule.map(|r| on_delete(&r)).unwrap_or_default(),
                        by_type: false,
                    };
                    k = foreign(k.columns, to);
                    k.name = name;
                }
                found.push((SchemaOp::AddKey { table: t(), key: k }, sure));
            }
            "drop_index" | "drop_constraint" => match name() {
                Some((name, known)) => {
                    let table = without_unknown_schema(&table);
                    found.push((SchemaOp::DropKey { table, name }, sure && known));
                }
                None => found.push(not_read()),
            },
            "create_table_comment" | "drop_table_comment" => {
                let text = word(after_table, "comment").map(|w| w.0);
                let comment = SchemaOp::Comment {
                    table: t(),
                    column: String::new(),
                    text: text.filter(|_| operation.starts_with("create")).unwrap_or_default(),
                };
                found.push((comment, sure));
            }
            _ => found.push(not_read()),
        }
        self.add_all(call, found);
        true
    }

    fn add_all(&mut self, call: Node<'t>, found: Vec<(SchemaOp, bool)>) {
        for (op, certain) in found {
            self.sites.add(lines(call), SchemaSource::Migration, certain, op);
        }
    }

    fn alter_column(
        &self,
        call: Node<'t>,
        table: &str,
        column: &str,
        names: &Names<'t>,
        found: &mut Vec<(SchemaOp, bool)>,
    ) {
        let args = self.args(call);
        let data_type = args.keyword("type_").map(|n| match self.value(n, names).node() {
            Some(n) => self.type_text(n),
            None => self.source(n),
        });
        let nullable = args.keyword("nullable");
        let said = nullable.map(|n| text(n, self.src));
        // `server_default=False` is how Alembic writes "not said".
        let default = args
            .keyword("server_default")
            .filter(|n| text(*n, self.src) != "False")
            .map(|n| self.server_default(n, names).unwrap_or_default());
        let known = said.is_none_or(|s| matches!(s, "True" | "False"));
        if data_type.is_some() || nullable.is_some() || default.is_some() {
            let changed = SchemaOp::ChangeColumn {
                table: table.to_string(),
                column: column.to_string(),
                data_type,
                nullable: said.filter(|_| known).map(|s| s == "True"),
                default,
            };
            found.push((changed, known));
        }
        if let Some(comment) = args.keyword("comment").filter(|n| text(*n, self.src) != "False") {
            let comment = SchemaOp::Comment {
                table: table.to_string(),
                column: column.to_string(),
                text: self.value(comment, names).plain().unwrap_or_default(),
            };
            found.push((comment, true));
        }
        let renamed = args.keyword("new_column_name").map(|n| self.value(n, names).word());
        match renamed {
            Some(Some((to, whole))) => {
                let renamed = SchemaOp::RenameColumn {
                    table: table.to_string(),
                    column: column.to_string(),
                    to,
                };
                found.push((renamed, whole));
            }
            Some(None) => found.push((unread(table, "op.alter_column gives a column an unknown name"), false)),
            None => {}
        }
    }
}

/// True when a block leaves the function at its end.
fn ends(block: Node) -> bool {
    let last = block.named_child_count().checked_sub(1);
    let last = last.and_then(|i| block.named_child(i as u32));
    last.is_some_and(|s| s.kind() == "return_statement")
}

fn is_postgres(product: &str) -> bool {
    let product = product.to_ascii_lowercase();
    product == "pg" || product.starts_with("postgres")
}

fn is_product(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    is_postgres(&name) || ["mysql", "mariadb", "sqlite", "oracle", "mssql", "cockroachdb"].contains(&name.as_str())
}
