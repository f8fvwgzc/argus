//! What is known about the databases of a repository, as text for a person or a
//! model.
//!
//! [`known`] reads it from the graph once. Everything after that is a pure
//! function over [`Known`]: the same knowledge gives the same bytes.
//!
//! The text never says more than was read. What may be different stands with
//! "not certain: ...", a database with places that could not be read is given
//! "as far as it could be read" with those places, and a table nobody describes
//! is said to be one that only the code names.

use crate::names::display_name;
use crate::ontology::Certainty;
use crate::pipeline::is_of_another_version;
use anyhow::Result;
use argus_core::schema::{
    compared, is_graph_name, is_graph_relation, last_part, relation_end_of, ColumnDef, Database, EnumDef, Extension,
    Key, KeyKind, NoTable, Place, Schema, SchemaSource, Table, WhyNoTable,
};
use argus_core::{kind, table_id_in, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write;

/// Places that could not be read, before only their number is given.
const UNREAD_SHOWN: usize = 5;
/// Functions that read or write a table, or changes of it, before only their
/// number is given.
const ROWS_SHOWN: usize = 20;
/// Characters of a text that a file has at will: a comment, a default, a check.
const TEXT_SHOWN: usize = 200;
const NAMES_OFFERED: usize = 3;

/// The databases the files describe, and the code that uses their tables.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    #[serde(flatten)]
    pub schema: Schema,
    pub uses: Vec<Use>,
    /// Foreign keys that lead into another database, as the ids of both tables.
    /// Two tables of one name in databases that have nothing to do with each
    /// other are told apart by the graph and not here.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub links: BTreeSet<(String, String)>,
    /// Those of `links` that follow from the name only.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub guessed_links: BTreeSet<(String, String)>,
    /// What the files say about names that code uses like a table and that are
    /// none of the databases: a view, a table that is gone or only of a test.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_tables: Vec<NoTable>,
    /// False when files have changed since they were read, as far as the caller knows.
    pub fresh: bool,
    /// It is not fresh because another version of Argus read the files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub another_version: bool,
    /// The databases that are asked about, by id; `None`: all. The others stay
    /// known, because a foreign key can lead to one of them.
    #[serde(skip)]
    asked: Option<BTreeSet<String>>,
}

/// One function or class that reads or writes a table.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Use {
    pub table: String,
    /// `argus_core::schema::Database::id`, "" when the code names a table and
    /// nothing says of which database.
    pub database: String,
    pub writes: bool,
    /// In a test.
    pub test: bool,
    /// Not read from the source but matched by a name.
    pub guessed: bool,
    pub file: String,
    pub line: i64,
    pub by: String,
}

/// One table, with everything that is known about it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct About<'a> {
    pub name: &'a str,
    /// `argus_core::schema::Database::id`, "" when only the code names the table.
    pub database: String,
    /// `None` when no file that was read describes it.
    pub table: Option<&'a Table>,
    /// What else a file says about the name when it is no table.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_table: Option<&'a NoTable>,
    pub referred_to_by: Vec<Referring<'a>>,
    /// Tables it refers to that no file describes.
    pub not_described: Vec<&'a str>,
    /// Tables it refers to that are found in another database by their name only.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub found_by_name: Vec<&'a str>,
    /// Those of `not_described` that only the database of another service has.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub of_others: Vec<&'a str>,
    /// The types of its columns that the database defines itself.
    pub enums: Vec<&'a EnumDef>,
    pub uses: Vec<&'a Use>,
    /// What could not be read of the whole database.
    pub unread: &'a [Place],
}

/// A foreign key of another table.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Referring<'a> {
    pub table: &'a str,
    pub key: &'a Key,
    pub file: &'a str,
    /// It is in another database, and only the name says that this table is meant.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub found_by_name: bool,
    /// For a relationship type that starts or ends at this label: the labels it
    /// joins, `from :User to :User`. Each type is there once then.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub joins: String,
}

