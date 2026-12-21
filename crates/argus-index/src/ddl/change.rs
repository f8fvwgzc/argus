//! Statements that change what is there: `ALTER`, `DROP`, `RENAME`, indexes,
//! enums and comments.

use super::cursor::{can_be_name, split, written, Cursor, Name};
use super::lex::{Kind, Lexer, Place, Token};
use super::table::{
    column, entry, key_columns, lines, ops_at, starts_key, table_key, unread, Style, AT_RUN_TIME, NO_NAME,
};
use super::{Reader, Statement};
use argus_core::schema::{Key, KeyKind, SchemaOp};

/// Actions of `ALTER TABLE` that change nothing the model holds.
const QUIET_ACTIONS: &[&str] = &[
    "ALGORITHM",
    "ANALYZE",
    "ATTACH",
    "AUTO_INCREMENT",
    "CHECK",
    "CLUSTER",
    "COALESCE",
    "CONVERT",
    "DEFAULT",
    "DETACH",
    "DISABLE",
    "ENABLE",
    "ENGINE",
    "EXCHANGE",
    "FORCE",
    "INHERIT",
    "LOCK",
    "MOVE",
    "NO",
    "NOCHECK",
    "OPTIMIZE",
    "ORDER",
    "OWNER",
    "PARTITION",
    "REBUILD",
    "REORGANIZE",
    "REPAIR",
    "REPLICA",
    "RESET",
    "ROW_FORMAT",
    "SET",
    "SWITCH",
    "TRUNCATE",
    "VALIDATE",
    "WITH",
];

/// Types only Oracle has: there `MODIFY` leaves what it does not name.
const ORACLE_TYPES: &[&str] = &["varchar2", "nvarchar2", "number", "clob", "nclob", "raw"];

/// What one action of an `ALTER TABLE` is.
enum Action {
    Does(Vec<SchemaOp>),
    /// The same, but a name in it is not fully known.
    Maybe(Vec<SchemaOp>),
    /// Not an action of SQL.
    Strange,
}

fn does(op: SchemaOp) -> Action {
    Action::Does(vec![op])
}

/// The last action, for SQL Server, where `ADD a int, b int` adds two columns.
#[derive(Clone, Copy, PartialEq)]
enum Before {
    Add,
    DropColumn,
    DropKey,
    Other,
}

impl Reader {
    /// `ALTER ...`, behind the first word.
    pub(super) fn alter(&mut self, mut c: Cursor, certain: bool, ended: bool) {
        c.eat_any(&["FOREIGN", "IGNORE", "ONLINE"]);
        if c.eat("TABLE") {
            self.alter_table(c, certain, ended);
        } else if c.eat("TYPE") {
            self.alter_type(c, certain);
        } else if c.eat("INDEX") {
            c.eat("IF EXISTS");
            let Some(name) = c.short_name() else { return };
            if c.eat("RENAME TO") {
                let to = c.short_name().map(|n| n.text).unwrap_or_default();
                let why = format!("renames the index {} to {to}", name.text);
                self.add(unread("", why), lines(c.sql, c.toks), certain);
            }
        }
    }

    fn alter_table(&mut self, mut c: Cursor, certain: bool, ended: bool) {
        let style = Style::of(&c);
        c.eat("IF EXISTS");
        c.eat("ONLY");
        let Some(name) = c.name().filter(can_be_name) else {
            return;
        };
        c.eat_sign("*");
        if self.is_no_table(&name.text) || c.done() {
            return;
        }
        let trusted = self.trusted;
        let mut found: Vec<Statement> = Vec::new();
        let mut before = Before::Other;
        for (i, part) in split(c.rest()).into_iter().enumerate() {
            let mut lines = lines(c.sql, part);
            if i == 0 {
                lines.0 = c.toks[0].line;
            }
            let mut item = c.over(part);
            let (ops, sure) = match action(&mut item, &name.text, &mut before, trusted, style) {
                Action::Does(ops) => (ops, true),
                Action::Maybe(ops) => (ops, false),
                Action::Strange if has_hole(part) => (vec![unread(&name.text, AT_RUN_TIME)], true),
                Action::Strange if trusted || style == Style::Upper && ended => {
                    let word = part[0].text;
                    let why = format!("ALTER TABLE ... {word} is not known");
                    (vec![unread(&name.text, why)], true)
                }
                // "Alter table orders to add a note"
                Action::Strange => return,
            };
            found.extend(ops.into_iter().map(|op| Statement {
                op,
                lines,
                certain: certain && sure && name.certain,
            }));
        }
        if found.is_empty() {
            return;
        }
        if name.text.is_empty() {
            self.add(unread("", NO_NAME), lines(c.sql, c.toks), certain);
            return;
        }
        for statement in &found {
            if let SchemaOp::AddColumn { column, .. } = &statement.op {
                self.note_type(&column.data_type);
            }
        }
        self.not_sqlite |= c.toks.iter().any(|t| t.is_sign("::"));
        self.out.extend(found);
    }

