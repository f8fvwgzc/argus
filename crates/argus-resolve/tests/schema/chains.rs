//! Which files make one database, and in which order they run.

use crate::support::*;
use argus_core::schema::{SchemaOp, SchemaSource};

/// Each file adds a column named after it to the one table, so the columns say
/// in which order the files ran.
fn order_of(paths: &[&str]) -> Vec<String> {
    let mut f = Files::new();
    for (n, path) in paths.iter().enumerate() {
        f.migration(path, create_if_missing("log", &[]));
        f.migration(path, add("log", &format!("c{n}")));
    }
    let db = f.only();
    let order: Vec<usize> = names(&db.tables[0])
        .iter()
        .map(|c| c[1..].parse().expect("a number"))
        .collect();
    order.into_iter().map(|n| paths[n].to_string()).collect()
}

/// The paths are given in the order they must run.
fn runs_in_order(paths: &[&str]) {
    let mut reversed = paths.to_vec();
    reversed.reverse();
    assert_eq!(order_of(&reversed), paths);
}

#[test]
fn numbers_versions_and_timestamps_are_compared_as_numbers() {
    runs_in_order(&["m/1_a.sql", "m/2_b.sql", "m/9_c.sql", "m/10_d.sql"]);
    runs_in_order(&["m/0001_z.sql", "m/0002_y.sql", "m/0010_a.sql"]);
    runs_in_order(&[
        "m/V1__a.sql",
        "m/V1_2__x.sql",
        "m/V1.10__x.sql",
        "m/V9__b.sql",
        "m/V10__a.sql",
    ]);
    runs_in_order(&["m/20240101120000_b.up.sql", "m/20240102000000_a.up.sql"]);
    runs_in_order(&[
        "m/2014_10_12_000000_create_users.php",
        "m/2023_01_05_081500_add.php",
        "m/2023_01_05_081501_a.php",
    ]);
    runs_in_order(&["m/m20220101_000001_z.rs", "m/m20220102_000001_a.rs"]);
    runs_in_order(&["m/1612345678901-Init.ts", "m/1712345678901-Add.ts"]);
    // Longer than any number of the machine.
    runs_in_order(&[
        "m/99999999999999999999999999999999999998_a.sql",
        "m/99999999999999999999999999999999999999_a.sql",
        "m/100000000000000000000000000000000000000_a.sql",
    ]);
}

#[test]
fn files_without_a_number_run_by_path_after_the_numbered_ones() {
    runs_in_order(&["m/b.sql", "m/c.sql", "m/d.sql"]);
    runs_in_order(&["m/changelog-2.xml", "m/changelog-10.xml"]);
    runs_in_order(&["m/001_a.sql", "m/002_b.sql", "m/aa_views.sql"]);
    // Flyway's repeatable migrations run after every version.
    runs_in_order(&[
        "m/V1__a.sql",
        "m/V2__a.sql",
        "m/extra.sql",
        "m/R__a_view.sql",
        "m/R__b_view.sql",
    ]);
}

#[test]
fn a_folder_for_every_migration_is_ordered_by_the_folder() {
    runs_in_order(&[
        "prisma/migrations/20240101000000_z/migration.sql",
        "prisma/migrations/20240201000000_a/migration.sql",
    ]);
    runs_in_order(&["d/2024-01-01-000000_z/up.sql", "d/2024-01-01-000001_a/up.sql"]);
    runs_in_order(&["m/9_x/up.sql", "m/10_a/up.sql"]);
    runs_in_order(&["m/0001_a.sql", "m/0002_b/one.sql", "m/0002_b/two.sql", "m/0003_c.sql"]);
    let mut f = Files::new();
    f.migration(
        "db/prisma/migrations/20240101000000_init/migration.sql",
        create("a", &["x"]),
    );
    f.migration("db/prisma/migrations/20240102000000_more/migration.sql", add("a", "y"));
    let db = f.only();
    assert_eq!(db.name, "db/prisma/migrations");
    assert!(table_of(&db, "a").certain);
}