/// Reads what the graph knows. `fresh`: it is known to match the files.
pub fn known(store: &dyn GraphStore, fresh: bool) -> Result<Known> {
    let schema = store.schema()?;
    let tables = store.nodes_by_label(NodeLabel::DbTable, 100_000)?;
    let ids: Vec<String> = tables.iter().map(|t| t.id.clone()).collect();
    let tables: HashMap<&str, &NodeRec> = tables.iter().map(|t| (t.id.as_str(), t)).collect();
    let edges = store.edges(&ids, &[EdgeType::ReadsFrom, EdgeType::WritesTo], Direction::In)?;
    let users: BTreeSet<&String> = edges.iter().map(|e| &e.from).collect();
    let users = store.nodes(&users.into_iter().cloned().collect::<Vec<_>>())?;
    let users: HashMap<&str, &NodeRec> = users.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut uses: Vec<Use> = Vec::new();
    for e in &edges {
        let (Some(table), Some(user)) = (tables.get(e.to.as_str()), users.get(e.from.as_str())) else {
            continue;
        };
        uses.push(Use {
            table: table.name.clone(),
            database: table.kind.clone(),
            writes: e.edge_type == EdgeType::WritesTo,
            test: user.is_test,
            guessed: Certainty::of(e) != Certainty::Certain,
            file: e.evidence_file.clone(),
            line: e.start_line,
            // The part of a SQL file that makes a view is called by its name.
            by: match user.kind.as_str() {
                kind::SECTION => user.name.clone(),
                _ => display_name(user),
            },
        });
    }
    uses.sort();
    uses.dedup();
    let database_of = |id: &str| tables.get(id).map(|t| t.kind.as_str());
    let keys = store.edges(&ids, &[EdgeType::RefersTo], Direction::Out)?;
    let between = keys.iter().filter(|e| database_of(&e.from) != database_of(&e.to));
    let ends = |e: &EdgeRec| (e.from.clone(), e.to.clone());
    let by_name = between.clone().filter(|e| Certainty::of(e) != Certainty::Certain);
    let mut known = Known {
        schema,
        uses,
        links: between.map(ends).collect(),
        guessed_links: by_name.map(ends).collect(),
        no_tables: Vec::new(),
        fresh,
        another_version: !fresh && is_of_another_version(store),
        asked: None,
    };
    let named: BTreeSet<String> = known.only_named().into_iter().map(compared).collect();
    if !named.is_empty() {
        let mut said = argus_resolve::no_tables(&store.schema_sites()?, &known.schema);
        said.retain(|n| named.contains(&compared(&n.name)));
        known.no_tables = said;
    }
    Ok(known)
}

impl Known {
    /// Asks about the databases only that `name` stands for: their id, their
    /// folder or the end of it, `.` for the repository itself. When it stands
    /// for none, the error names those there are.
    pub fn only(mut self, name: &str) -> std::result::Result<Known, String> {
        let wanted = name.trim().trim_end_matches('/');
        let end = format!("/{wanted}");
        let is_meant = |d: &&Database| d.id() == wanted || shown(&d.name) == wanted || d.name.ends_with(&end);
        let meant: BTreeSet<String> = self
            .schema
            .databases
            .iter()
            .filter(is_meant)
            .map(Database::id)
            .collect();
        if meant.is_empty() {
            let there: Vec<String> = self.schema.databases.iter().map(Database::id).collect();
            return Err(match there.as_slice() {
                [] => "No file that was read describes a database.".to_string(),
                _ => format!(
                    "There is no database `{}`. There is: {}.",
                    one_line(name),
                    there.join(", ")
                ),
            });
        }
        self.asked = Some(meant);
        Ok(self)
    }

    /// The databases that are asked about.
    pub fn databases(&self) -> impl Iterator<Item = &Database> {
        let is_asked = |d: &&Database| self.asked.as_ref().is_none_or(|ids| ids.contains(&d.id()));
        self.schema.databases.iter().filter(is_asked)
    }

    /// The uses of the tables of these databases, and of a name that can mean one
    /// of them.
    pub fn uses_of_asked(&self) -> impl Iterator<Item = &Use> {
        let is_one = |u: &Use| {
            self.databases()
                .flat_map(|d| &d.tables)
                .any(|t| can_mean(&u.table, &t.name))
        };
        self.uses.iter().filter(move |u| match &self.asked {
            None => true,
            Some(_) if u.database.is_empty() => is_one(u),
            Some(ids) => ids.contains(&u.database),
        })
    }