    /// `ALTER TYPE ...`, behind the second word.
    fn alter_type(&mut self, mut c: Cursor, certain: bool) {
        let all = lines(c.sql, c.toks);
        let Some(name) = c.name().filter(|n| can_be_name(n) && !n.text.is_empty()) else {
            return;
        };
        let certain = certain && name.certain;
        let name = name.text;
        if c.eat("ADD VALUE") {
            c.eat("IF NOT EXISTS");
            let Some(value) = c.text() else { return };
            if let Some(values) = self.enums.get_mut(&name.to_lowercase()) {
                values.push(value.clone());
            }
            self.add(SchemaOp::AddEnumValue { name, value }, all, certain);
        } else if c.eat("RENAME VALUE") {
            let from = c.text().unwrap_or_default();
            c.eat("TO");
            let to = c.text().unwrap_or_default();
            let why = format!("renames the value {from} of the enum {name} to {to}");
            self.add(unread("", why), all, certain);
        } else if c.eat("RENAME TO") {
            let Some(to) = c.name().filter(|n| !n.text.is_empty()) else {
                return;
            };
            let to = in_schema_of(&name, &to.text);
            self.rename_type(&name, &to, all, certain);
        }
    }

    /// The model has no rename of an enum: one whose values are known here is
    /// made anew, of any other only the old name is gone for certain.
    fn rename_type(&mut self, name: &str, to: &str, all: (i64, i64), certain: bool) {
        self.add(SchemaOp::DropEnum { name: name.to_string() }, all, certain);
        self.renamed_types
            .push((self.out.len(), name.to_lowercase(), to.to_string()));
        if let Some(values) = self.enums.remove(&name.to_lowercase()) {
            self.enums.insert(to.to_lowercase(), values.clone());
            let name = to.to_string();
            self.add(SchemaOp::CreateEnum { name, values }, all, certain);
        } else {
            self.renamed_unread.insert(to.to_lowercase(), self.out.len());
            self.add(unread("", format!("the type {name} is now called {to}")), all, certain);
        }
    }

    /// `CREATE TYPE ... AS ENUM`, behind the second word. Other types are no
    /// part of the model.
    pub(super) fn create_type(&mut self, mut c: Cursor, certain: bool) {
        let all = lines(c.sql, c.toks);
        let Some(name) = c.name().filter(|n| can_be_name(n) && !n.text.is_empty()) else {
            return;
        };
        if !c.eat("AS ENUM") {
            self.other_types.insert(name.text.to_lowercase());
            return;
        }
        let closes = c.closes();
        let Some(inner) = c.paren() else { return };
        let values: Vec<String> = split(inner).iter().filter_map(|part| c.over(part).text()).collect();
        if values.len() < split(inner).len() || !closes {
            let why = format!("the values of the enum {} are made at run time", name.text);
            self.add(unread("", why), all, certain);
            return;
        }
        self.not_sqlite = true;
        self.enums.insert(name.text.to_lowercase(), values.clone());
        let certain = certain && name.certain;
        self.add(
            SchemaOp::CreateEnum {
                name: name.text,
                values,
            },
            all,
            certain,
        );
    }

