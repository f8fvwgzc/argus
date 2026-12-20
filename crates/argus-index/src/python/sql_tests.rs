//! Which tables the SQL of a Python file uses. Every project here is invented.

use super::tests::parse;
use argus_core::{described, fact, ParsedFile};

/// Tables read and written, in the order of the lines: `r books @count`, with
/// what the use depends on behind it. A `?` in front is a use that is not certain.
fn tables_of(parsed: &ParsedFile) -> Vec<String> {
    let of_kind = |kind: &str| kind == fact::DB_READ || kind == fact::DB_WRITE;
    let mut found: Vec<_> = parsed.facts.iter().filter(|f| of_kind(&f.kind)).collect();
    found.sort_by_key(|f| (f.line, f.kind == fact::DB_READ));
    let shown = found.iter().map(|f| {
        let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
        let guess = if f.literal { "" } else { "?" };
        let way = if f.kind == fact::DB_WRITE { "w" } else { "r" };
        let depends = match f.detail.as_str() {
            "" => "",
            described::SURE => " sure",
            described::COUNTS => " counts",
            other => panic!("{other}"),
        };
        format!("{guess}{way} {} @{}{depends}", f.key, owner.name)
    });
    shown.collect()
}

fn tables(source: &str) -> Vec<String> {
    tables_of(&parse("shop/store.py", source))
}

/// The tables of a statement in a function of a file that imports a library.
fn of_statement(statement: &str) -> String {
    let body = statement.replace('\n', "\n    ");
    let found = tables(&format!("import sqlite3\n\ndef use(cur, schema):\n    {body}\n"));
    found.join(", ").replace(" @use", "")
}

#[test]
fn a_call_with_one_text_names_the_table() {
    for (statement, expected) in [
        (
            "cur.execute(f\"UPDATE {table('loans')} SET due = 1\")",
            "?w loans counts",
        ),
        (
            "cur.execute(f\"SELECT 1 FROM {t('books')} b JOIN {t('loans')} l ON l.book = b.id\")",
            "?r books counts, ?r loans counts",
        ),
        (
            "cur.execute(f\"DELETE FROM {name_of(kind='table', name='loans')}\")",
            "",
        ),
        (
            "cur.execute(f\"DELETE FROM {table(prefix, 'loans')}\")",
            "?w loans counts",
        ),
        ("cur.execute(f\"DELETE FROM {table('shop', 'loans')}\")", ""),
        ("cur.execute(f\"DELETE FROM {table()}\")", ""),
        ("cur.execute(f\"DELETE FROM {table(schema)}\")", ""),
        // A value is no table, whatever it is called with.
        (
            "cur.execute(f\"SELECT 1 FROM loans WHERE state = {quote('open')}\")",
            "r loans",
        ),
        ("cur.execute(f\"SELECT {column('due')} FROM loans\")", "r loans"),
        // Part of a name is not the name.
        ("cur.execute(f\"DELETE FROM old_{table('loans')}\")", ""),
    ] {
        assert_eq!(of_statement(statement), expected, "{statement}");
    }
}

#[test]
fn values_of_format_and_percent_name_the_table() {
    for (statement, expected) in [
        (
            "cur.execute(\"SELECT 1 FROM {}\".format(t('books')))",
            "?r books counts",
        ),
        (
            "cur.execute(\"SELECT {} FROM {} b, {} l\".format('id', t('books'), t('loans')))",
            "?r books counts, ?r loans counts",
        ),
        (
            "cur.execute(\"INSERT INTO {1} SELECT '{{}}' FROM {0}\".format(t('books'), t('loans')))",
            "?w loans counts, ?r books counts",
        ),
        (
            "cur.execute(\"SELECT 1 FROM {books}\".format(books=t('books')))",
            "?r books counts",
        ),
        ("cur.execute(\"DELETE FROM %s\" % t('loans'))", "?w loans counts"),
        (
            "cur.execute(\"DELETE FROM %s WHERE note LIKE '%%%s'\" % (t('loans'), end))",
            "?w loans counts",
        ),
        (
            "cur.execute(\"UPDATE %(loans)s SET due = %(due)s\" % {'loans': t('loans'), 'due': 1})",
            "?w loans counts",
        ),
        // Asked of something else, the placeholder is for a value of the database.
        ("cur.execute(\"SELECT 1 FROM books WHERE id = %s\", (book,))", "r books"),
        ("cur.execute(\"SELECT 1 FROM %s\" % pair)", ""),
        ("cur.execute(\"SELECT 1 FROM {}\".format(*names))", ""),
    ] {
        assert_eq!(of_statement(statement), expected, "{statement}");
    }
}