    /// The tables a name stands for. A name without a schema is also that of a
    /// table in one (`users` for `auth.users`), and where no table is called so,
    /// that of a node label or a relationship type (`User` for `:User`). Empty:
    /// there is none.
    pub fn find(&self, name: &str) -> Vec<About<'_>> {
        let tables = self.called(|table| can_mean(name, table));
        match tables.is_empty() {
            true => self.called(|table| bare_graph_name(table) == Some(name.trim())),
            false => tables,
        }
    }

    fn called(&self, is_meant: impl Fn(&str) -> bool) -> Vec<About<'_>> {
        let mut found = Vec::new();
        for database in self.databases() {
            let tables = database.tables.iter().filter(|t| is_meant(&t.name));
            found.extend(tables.map(|t| self.about(database, t)));
        }
        if found.is_empty() {
            let named: BTreeSet<&str> = self.only_named().into_iter().filter(|t| is_meant(t)).collect();
            found.extend(named.into_iter().map(|name| About {
                name,
                database: String::new(),
                table: None,
                no_table: self.no_table(name),
                referred_to_by: Vec::new(),
                not_described: Vec::new(),
                found_by_name: Vec::new(),
                of_others: Vec::new(),
                enums: Vec::new(),
                uses: self.uses.iter().filter(|u| u.table == name).collect(),
                unread: &[],
            }));
        }
        found
    }

    fn about<'a>(&'a self, database: &'a Database, table: &'a Table) -> About<'a> {
        let name = compared(&table.name);
        let mut referred_to_by = Vec::new();
        for from in &self.schema.databases {
            for other in &from.tables {
                for (key, to) in foreign(other) {
                    let is_meant = |(_, t): (&Database, &Table)| std::ptr::eq(t, table);
                    if compared(&to.table) == name && self.target(from, other, key).is_some_and(is_meant) {
                        let joins = match relation_end_of(key) {
                            Some(_) => joins(other),
                            None => String::new(),
                        };
                        let said = |r: &Referring| r.table == other.name && !r.joins.is_empty();
                        if !joins.is_empty() && referred_to_by.iter().any(said) {
                            continue;
                        }
                        referred_to_by.push(Referring {
                            table: &other.name,
                            key,
                            file: file_of(&key.file, key.line, other),
                            found_by_name: self.is_found_by_name(from, other, key),
                            joins,
                        });
                    }
                }
            }
        }
        let not_described =
            foreign(table).filter(|(key, to)| !to.by_type && self.target(database, table, key).is_none());
        let not_described: BTreeSet<&str> = not_described.map(|(_, to)| to.table.as_str()).collect();
        let of = database.id();
        let found_by_name = foreign(table).filter(|(key, _)| self.is_found_by_name(database, table, key));
        let found_by_name: BTreeSet<&str> = found_by_name.map(|(_, to)| to.table.as_str()).collect();
        let tables = || self.schema.databases.iter().flat_map(|d| &d.tables);
        let is_of_others = |name: &&&str| tables().any(|t| compared(&t.name) == compared(name));
        let of_others = not_described.iter().filter(is_of_others).copied().collect();
        let is_model = |u: &Use| table.models.iter().any(|m| m.what == u.by && m.file == u.file);
        let is_of = |u: &Use| match u.database.as_str() {
            "" => can_mean(&u.table, &table.name),
            database => database == of && compared(&u.table) == name,
        };
        let uses = self.uses.iter().filter(|u| is_of(u) && !is_model(u));
        let types: BTreeSet<String> = table.columns.iter().map(|c| type_name(&c.data_type)).collect();
        About {
            name: &table.name,
            database: of.clone(),
            table: Some(table),
            no_table: None,
            referred_to_by,
            not_described: not_described.into_iter().collect(),
            found_by_name: found_by_name.into_iter().collect(),
            of_others,
            enums: database
                .enums
                .iter()
                .filter(|e| types.contains(&compared(&e.name)))
                .collect(),
            uses: uses.collect(),
            unread: &database.unread,
        }
    }

    /// The table a foreign key of a table of `database` leads to: one of the same
    /// database, or the only one of that name that the graph links it with.
    fn target<'a>(&'a self, database: &'a Database, table: &Table, key: &Key) -> Option<(&'a Database, &'a Table)> {
        let to = key.to.as_ref().filter(|to| !to.by_type)?;
        let wanted = compared(&to.table);
        let is_wanted = |t: &&Table| compared(&t.name) == wanted;
        if let Some(own) = database.tables.iter().find(is_wanted) {
            return Some((database, own));
        }
        let from = table_id_in(&database.id(), &table.name);
        let is_linked = |d: &Database, t: &Table| self.links.contains(&(from.clone(), table_id_in(&d.id(), &t.name)));
        let in_others = self
            .schema
            .databases
            .iter()
            .flat_map(|d| d.tables.iter().map(move |t| (d, t)));
        let mut others = in_others.filter(|(d, t)| is_wanted(t) && is_linked(d, t));
        let only = others.next()?;
        others.next().is_none().then_some(only)
    }

    /// Whether a foreign key leads to a table of another database that only its
    /// name was found by.
    fn is_found_by_name(&self, database: &Database, table: &Table, key: &Key) -> bool {
        let to = self.target(database, table, key);
        let link = to.map(|(of, to)| {
            (
                table_id_in(&database.id(), &table.name),
                table_id_in(&of.id(), &to.name),
            )
        });
        link.is_some_and(|link| self.guessed_links.contains(&link))
    }

    /// Tables that code reads or writes and no file describes. They are in no
    /// database, so there are none in one that is asked about.
    fn only_named(&self) -> BTreeSet<&str> {
        if self.asked.is_some() {
            return BTreeSet::new();
        }
        let tables = self.schema.databases.iter().flat_map(|d| &d.tables);
        let described: BTreeSet<String> = tables.map(|t| compared(&t.name)).collect();
        let in_schemas: BTreeSet<&str> = described.iter().map(|t| last_part(t)).collect();
        let is_described = |name: &&str| {
            described.contains(&compared(name)) || !name.contains('.') && in_schemas.contains(compared(name).as_str())
        };
        let named = self.uses.iter().map(|u| u.table.as_str());
        named.filter(|name| !is_described(name)).collect()
    }

    fn no_table(&self, name: &str) -> Option<&NoTable> {
        let wanted = compared(name);
        self.no_tables.iter().find(|n| compared(&n.name) == wanted)
    }

    /// The names that are closest to one that is no table.
    pub fn closest(&self, name: &str) -> Vec<&str> {
        let wanted = compared(name);
        let tables = self.databases().flat_map(|d| &d.tables);
        let names = tables.map(|t| t.name.as_str()).chain(self.only_named());
        // A label is never offered for a table of SQL, nor the other way round.
        let names: BTreeSet<&str> = names.filter(|n| is_graph_name(n) == is_graph_name(name)).collect();
        // A name that holds the other is closer than one with other letters.
        let mut near: Vec<(bool, usize, &str)> = names
            .into_iter()
            .map(|n| {
                let there = compared(n);
                let parts = distance(last_part(&wanted), last_part(&there));
                let holds = there.contains(last_part(&wanted)) || wanted.contains(last_part(&there));
                (!holds, distance(&wanted, &there).min(parts), n)
            })
            .collect();
        near.sort();
        // `User` asked for and only the label `:User` there: it is offered first,
        // since a label is written without its `:` in many places.
        let tables = self.databases().flat_map(|d| &d.tables);
        let same: BTreeSet<&str> = tables
            .map(|t| t.name.as_str())
            .filter(|n| !is_graph_name(name) && bare_graph_name(n).is_some_and(|b| b.eq_ignore_ascii_case(name.trim())))
            .collect();
        let near = near.into_iter().map(|(_, _, n)| n);
        same.into_iter().chain(near).take(NAMES_OFFERED).collect()
    }
}