    /// `CREATE INDEX ...`, behind the word `INDEX`.
    pub(super) fn create_index(&mut self, mut c: Cursor, certain: bool, unique: bool) {
        c.eat("CONCURRENTLY");
        c.eat("IF NOT EXISTS");
        let name = match c.is("ON") {
            true => None,
            false => c.short_name(),
        };
        // MySQL writes the method in front of the table, PostgreSQL behind it.
        let mut method = using(&mut c);
        if !c.eat("ON") {
            return;
        }
        c.eat("ONLY");
        let Some(table) = c.name().filter(can_be_name) else {
            return;
        };
        method = using(&mut c).or(method);
        if !c.closes() {
            return;
        }
        let Some(inner) = c.paren() else { return };
        let all = lines(c.sql, c.toks);
        if table.text.is_empty() {
            self.add(unread("", NO_NAME), all, certain);
            return;
        }
        if self.is_no_table(&table.text) {
            return;
        }
        let mut key = Key {
            kind: if unique { KeyKind::Unique } else { KeyKind::Index },
            name: name.map(|n| n.text).unwrap_or_default(),
            columns: key_columns(&c, inner),
            line: all.0,
            ops: key_ops(&c, inner),
            ..Key::default()
        };
        // A `WHERE` inside of a parenthesis is none of the index.
        while !c.done() && !c.is("WHERE") {
            if c.is("WITH") && c.peek(1).is_some_and(|t| t.is_sign("(")) {
                c.at += 1;
                let inner = c.paren().unwrap_or_default();
                key.options = index_options(&c, inner);
            } else if c.is("USING") && c.peek(1).is_some_and(|t| t.kind == Kind::Word) {
                // MySQL: `(a) USING BTREE`.
                method = using(&mut c).or(method);
            } else if c.paren().is_none() {
                c.at += 1;
            }
        }
        if c.eat("WHERE") {
            let condition = until_option(c.rest());
            key.condition = written(c.sql, condition);
            // SQL Server: `WHERE ... WITH (ONLINE = ON)`.
            let mut behind = c.over(&c.rest()[condition.len()..]);
            if behind.eat("WITH") && key.options.is_empty() {
                let inner = behind.paren().unwrap_or_default();
                key.options = index_options(&c, inner);
            }
        }
        key.method = method.unwrap_or_default();
        if key.columns.is_empty() {
            return;
        }
        let certain = certain && table.certain && inner.iter().all(|t| t.kind != Kind::Hole);
        self.add(SchemaOp::AddKey { table: table.text, key }, all, certain);
    }

    /// `DROP ...`, behind the first word.
    pub(super) fn drop(&mut self, mut c: Cursor, certain: bool, ended: bool) {
        let sentence = !self.trusted && !ended && Style::of(&c) == Style::Sentence;
        let all = lines(c.sql, c.toks);
        if c.eat("EXTENSION") {
            self.drop_extension(c, certain, sentence);
            return;
        }
        c.eat_any(&["FOREIGN", "TEMPORARY"]);
        let (table, index, kind) = (c.eat("TABLE"), c.eat("INDEX"), c.eat("TYPE"));
        if !(table || index || kind) {
            if c.eat("SCHEMA") {
                c.eat("IF EXISTS");
                let name = c.name().map(|n| n.text).unwrap_or_default();
                if c.rest().iter().any(|t| t.is("CASCADE")) && !sentence {
                    let why = format!("drops the schema {name} with all its tables");
                    self.add(unread("", why), all, certain);
                }
            }
            return;
        }
        c.eat("CONCURRENTLY");
        c.eat("IF EXISTS");
        let mut names: Vec<Name> = Vec::new();
        loop {
            let Some(name) = (if index { c.short_name() } else { c.name() }) else {
                return;
            };
            if !can_be_name(&name) {
                return;
            }
            names.push(name);
            if !c.eat_sign(",") {
                break;
            }
        }
        let mut on = String::new();
        if index && c.eat("ON") {
            let Some(name) = c.name() else { return };
            on = name.text;
        }
        c.eat_any(&["CASCADE", "CONSTRAINTS", "RESTRICT", "PURGE", "FORCE"]);
        // "Drop table orders from the list"
        if !self.trusted && !(c.done() || c.is_any(&["END", "ELSE", "WITH", "ALGORITHM", "LOCK"])) || sentence {
            return;
        }
        for name in names {
            if name.text.is_empty() {
                let what = if table {
                    NO_NAME
                } else {
                    "the name of an index or type is made at run time"
                };
                self.add(unread("", what), all, certain);
                continue;
            }
            let lower = name.text.to_lowercase();
            let certain = certain && name.certain;
            if index {
                let table = on.clone();
                self.add(SchemaOp::DropKey { table, name: name.text }, all, certain);
            } else if table {
                if !self.is_no_table(&name.text) {
                    self.add(SchemaOp::DropTable { table: name.text }, all, certain);
                }
                self.not_tables.remove(&lower);
            } else if !self.other_types.remove(&lower) {
                self.enums.remove(&lower);
                match self.renamed_unread.remove(&lower) {
                    // It went under its old name already.
                    Some(at) => {
                        self.taken_back.insert(at);
                    }
                    None => self.add(SchemaOp::DropEnum { name: name.text }, all, certain),
                }
            }
        }
    }