#[test]
fn folders_of_a_year_or_a_version_belong_to_one_chain() {
    runs_in_order(&["db/2023/V7__a.sql", "db/2024/V8__a.sql", "db/V9__a.sql"]);
    runs_in_order(&["versions/2023/0009_a.py", "versions/2024/0001_a.py"]);
    runs_in_order(&["db/v1.9/01_a.sql", "db/v1.10/01_a.sql"]);
    // The version of an interface in front of code is no step of a chain.
    let mut f = Files::new();
    f.migration("internal/api/v1/store.go", create("a", &["x"]));
    f.migration("internal/api/v2/store.go", create("a", &["x"]));
    assert_eq!(f.schema().databases.len(), 2);
}

#[test]
fn steps_that_name_their_parents_run_behind_them() {
    let mut f = Files::new();
    f.step("versions/ff_first.py", "ff", &[], create("a", &["x"]));
    f.step("versions/cc_second.py", "cc", &["ff"], rename_column("a", "x", "y"));
    f.step("versions/aa_third.py", "aa", &["cc"], rename_column("a", "y", "z"));
    f.step("versions/bb_fourth.py", "bb", &["aa"], add("a", "w"));
    let db = f.only();
    let a = table_of(&db, "a");
    assert_eq!(names(a), ["z", "w"]);
    assert!(a.certain);
    assert_eq!(
        changes(a),
        [
            "versions/cc_second.py:1",
            "versions/aa_third.py:1",
            "versions/bb_fourth.py:1"
        ]
    );
}

#[test]
fn several_heads_and_a_merge_run_in_a_stable_order() {
    let mut f = Files::new();
    f.step(
        "app/migrations/0001_initial.py",
        "app.0001_initial",
        &["auth.0012_x"],
        create("a", &["x"]),
    );
    f.step(
        "app/migrations/0003_left.py",
        "app.0003_left",
        &["app.0001_initial"],
        add("a", "left"),
    );
    f.step(
        "app/migrations/0002_right.py",
        "app.0002_right",
        &["app.0001_initial"],
        add("a", "right"),
    );
    f.step(
        "app/migrations/0002_merge.py",
        "app.0002_merge",
        &["app.0003_left", "app.0002_right"],
        rename_column("a", "left", "both"),
    );
    // Another head, and one whose parent is nowhere.
    f.step(
        "app/migrations/0004_alone.py",
        "app.0004_alone",
        &["gone.0001"],
        create("b", &["x"]),
    );
    let db = f.only();
    assert_eq!(names(table_of(&db, "a")), ["x", "right", "both"]);
    assert!(db.tables.iter().all(|t| t.certain));
    assert!(db.unread.is_empty());
}

#[test]
fn steps_that_name_each_other_end_and_are_reported() {
    let mut f = Files::new();
    f.step("m/a.py", "a", &["b"], create("a", &["x"]));
    f.step("m/b.py", "b", &["a"], create("b", &["x"]));
    f.step("m/c.py", "c", &["b", "c"], create("c", &["x"]));
    let db = f.only();
    assert_eq!(table_names(&db), ["a", "b", "c"]);
    assert_eq!(db.unread.len(), 1, "{:?}", db.unread);
    assert_eq!(db.unread[0].file, "m/a.py");
}

#[test]
fn a_folder_per_service_module_or_dialect_is_a_database() {
    let mut f = Files::new();
    for folder in [
        "orders/migrations",
        "users/migrations",
        "jobs/migrations/postgres",
        "jobs/migrations/sqlite",
    ] {
        f.migration(&format!("{folder}/0001_init.sql"), create("jobs", &["id"]));
        f.migration(&format!("{folder}/0002_more.sql"), add("jobs", "state"));
    }
    let schema = f.schema();
    let migration = SchemaSource::Migration;
    assert_eq!(
        database_names(&schema),
        [
            (migration, "jobs/migrations/postgres"),
            (migration, "jobs/migrations/sqlite"),
            (migration, "orders/migrations"),
            (migration, "users/migrations"),
        ]
    );
    for db in &schema.databases {
        assert_eq!(names(table_of(db, "jobs")), ["id", "state"]);
        assert!(db.tables[0].certain);
    }
}