/// A label or relationship type without its `:` and brackets: `User` for
/// `:User`, `FOLLOWS` for `[:FOLLOWS]`.
pub(crate) fn bare_graph_name(name: &str) -> Option<&str> {
    let relation = name.strip_prefix("[:").and_then(|rest| rest.strip_suffix(']'));
    relation.or_else(|| name.strip_prefix(':'))
}

/// All tables of the databases, one line each.
pub fn render_tables(known: &Known) -> String {
    let mut out = String::new();
    for d in known.databases() {
        if !out.is_empty() {
            out.push('\n');
        }
        let in_code = is_in_code(d.source, d.tables.iter().flat_map(files_of));
        let _ = writeln!(
            out,
            "{}, {}: {}{}",
            one_line(shown(&d.name)),
            read_from(d.source, in_code),
            tables_count(&d.tables),
            as_far(d.source, in_code, &d.unread)
        );
        if d.source == SchemaSource::Model {
            let _ = writeln!(out, "  {SEEN_BY_CODE}");
        }
        for t in &d.tables {
            let columns = count(
                t.columns.len(),
                if is_graph_name(&t.name) { "property" } else { "column" },
            );
            let mut text = format!("{}: {columns}", one_line(&title(t)));
            let mut refers: Vec<String> = Vec::new();
            // The labels a type joins are in its title.
            for (key, to) in foreign(t).filter(|(key, _)| relation_end_of(key).is_none()) {
                let class = if to.by_type { "the class " } else { "" };
                let guess = if key.guessed { " (not certain)" } else { "" };
                let one = format!("{class}{}{guess}", one_line(&to.table));
                if !refers.contains(&one) {
                    refers.push(one);
                }
            }
            if !refers.is_empty() {
                let _ = write!(text, ", refers to {}", refers.join(", "));
            }
            unsure(&mut text, !t.certain);
            line(&mut out, 1, &text, &t.place.file, t.place.line);
        }
        for e in &d.enums {
            line(&mut out, 1, &enum_text(e), &e.place.file, e.place.line);
        }
        for e in &d.extensions {
            line(&mut out, 1, &extension_text(e), &e.file, e.line);
        }
        unread(&mut out, &d.unread);
    }
    let named = known.only_named();
    let mut uses: BTreeMap<&str, Vec<&Use>> = BTreeMap::new();
    for u in known.uses.iter().filter(|u| named.contains(u.table.as_str())) {
        uses.entry(&u.table).or_default().push(u);
    }
    // A test that makes its own table says nothing about the databases.
    let is_of_tests = |name: &str, uses: &[&Use]| {
        uses.iter().all(|u| u.test) && known.no_table(name).is_some_and(|n| n.why == WhyNoTable::Aside)
    };
    uses.retain(|name, uses| !is_of_tests(name, uses));
    let (explained, unknown): (Vec<_>, Vec<_>) = uses
        .into_iter()
        .map(|(name, uses)| (name, known.no_table(name), uses))
        .partition(|(_, no_table, _)| no_table.is_some());
    if !explained.is_empty() {
        begin(&mut out);
        let _ = writeln!(
            out,
            "Named by the code, but no table of the databases: {}",
            count(explained.len(), "name")
        );
    }
    for (name, no_table, uses) in explained {
        let Some(NoTable { why, place, .. }) = no_table else {
            continue;
        };
        let text = format!("{}: {}; {}", one_line(name), why_text(why), how_often(&uses));
        line(&mut out, 1, &text, &place.file, place.line);
    }
    if !unknown.is_empty() {
        begin(&mut out);
        let _ = writeln!(
            out,
            "Named by the code only, no file that was read describes {}: {}",
            if unknown.len() == 1 { "it" } else { "them" },
            count(unknown.len(), "table")
        );
        let _ = writeln!(out, "  {PART_OF_A_QUERY}");
    }
    for (name, _, uses) in unknown {
        let text = format!("{}: {}", one_line(name), how_often(&uses));
        line(&mut out, 1, &text, &uses[0].file, uses[0].line);
    }
    if out.is_empty() {
        out.push_str(
            "No table was found in the files that were read. A database that is set up elsewhere is not seen.\n",
        );
    }
    changed_since(&mut out, known);
    out
}

/// An empty line in front of what comes next.
fn begin(out: &mut String) {
    if !out.is_empty() {
        out.push('\n');
    }
}

