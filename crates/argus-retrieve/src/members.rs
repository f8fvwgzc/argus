//! Names that are no symbols and still have a place: the field of a type, the member
//! of an enum, the column of a table. They lead to the type or the table that has them.

use crate::ask::answers::in_words;
use crate::names::{clean_target, display_name};
use crate::roles::{is_identifier, Roles};
use anyhow::Result;
use argus_core::schema::{compared, last_part, Place, Schema, Table};
use argus_core::{fact, kind, table_id_in, FactSite, Hit, NodeLabel, NodeRec};
use argus_store::GraphStore;
use std::collections::{HashMap, HashSet};

/// A field, a member or a column, and what has it.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub name: String,
    /// The type or the table.
    pub owner: NodeRec,
    pub file: String,
    pub line: i64,
    /// Where to read about the owner of a column: the class that stands for the
    /// table in code, or else what creates it.
    table_at: Option<Place>,
}

impl Member {
    /// `a field of interface Order`, `a member of enum Status`, `a column of table orders`.
    pub fn what_it_is(&self) -> String {
        let (what, of) = match (self.owner.label, self.owner.kind.as_str()) {
            (NodeLabel::DbTable, _) => ("column", "table"),
            (_, kind::ENUM) => ("member", "enum"),
            (_, of) => ("field", of),
        };
        format!("a {what} of {of} `{}`", display_name(&self.owner))
    }

    /// `totalCents, a field of interface Order`, for a list.
    pub fn in_a_list(&self) -> String {
        format!("{}, {}", self.name, self.what_it_is().replace('`', ""))
    }
}

/// Every such name of a graph.
pub struct Members {
    types: Vec<FactSite>,
    schema: Schema,
    roles: Roles,
}

impl Members {
    pub fn read(store: &dyn GraphStore) -> Result<Members> {
        Ok(Members {
            types: store.facts_of_kind(fact::MEMBERS)?,
            schema: store.schema()?,
            roles: Roles::read(store)?,
        })
    }

    /// What has a field, a member or a column of this name, first what people write.
    /// `Order.totalCents` asks for that of one type, `orders.total_cents` for that of
    /// one table. A model class that says what its table has is given, not the table.
    pub fn called(&self, store: &dyn GraphStore, name: &str) -> Result<Vec<Member>> {
        let dotted = name.replace("::", ".");
        let (of, name) = match dotted.rsplit_once('.') {
            Some((of, name)) => (last_part(of), name),
            None => ("", dotted.as_str()),
        };
        if name.is_empty() {
            return Ok(Vec::new());
        }
        let mut found = self.in_types(name);
        found.extend(self.in_tables(name));
        if found.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<String> = found.iter().map(|(id, ..)| id.clone()).collect();
        let owners = store.nodes(&ids)?.into_iter().map(|n| (n.id.clone(), n));
        let owners: HashMap<String, NodeRec> = owners.collect();
        let is_of = |owner: &NodeRec| of.is_empty() || compared(last_part(&owner.name)) == compared(of);
        let mut seen = HashSet::new();
        let mut members: Vec<Member> = found
            .into_iter()
            .filter_map(|(id, at, table_at)| {
                let owner = owners.get(&id).filter(|n| is_of(n))?.clone();
                seen.insert((at.file.clone(), at.line)).then(|| Member {
                    name: name.to_string(),
                    owner,
                    file: at.file,
                    line: at.line,
                    table_at,
                })
            })
            .collect();
        members.sort_by_cached_key(|m| (self.roles.place(&m.owner), m.file.clone(), m.line));
        Ok(members)
    }

    /// The types with that name in them, and where it stands.
    fn in_types(&self, name: &str) -> Vec<Found> {
        // Most types are passed over without a look at each of their names.
        let types = self.types.iter().filter(|f| f.key.contains(name));
        types
            .filter_map(|f| {
                let nth = f.key.split(' ').position(|n| n == name)?;
                let line = f.detail.split(' ').nth(nth)?.parse().ok()?;
                Some((f.symbol_id.clone(), place(&f.file_path, line), None))
            })
            .collect()
    }

    /// The tables with that column, and where a file says so.
    fn in_tables(&self, name: &str) -> Vec<Found> {
        let tables = self
            .schema
            .databases
            .iter()
            .flat_map(|d| d.tables.iter().map(move |t| (d, t)));
        tables
            .filter_map(|(database, table)| {
                let column = table.columns.iter().find(|c| c.name.eq_ignore_ascii_case(name))?;
                let file = match column.file.is_empty() {
                    true => &table.place.file,
                    false => &column.file,
                };
                Some((
                    table_id_in(&database.id(), &table.name),
                    place(file, column.line),
                    Some(described(table).clone()),
                ))
            })
            .collect()
    }

    /// [`Members::called`] for a name as somebody wrote it. What stands before the dot can
    /// be a variable (`row.totalCents`), which says nothing of the type; the last part has
    /// to look like code then, for `notes.txt` is no field. When it is a type that has no
    /// such field, no other one is meant.
    fn meant(&self, store: &dyn GraphStore, name: &str) -> Result<Vec<Member>> {
        let found = self.called(store, name)?;
        let Some((of, last)) = name.rsplit_once('.').filter(|(_, last)| is_identifier(last)) else {
            return Ok(found);
        };
        if !found.is_empty() || store.find(last_part(of))?.iter().any(|h| is_type(&h.kind)) {
            return Ok(found);
        }
        self.called(store, last)
    }