#[test]
fn a_name_in_between_is_followed() {
    let found = tables(
        r#"
import sqlite3

BOOKS = "books"
KEPT = ("loans", "wishes")
TABLES = {"reader": "readers", "fee": "fees"}

class Store:
    LOANS = "loans"
    prefix = "shop_"

    def __init__(self, schema):
        self.books = table("books")
        self.kind = "wishes"
        self.kind = schema

    def count(self, cur):
        cur.execute(f"SELECT count(*) FROM {self.books}")

    def lend(self, cur):
        cur.execute(f"INSERT INTO {self.LOANS} (id) VALUES (1)")
        cur.execute(f"DELETE FROM {Store.LOANS}")

    def unclear(self, cur):
        cur.execute(f"SELECT 1 FROM {self.kind}")
        cur.execute(f"SELECT 1 FROM {self.prefix}")

def local(cur):
    books = t("books")
    loans: str = t("loans")
    cur.execute(f"SELECT 1 FROM {books} JOIN {loans} ON true")

def constant(cur):
    cur.execute(f"SELECT 1 FROM {BOOKS}")

def twice(cur, old):
    books = t("books")
    books = old
    cur.execute(f"SELECT 1 FROM {books}")

def parameter(cur, BOOKS):
    cur.execute(f"SELECT 1 FROM {BOOKS}")

def by_key(cur):
    cur.execute(f"SELECT 1 FROM {TABLES['reader']}")

def each(cur):
    for name in KEPT:
        cur.execute(f"DELETE FROM {name}")
    cur.execute(f"DELETE FROM {name}")

def each_pair(cur):
    for name, key in [("books", "id"), ("loans", "book_id")]:
        cur.execute(f"SELECT {key} FROM {name}")

def each_unknown(cur, names):
    for name in names:
        cur.execute(f"DELETE FROM {name}")

def comprehension(cur):
    return [cur.execute(f"SELECT 1 FROM {table(name)}") for name in TABLES.values()]
"#,
    );
    assert_eq!(
        found,
        [
            "?r books @count counts",
            "?w loans @lend",
            "?w loans @lend",
            // Counts only when the project has a table with the name "shop_".
            "?r shop_ @unclear",
            "?r books @local counts",
            "?r loans @local counts",
            "?r books @constant",
            "?r readers @by_key counts",
            "?w loans @each counts",
            "?w wishes @each counts",
            "?r books @each_pair counts",
            "?r loans @each_pair counts",
            "?r readers @comprehension counts",
            "?r fees @comprehension counts",
        ]
    );
}

#[test]
fn a_schema_that_is_put_in_leaves_the_table() {
    for (statement, expected) in [
        ("cur.execute(f\"SELECT 1 FROM {schema}.books\")", "?r books"),
        ("cur.execute(f'SELECT 1 FROM \"{self.schema}\".books')", "?r books"),
        ("cur.execute(f'SELECT 1 FROM \"{schema}\".\"books\"')", "?r books"),
        ("cur.execute(\"DELETE FROM {}.loans\".format(schema))", "?w loans"),
        ("cur.execute(\"DELETE FROM %s.loans\" % schema)", "?w loans"),
        ("query = f\"SELECT 1 FROM {schema}.books\"", "?r books"),
        // In between, and as a name of its own.
        (
            "books = f\"{schema}.books\"\ncur.execute(f\"DELETE FROM {books}\")",
            "?w books counts",
        ),
        // The name of the table itself is open.
        ("cur.execute(f\"SELECT 1 FROM {schema}.{name}\")", ""),
        // A column of a row is no table.
        ("cur.execute(f\"SELECT {b}.id FROM books\")", "r books"),
    ] {
        assert_eq!(of_statement(statement), expected, "{statement}");
    }
}