    /// `DROP EXTENSION [IF EXISTS] a, b [CASCADE]`, behind the word `EXTENSION`.
    fn drop_extension(&mut self, mut c: Cursor, certain: bool, sentence: bool) {
        let all = lines(c.sql, c.toks);
        c.eat("IF EXISTS");
        let mut names: Vec<Name> = Vec::new();
        loop {
            let Some(name) = c.short_name().filter(|n| can_be_name(n) && !n.text.is_empty()) else {
                return;
            };
            names.push(name);
            if !c.eat_sign(",") {
                break;
            }
        }
        c.eat_any(&["CASCADE", "RESTRICT"]);
        // "Drop extension packs from the list"
        if sentence || !self.trusted && !(c.done() || c.is_any(&["END", "ELSE"])) {
            return;
        }
        for name in names {
            let certain = certain && name.certain;
            self.add(SchemaOp::DropExtension { name: name.text }, all, certain);
        }
    }

    /// `RENAME TABLE a TO b, c TO d` of MySQL, `RENAME a TO b` of Oracle.
    pub(super) fn rename(&mut self, mut c: Cursor, certain: bool, ended: bool) {
        let style = Style::of(&c);
        if !c.eat("TABLE") && !self.trusted {
            return;
        }
        let mut found = Vec::new();
        for part in split(c.rest()) {
            let mut item = c.over(part);
            let Some(from) = item.name().filter(can_be_name) else {
                return;
            };
            if !item.eat("TO") {
                return;
            }
            let Some(to) = item.name().filter(can_be_name) else {
                return;
            };
            if !item.done() {
                return;
            }
            found.push((from, to));
        }
        if !self.trusted && !ended && style == Style::Sentence {
            return;
        }
        let all = lines(c.sql, c.toks);
        for (from, to) in found {
            self.rename_table(from, to, all, certain);
        }
    }

    fn rename_table(&mut self, from: Name, to: Name, all: (i64, i64), certain: bool) {
        if from.text.is_empty() || to.text.is_empty() {
            self.add(unread(&from.text, NO_NAME), all, certain);
            return;
        }
        let certain = certain && from.certain && to.certain;
        let op = SchemaOp::RenameTable {
            table: from.text,
            to: to.text,
        };
        self.add(op, all, certain);
    }

    /// `sp_rename 'table.column', 'new name', 'COLUMN'` of SQL Server.
    pub(super) fn sp_rename(&mut self, c: Cursor, certain: bool) {
        let all = lines(c.sql, c.toks);
        let mut arguments = Vec::new();
        for part in split(c.rest()) {
            // `@objname = N'...'`
            let from = part.iter().position(|t| t.is_sign("=")).map_or(0, |i| i + 1);
            arguments.extend(c.over(&part[from..]).text());
        }
        let (Some(old), Some(new)) = (arguments.first(), arguments.get(1)) else {
            return;
        };
        let what = arguments.get(2).map_or("OBJECT", |a| a.as_str()).to_ascii_uppercase();
        let tokens: Vec<Token> = Lexer::new(old, 0, Place::Block).collect();
        match what.as_str() {
            "COLUMN" => {
                let Some(dot) = tokens.iter().rposition(|t| t.is_sign(".")) else {
                    return;
                };
                let table = Cursor::new(old, &tokens[..dot]).name();
                let column = Cursor::new(old, &tokens[dot + 1..]).short_name();
                let (Some(table), Some(column)) = (table, column) else {
                    return;
                };
                let op = SchemaOp::RenameColumn {
                    table: table.text,
                    column: column.text,
                    to: new.clone(),
                };
                self.add(op, all, certain);
            }
            "OBJECT" => {
                let Some(from) = Cursor::new(old, &tokens).name() else {
                    return;
                };
                let to = Name {
                    text: in_schema_of(&from.text, new),
                    certain: true,
                    quoted: true,
                };
                self.rename_table(from, to, all, certain);
            }
            _ => self.add(
                unread("", format!("renames the {} {old} to {new}", what.to_lowercase())),
                all,
                certain,
            ),
        }
    }

