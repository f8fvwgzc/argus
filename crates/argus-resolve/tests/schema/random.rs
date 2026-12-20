//! Statements picked at random, and many of them. No input may make the replay
//! panic, give one table twice, or depend on the order it comes in.

use crate::support::*;
use argus_core::schema::{ColumnDef, KeyKind, SchemaOp, SchemaSource, TableDef};
use std::time::{Duration, Instant};

struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }

    fn some<'a>(&mut self, from: &[&'a str], most: usize) -> Vec<&'a str> {
        (0..self.below(most + 1)).map(|_| self.pick(from)).collect()
    }
}

const TABLES: &[&str] = &["a", "b", "A", "public.a", "s.a", "s.b", "c", "", "Ünü", "st"];
const COLUMNS: &[&str] = &["x", "y", "X", "z int", "ü", "", "w st", "lower(x)"];
const CLASSES: &[&str] = &["A", "B", "Base", "m.A", "n.Base", "Base<A>", "", "Other"];
const NAMES: &[&str] = &["", "", "a_pkey", "i", "I", "a_x_fkey", "b_x_idx"];

fn any_key(dice: &mut Dice) -> argus_core::schema::Key {
    let over = dice.some(COLUMNS, 2);
    let mut found = match dice.below(6) {
        0 => primary(&over),
        1 => foreign(&over, dice.pick(TABLES), &dice.some(COLUMNS, 1)),
        2 => foreign_to_class(&over, dice.pick(CLASSES)),
        3 => key(KeyKind::Unique, "", &over),
        4 => key(KeyKind::Check, "", &over),
        _ => index("", &over),
    };
    found.name = dice.pick(NAMES).to_string();
    if dice.below(4) == 0 {
        found.condition = "x > 0 AND y = 'x'".into();
    }
    found.guessed = dice.below(4) == 0;
    found
}

fn any_op(dice: &mut Dice) -> SchemaOp {
    let table = dice.pick(TABLES);
    let text = |t: &str| t.to_string();
    match dice.below(26) {
        0..=5 => {
            let columns = dice.some(COLUMNS, 4);
            SchemaOp::CreateTable(TableDef {
                type_name: text(dice.pick(CLASSES)),
                includes: dice.some(CLASSES, 2).into_iter().map(text).collect(),
                keys: (0..dice.below(3)).map(|_| any_key(dice)).collect(),
                if_missing: dice.below(3) == 0,
                ..crate::support::table(table, &columns)
            })
        }
        6 => drop_table(table),
        7 | 8 => rename_table(table, dice.pick(TABLES)),
        9 | 10 => add(table, dice.pick(COLUMNS)),
        11 => drop_column(table, dice.pick(COLUMNS)),
        12 | 13 => rename_column(table, dice.pick(COLUMNS), dice.pick(COLUMNS)),
        14 => change_type(table, dice.pick(COLUMNS), dice.pick(&["int", "st", "st[]"])),
        15 | 16 => add_key(table, any_key(dice)),
        17 => drop_key(dice.pick(&["", "a", "b"]), dice.pick(NAMES)),
        18 => create_enum(dice.pick(&["st", "St", "c", ""]), &dice.some(&["p", "q"], 2)),
        19 => SchemaOp::AddEnumValue {
            name: text(dice.pick(&["st", "c"])),
            value: "r".into(),
        },
        20 => SchemaOp::DropEnum { name: "st".into() },
        21 => SchemaOp::Comment {
            table: text(table),
            column: text(dice.pick(COLUMNS)),
            text: "said".into(),
        },
        22 => mixin(dice.pick(CLASSES), &dice.some(COLUMNS, 3), &dice.some(CLASSES, 2)),
        23 => of_type(dice.pick(CLASSES), &dice.some(COLUMNS, 2), vec![any_key(dice)]),
        24 => SchemaOp::default(),
        _ => unread(table, "a block"),
    }
}