    /// The symbols a request can start from that has such a name, first what people
    /// write: the types themselves, and for a table what describes it.
    pub(crate) fn starts(&self, store: &dyn GraphStore, name: &str) -> Result<Vec<Hit>> {
        let mut out: Vec<NodeRec> = Vec::new();
        // Most tables of a schema have a `created_at`, and one file can hold them all.
        let mut read: HashMap<String, Vec<NodeRec>> = HashMap::new();
        for member in self.meant(store, name)? {
            let start = match member.table_at {
                None => Some(member.owner),
                Some(at) => {
                    if !read.contains_key(&at.file) {
                        read.insert(at.file.clone(), store.symbols_of_file(&at.file)?);
                    }
                    innermost(&read[&at.file], &at).cloned()
                }
            };
            out.extend(start.filter(|n| !out.iter().any(|o| o.id == n.id)));
        }
        Ok(out.into_iter().map(hit).collect())
    }
}

/// The id of what has a name, where the name stands, and where to read about a table.
type Found = (String, Place, Option<Place>);

fn place(file: &str, line: i64) -> Place {
    Place {
        file: file.to_string(),
        line,
        what: String::new(),
    }
}

/// Where to read about a table: the class that stands for it in code, or else what creates it.
pub(crate) fn described(table: &Table) -> &Place {
    table.models.first().unwrap_or(&table.place)
}

/// The innermost symbol around a line: the class of a model, the statement of a SQL file.
pub(crate) fn around(store: &dyn GraphStore, at: &Place) -> Result<Option<NodeRec>> {
    Ok(innermost(&store.symbols_of_file(&at.file)?, at).cloned())
}

/// [`around`] among the symbols of its file.
fn innermost<'n>(symbols: &'n [NodeRec], at: &Place) -> Option<&'n NodeRec> {
    symbols
        .iter()
        .filter(|n| !matches!(n.kind.as_str(), kind::MODULE | kind::DOCUMENT))
        .filter(|n| n.start_line <= at.line && at.line <= n.end_line)
        .max_by_key(|n| n.start_line)
}

/// A symbol as a search would give it, without a score.
pub(crate) fn hit(n: NodeRec) -> Hit {
    Hit {
        id: n.id,
        name: n.name,
        qualified_name: n.qualified_name,
        kind: n.kind,
        file_path: n.file_path,
        service: n.service,
        start_line: n.start_line,
        end_line: n.end_line,
        is_test: n.is_test,
        score: 0.0,
    }
}

/// What has a field, a member or a column that is called as somebody wrote it. A
/// sentence is no name.
pub fn called(store: &dyn GraphStore, raw: &str) -> Result<Vec<Member>> {
    let name = clean_target(raw).text;
    if name.contains(char::is_whitespace) {
        return Ok(Vec::new());
    }
    Members::read(store)?.meant(store, &name)
}

/// How many places a search lists for the name of a field or a column.
const LISTED: usize = 5;

/// What stands in front of the hits of a search for a name that no symbol has, or only a
/// test: what has such a field or column. Nothing for a plain word (`status`).
pub fn rows(store: &dyn GraphStore, roles: &Roles, query: &str) -> Result<Vec<String>> {
    if !is_identifier(query) || store.find(query)?.iter().any(|h| !h.is_test) {
        return Ok(Vec::new());
    }
    let members = called(store, query)?;
    let row = |m: &Member| format!("{}  {}:{}{}", m.in_a_list(), m.file, m.line, roles.mark(&m.file));
    let mut rows: Vec<String> = members.iter().take(LISTED).map(row).collect();
    if members.len() > LISTED {
        rows.push(format!("and {} more with {}", members.len() - LISTED, members[0].name));
    }
    Ok(rows)
}

/// What can have members: a class, an interface, a type or an enum.
pub(crate) fn is_type(kind: &str) -> bool {
    matches!(kind, kind::CLASS | kind::INTERFACE | kind::TYPE | kind::ENUM)
}

/// How many places are told in one sentence.
const TOLD: usize = 3;

/// What to say of a name that nothing in the graph has, but that is in these. "" for none.
pub fn told(members: &[Member]) -> String {
    let Some(first) = members.first() else {
        return String::new();
    };
    let mut places: Vec<String> = members
        .iter()
        .take(TOLD)
        .map(|m| format!("{} ({}:{})", m.what_it_is(), m.file, m.line))
        .collect();
    if members.len() > TOLD {
        places.push(format!("in {} more", members.len() - TOLD));
    }
    let owner = match members {
        [one] => format!("`{}`", display_name(&one.owner)),
        _ => "what has it".to_string(),
    };
    format!(
        "`{}` is {}. The graph does not know who uses a single field or column, so ask about {owner}.",
        first.name,
        in_words(&places)
    )
}