#[test]
fn long_statements_work_with_holes_in_them() {
    let found = tables(
        r#"
import textwrap
from sqlalchemy import text

def late(session):
    return session.execute(text(f"""
        WITH late AS (
            SELECT book_id FROM {t('loans')} WHERE due < now()
        )
        SELECT * FROM {t('books')} b JOIN late ON late.book_id = b.id
    """))

def keep(session):
    session.execute(text(textwrap.dedent("""
        INSERT INTO {books} (id) VALUES (:id)
        ON CONFLICT (id) DO UPDATE SET seen = now()
    """).format(books=t("books"))))

def move(session):
    session.execute(
        text(
            f"UPDATE {t('loans')} l "
            f"SET due = b.due FROM {t('books')} b "
            "WHERE b.id = l.book_id"
        )
    )

def clean(session):
    session.execute(text("DELETE FROM " + t("loans") + " l USING " + t("books") + " b WHERE b.id = l.book_id"))
"#,
    );
    assert_eq!(
        found,
        [
            "?r loans @late counts",
            "?r books @late counts",
            "?w books @keep counts",
            "?w loans @move counts",
            "?r books @move counts",
            "?w loans @clean counts",
            "?r books @clean counts",
        ]
    );
}

#[test]
fn the_function_that_holds_the_text_uses_the_table() {
    let found = tables(
        r#"
import sqlite3

LATE = "SELECT 1 FROM {} WHERE due < 1"

def late_sql(schema):
    return f"SELECT 1 FROM {schema}.loans JOIN {t('books')} ON true"

def late(cur, schema):
    cur.execute(late_sql(schema))

def from_constant(cur):
    cur.execute(LATE.format(t("loans")))
    cur.execute(LATE.format(anything))
"#,
    );
    assert_eq!(
        found,
        [
            "?r loans @late_sql",
            "?r books @late_sql counts",
            "?r loans @from_constant counts",
        ]
    );
}

#[test]
fn a_function_of_another_file_is_a_maybe() {
    let found = tables(
        r#"
from .database import execute_with_retry

async def direct(conn):
    await conn.fetch("SELECT 1 FROM books")

async def helper(conn):
    await execute_with_retry(conn, "DELETE FROM loans WHERE id = $1", 1)

class Store:
    def own(self):
        self._run("UPDATE books SET seen = 1")
        self.db.execute_all(self.conn, "DELETE FROM wishes")

def text_only(conn):
    log.debug("DELETE FROM loans")
    raise ValueError("SELECT 1 FROM loans")
"#,
    );
    assert_eq!(
        found,
        [
            "r books @direct sure",
            "?w loans @helper",
            "w books @own sure",
            "?w wishes @own",
        ]
    );
    // With the library in the same file nothing has to vouch for the name.
    assert_eq!(of_statement("cur.execute(\"DELETE FROM loans\")"), "w loans");
    assert_eq!(
        of_statement("execute_with_retry(cur, \"DELETE FROM loans\")"),
        "?w loans"
    );
}

#[test]
fn a_class_without_bases_gives_its_names_to_others() {
    let found = tables(
        r#"
import sqlite3

class Names:
    TABLE = "books"

class Open(Elsewhere):
    TABLE = "loans"

class Store(Names):
    def clear(self, conn):
        conn.execute(f"DELETE FROM {self.TABLE}")

class Late(Open):
    def clear(self, conn):
        conn.execute(f"DELETE FROM {self.TABLE}")
"#,
    );
    assert_eq!(found, ["?w books @clear", "?w loans @clear"]);
}