#[test]
fn any_statements_in_any_files_give_a_schema_that_holds() {
    let paths = [
        "db/migrations/V1__a.sql",
        "db/migrations/V2__b.sql",
        "db/migrations/R__c.sql",
        "db/migrations/B1__d.sql",
        "db/migrations/late.sql",
        "db/migrations/V2__b.down.sql",
        "m/migrations/0001_a.py",
        "m/migrations/0002_b.py",
        "m/migrations/0003_c.py",
        "db/schema.sql",
        "db/schema.prisma",
        "m/a.py",
        "m/n/b.py",
        "n/c.java",
        "n/o/d.java",
        "tests/e.py",
        "x",
    ];
    for seed in 0..400u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 1);
        let mut f = Files::new();
        for path in &paths {
            f.file_of(path, if path.starts_with('n') { "n" } else { "m" });
        }
        for _ in 0..dice.below(60) {
            let path = paths[dice.below(paths.len())];
            let source = match path {
                p if p.contains("migrations/") => SchemaSource::Migration,
                p if p.contains("schema.") => SchemaSource::Snapshot,
                _ => SchemaSource::Model,
            };
            let op = any_op(&mut dice);
            let site = f.site(path, source, op);
            site.certain = dice.below(5) > 0;
            if path.starts_with("m/migrations") {
                site.step = dice.pick(&["", "p", "q", "r"]).into();
                site.after = dice
                    .some(&["p", "q", "r", "gone"], 2)
                    .iter()
                    .map(|s| s.to_string())
                    .collect();
            }
        }
        f.schema();
    }
}

/// Every site that says nothing uncertain, replayed in a chain that says the
/// order, leaves only certain tables; one that is uncertain never adds one.
#[test]
fn nothing_certain_comes_from_what_is_not() {
    for seed in 0..200u64 {
        let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) + 7);
        let mut f = Files::new();
        for n in 0..dice.below(40) {
            let op = any_op(&mut dice);
            f.migration(&format!("m/{n:03}_x.sql"), op).certain = false;
        }
        for db in &f.schema().databases {
            assert!(db.tables.iter().all(|t| !t.certain), "{db:#?}");
        }
    }
}

/// Far more than it takes on a busy machine, and far less than a search of all
/// sites for each site would take with the numbers below.
const ENOUGH: Duration = Duration::from_secs(5);

fn quick(what: &str, f: &Files) -> argus_core::schema::Schema {
    let start = Instant::now();
    let found = argus_resolve::schema(&f.files, &f.sites);
    let took = start.elapsed();
    assert!(took < ENOUGH, "{what}: {took:?} for {} sites", f.sites.len());
    check(&found);
    found
}

/// `Files::file_of` looks through all files, which is too slow here.
fn many(count: usize, source: SchemaSource, site: impl Fn(usize) -> (String, SchemaOp)) -> Files {
    let mut f = Files::new();
    f.site("seed", source, SchemaOp::DropEnum { name: "none".into() });
    let (file, first) = (f.files.remove(0), f.sites.remove(0));
    let mut paths = std::collections::BTreeSet::new();
    for n in 0..count {
        let (path, op) = site(n);
        if paths.insert(path.clone()) {
            f.files.push(argus_core::FileRec {
                id: argus_core::file_id(&path),
                path: path.clone(),
                lang: if path.ends_with(".py") { "python" } else { "" }.into(),
                ..file.clone()
            });
        }
        f.sites.push(argus_core::schema::SchemaSite {
            id: format!("{n}"),
            file_path: path,
            line: n as i64,
            end_line: n as i64,
            seq: n as i64,
            op,
            ..first.clone()
        });
    }
    f
}