    /// `COMMENT ON TABLE a IS '...'`, behind the first word.
    pub(super) fn comment(&mut self, mut c: Cursor, certain: bool) {
        let on_column = c.eat("ON COLUMN");
        if !on_column && !c.eat("ON TABLE") {
            return;
        }
        let all = lines(c.sql, c.toks);
        let from = c.at;
        let end = c.rest().iter().position(|t| t.is("IS")).unwrap_or(0);
        let name = &c.toks[from..from + end];
        let dot = name.iter().rposition(|t| t.is_sign("."));
        let (table, column) = match (on_column, dot) {
            (false, _) => (name, None),
            (true, Some(dot)) => (&name[..dot], Some(&name[dot + 1..])),
            (true, None) => return,
        };
        let Some(table) = c.over(table).name().filter(|n| can_be_name(n) && !n.text.is_empty()) else {
            return;
        };
        let column = match column.map(|toks| c.over(toks).short_name()) {
            None => String::new(),
            Some(Some(name)) if !name.text.is_empty() => name.text,
            Some(_) => return,
        };
        c.at = from + end + 1;
        let text = match c.is("NULL") {
            true => Some(String::new()),
            false => c.text(),
        };
        let Some(text) = text.filter(|_| !self.is_no_table(&table.text)) else {
            return;
        };
        let certain = certain && table.certain;
        let table = table.text;
        self.add(SchemaOp::Comment { table, column, text }, all, certain);
    }
}

/// An action with a part that is filled in: `ADD COLUMN ${name} text`, `${actions}`.
fn has_hole(part: &[Token]) -> bool {
    part.iter().any(|t| t.kind == Kind::Hole)
        && (part[0].kind == Kind::Hole || part[0].is_any(&["ADD", "DROP", "ALTER", "RENAME", "MODIFY", "CHANGE"]))
}

/// `USING btree`: the method in small letters, `None` when none stands here.
fn using(c: &mut Cursor) -> Option<String> {
    if !c.eat("USING") {
        return None;
    }
    let method = c.peek(0).filter(|t| matches!(t.kind, Kind::Word | Kind::Name));
    c.at += 1;
    method.map(|t| t.text.to_lowercase())
}

/// The operator class of each column of an index, "" for a column without one:
/// `(embedding vector_cosine_ops, lower(name) text_pattern_ops, id)`. Empty when
/// no column has one.
pub(super) fn key_ops(c: &Cursor, toks: &[Token]) -> Vec<String> {
    let one = |part: &[Token]| ops_at(c, part).map_or_else(String::new, |at| written(c.sql, &part[at]));
    let ops: Vec<String> = split(toks).into_iter().map(one).collect();
    match ops.iter().all(String::is_empty) {
        true => Vec::new(),
        false => ops,
    }
}

/// The settings of an index in one spelling: `name = value` with ", " between.
pub(super) fn index_options(c: &Cursor, toks: &[Token]) -> String {
    let one = |part: &[Token]| match part.iter().position(|t| t.is_sign("=")) {
        Some(at) => format!("{} = {}", written(c.sql, &part[..at]), written(c.sql, &part[at + 1..])),
        None => written(c.sql, part),
    };
    let parts: Vec<String> = split(toks).into_iter().map(one).collect();
    parts.join(", ")
}

/// The condition of an index ends at an option of SQL Server.
fn until_option<'t, 'a>(toks: &'t [Token<'a>]) -> &'t [Token<'a>] {
    let end = toks
        .windows(2)
        .position(|w| w[0].is("WITH") && w[1].is_sign("(") || w[0].is("ON") && w[1].kind == Kind::Name)
        .unwrap_or(toks.len());
    &toks[..end]
}

/// `RENAME TO b` leaves the table in its schema: `shop.a` becomes `shop.b`.
fn in_schema_of(old: &str, new: &str) -> String {
    match old.rsplit_once('.') {
        Some((schema, _)) if !new.contains('.') => format!("{schema}.{new}"),
        _ => new.to_string(),
    }
}

