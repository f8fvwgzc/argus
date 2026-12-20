//! Classes in one service and the migrations that make their tables in another.

use crate::support::*;
use argus_core::schema::{ColumnDef, SchemaOp};
use argus_core::{fact, EdgeType, Resolved};

/// Each database with its tables, and behind a table the classes that stand for
/// it: `migrations:db/versions books=Book loans`.
fn databases(res: &Resolved) -> Vec<String> {
    let shown = res.schema.databases.iter().map(|d| {
        let tables = d.tables.iter().map(|t| {
            let classes: Vec<&str> = t.models.iter().map(|m| m.what.as_str()).collect();
            format!(" {}={}", t.name, classes.join(","))
        });
        let tables: String = tables.collect();
        format!("{}{}", d.id(), tables.replace("= ", " "))
            .trim_end_matches('=')
            .to_string()
    });
    shown.collect()
}

/// `db/` with migrations and a file that opens the connection, and `core/` with
/// classes. Returns a function of `core/` that reads `books`.
fn library(migrated: &[&str], classes: &[(&str, &str)]) -> (Repo, String) {
    let mut r = Repo::new();
    r.file("db/versions/0001_first.py", "db");
    r.function("db/versions/0001_first.py", "upgrade");
    for table in migrated {
        r.creates("db/versions/0001_first.py", table);
    }
    r.file("db/session.py", "db");
    r.function("db/session.py", "connect");
    r.file("core/models.py", "core");
    for (class, table) in classes {
        r.class("core/models.py", class);
        r.table_class("core/models.py", class, table, true);
    }
    r.file("core/store.py", "core");
    let load = r.function("core/store.py", "load");
    r.fact(&load, fact::DB_READ, "books", "", 7, true);
    (r, load)
}

/// Gives columns to the tables of a file, in the order in which they are there.
fn with_columns(r: &mut Repo, path: &str, columns: &[&[&str]]) {
    let sites = r.input.schema.iter_mut().filter(|s| s.file_path == path);
    for (site, names) in sites.zip(columns) {
        let SchemaOp::CreateTable(def) = &mut site.op else {
            panic!("{site:?}");
        };
        let column = |name: &&str| ColumnDef {
            name: name.to_string(),
            certain: true,
            ..ColumnDef::default()
        };
        def.columns = names.iter().map(column).collect();
    }
}

/// Which database the function reads from, and how sure that is.
fn read(res: &Resolved, symbol: &str) -> (String, &'static str) {
    let edges = edges_from(res, EdgeType::ReadsFrom, symbol);
    assert_eq!(edges.len(), 1, "{edges:?}");
    let is_static = edges[0].method == "static";
    let table = res.nodes.iter().find(|n| n.id == edges[0].to).expect("a table");
    (table.file_path.clone(), if is_static { "static" } else { "inferred" })
}

#[test]
fn the_tables_join_when_the_names_agree() {
    let (mut r, load) = library(
        &["books", "loans", "fees"],
        &[("Book", "books"), ("Loan", "loans"), ("Wish", "wishes")],
    );
    let book = r.id("core.models.Book");
    r.fact(&book, fact::TABLE_MODEL, "books", "", 3, true);
    let res = run(&r);
    assert_eq!(read(&res, &book).1, "inferred");
    // What only one side has stays where it is.
    assert_eq!(
        databases(&res),
        [
            "migrations:db/versions books=Book fees loans=Loan",
            "models:core wishes=Wish"
        ]
    );
    // Nothing but the names says so.
    assert_eq!(read(&res, &load), ("db/versions/0001_first.py".to_string(), "inferred"));
    let notes = res.schema.databases[0].unread.iter();
    let notes: Vec<(&str, &str)> = notes.map(|p| (p.file.as_str(), p.what.as_str())).collect();
    let why = "the classes here are taken for this database because the names of the tables agree; \
               nothing that was read says so";
    assert_eq!(notes, [("core/models.py", why)]);
}

#[test]
fn names_that_agree_say_nothing_when_the_columns_do_not() {
    let tables = [("Book", "books"), ("Loan", "loans")];
    for (books, databases) in [(&["id", "title"][..], 1), (&["id", "color"], 2), (&["id"], 1)] {
        let (mut r, _) = library(&["books", "loans"], &tables);
        with_columns(&mut r, "db/versions/0001_first.py", &[&["id", "title"], &["id", "due"]]);
        with_columns(&mut r, "core/models.py", &[books, &["id", "due"]]);
        assert_eq!(run(&r).schema.databases.len(), databases, "{books:?}");
    }
}

#[test]
fn a_program_that_makes_its_tables_itself_has_a_database_of_its_own() {
    let tables = [("Book", "books"), ("Loan", "loans")];
    let (mut r, load) = library(&["books", "loans"], &tables);
    let models = r.id_of_module("core/models.py");
    r.call(&models, "Base.metadata", "create_all", 20);
    let res = run(&r);
    assert_eq!(res.schema.databases.len(), 2);
    assert_eq!(read(&res, &load), ("core/models.py".to_string(), "static"));
    // A test that does it says nothing about the program.
    let (mut r, _) = library(&["books", "loans"], &tables);
    let test = r.test_file("core/tests/test_store.py", "core");
    r.call(&test, "Base.metadata", "create_all", 20);
    assert_eq!(run(&r).schema.databases.len(), 1);
}