#[test]
fn every_snapshot_file_is_a_database() {
    let mut f = Files::new();
    f.snapshot("db/schema.sql", create("a", &["x"]));
    f.snapshot("other/schema.sql", create("a", &["y"]));
    f.migration("shop/migrations/1_a.sql", create("a", &["x"]));
    let schema = f.schema();
    assert_eq!(
        database_names(&schema),
        [
            (SchemaSource::Migration, "shop/migrations"),
            (SchemaSource::Snapshot, "db"),
            (SchemaSource::Snapshot, "other"),
        ]
    );
    // Two of one folder are told apart by their files.
    f.snapshot("db/reports.sql", create("r", &["x"]));
    let schema = f.schema();
    assert_eq!(database(&schema, "db/schema.sql").tables.len(), 1);
    assert_eq!(table_names(database(&schema, "db/reports.sql")), ["r"]);
}

#[test]
fn ways_back_are_left_out_by_name() {
    let mut f = Files::new();
    f.migration("a/0001_x.up.sql", create("a", &["x"]));
    f.migration("a/0001_x.down.sql", drop_table("a"));
    f.migration("b/0001_x/up.sql", create("b", &["x"]));
    f.migration("b/0001_x/down.sql", drop_table("b"));
    f.migration("c/V1__x.sql", create("c", &["x"]));
    f.migration("c/U1__x.sql", drop_table("c"));
    f.migration("d/001_x_up.sql", create("d", &["x"]));
    f.migration("d/001_x_down.sql", drop_table("d"));
    f.migration("e/up/001_x.sql", create("e", &["x"]));
    f.migration("e/down/001_x.sql", create("old", &["x"]));
    let schema = f.schema();
    let found: Vec<&str> = schema.databases.iter().flat_map(table_names).collect();
    assert_eq!(found, ["a", "b", "c", "d", "e"]);
    assert!(schema.databases.iter().all(|d| d.tables[0].certain));
}

#[test]
fn a_name_that_only_looks_like_a_way_back_is_read() {
    let mut f = Files::new();
    f.migration("m/001_init.sql", create("a", &["x"]));
    f.migration("m/002_scale_down.sql", add("a", "y"));
    f.migration("m/003_download.sql", add("a", "z"));
    f.migration("m/U2_albums.sql", create("u2", &["x"]));
    let db = f.only();
    assert_eq!(names(table_of(&db, "a")), ["x", "y", "z"]);
    assert_eq!(table_names(&db), ["a", "u2"]);
}

#[test]
fn a_baseline_stands_for_the_versions_it_replaces() {
    let mut f = Files::new();
    f.migration("m/B5__base.sql", create("a", &["x", "y"]));
    f.migration("m/V6__more.sql", add("a", "z"));
    let db = f.only();
    assert_eq!(names(table_of(&db, "a")), ["x", "y", "z"]);
    // With the old versions still there it says the same once more.
    f.migration("m/V1__a.sql", create("a", &["x"]));
    f.migration("m/V5__b.sql", add("a", "y"));
    let db = f.only();
    let a = table_of(&db, "a");
    assert_eq!(names(a), ["x", "y", "z"]);
    assert!(a.certain);
    assert_eq!(a.place.file, "m/V1__a.sql");
}

#[test]
fn tests_examples_and_fixtures_are_left_out_when_there_is_more() {
    let aside = [
        "tests/data/schema.sql",
        "svc/test/migrations/001_a.sql",
        "examples/shop/schema.sql",
        "pkg/testdata/schema.sql",
        "web/__fixtures__/schema.sql",
        "Shop.Tests/Migrations/001_a.sql",
    ];
    let mut f = Files::new();
    for path in aside {
        f.migration(path, create("a", &["x"]));
    }
    f.model("store/order_test.go", class("Order", "orders", &["id"], &[]));
    f.model("store/test_models.py", class("Fake", "fakes", &["id"], &[]));
    assert_eq!(f.schema().databases.len(), 7, "nothing else is there");
    f.migration("db/001_a.sql", create("real", &["x"]));
    let db = f.only();
    assert_eq!((db.name.as_str(), table_names(&db)), ("db", vec!["real"]));
}