/// One action of an `ALTER TABLE`.
fn action(c: &mut Cursor, table: &str, before: &mut Before, trusted: bool, style: Style) -> Action {
    let last = std::mem::replace(before, Before::Other);
    // SQL Server: `WITH CHECK ADD CONSTRAINT`.
    if c.is("WITH") && c.peek(2).is_some_and(|t| t.is("ADD")) {
        c.at += 2;
    }
    if c.eat("ADD") {
        *before = Before::Add;
        return add(c, table, trusted, style);
    }
    if c.eat("DROP") {
        return drop(c, table, before);
    }
    if c.eat("RENAME") {
        return rename(c, table);
    }
    if c.eat("ALTER") {
        return alter_column(c, table);
    }
    if c.eat("MODIFY") {
        return modify(c, table);
    }
    if c.eat("CHANGE") {
        c.eat("COLUMN");
        c.eat("IF EXISTS");
        let Some(old) = c.short_name().filter(|n| !n.text.is_empty()) else {
            return Action::Strange;
        };
        return redefine(c, table, Some(old.text));
    }
    if c.eat("SET SCHEMA") {
        let Some(schema) = c.short_name().filter(|n| !n.text.is_empty()) else {
            return Action::Strange;
        };
        let short = table.rsplit('.').next().unwrap_or(table);
        return does(SchemaOp::RenameTable {
            table: table.to_string(),
            to: format!("{}.{short}", schema.text),
        });
    }
    if c.is("COMMENT") && c.peek(1).is_some_and(|t| t.is_sign("=") || t.kind == Kind::Text) {
        c.at += 1;
        c.eat_sign("=");
        let text = c.text().unwrap_or_default();
        return does(SchemaOp::Comment {
            table: table.to_string(),
            column: String::new(),
            text,
        });
    }
    // Behind `ADD a int` these words can name the next column.
    let quiet = c.is_any(QUIET_ACTIONS) && !(last == Before::Add && c.knows_type(1));
    if quiet {
        return Action::Does(Vec::new());
    }
    match last {
        Before::Add if c.peek(0).is_some_and(|t| t.kind != Kind::Sign) => {
            *before = Before::Add;
            add(c, table, trusted, style)
        }
        // `DROP CONSTRAINT a, COLUMN b, c`
        Before::DropColumn | Before::DropKey if c.is_any(&["COLUMN", "CONSTRAINT"]) => drop(c, table, before),
        Before::DropColumn => {
            *before = Before::DropColumn;
            drop_columns(c, table)
        }
        Before::DropKey if c.toks.len() == 1 => {
            *before = Before::DropKey;
            drop_key(c, table)
        }
        _ => Action::Strange,
    }
}

/// `ADD ...`, behind the word.
fn add(c: &mut Cursor, table: &str, trusted: bool, style: Style) -> Action {
    if c.is("PARTITION") && !c.knows_type(1) {
        return Action::Does(Vec::new());
    }
    // SQL Server: `ADD CONSTRAINT name DEFAULT 0 FOR column`.
    let mut named = *c;
    if named.eat("CONSTRAINT") {
        named.short_name();
    }
    if named.eat("DEFAULT") {
        let value = named.expression();
        if named.eat("FOR") {
            let Some(column) = named.short_name().filter(|n| !n.text.is_empty()) else {
                return Action::Strange;
            };
            return does(SchemaOp::ChangeColumn {
                table: table.to_string(),
                column: column.text,
                data_type: None,
                nullable: None,
                default: Some(value),
            });
        }
    }
    if starts_key(c) {
        let holes = c.rest().iter().any(|t| t.kind == Kind::Hole);
        let takes_index = c.rest().windows(2).any(|w| w[0].is("USING") && w[1].is("INDEX"));
        let Some(key) = table_key(c) else {
            return match takes_index {
                true => does(unread(table, "a key takes its columns from an index")),
                false => Action::Strange,
            };
        };
        let table = table.to_string();
        let ops = vec![SchemaOp::AddKey { table, key }];
        return if holes { Action::Maybe(ops) } else { Action::Does(ops) };
    }
    let said = c.eat("COLUMN") || c.eat("COLUMNS");
    c.eat("IF NOT EXISTS");
    // Oracle and MySQL: `ADD (a int, b int)`.
    if let Some(inner) = c.paren() {
        let mut ops = Vec::new();
        let mut sure = true;
        for part in split(inner) {
            match add_entry(&mut c.over(part), table, trusted, style, said) {
                Action::Does(more) => ops.extend(more),
                Action::Maybe(more) => {
                    sure = false;
                    ops.extend(more);
                }
                Action::Strange => return Action::Strange,
            }
        }
        return if sure { Action::Does(ops) } else { Action::Maybe(ops) };
    }
    add_entry(c, table, trusted, style, said)
}

/// One column or key that is added; `said` when the word `COLUMN` stands there.
fn add_entry(c: &mut Cursor, table: &str, trusted: bool, style: Style, said: bool) -> Action {
    let Some(found) = entry(c) else { return Action::Strange };
    let no_type = found.column.as_ref().is_some_and(|d| d.data_type.is_empty());
    // "alter table settings add a row": a sentence has no types and other words.
    let plain = found.is_sql && !found.strange || style == Style::Upper && (said || found.is_sql);
    if !trusted && !plain && !found.hole {
        return Action::Strange;
    }
    if found.hole && found.column.is_none() {
        return Action::Strange;
    }
    let mut ops = Vec::new();
    ops.extend(found.column.map(|column| SchemaOp::AddColumn {
        table: table.to_string(),
        column,
    }));
    ops.extend(found.keys.into_iter().map(|key| SchemaOp::AddKey {
        table: table.to_string(),
        key,
    }));
    // SQLite adds a column without a type; so does a title in a program.
    if no_type && !trusted {
        return Action::Maybe(ops);
    }
    Action::Does(ops)
}

