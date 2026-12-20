//! Prints the databases of a folder, to be read against its source files:
//!
//! `ARGUS_SCHEMA_FOLDER=/path cargo test -p argus-index --test schema_of_folder
//! -- --ignored --nocapture`

use argus_core::schema::{ColumnDef, Key, Place};

fn at(place: &Place) -> String {
    format!("{}:{}", place.file, place.line)
}

/// Where a column or key is written, when that is not the file of its table.
fn elsewhere(file: &str, line: i64) -> String {
    match file {
        "" => format!(":{line}"),
        file => format!("{file}:{line}"),
    }
}

fn column(c: &ColumnDef) -> String {
    let null = match c.nullable {
        Some(true) => " null",
        Some(false) => " not null",
        None => "",
    };
    let default = c.default.as_ref().map_or(String::new(), |d| format!(" default {d}"));
    let field = if c.field.is_empty() { "" } else { " of " };
    format!(
        "{}{} {}{null}{default}{field}{}  [{}]",
        if c.certain { "" } else { "? " },
        c.name,
        c.data_type,
        c.field,
        elsewhere(&c.file, c.line)
    )
}

fn key(k: &Key) -> String {
    let to = k.to.as_ref().map_or(String::new(), |to| {
        let class = if to.by_type { "class " } else { "" };
        format!(" -> {class}{}({}) {}", to.table, to.columns.join(", "), to.on_delete)
    });
    format!(
        "{}{:?} {}({}){to} {} [{}]",
        if k.guessed { "? " } else { "" },
        k.kind,
        k.name,
        k.columns.join(", "),
        k.condition,
        elsewhere(&k.file, k.line)
    )
}

#[test]
#[ignore = "prints the databases of the folder in ARGUS_SCHEMA_FOLDER"]
fn print_the_databases_of_a_folder() {
    let folder = std::env::var("ARGUS_SCHEMA_FOLDER").expect("ARGUS_SCHEMA_FOLDER names a folder");
    let scanned = argus_index::scan(folder.as_ref(), 1).expect("the folder can be read");
    let (mut files, mut sites) = (Vec::new(), Vec::new());
    for (path, parsed) in argus_index::parse_many(&scanned) {
        match parsed {
            Ok(parsed) => {
                files.extend(parsed.file);
                sites.extend(parsed.schema);
            }
            Err(why) => println!("not read: {path}: {why}"),
        }
    }
    for db in argus_resolve::schema(&files, &sites).databases {
        println!("\n=== {:?} {:?}", db.source, db.name);
        for t in &db.tables {
            println!("{}{}  [{}]", if t.certain { "" } else { "? " }, t.name, at(&t.place));
            for model in &t.models {
                println!("    class {} [{}]", model.what, at(model));
            }
            t.columns.iter().for_each(|c| println!("    {}", column(c)));
            t.keys.iter().for_each(|k| println!("    {}", key(k).trim_end()));
            if !t.comment.is_empty() {
                println!("    -- {}", t.comment);
            }
        }
        for e in &db.enums {
            println!("enum {} ({}) [{}]", e.name, e.values.join(", "), at(&e.place));
        }
        for place in &db.unread {
            println!("unread [{}] {}", at(place), place.what);
        }
    }
}
