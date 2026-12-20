//! What the readers, the resolver and the store say together about databases,
//! from files to the text of `argus schema`.
use argus_retrieve::schema::{known, render_table, render_tables, Known};
use argus_retrieve::{index_repo, IndexOptions};
use argus_store::Store;

/// What is known about a repository of these files.
fn of(files: &[(&str, &str)]) -> Known {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    known(&store, true).unwrap()
}

/// `database/table` of each table.
fn tables(known: &Known) -> Vec<String> {
    let of_each = known.databases();
    of_each
        .flat_map(|d| d.tables.iter().map(|t| format!("{}/{}", d.name, t.name)))
        .collect()
}

#[test]
fn a_table_that_only_a_test_makes_is_none_of_the_program() {
    let real = (
        "shop/migrations/1_init.sql",
        "CREATE TABLE orders (id bigint PRIMARY KEY);\n",
    );
    let makes = "CREATE TABLE scratch (id int)";
    let in_tests = [
        (
            "shop/tests/test_orders.py",
            format!("def test_orders(db):\n    db.execute(\"{makes}\")\n"),
        ),
        (
            "shop/test_models.py",
            "from django.db import models\n\n\nclass Scratch(models.Model):\n    name = models.TextField()\n".to_string(),
        ),
        (
            "shop/store_test.go",
            format!(
                "package shop\n\nimport (\n\t\"database/sql\"\n\t\"testing\"\n)\n\nfunc TestStore(t *testing.T) {{\n\
                 \tdb, _ := sql.Open(\"sqlite\", \"\")\n\tdb.Exec(\"{makes}\")\n}}\n"
            ),
        ),
        (
            "shop/store.test.ts",
            format!("test(\"orders\", async () => {{\n  await db.query(\"{makes}\");\n}});\n"),
        ),
        (
            "shop/src/test/java/shop/StoreTest.java",
            "package shop;\n\nimport jakarta.persistence.*;\n\n@Entity\n@Table(name = \"scratch\")\nclass Scratch {\n  \
             @Id Long id;\n}\n"
            .to_string(),
        ),
        (
            "shop/src/test/kotlin/shop/ScratchTest.kt",
            "package shop\n\nimport jakarta.persistence.*\n\n@Entity\n@Table(name = \"scratch\")\nclass Scratch(@Id val \
             id: Long)\n"
            .to_string(),
        ),
        (
            "Shop.Tests/ScratchContext.cs",
            "using Microsoft.EntityFrameworkCore;\n\nnamespace Shop.Tests;\n\npublic class Scratch { public int Id { get; \
             set; } }\n\npublic class ScratchContext : DbContext\n{\n    public DbSet<Scratch> Scratches { get; set; }\n}\n"
            .to_string(),
        ),
        (
            "shop/src/store.rs",
            format!(
                "pub fn open() {{}}\n\n#[cfg(test)]\nmod tests {{\n    #[test]\n    fn opens() {{\n        \
                 sqlx::query(\"{makes}\").execute(&db);\n    }}\n}}\n"
            ),
        ),
        ("shop/src/test/resources/schema.sql", format!("{makes};\n")),
    ];
    for (path, text) in &in_tests {
        let known = of(&[real, (path, text)]);
        assert_eq!(tables(&known), ["shop/migrations/orders"], "{path}");
    }
}

/// A foreign key leads out of its database only into one that the service
/// works with too, and the text says what the graph says.
#[test]
fn a_foreign_key_leads_to_no_table_of_another_service() {
    let orders = "CREATE TABLE orders (id bigint, customer bigint REFERENCES customers (id));\n";
    let customers = "CREATE TABLE customers (id bigint);\n";
    let code = "def ping():\n    return 1\n";
    let apart = of(&[
        ("orders/migrations/1_init.sql", orders),
        ("orders/app.py", code),
        ("people/migrations/1_init.sql", customers),
        ("people/app.py", code),
    ]);
    assert!(apart.links.is_empty());
    assert!(apart.find("customers")[0].referred_to_by.is_empty());
    assert_eq!(apart.find("orders")[0].not_described, ["customers"]);
    let text = render_table(&apart.find("orders")[0]);
    assert!(
        text.contains("customers(id) (not certain: no file describes this table in its own database)"),
        "{text}"
    );

    let together = of(&[
        ("shop/orders/migrations/1_init.sql", orders),
        ("shop/people/migrations/1_init.sql", customers),
        ("shop/app.py", code),
    ]);
    assert_eq!(together.links.len(), 1, "{}", render_tables(&together));
    assert_eq!(together.find("customers")[0].referred_to_by[0].table, "orders");
    assert!(together.find("orders")[0].not_described.is_empty());
}