fn drop_columns(c: &mut Cursor, table: &str) -> Action {
    c.eat("IF EXISTS");
    let names: Vec<Option<Name>> = match c.paren() {
        Some(inner) => split(inner).iter().map(|part| c.over(part).short_name()).collect(),
        None => vec![c.short_name()],
    };
    let mut ops = Vec::new();
    for name in names {
        let Some(name) = name.filter(|n| !n.text.is_empty() && can_be_name(n)) else {
            return Action::Strange;
        };
        ops.push(SchemaOp::DropColumn {
            table: table.to_string(),
            column: name.text,
        });
    }
    c.eat_any(&["CASCADE", "CONSTRAINTS", "RESTRICT"]);
    match c.done() || c.is_any(&["END", "ELSE"]) {
        true => Action::Does(ops),
        false => Action::Strange,
    }
}

/// `DROP ...`, behind the word.
fn drop(c: &mut Cursor, table: &str, before: &mut Before) -> Action {
    if c.eat("PRIMARY KEY") {
        return does(SchemaOp::DropKey {
            table: table.to_string(),
            // What MySQL calls it.
            name: "PRIMARY".to_string(),
        });
    }
    if c.is("PARTITION") && c.peek(1).is_some() {
        return Action::Does(Vec::new());
    }
    let of_key = c.eat("CONSTRAINT") || c.eat("FOREIGN KEY") || {
        // A column can be called `key`.
        c.peek(1).is_some_and(|t| !t.is_any(&["CASCADE", "RESTRICT"]))
            && (c.eat("INDEX") || c.eat("KEY") || c.eat("CHECK"))
    };
    if !of_key {
        *before = Before::DropColumn;
        c.eat("COLUMN");
        return drop_columns(c, table);
    }
    *before = Before::DropKey;
    drop_key(c, table)
}

fn drop_key(c: &mut Cursor, table: &str) -> Action {
    c.eat("IF EXISTS");
    match c.short_name() {
        Some(name) if !name.text.is_empty() => does(SchemaOp::DropKey {
            table: table.to_string(),
            name: name.text,
        }),
        Some(_) => does(unread(table, "drops a key whose name is made at run time")),
        None => Action::Strange,
    }
}

/// `RENAME ...`, behind the word.
fn rename(c: &mut Cursor, table: &str) -> Action {
    if c.eat("TO") || c.eat("AS") {
        let Some(to) = c.name().filter(|_| c.done()) else {
            return Action::Strange;
        };
        if to.text.is_empty() {
            return does(unread(table, NO_NAME));
        }
        let ops = vec![SchemaOp::RenameTable {
            table: table.to_string(),
            to: in_schema_of(table, &to.text),
        }];
        return if to.certain {
            Action::Does(ops)
        } else {
            Action::Maybe(ops)
        };
    }
    let is_key = c.peek(1).is_some_and(|t| !t.is("TO")) && (c.eat("CONSTRAINT") || c.eat("INDEX") || c.eat("KEY"));
    if !is_key && c.peek(1).is_some_and(|t| !t.is("TO")) {
        c.eat("COLUMN");
    }
    let from = c.short_name();
    let to = c.eat("TO").then(|| c.short_name()).flatten().filter(|_| c.done());
    match (from, to) {
        (Some(from), Some(to)) if is_key => {
            does(unread(table, format!("renames the key {} to {}", from.text, to.text)))
        }
        (Some(from), Some(to)) if !from.text.is_empty() && !to.text.is_empty() => does(SchemaOp::RenameColumn {
            table: table.to_string(),
            column: from.text,
            to: to.text,
        }),
        _ => Action::Strange,
    }
}