#[test]
fn a_message_about_a_statement_uses_no_table() {
    for (statement, expected) in [
        ("raise ValueError(f\"INSERT INTO {t('books')} failed\")", ""),
        ("return LookupError(f\"INSERT INTO {t('books')} failed\")", ""),
        ("log.info(f\"INSERT INTO {t('books')}\")", ""),
        ("logger.info(\"Delete from cart: %s\", cart)", ""),
        // A text that is kept can be run by somebody else.
        ("statement = f\"INSERT INTO {t('books')}\"", "?w books counts"),
        (
            "statement = f\"DELETE FROM {t('books')}\"\nlog.info(statement)\ncur.execute(statement)",
            "?w books counts",
        ),
    ] {
        assert_eq!(of_statement(statement), expected, "{statement}");
    }
    // A constant names a table that nobody describes only when the text runs.
    let found = tables(
        r#"
import sqlite3

class Worker:
    QUEUE = "mails"

    def keep(self):
        self.text = f"INSERT INTO {self.QUEUE} VALUES (1)"

    def add(self, conn):
        conn.execute(f"INSERT INTO {self.QUEUE} VALUES (1)")
"#,
    );
    assert_eq!(found, ["?w mails @keep counts", "?w mails @add"]);
}

#[test]
fn a_table_is_named_in_other_plain_ways() {
    for (statement, expected) in [
        (
            "cur.execute(sql.SQL('DELETE FROM {}').format(sql.Identifier('public', 'books')))",
            "?w public.books counts",
        ),
        (
            "cur.execute(sql.SQL('DELETE FROM {}').format(sql.Identifier(schema, 'books')))",
            "?w books counts",
        ),
        (
            "table = '%s.%s' % (schema, 'books')\ncur.execute(f'DELETE FROM {table}')",
            "?w books counts",
        ),
        (
            "table = '{}.{}'.format('shop', 'books')\ncur.execute(f'DELETE FROM {table}')",
            "?w shop.books counts",
        ),
        (
            "table = '%s_%s' % (schema, 'books')\ncur.execute(f'DELETE FROM {table}')",
            "",
        ),
        (
            "books = db.table('books') if schema else db.own_table('books')\ncur.execute(f'DELETE FROM {books}')",
            "?w books counts",
        ),
        (
            "books = db.table('books') if schema else None\ncur.execute(f'DELETE FROM {books}')",
            "?w books counts",
        ),
        (
            "text = 'DELETE FROM {}'\ntext = text.format(db.table('books'))\ncur.execute(text)",
            "?w books counts",
        ),
        // Two texts, and nobody says which of them it is.
        (
            "text = 'DELETE FROM {}'\ntext = other()\ncur.execute(text.format(db.table('books')))",
            "",
        ),
    ] {
        assert_eq!(of_statement(statement), expected, "{statement}");
    }
    let found = tables(
        r#"
import sqlite3
from enum import Enum

class Names(Enum):
    BOOKS = "books"

def clear(conn, name):
    conn.execute(f"DELETE FROM {Names.BOOKS.value}")
    conn.execute(f"DELETE FROM {name.value}")
    conn.execute(f"DELETE FROM {Names.BOOKS.name}")
"#,
    );
    assert_eq!(found, ["?w books @clear counts"]);
}

#[test]
fn a_word_of_many_things_does_not_run_a_statement_for_sure() {
    let source = r#"
def answer(parser, db, get_connection):
    parser.run("SELECT 1 FROM books")
    db.run("SELECT 1 FROM loans")
    get_connection().run("SELECT 1 FROM fees")
    parser.execute("SELECT 1 FROM wishes")
"#;
    let found = [
        "?r books @answer",
        "r loans @answer sure",
        "r fees @answer sure",
        "r wishes @answer sure",
    ];
    assert_eq!(tables(source), found);
    let found = [
        "r books @answer",
        "r loans @answer",
        "r fees @answer",
        "r wishes @answer",
    ];
    assert_eq!(tables(&format!("import sqlite3\n{source}")), found);
}