fn how_often(uses: &[&Use]) -> String {
    let writes = uses.iter().filter(|u| u.writes).count();
    let said = [("read", uses.len() - writes), ("written", writes)];
    let said = said.iter().filter(|(_, n)| *n > 0);
    let said: Vec<String> = said
        .map(|(how, n)| format!("{how} in {}", count(*n, "place")))
        .collect();
    said.join(", ")
}

fn why_text(why: &WhyNoTable) -> String {
    match why {
        WhyNoTable::View { reads } if reads.is_empty() => "a view".to_string(),
        WhyNoTable::View { reads } => format!("a view over {}", one_line(&reads.join(", "))),
        WhyNoTable::Renamed { to } => format!("a table that was renamed to {}", one_line(to)),
        WhyNoTable::Dropped => "a table that was dropped".to_string(),
        WhyNoTable::Aside => "a table that only a test, an example or a script out of use creates".to_string(),
    }
}

/// Everything about the tables a name stands for in `known`, one after the other.
pub fn render_found(found: &[About], known: &Known) -> String {
    let texts: Vec<String> = found.iter().map(render_table).collect();
    let mut out = texts.join("\n");
    changed_since(&mut out, known);
    out
}

/// Everything about one table.
pub fn render_table(about: &About) -> String {
    let mut out = String::new();
    if let Some(NoTable { why, place, .. }) = about.no_table {
        let text = format!("{}: {}", one_line(about.name), why_text(why));
        line(&mut out, 0, &text, &place.file, place.line);
        uses(&mut out, about);
        return out;
    }
    let Some(t) = about.table else {
        let _ = writeln!(
            out,
            "{}: only the code names this table, no file that was read describes it",
            one_line(about.name)
        );
        uses(&mut out, about);
        return out;
    };
    let source = source_of(&about.database);
    let database = about.database.split_once(':').map_or("", |(_, name)| name);
    let in_code = is_in_code(source, files_of(t));
    let _ = writeln!(
        out,
        "{}: {} of {}, {}{}",
        one_line(&title(t)),
        what_it_is(&t.name),
        one_line(shown(database)),
        read_from(source, in_code),
        as_far(source, in_code, about.unread)
    );
    if source == SchemaSource::Model {
        let _ = writeln!(out, "  {SEEN_BY_CODE}");
    }
    if !t.certain {
        let _ = writeln!(out, "  {NOT_CERTAIN}");
    }
    if !t.place.file.is_empty() {
        let how = match source {
            SchemaSource::Migration => "created",
            SchemaSource::Snapshot | SchemaSource::Model => "described",
        };
        line(&mut out, 1, how, &t.place.file, t.place.line);
    }
    let earlier = t.changes.len().saturating_sub(ROWS_SHOWN);
    if earlier > 0 {
        let _ = writeln!(out, "  changed {} before these", count(earlier, "time"));
    }
    for c in &t.changes[earlier..] {
        let what = if c.what.is_empty() {
            String::new()
        } else {
            format!(": {}", one_line(&c.what))
        };
        line(&mut out, 1, &format!("changed{what}"), &c.file, c.line);
    }
    if !t.comment.trim().is_empty() {
        let _ = writeln!(out, "  comment: {}", one_line(&t.comment));
    }

    let columns = if is_graph_name(&t.name) {
        "Properties"
    } else {
        "Columns"
    };
    let _ = writeln!(out, "\n{columns} ({})", t.columns.len());
    for c in &t.columns {
        line(&mut out, 1, &column_text(c), file_of(&c.file, c.line, t), c.line);
    }
    let own: Vec<&Key> = t.keys.iter().filter(|k| k.to.is_none()).collect();
    if !own.is_empty() {
        out.push_str("\nKeys and checks\n");
    }
    for k in own {
        line(&mut out, 1, &key_text(k), file_of(&k.file, k.line, t), k.line);
    }
    if foreign(t).next().is_some() {
        let joins = foreign(t).all(|(k, _)| relation_end_of(k).is_some());
        out.push_str(if joins { "\nJoins\n" } else { "\nRefers to\n" });
    }
    for (k, to) in foreign(t) {
        let found = match to.table.as_str() {
            to if about.of_others.contains(&to) => Found::OfOthers,
            to if about.not_described.contains(&to) => Found::Nowhere,
            to if about.found_by_name.contains(&to) => Found::ByName,
            _ => Found::Sure,
        };
        line(
            &mut out,
            1,
            &reference_text(k, "", found),
            file_of(&k.file, k.line, t),
            k.line,
        );
    }
    if !about.referred_to_by.is_empty() {
        out.push_str("\nReferred to by\n");
    }
    for r in &about.referred_to_by {
        let found = if r.found_by_name { Found::ByName } else { Found::Sure };
        let text = match r.joins.as_str() {
            "" => reference_text(r.key, &format!("{}.", r.table), found),
            joins => one_line(&format!("{} {joins}", r.table)),
        };
        line(&mut out, 1, &text, r.file, r.key.line);
    }
    if !about.enums.is_empty() {
        out.push_str("\nTypes\n");
    }
    for e in &about.enums {
        line(&mut out, 1, &enum_text(e), &e.place.file, e.place.line);
    }
    if !t.models.is_empty() {
        out.push_str("\nClasses that stand for it\n");
    }
    for m in &t.models {
        // The table between two classes, and one that is described by its columns only.
        let class = match one_line(&m.what) {
            name if name.is_empty() => "in code, without a class of its own".to_string(),
            name => name,
        };
        line(&mut out, 1, &class, &m.file, m.line);
    }
    uses(&mut out, about);
    if !about.unread.is_empty() {
        out.push('\n');
        unread(&mut out, about.unread);
    }
    out
}