/// `ALTER [COLUMN] name ...`, behind the word `ALTER`.
fn alter_column(c: &mut Cursor, table: &str) -> Action {
    if c.is_any(&["INDEX", "CONSTRAINT", "CHECK"]) && !c.peek(1).is_some_and(|t| t.is_any(&["SET", "DROP", "TYPE"])) {
        return Action::Does(Vec::new());
    }
    c.eat("COLUMN");
    let Some(name) = c.short_name().filter(|n| !n.text.is_empty() && can_be_name(n)) else {
        return Action::Strange;
    };
    let (mut data_type, mut nullable, mut default) = (None, None, None);
    if c.eat("SET NOT NULL") {
        nullable = Some(false);
    } else if c.eat("DROP NOT NULL") {
        nullable = Some(true);
    } else if c.eat("SET DEFAULT") {
        let text = c.expression();
        default = Some(if text.eq_ignore_ascii_case("null") {
            String::new()
        } else {
            text
        });
    } else if c.eat("DROP DEFAULT") || c.eat("DROP IDENTITY") || c.eat("DROP EXPRESSION") {
        default = Some(String::new());
    } else if c.eat("ADD GENERATED") {
        // The model has no word for it here; what stands in the statement says it.
        let always = c.is("ALWAYS");
        let said = if always { "ALWAYS" } else { "BY DEFAULT" };
        default = Some(format!("GENERATED {said} AS IDENTITY"));
    } else if c.eat("SET DATA TYPE") || c.eat("TYPE") {
        data_type = Some(c.data_type().text).filter(|t| !t.is_empty());
        if data_type.is_none() {
            return Action::Strange;
        }
    } else if c.is_any(&["SET", "RESET", "RESTART", "ADD", "DROP"]) {
        // `SET STATISTICS 100`, `SET STORAGE external`
        return Action::Does(Vec::new());
    } else {
        // SQL Server: the type, and null when nothing else is said.
        let found = c.data_type();
        if found.text.is_empty() {
            return Action::Strange;
        }
        data_type = Some(found.text);
        if c.eat("COLLATE") {
            c.name();
        }
        nullable = Some(!c.eat("NOT NULL"));
        c.eat("NULL");
        if !(c.done() || c.is_any(&["WITH", "END", "ELSE"])) {
            return Action::Strange;
        }
    }
    does(SchemaOp::ChangeColumn {
        table: table.to_string(),
        column: name.text,
        data_type,
        nullable,
        default,
    })
}

/// `MODIFY ...`, behind the word.
fn modify(c: &mut Cursor, table: &str) -> Action {
    if c.eat("COLUMN") {
        c.eat("IF EXISTS");
        return redefine(c, table, None);
    }
    // Oracle: several in a parenthesis, and only what is named changes.
    let (parts, oracle) = match c.paren() {
        Some(inner) => (split(inner), true),
        None => (vec![c.rest()], false),
    };
    let mut ops = Vec::new();
    for part in parts {
        let mut item = c.over(part);
        let mut look = item;
        look.short_name();
        let data_type = look.data_type();
        let base = data_type.text.split('(').next().unwrap_or("").to_ascii_lowercase();
        if !oracle && !data_type.text.is_empty() && !ORACLE_TYPES.contains(&base.as_str()) {
            return redefine(&mut item, table, None);
        }
        let Some(def) = column(&mut item).and_then(|e| e.column) else {
            return Action::Strange;
        };
        let says = |words: &[&str]| part.iter().any(|t| t.is_any(words));
        ops.push(SchemaOp::ChangeColumn {
            table: table.to_string(),
            column: def.name,
            data_type: Some(def.data_type).filter(|t| !t.is_empty()),
            nullable: def.nullable.filter(|_| says(&["NULL"])),
            default: says(&["DEFAULT"]).then(|| def.default.unwrap_or_default()),
        });
    }
    Action::Does(ops)
}

/// MySQL writes the whole column again: what is not named is gone.
fn redefine(c: &mut Cursor, table: &str, old: Option<String>) -> Action {
    let Some(found) = column(c) else { return Action::Strange };
    let Some(def) = found.column.filter(|d| !d.data_type.is_empty()) else {
        return Action::Strange;
    };
    let mut ops = Vec::new();
    if let Some(old) = old.filter(|old| *old != def.name) {
        ops.push(SchemaOp::RenameColumn {
            table: table.to_string(),
            column: old,
            to: def.name.clone(),
        });
    }
    ops.push(SchemaOp::ChangeColumn {
        table: table.to_string(),
        column: def.name.clone(),
        data_type: Some(def.data_type),
        nullable: def.nullable,
        default: Some(match def.generated && def.default.is_none() {
            true => "AUTO_INCREMENT".to_string(),
            false => def.default.unwrap_or_default(),
        }),
    });
    if !def.comment.is_empty() {
        ops.push(SchemaOp::Comment {
            table: table.to_string(),
            column: def.name,
            text: def.comment,
        });
    }
    ops.extend(found.keys.into_iter().map(|key| SchemaOp::AddKey {
        table: table.to_string(),
        key,
    }));
    Action::Does(ops)
}
