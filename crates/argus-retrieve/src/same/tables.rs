//! The tables a change adds, and those that were there and come closest.

use super::NewFile;
use crate::near_tables::closest;
use argus_core::schema::{compared, Place, SchemaOp, SchemaSite, Table, TableDef};
use argus_store::GraphStore;
use std::collections::BTreeSet;

/// A table that a change adds, with the old ones that come closest.
#[derive(Debug, Clone, PartialEq)]
pub struct TableCandidate {
    pub new: Table,
    pub near: Vec<(Table, f64, f64)>,
}

/// For each table that `files` add, the `most` closest of those the graph
/// knows. They need not be in the same database.
pub fn nearest_tables(store: &dyn GraphStore, files: &[NewFile], most: usize) -> anyhow::Result<Vec<TableCandidate>> {
    let known = store.schema()?;
    let is_changed = |place: &Place| files.iter().any(|f| f.path == place.file);
    let old: Vec<&Table> = known
        .databases
        .iter()
        .flat_map(|d| &d.tables)
        .filter(|t| !is_changed(&t.place))
        .collect();
    let mut seen: BTreeSet<String> = old.iter().map(|t| compared(&t.name)).collect();
    for file in files {
        let before = created(&file.path, file.before.as_deref().unwrap_or(""));
        seen.extend(before.iter().map(|t| compared(&t.name)));
    }
    let mut found = Vec::new();
    for new in files.iter().flat_map(|f| created(&f.path, &f.text)) {
        if seen.insert(compared(&new.name)) {
            let near = closest(&new, &old).into_iter().take(most);
            let near = near.map(|n| (n.table.clone(), n.by_name, n.by_columns)).collect();
            found.push(TableCandidate { new, near });
        }
    }
    Ok(found)
}

/// The tables a file creates.
fn created(path: &str, text: &str) -> Vec<Table> {
    let parsed = argus_index::parse_file(path, "", text.as_bytes(), "").ok().flatten();
    let sites = parsed.map(|p| p.schema).unwrap_or_default();
    sites.iter().filter_map(table_of).collect()
}

fn table_of(site: &SchemaSite) -> Option<Table> {
    let SchemaOp::CreateTable(def) = &site.op else {
        return None;
    };
    let TableDef {
        name,
        type_name,
        columns,
        keys,
        comment,
        ..
    } = def;
    let name = if name.is_empty() { type_name } else { name };
    (!name.is_empty()).then(|| Table {
        name: name.clone(),
        columns: columns.clone(),
        keys: keys.clone(),
        comment: comment.clone(),
        place: Place {
            file: site.file_path.clone(),
            line: site.line,
            what: type_name.clone(),
        },
        certain: site.certain,
        ..Table::default()
    })
}