const NOT_CERTAIN: &str = "not certain: may not be there, or not like this";
const PART_OF_A_QUERY: &str = "a name that a query gives to a part of itself can be among them";
const SEEN_BY_CODE: &str = "read from classes: this is how the code sees it, the database itself can be different";

/// The foreign keys of a table, with what they refer to.
fn foreign(t: &Table) -> impl Iterator<Item = (&Key, &argus_core::schema::Reference)> {
    t.keys.iter().filter_map(|k| Some((k, k.to.as_ref()?)))
}

/// The file of a column or a key: its own, when another file than the one the
/// table is created in adds it. "" when not even its line is known: it can be
/// from a later file then.
fn file_of<'a>(own: &'a str, line: i64, t: &'a Table) -> &'a str {
    match own {
        "" if line <= 0 => "",
        "" => &t.place.file,
        own => own,
    }
}

fn source_of(database: &str) -> SchemaSource {
    let sources = [SchemaSource::Migration, SchemaSource::Snapshot, SchemaSource::Model];
    let is_it = |source: &SchemaSource| {
        let of = Database {
            source: *source,
            ..Database::default()
        };
        database.starts_with(&of.id())
    };
    sources.into_iter().find(is_it).unwrap_or_default()
}

/// The files that create and change a table.
fn files_of(t: &Table) -> impl Iterator<Item = &str> {
    std::iter::once(&t.place).chain(&t.changes).map(|p| p.file.as_str())
}

/// Whether a program creates the tables itself, with statements in files that do
/// not call themselves migrations or a schema.
fn is_in_code<'a>(source: SchemaSource, files: impl Iterator<Item = &'a str>) -> bool {
    let called = match source {
        SchemaSource::Migration => ["migrat", "alembic"],
        SchemaSource::Snapshot => ["schema", "snapshot"],
        SchemaSource::Model => return false,
    };
    let is_code = |file: &str| {
        let is_document = argus_index::lang_of(file).is_none_or(argus_index::is_document);
        !is_document && !called.iter().any(|word| file.to_lowercase().contains(word))
    };
    let mut files = files.filter(|f| !f.is_empty()).peekable();
    files.peek().is_some() && files.all(is_code)
}

fn read_from(source: SchemaSource, in_code: bool) -> &'static str {
    match source {
        _ if in_code => "read from statements in code",
        SchemaSource::Migration => "read from migrations",
        SchemaSource::Snapshot => "read from a schema file",
        SchemaSource::Model => "read from classes",
    }
}

fn as_far(source: SchemaSource, in_code: bool, unread: &[Place]) -> &'static str {
    match source {
        _ if unread.is_empty() => "",
        _ if in_code => ", as far as the statements could be read",
        SchemaSource::Migration => ", as far as the migrations could be read",
        SchemaSource::Snapshot => ", as far as the schema file could be read",
        SchemaSource::Model => ", as far as the classes could be read",
    }
}

/// The folder of a database; the repository itself has no name.
fn shown(database: &str) -> &str {
    if database.is_empty() {
        "."
    } else {
        database
    }
}

fn count(n: usize, one: &str) -> String {
    match one.strip_suffix('y') {
        Some(stem) if n != 1 => format!("{n} {stem}ies"),
        _ => format!("{n} {one}{}", if n == 1 { "" } else { "s" }),
    }
}

fn column_text(c: &ColumnDef) -> String {
    let mut text = one_line(&c.name);
    text.push(' ');
    text.push_str(&match c.data_type.trim() {
        "" => "(type not known)".to_string(),
        written => one_line(written),
    });
    text.push_str(match c.nullable {
        Some(false) => " NOT NULL",
        Some(true) => " NULL",
        None => ", not said whether it can be NULL",
    });
    if c.generated {
        text.push_str(", generated");
    }
    if let Some(default) = c.default.as_deref().filter(|d| !d.is_empty()) {
        let _ = write!(text, ", default {}", one_line(default));
    }
    if !c.field.is_empty() {
        let _ = write!(text, ", in code {}", one_line(&c.field));
    }
    if !c.comment.trim().is_empty() {
        let _ = write!(text, ", comment: {}", one_line(&c.comment));
    }
    unsure(&mut text, !c.certain);
    text
}