#[test]
fn one_table_in_common_is_no_agreement() {
    let (r, load) = library(&["books"], &[("Book", "books")]);
    let res = run(&r);
    assert_eq!(
        databases(&res),
        ["migrations:db/versions books", "models:core books=Book"]
    );
    assert_eq!(read(&res, &load), ("core/models.py".to_string(), "static"));
    // Two of five are not half of the larger side.
    let (r, _) = library(
        &["books", "loans", "fees", "shelves", "rooms"],
        &[("Book", "books"), ("Loan", "loans")],
    );
    assert_eq!(databases(&run(&r)).len(), 2);
}

#[test]
fn a_service_that_works_with_its_tables_has_a_database_of_its_own() {
    let tables = [("Book", "books"), ("Loan", "loans")];
    let (mut r, _) = library(&["books", "loans"], &tables);
    let connect = r.id("db.session.connect");
    r.fact(&connect, fact::DB_READ, "loans", "", 3, true);
    assert_eq!(databases(&run(&r)).len(), 2);
    // So has one with classes.
    let (mut r, _) = library(&["books", "loans"], &tables);
    r.table_class("db/session.py", "Room", "rooms", true);
    assert_eq!(databases(&run(&r)).len(), 3);
    // Classes of two services fit: nothing says whose database it is.
    let (mut r, _) = library(&["books", "loans"], &tables);
    r.file("shop/models.py", "shop");
    r.table_class("shop/models.py", "Book", "books", true);
    r.table_class("shop/models.py", "Loan", "loans", true);
    assert_eq!(databases(&run(&r)).len(), 3);
}

#[test]
fn the_classes_that_alembic_imports_are_those_of_its_tables() {
    let (mut r, load) = library(&["books"], &[("Book", "books")]);
    r.file("db/env.py", "db");
    r.import("db/env.py", "core.models", "Base", "Base");
    // Also when the service of the migrations works with them.
    let connect = r.id("db.session.connect");
    r.fact(&connect, fact::DB_READ, "books", "", 3, true);
    r.file("shop/models.py", "shop");
    r.table_class("shop/models.py", "Book", "books", true);
    let res = run(&r);
    assert_eq!(
        databases(&res),
        ["migrations:db/versions books=Book", "models:shop books=Book"]
    );
    let expected = ("db/versions/0001_first.py".to_string(), "static");
    assert_eq!(read(&res, &load), expected);
    assert_eq!(read(&res, &connect), expected);
}

#[test]
fn an_import_of_something_else_than_the_classes_joins_nothing() {
    // `from core.settings import url`
    let (mut r, load) = library(&["books"], &[("Book", "books")]);
    r.file("db/env.py", "db");
    r.file("core/settings.py", "core");
    r.import("db/env.py", "core.settings", "url", "url");
    let res = run(&r);
    assert_eq!(
        databases(&res),
        ["migrations:db/versions books", "models:core books=Book"]
    );
    assert_eq!(read(&res, &load), ("core/models.py".to_string(), "static"));
    // `from core.base import Base`, and that file imports the classes.
    r.file("core/base.py", "core");
    r.import("db/env.py", "core.base", "Base", "Base");
    r.import("core/base.py", "core.models", "Book", "Book");
    let res = run(&r);
    assert_eq!(databases(&res), ["migrations:db/versions books=Book"]);
    assert_eq!(read(&res, &load), ("db/versions/0001_first.py".to_string(), "static"));
    // `from core import models`
    let (mut r, _) = library(&["books"], &[("Book", "books")]);
    r.file("db/env.py", "db");
    r.file("core/__init__.py", "core");
    r.import("db/env.py", "core", "models", "models");
    assert_eq!(databases(&run(&r)), ["migrations:db/versions books=Book"]);
}

#[test]
fn a_table_that_both_services_have_a_class_for_stays_two() {
    let (mut r, load) = library(&["books", "fees"], &[("Book", "books")]);
    r.file("db/models.py", "db");
    r.class("db/models.py", "Volume");
    r.table_class("db/models.py", "Volume", "books", true);
    r.file("db/env.py", "db");
    r.import("db/env.py", "db.models", "Base", "Base");
    r.import("db/env.py", "core.models", "Base", "CoreBase");
    let res = run(&r);
    assert_eq!(
        databases(&res),
        ["migrations:db/versions books=Volume fees", "models:core books=Book"]
    );
    assert_eq!(read(&res, &load), ("core/models.py".to_string(), "static"));
}

#[test]
fn an_import_alone_joins_nothing() {
    let (mut r, _) = library(
        &["rooms", "shelves", "books"],
        &[("Book", "books"), ("Loan", "loans"), ("Fee", "fees")],
    );
    r.file("db/env.py", "db");
    r.import("db/env.py", "core.models", "Base", "Base");
    assert_eq!(
        databases(&run(&r)),
        [
            "migrations:db/versions books rooms shelves",
            "models:core books=Book fees=Fee loans=Loan"
        ]
    );
}

#[test]
fn two_services_that_both_have_users_stay_two() {
    let mut r = Repo::new();
    for service in ["shop", "depot"] {
        let step = format!("{service}/alembic/versions/0001_first.py");
        r.file(&step, service);
        r.creates(&step, "users");
        let models = format!("{service}/models.py");
        r.file(&models, service);
        r.table_class(&models, "User", "users", true);
    }
    assert_eq!(
        databases(&run(&r)),
        [
            "migrations:depot/alembic/versions users=User",
            "migrations:shop/alembic/versions users=User"
        ]
    );
}
