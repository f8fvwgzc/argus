//! Statements about the schema inside strings: migrations written in Go and a
//! schema kept in a constant. What they say is read by [`crate::ddl`].

use super::imports::Library;
use super::texts::{Use, Written};
use super::walk::Reader;
use super::Site;
use crate::ddl::{self, Statement};
use crate::facts::{template_key, Piece};
use crate::sites::takes_away;
use argus_core::schema::SchemaSource;

impl<'a> Reader<'a> {
    /// What the strings of the file say about the schema.
    pub(super) fn statements(&self) -> Vec<Site> {
        let mut out = Vec::new();
        for text in self.texts.iter().filter(|t| self.is_about_schema(t)) {
            for statement in ddl::statements(&template_key(&text.pieces), text.lines.0) {
                // The lines of a text in quotes are not those of the file.
                let statement = match text.raw {
                    true => statement,
                    false => Statement {
                        lines: text.lines,
                        ..statement.within(text.lines)
                    },
                };
                let source = self.source_of(text);
                // A function that drops a table can be the one that empties a test.
                let is_step = source == SchemaSource::Migration || !takes_away(&statement.op);
                out.push(Site {
                    start: text.start,
                    lines: statement.lines,
                    owner: text.owner.id.clone(),
                    source,
                    certain: statement.certain && is_step && Self::always_runs(text),
                    op: statement.op,
                });
            }
        }
        out
    }

    /// Nothing in it is open, and it stands behind no condition.
    fn always_runs(text: &Written<'a>) -> bool {
        let is_known = text.pieces.iter().all(|p| matches!(p, Piece::Text(_)));
        is_known && !text.conditional && text.is_whole()
    }

    /// Whether a string is to be read for the schema: not when it was printed, is
    /// a part of a longer one, or takes a migration back.
    fn is_about_schema(&self, text: &Written<'a>) -> bool {
        let used = matches!(text.used, Use::Open | Use::Run);
        let runs = self.types.imports.has_sql() || text.top_level;
        used && runs && !text.down && !self.down_functions.contains(text.function) && text.names_schema()
    }

    /// A migration changes what is there; a schema in one piece is the whole of it.
    fn source_of(&self, text: &Written<'a>) -> SchemaSource {
        let says = |name: &str| name.to_ascii_lowercase().contains("migrat");
        if self.has(Library::Migrations) || says(self.path) || says(text.function) || says(text.variable) {
            SchemaSource::Migration
        } else {
            SchemaSource::Snapshot
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::stacks::go::read_file;
    use crate::stacks::Source;
    use argus_core::schema::SchemaSource;

    /// The strings of a file that go to the reader of statements: the first
    /// line, the source, whether it is certain, and the text.
    fn about_schema(path: &str, text: &str) -> Vec<(i64, SchemaSource, bool, String)> {
        let parsed = crate::parse_file(path, "shop", text.as_bytes(), "h").unwrap().unwrap();
        let mut parser = tree_sitter::Parser::new();
        parser.set_language(&tree_sitter_go::LANGUAGE.into()).unwrap();
        let tree = parser.parse(text, None).unwrap();
        let src = Source {
            path,
            lang: argus_core::lang::GO,
            text,
            root: tree.root_node(),
            symbols: &parsed.symbols,
        };
        let reader = read_file(&src).unwrap();
        let texts = reader.texts.iter().filter(|t| reader.is_about_schema(t));
        texts
            .map(|t| {
                let text = crate::facts::template_key(&t.pieces);
                let certain = super::Reader::always_runs(t);
                (t.lines.0, reader.source_of(t), certain, text)
            })
            .collect()
    }

    #[test]
    fn a_migration_in_go_is_read_without_its_way_back() {
        let found = about_schema(
            "shop/migrations/001_orders.go",
            r#"package migrations

import (
	"database/sql"

	"github.com/pressly/goose/v3"
)

func init() {
	goose.AddMigrationContext(upOrders, removeOrders)
	goose.AddMigration(func(tx *sql.Tx) error {
		_, err := tx.Exec("ALTER TABLE orders ADD COLUMN note text")
		return err
	}, func(tx *sql.Tx) error {
		_, err := tx.Exec("ALTER TABLE orders DROP COLUMN note")
		return err
	})
}

func upOrders(ctx context.Context, tx *sql.Tx) error {
	_, err := tx.ExecContext(ctx, `
		CREATE TABLE orders (id bigint)`)
	if old {
		tx.ExecContext(ctx, "DROP TABLE carts")
	}
	fmt.Println("CREATE TABLE printed (id int)")
	return err
}

func removeOrders(ctx context.Context, tx *sql.Tx) error {
	_, err := tx.ExecContext(ctx, "DROP TABLE orders")
	return err
}

func downMore(tx *sql.Tx) {
	tx.Exec("DROP TABLE more")
}
"#,
        );
        let migration = SchemaSource::Migration;
        assert_eq!(
            found,
            [
                (
                    12,
                    migration,
                    true,
                    "ALTER TABLE orders ADD COLUMN note text".to_string()
                ),
                (21, migration, true, "\n\t\tCREATE TABLE orders (id bigint)".to_string()),
                (24, migration, false, "DROP TABLE carts".to_string()),
            ]
        );
    }

    #[test]
    fn a_schema_in_a_constant_needs_no_import() {
        let found = about_schema(
            "shop/schema.go",
            r#"package shop

// CREATE TABLE in_a_comment (id int)
const schema = `CREATE TABLE a (id int);`

var tables = []string{
	"CREATE TABLE b (id int)",
	"CREATE TABLE " + name + " (id int)",
}

const text = "create an order"

var migrations = []string{"ALTER TABLE a ADD b int"}

func f() string {
	return "CREATE TABLE c (id int)"
}
"#,
        );
        let snapshot = SchemaSource::Snapshot;
        assert_eq!(
            found,
            [
                (4, snapshot, true, "CREATE TABLE a (id int);".to_string()),
                (7, snapshot, true, "CREATE TABLE b (id int)".to_string()),
                (8, snapshot, false, "CREATE TABLE ${name} (id int)".to_string()),
                (11, snapshot, true, "create an order".to_string()),
                (13, SchemaSource::Migration, true, "ALTER TABLE a ADD b int".to_string()),
            ]
        );
    }
}