fn key_text(k: &Key) -> String {
    let kind = match k.kind {
        KeyKind::Primary => "primary key",
        KeyKind::Unique => "unique",
        KeyKind::Foreign => "foreign key",
        KeyKind::Index => "index",
        KeyKind::Check => "check",
    };
    let mut text = kind.to_string();
    if !k.columns.is_empty() {
        let _ = write!(text, " ({})", one_line(&k.columns.join(", ")));
    }
    if !k.method.is_empty() {
        let _ = write!(text, " using {}", one_line(&k.method));
    }
    // The operator class of each column, by its column when there are several.
    let ops: Vec<String> = match k.columns.as_slice() {
        [_] => k.ops.iter().filter(|o| !o.is_empty()).cloned().collect(),
        columns => columns
            .iter()
            .zip(&k.ops)
            .filter(|(_, o)| !o.is_empty())
            .map(|(c, o)| format!("{c} {o}"))
            .collect(),
    };
    if !ops.is_empty() {
        let _ = write!(text, " ({})", one_line(&ops.join(", ")));
    }
    if !k.options.is_empty() {
        let _ = write!(text, " with {}", one_line(&k.options));
    }
    if !k.condition.is_empty() {
        let word = if k.kind == KeyKind::Check { ":" } else { " where" };
        let _ = write!(text, "{word} {}", one_line(&k.condition));
    }
    named(&mut text, k);
    unsure(&mut text, k.guessed);
    text
}

/// The table a foreign key leads to.
enum Found {
    Sure,
    /// In another database, by its name only.
    ByName,
    /// Only the database of another service has one of this name.
    OfOthers,
    /// No file describes it.
    Nowhere,
}

/// `customer_id -> customers(id), on delete cascade`, with `from` in front of
/// the column.
fn reference_text(k: &Key, from: &str, found: Found) -> String {
    let Some(to) = &k.to else { return key_text(k) };
    if let Some(start) = relation_end_of(k) {
        let word = if start { "starts at" } else { "ends at" };
        let mut text = one_line(&format!("{word} {}", to.table));
        unsure(&mut text, k.guessed);
        match found {
            Found::Sure => {}
            Found::ByName => text.push_str(" (not certain: found by its name in another database)"),
            Found::OfOthers => text.push_str(" (not certain: no file describes this label in its own database)"),
            Found::Nowhere => text.push_str(" (not certain: no file that was read describes this label)"),
        }
        return text;
    }
    let columns = match k.columns.as_slice() {
        [] => "(column not known)".to_string(),
        [one] => one.clone(),
        several => format!("({})", several.join(", ")),
    };
    let class = if to.by_type { "the class " } else { "" };
    let mut text = one_line(&format!("{from}{columns} -> {class}{}", to.table));
    if !to.columns.is_empty() {
        let _ = write!(text, "({})", one_line(&to.columns.join(", ")));
    }
    if !to.on_delete.is_empty() {
        let _ = write!(text, ", on delete {}", one_line(&to.on_delete));
    }
    named(&mut text, k);
    unsure(&mut text, k.guessed);
    if to.by_type {
        text.push_str(" (not certain: the table of this class is not known)");
        return text;
    }
    match found {
        Found::Sure => {}
        Found::ByName => text.push_str(" (not certain: found by its name in another database)"),
        Found::OfOthers => text.push_str(" (not certain: no file describes this table in its own database)"),
        Found::Nowhere => text.push_str(" (not certain: no file that was read describes this table)"),
    }
    text
}

fn named(text: &mut String, k: &Key) {
    if !k.name.is_empty() {
        let _ = write!(text, ", named {}", one_line(&k.name));
    }
}

fn unsure(text: &mut String, is_unsure: bool) {
    if is_unsure {
        let _ = write!(text, " ({NOT_CERTAIN})");
    }
}

/// `extension vector`, `extension pg_trgm, in schema extensions`.
fn extension_text(e: &Extension) -> String {
    match e.schema.as_str() {
        "" => format!("extension {}", one_line(&e.name)),
        schema => format!("extension {}, in schema {}", one_line(&e.name), one_line(schema)),
    }
}

/// How many tables, node labels and relationship types there are.
fn tables_count(tables: &[Table]) -> String {
    let relations = tables.iter().filter(|t| is_graph_relation(&t.name)).count();
    let labels = tables.iter().filter(|t| is_graph_name(&t.name)).count() - relations;
    let sql = tables.len() - labels - relations;
    let parts = [(sql, "table"), (labels, "node label"), (relations, "relationship type")];
    let mut said: Vec<String> = parts
        .iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, one)| count(*n, one))
        .collect();
    if said.is_empty() {
        said.push(count(0, "table"));
    }
    said.join(", ")
}

/// What a table is: `a node label`, `a relationship type`, `a table`.
fn what_it_is(name: &str) -> &'static str {
    match (is_graph_name(name), is_graph_relation(name)) {
        (_, true) => "a relationship type",
        (true, false) => "a node label",
        _ => "a table",
    }
}

/// The name of a table, and for a relationship type the labels it joins:
/// `[:FOLLOWS] from :User to :User`.
fn title(t: &Table) -> String {
    match joins(t).as_str() {
        "" => t.name.clone(),
        joins => format!("{} {joins}", t.name),
    }
}