#[test]
fn five_thousand_sites_are_quick_whatever_they_say() {
    const N: usize = 5000;
    let in_chain = |n: usize| format!("m/{n:05}_x.sql");

    let f = many(N, SchemaSource::Migration, |n| {
        let op = match n % 5 {
            0 => create_with(
                &format!("t{}", n / 5),
                &["id", "other"],
                vec![foreign(&["other"], &format!("t{}", n / 10), &["id"])],
            ),
            1 => add(&format!("t{}", n / 5), "more int"),
            2 => rename_column(&format!("t{}", n / 5), "id", "key"),
            3 => add_key(&format!("t{}", n / 5), index(&format!("i{n}"), &["more"])),
            _ => drop_key("", &format!("i{}", n - 1)),
        };
        (in_chain(n), op)
    });
    let found = quick("many tables", &f);
    assert_eq!(found.databases[0].tables.len(), N / 5);
    assert!(found.databases[0].tables.iter().all(|t| t.certain && t.keys.len() == 1));

    let f = many(N, SchemaSource::Migration, |n| {
        let op = match n {
            0 => create("t", &["id"]),
            _ if n < N / 2 => add("t", &format!("c{n}")),
            _ => add_key("t", index("", &[&format!("c{}", n + 1 - N / 2)])),
        };
        (in_chain(n), op)
    });
    assert_eq!(quick("one wide table", &f).databases[0].tables[0].columns.len(), N / 2);

    let f = many(N, SchemaSource::Migration, |n| {
        let op = match n {
            0 => create("t", &["id", "x"]),
            _ if n < N / 2 => add_key("t", index(&format!("i{n}"), &["lower(x) || 'x'"])),
            _ if n % 2 == 0 => rename_column("t", "x", "y"),
            _ => rename_column("t", "y", "x"),
        };
        (in_chain(n), op)
    });
    quick("one column of many keys", &f);

    let f = many(N, SchemaSource::Migration, |n| {
        let op = match n {
            0 => create("hub", &["id"]),
            _ if n < N / 2 => create_with(&format!("t{n}"), &["h"], vec![foreign(&["h"], "hub", &["id"])]),
            _ if n % 3 == 0 => drop_table("hub"),
            _ if n % 3 == 1 => create("hub", &["id"]),
            _ => rename_table("hub", "hub"),
        };
        (in_chain(n), op)
    });
    quick("one table that all refer to", &f);

    let f = many(N, SchemaSource::Migration, |n| {
        let name = |n: usize| format!("s{n}.t");
        let op = match n {
            _ if n < N / 2 => create_with(&name(n), &["x"], vec![index("same", &["x"])]),
            _ if n % 2 == 0 => add("t", "y"),
            _ => drop_key("", "same"),
        };
        (in_chain(n), op)
    });
    quick("one name in many schemas", &f);

    let f = many(N, SchemaSource::Model, |n| {
        let folder = format!("a{}/b{}/c{n}", n % 7, n % 50);
        let op = match n % 2 {
            0 => mixin("Base", &["id"], &["Base"]),
            _ => class("Item", "items", &["x"], &["Base"]),
        };
        (format!("{folder}/m.py"), op)
    });
    quick("one class name in many folders", &f);

    let f = many(N, SchemaSource::Model, |n| {
        let op = match n % 2 {
            0 => class(&format!("C{n}"), &format!("t{n}"), &["x"], &[]),
            _ => add_key(
                &format!("C{}", n - 1),
                foreign_to_class(&["x"], &format!("C{}", (n * 7) % N / 2 * 2)),
            ),
        };
        ("m/all.py".to_string(), op)
    });
    let found = quick("many classes that refer to each other", &f);
    assert!(found.databases[0].tables.iter().all(|t| t.certain && t.keys.len() == 1));

    let mut f = many(N, SchemaSource::Migration, |n| {
        (format!("m/{n}.py"), add("t", &format!("c{n}")))
    });
    for (n, site) in f.sites.iter_mut().enumerate() {
        // A chain against the numbers of the files.
        site.step = format!("s{n}");
        site.after = vec![format!("s{}", n + 1)];
    }
    let found = quick("a chain of steps", &f);
    assert_eq!(found.databases[0].tables[0].columns[0].name, format!("c{}", N - 1));

    let deep = "d/".repeat(50);
    let f = many(N, SchemaSource::Snapshot, |n| {
        let column = ColumnDef {
            name: "x".repeat(n % 200 + 1),
            ..ColumnDef::default()
        };
        let op = SchemaOp::CreateTable(TableDef {
            columns: vec![column],
            ..crate::support::table(&format!("t{n}"), &[])
        });
        (format!("{deep}{n}.sql"), op)
    });
    assert_eq!(quick("many snapshots deep down", &f).databases.len(), N);
}