#[test]
fn what_is_only_kept_is_left_out_when_there_is_more() {
    let kept = [
        "docs/tutorial.sql",
        "scripts/old/backup_2019.sql",
        "db/Archive/orders.sql",
        "doc/shop/schema.sql",
    ];
    let mut f = Files::new();
    for path in kept {
        f.migration(path, create("a", &["x"]));
    }
    assert_eq!(f.schema().databases.len(), 4, "nothing else is there");
    // Something of the same names that runs: an application, and a chain in one.
    f.migration("archive/migrations/001_a.sql", create("real", &["x"]));
    f.model("docs/models.py", class("Page", "pages", &["id"], &[]));
    f.migration("db/tables/backup_rules.sql", create("backup_rules", &["x"]));
    let schema = f.schema();
    let mut found: Vec<&str> = schema.databases.iter().flat_map(table_names).collect();
    found.sort();
    assert_eq!(found, ["backup_rules", "pages", "real"]);
}

#[test]
fn a_name_that_is_no_table_says_why() {
    let mut f = Files::new();
    let view = SchemaOp::View {
        name: "Active".into(),
        reads: vec!["customers".into()],
    };
    for (path, op) in [
        ("db/1.sql", create("clients", &["x"])),
        ("db/1.sql", create("jobs", &["x"])),
        ("db/1.sql", create("notes", &["x"])),
        ("db/2.sql", rename_table("clients", "customers")),
        ("db/2.sql", drop_table("jobs")),
        ("db/2.sql", view),
        ("db/2.sql", drop_table("active")),
        ("db/3.sql", drop_table("notes")),
        ("db/4.sql", create("notes", &["x"])),
        ("db/5.sql", drop_table("jobs")),
        ("tests/1.sql", create("doubles", &["x"])),
        ("tests/1.sql", create("notes", &["x"])),
    ] {
        f.migration(path, op);
    }
    let found = f.no_tables();
    let rows: Vec<String> = found
        .iter()
        .map(|n| format!("{} {:?} {}", n.name, n.why, n.place.file))
        .collect();
    assert_eq!(
        rows,
        [
            "Active View { reads: [\"customers\"] } db/2.sql",
            "clients Renamed { to: \"customers\" } db/2.sql",
            "doubles Aside tests/1.sql",
            "jobs Dropped db/5.sql",
        ]
    );
}

#[test]
fn a_name_with_test_in_it_is_not_always_a_test() {
    let mut f = Files::new();
    f.migration("m/001_init.sql", create("a", &["x"]));
    f.migration("m/002_add_test.sql", create("ab_test", &["x"]));
    f.migration("m/003_test_results.sql", create("test_results", &["x"]));
    f.step("v/ab12_add_test.py", "ab12", &[], create("labs", &["x"]));
    f.model(
        "src/main/java/com/example/shop/Order.java",
        class("Order", "orders", &["id"], &[]),
    );
    f.model("app/com/example/Item.kt", class("Item", "items", &["id"], &[]));
    f.model("src/latest/contest.ts", class("Contest", "contests", &["id"], &[]));
    let schema = f.schema();
    let mut found: Vec<&str> = schema.databases.iter().flat_map(table_names).collect();
    found.sort();
    assert_eq!(
        found,
        ["a", "ab_test", "contests", "items", "labs", "orders", "test_results"]
    );
}

#[test]
fn a_guessed_order_is_not_certain_where_it_matters() {
    // Nothing says which of the two files runs first.
    let mut f = Files::new();
    f.migration("sql/a_create.sql", create("a", &["x"]));
    f.migration("sql/a_create.sql", create("b", &["x"]));
    f.migration("sql/b_more.sql", add_key("a", index("a_x", &["x"])));
    f.migration("sql/b_more.sql", rename_column("b", "x", "y"));
    let db = f.only();
    assert!(table_of(&db, "a").certain, "an index can come at any time");
    let b = table_of(&db, "b");
    assert_eq!((names(b), b.certain), (vec!["y"], false));
}

#[test]
fn no_sites_give_no_schema() {
    let mut f = Files::new();
    f.file_of("a.sql", "shop");
    assert!(f.schema().databases.is_empty());
    f.migration("m/1_a.sql", drop_table("a"));
    f.migration("m/1_a.sql", drop_key("", "a"));
    assert!(f.schema().databases.is_empty(), "nothing is left of it");
}