/// The labels a relationship type starts and ends at: `from :User to :Movie`,
/// `from :User or :Admin to :Movie`; "" when neither is known.
fn joins(t: &Table) -> String {
    let mut ends: [Vec<&str>; 2] = [Vec::new(), Vec::new()];
    for (key, to) in foreign(t) {
        if let Some(start) = relation_end_of(key) {
            let side = &mut ends[usize::from(!start)];
            if !side.contains(&to.table.as_str()) {
                side.push(&to.table);
            }
        }
    }
    let [from, to] = ends;
    let mut text = Vec::new();
    if !from.is_empty() {
        text.push(format!("from {}", from.join(" or ")));
    }
    if !to.is_empty() {
        text.push(format!("to {}", to.join(" or ")));
    }
    text.join(" ")
}

fn enum_text(e: &EnumDef) -> String {
    format!("type {}: {}", one_line(&e.name), one_line(&e.values.join(", ")))
}

/// Who reads and who writes the table.
fn uses(out: &mut String, about: &About) {
    let all = &about.uses;
    if all.is_empty() {
        out.push_str("\nNothing that was read uses it. A use can be missed: a statement that is put together while the program runs.\n");
        return;
    }
    for (title, writes) in [("Read by", false), ("Written by", true)] {
        let mut rows: Vec<&&Use> = all.iter().filter(|u| u.writes == writes).collect();
        rows.sort_by_key(|u| (u.test, u.guessed || u.database.is_empty()));
        if rows.is_empty() {
            continue;
        }
        let _ = writeln!(out, "\n{title}");
        for u in rows.iter().take(ROWS_SHOWN) {
            let mut text = one_line(&u.by);
            if u.test {
                text.push_str(" (in a test)");
            }
            if u.guessed {
                text.push_str(" (not certain: matched by name only)");
            } else if u.database.is_empty() && about.table.is_some() {
                text.push_str(" (not certain: the code does not say in which database or schema)");
            }
            line(out, 1, &text, &u.file, u.line);
        }
        if rows.len() > ROWS_SHOWN {
            let _ = writeln!(out, "  and {} more", rows.len() - ROWS_SHOWN);
        }
    }
    let only_tests = |writes: bool| {
        let mut of_side = all.iter().filter(|u| u.writes == writes).peekable();
        of_side.peek().is_some() && of_side.all(|u| u.test)
    };
    let verb = match (only_tests(false), only_tests(true)) {
        (true, true) => "use",
        (true, false) => "read",
        (false, true) => "write",
        (false, false) => return,
    };
    // A table that only a test creates is used by tests alone.
    if about.no_table.is_some() {
        return;
    }
    // The code can name it as `fq_table("orders")`, and only that command reads the source.
    let _ = writeln!(
        out,
        "\nOnly tests are known to {verb} it. `argus ask \"who {verb}s table {}\"` also gives the lines that name it \
         without a link.",
        one_line(about.name)
    );
}

fn unread(out: &mut String, places: &[Place]) {
    if places.is_empty() {
        return;
    }
    out.push_str("  Not read, or not the same everywhere, so more can be there or be different:\n");
    for p in places.iter().take(UNREAD_SHOWN) {
        let what = if p.what.is_empty() { "a statement" } else { &p.what };
        line(out, 2, &one_line(what), &p.file, p.line);
    }
    if places.len() > UNREAD_SHOWN {
        let _ = writeln!(out, "    and {}", count(places.len() - UNREAD_SHOWN, "more place"));
    }
}

fn changed_since(out: &mut String, known: &Known) {
    out.push_str(match (known.fresh, known.another_version) {
        (true, _) => "",
        (false, true) => "\nAnother version of Argus read these files, so what this one finds can be missing.\n",
        (false, false) => "\nFiles have changed since they were read.\n",
    });
}

/// One line of the text: a fact and where it stands.
fn line(out: &mut String, depth: usize, text: &str, file: &str, at: i64) {
    let _ = write!(out, "{}{text}", "  ".repeat(depth));
    if !file.is_empty() {
        let _ = write!(out, "  {}", one_line(file));
        if at > 0 {
            let _ = write!(out, ":{at}");
        }
    }
    out.push('\n');
}

/// Text of a file inside a line: no line breaks, nothing a terminal would act
/// on, and not without end.
fn one_line(text: &str) -> String {
    let words: Vec<&str> = text.split(|c: char| c.is_whitespace() || c.is_control()).collect();
    let words: Vec<&str> = words.into_iter().filter(|w| !w.is_empty()).collect();
    let text = words.join(" ");
    match text.char_indices().nth(TEXT_SHOWN) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text,
    }
}

/// Whether a name, as code or a person writes it, can stand for a table. One
/// without a schema is also that of a table in one (`users` for `auth.users`);
/// `public.users` names a schema, so it is not `auth.users`.
fn can_mean(name: &str, table: &str) -> bool {
    let (wanted, table) = (compared(name), compared(table));
    table == wanted || !name.contains('.') && last_part(&table) == wanted
}

/// The type of a column as the name of an enum: `state[]` is a list of `state`.
fn type_name(data_type: &str) -> String {
    compared(data_type.trim().trim_end_matches("[]"))
}

/// How many letters have to be put in, left out or changed to make one name
/// the other.
pub(crate) fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, from) in a.chars().enumerate() {
        let mut above_left = row[0];
        row[0] = i + 1;
        for (j, to) in b.iter().enumerate() {
            let changed = above_left + usize::from(from != *to);
            above_left = row[j + 1];
            row[j + 1] = changed.min(above_left + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}
