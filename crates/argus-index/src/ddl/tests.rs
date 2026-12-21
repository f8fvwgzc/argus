use super::*;
use argus_core::schema::{ColumnDef, Key, KeyKind};

/// A column on one line: `name type`, `!` not null, `?` null allowed, `auto`
/// filled by the database, `=default`, `~` not certain, `'comment'`.
fn column(c: &ColumnDef) -> String {
    let mut s = c.name.clone();
    if !c.data_type.is_empty() {
        s += &format!(" {}", c.data_type);
    }
    s += match c.nullable {
        Some(false) => " !",
        Some(true) => " ?",
        None => "",
    };
    if c.generated {
        s += " auto";
    }
    if let Some(d) = &c.default {
        s += &format!(" ={d}");
    }
    if !c.certain {
        s += " ~";
    }
    if !c.comment.is_empty() {
        s += &format!(" '{}'", c.comment);
    }
    s
}

fn key(k: &Key) -> String {
    let kind = match k.kind {
        KeyKind::Primary => "primary",
        KeyKind::Unique => "unique",
        KeyKind::Foreign => "foreign",
        KeyKind::Index => "index",
        KeyKind::Check => "check",
    };
    let mut s = kind.to_string();
    if !k.name.is_empty() {
        s += &format!(" {}", k.name);
    }
    s += &format!("({})", k.columns.join(", "));
    if let Some(r) = &k.to {
        s += &format!(" -> {}({})", r.table, r.columns.join(", "));
        if !r.on_delete.is_empty() {
            s += &format!(" {}", r.on_delete);
        }
        assert!(!r.by_type);
    }
    if !k.condition.is_empty() {
        s += &format!(" if {}", k.condition);
    }
    s
}

fn show(s: &Statement) -> String {
    let text = match &s.op {
        SchemaOp::CreateTable(t) => {
            let mut s = format!("create {}", t.name);
            if t.if_missing {
                s += " if missing";
            }
            let mut inside: Vec<String> = t.columns.iter().map(column).collect();
            inside.extend(t.keys.iter().map(key));
            s += &format!(" [{}]", inside.join("; "));
            if !t.includes.is_empty() {
                s += &format!(" like {}", t.includes.join(", "));
            }
            if !t.comment.is_empty() {
                s += &format!(" '{}'", t.comment);
            }
            s
        }
        SchemaOp::DropTable { table } => format!("drop {table}"),
        SchemaOp::RenameTable { table, to } => format!("rename {table} to {to}"),
        SchemaOp::AddColumn { table, column: c } => format!("{table} add {}", column(c)),
        SchemaOp::DropColumn { table, column } => format!("{table} drop {column}"),
        SchemaOp::RenameColumn { table, column, to } => format!("{table} rename {column} to {to}"),
        SchemaOp::ChangeColumn {
            table,
            column,
            data_type,
            nullable,
            default,
        } => {
            let mut s = format!("{table} change {column}");
            if let Some(t) = data_type {
                s += &format!(" {t}");
            }
            if let Some(n) = nullable {
                s += if *n { " ?" } else { " !" };
            }
            if let Some(d) = default {
                s += &format!(" ={d}");
            }
            s
        }
        SchemaOp::AddKey { table, key: k } => format!("{table} add {}", key(k)),
        SchemaOp::DropKey { table, name } => format!("{table} drop key {name}"),
        SchemaOp::CreateEnum { name, values } => format!("enum {name} [{}]", values.join(", ")),
        SchemaOp::AddEnumValue { name, value } => format!("enum {name} add {value}"),
        SchemaOp::DropEnum { name } => format!("drop enum {name}"),
        SchemaOp::Comment { table, column, text } => format!("comment {table}.{column} '{text}'"),
        SchemaOp::View { name, reads } => format!("view {name} over {}", reads.join(", ")),
        SchemaOp::CreateExtension { name, schema } if schema.is_empty() => format!("extension {name}"),
        SchemaOp::CreateExtension { name, schema } => format!("extension {name} in {schema}"),
        SchemaOp::DropExtension { name } => format!("drop extension {name}"),
        SchemaOp::Mixin { .. } | SchemaOp::OfType { .. } => unreachable!("SQL has no classes"),
        SchemaOp::Unread { table, why } => format!("unread {table}: {why}"),
    };
    if s.certain {
        text
    } else {
        format!("~ {text}")
    }
}

/// What a string inside a program says.
fn read(sql: &str) -> Vec<String> {
    statements(sql, 1).iter().map(show).collect()
}

/// What a SQL file says.
fn file(sql: &str) -> Vec<String> {
    file_statements(sql).iter().map(show).collect()
}

/// Both ways must say the same.
fn both(sql: &str) -> Vec<String> {
    let found = read(sql);
    assert_eq!(found, file(sql), "a string and a file say the same: {sql}");
    found
}

#[test]
fn a_table_has_its_columns_types_and_defaults() {
    let sql = "CREATE TABLE shop.orders (\n\
               id bigserial PRIMARY KEY, -- the number, as printed\n\
               total NUMERIC( 10,2 ) NOT NULL DEFAULT 0.00,\n\
               state varchar (20) DEFAULT 'new'::character varying,\n\
               placed_at timestamp(3) with time zone NOT NULL DEFAULT now(),\n\
               tags text[] DEFAULT '{}'::text[],\n\
               note text NULL,\n\
               \"group\" public.citext DEFAULT NULL,\n\
               rate double precision DEFAULT -1.5,\n\
               key uuid DEFAULT gen_random_uuid()\n\
               );";
    assert_eq!(
        both(sql),
        ["create shop.orders [\
          id bigserial ! auto; \
          total NUMERIC(10, 2) ! =0.00; \
          state varchar(20) ? ='new'::character varying; \
          placed_at timestamp(3) with time zone ! =now(); \
          tags text[] ? ='{}'::text[]; \
          note text ?; \
          group public.citext ?; \
          rate double precision ? =-1.5; \
          key uuid ? =gen_random_uuid(); \
          primary(id)]"]
    );
    let found = statements(sql, 10);
    assert_eq!(found[0].lines, (10, 20));
    let SchemaOp::CreateTable(table) = &found[0].op else {
        panic!()
    };
    let lines: Vec<i64> = table.columns.iter().map(|c| c.line).collect();
    assert_eq!(lines, (11..=19).collect::<Vec<_>>());
    assert!(table.columns.iter().all(|c| c.certain && c.field.is_empty()));
}

#[test]
fn a_table_has_its_keys_inline_and_below() {
    assert_eq!(
        both(
            "CREATE TABLE IF NOT EXISTS lines (
               order_id bigint NOT NULL REFERENCES orders (id) ON UPDATE CASCADE ON DELETE SET NULL,
               item_id bigint CONSTRAINT lines_item REFERENCES shop.items,
               code text NOT NULL UNIQUE CHECK (code <> ''),
               amount int CHECK ( amount  >  0 ),
               PRIMARY KEY (order_id, item_id),
               CONSTRAINT one_code UNIQUE NULLS NOT DISTINCT (code, item_id),
               CONSTRAINT to_item FOREIGN KEY (item_id, code) REFERENCES items (id, code) MATCH FULL ON DELETE NO ACTION DEFERRABLE INITIALLY DEFERRED,
               CHECK (amount < 100 AND code IN ('a', 'b')),
               EXCLUDE USING gist (code WITH =)
             );"
        ),
        ["create lines if missing [\
          order_id bigint !; item_id bigint; code text !; amount int ?; \
          foreign(order_id) -> orders(id) set null; \
          foreign lines_item(item_id) -> shop.items(); \
          unique(code); \
          check(code) if code <> ''; \
          check(amount) if amount > 0; \
          primary(order_id, item_id); \
          unique one_code(code, item_id); \
          foreign to_item(item_id, code) -> items(id, code) no action; \
          check() if amount < 100 AND code IN ('a', 'b'); \
          check() if EXCLUDE USING gist (code WITH =)]"]
    );
}

#[test]
fn a_primary_key_is_not_null_where_that_is_certain() {
    // SQLite lets a primary key be null, and this text can be SQLite.
    assert_eq!(
        read("CREATE TABLE a (id TEXT PRIMARY KEY)"),
        ["create a [id TEXT; primary(id)]"]
    );
    // The names of columns say nothing.
    assert_eq!(
        read("CREATE TABLE a (id TEXT PRIMARY KEY, identity TEXT, number INT, engine TEXT, serial TEXT)"),
        ["create a [id TEXT; identity TEXT ?; number INT ?; engine TEXT ?; serial TEXT ?; primary(id)]"]
    );
    // PostgreSQL.
    assert_eq!(
        read("CREATE TABLE a (id uuid PRIMARY KEY, at timestamptz)"),
        ["create a [id uuid !; at timestamptz ?; primary(id)]"]
    );
    // MySQL.
    assert_eq!(
        read("CREATE TABLE a (id int, PRIMARY KEY (id)) ENGINE=InnoDB"),
        ["create a [id int !; primary(id)]"]
    );
}

#[test]
fn mysql_tables_have_their_own_words() {
    assert_eq!(
        both(
            "CREATE TABLE `orders` (
               `id` int(10) unsigned NOT NULL AUTO_INCREMENT,
               `key` varchar(64) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL COMMENT 'it''s the key',
               `state` enum('new','paid') NOT NULL DEFAULT 'new',
               `at` timestamp NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
               `total` decimal(10,2) GENERATED ALWAYS AS (`a` * `b`) STORED,
               PRIMARY KEY (`id`) USING BTREE,
               UNIQUE KEY `uq_key` (`key`(20)),
               KEY `idx_at` (`at` DESC, `state`),
               FULLTEXT KEY `words` (`state`),
               CONSTRAINT `fk` FOREIGN KEY (`key`) REFERENCES `keys` (`id`) ON DELETE CASCADE
             ) ENGINE=InnoDB AUTO_INCREMENT=5 DEFAULT CHARSET=utf8mb4 COMMENT='All orders';"
        ),
        ["create orders [\
          id int(10) unsigned ! auto; \
          key varchar(64) ! 'it's the key'; \
          state enum('new', 'paid') ! ='new'; \
          at timestamp ! =CURRENT_TIMESTAMP; \
          total decimal(10, 2) ? auto; \
          primary(id); unique uq_key(key); index idx_at(at, state); index words(state); \
          foreign fk(key) -> keys(id) cascade] 'All orders'"]
    );
    assert_eq!(
        both(
            "ALTER TABLE orders ADD COLUMN note text AFTER id, ADD INDEX idx_note (note(10)), DROP INDEX idx_at,\n\
             MODIFY COLUMN state varchar(20) NOT NULL, CHANGE COLUMN total sum decimal(12,2) DEFAULT 0,\n\
             DROP FOREIGN KEY fk, ADD UNIQUE uq (sum), RENAME COLUMN a TO b, ENGINE=InnoDB, ALGORITHM=INPLACE;"
        ),
        [
            "orders add note text ?",
            "orders add index idx_note(note)",
            "orders drop key idx_at",
            "orders change state varchar(20) ! =",
            "orders rename total to sum",
            "orders change sum decimal(12, 2) ? =0",
            "orders drop key fk",
            "orders add unique uq(sum)",
            "orders rename a to b",
        ]
    );
    assert_eq!(
        both("RENAME TABLE a TO b, shop.c TO shop.d;"),
        ["rename a to b", "rename shop.c to shop.d"]
    );
    assert_eq!(both("DROP INDEX idx ON orders;"), ["orders drop key idx"]);
    assert_eq!(
        both("CREATE TABLE b LIKE a;"),
        [
            "create b [] like a",
            "unread b: it has the keys and checks of a too, which are not listed here"
        ]
    );
    assert_eq!(
        both("ALTER TABLE a DROP PRIMARY KEY, COMMENT = 'old';"),
        ["a drop key PRIMARY", "comment a. 'old'"]
    );
}

#[test]
fn a_mysql_dump_is_read_around_its_data() {
    let sql = "-- MySQL dump 10.13\n\
               /*!40101 SET character_set_client = utf8 */;\n\
               DROP TABLE IF EXISTS `a`;\n\
               CREATE TABLE `a` (\n  `id` int NOT NULL,\n  `t` text\n) ENGINE=InnoDB;\n\
               INSERT INTO `a` VALUES (1,'it\\'s; CREATE TABLE `x` (`id` int);'),(2,'\n\
               CREATE TABLE y (id int);\n');\n\
               DELIMITER ;;\n\
               CREATE TRIGGER `t` BEFORE INSERT ON `a` FOR EACH ROW BEGIN\n  SET NEW.t = 'x';\n  IF 1 THEN SET NEW.t = 'y'; END IF;\nEND ;;\n\
               CREATE PROCEDURE p() CREATE TABLE inside (id int);;\n\
               DELIMITER ;\n\
               CREATE TABLE `b` (`id` int NOT NULL);\n";
    assert_eq!(
        file(sql),
        ["drop a", "create a [id int !; t text ?]", "create b [id int !]"]
    );
}

#[test]
fn sql_server_scripts_have_brackets_and_go_and_no_semicolons() {
    let sql = "USE [Shop]\nGO\nSET ANSI_NULLS ON\nGO\n\
               CREATE TABLE [dbo].[Order Lines](\n\
               \t[Id] [int] IDENTITY(1,1) NOT NULL,\n\
               \t[Name] [nvarchar](50) COLLATE Latin1_General_CI_AS NULL,\n\
               \t[Total] AS ([Qty]*[Price]) PERSISTED,\n\
               \t[Qty] [decimal](10, 2) CONSTRAINT [DF_Qty] DEFAULT ((0)) NOT NULL,\n\
               \t[CustomerId] int FOREIGN KEY REFERENCES [dbo].[Customers]([Id]),\n\
               CONSTRAINT [PK_Lines] PRIMARY KEY CLUSTERED ([Id] ASC) WITH (PAD_INDEX = OFF) ON [PRIMARY]\n\
               ) ON [PRIMARY]\nGO\n\
               ALTER TABLE [dbo].[Order Lines]  WITH CHECK ADD  CONSTRAINT [FK_C] FOREIGN KEY([CustomerId])\nREFERENCES [dbo].[Customers] ([Id])\nON DELETE CASCADE\nGO\n\
               ALTER TABLE [dbo].[Order Lines] CHECK CONSTRAINT [FK_C]\nGO\n\
               ALTER TABLE a ADD b int NULL, c nvarchar(max) NOT NULL\n\
               ALTER TABLE a ALTER COLUMN b bigint NOT NULL\n\
               ALTER TABLE a DROP COLUMN b, c\n\
               ALTER TABLE a ADD CONSTRAINT DF_x DEFAULT (getdate()) FOR b\n\
               CREATE NONCLUSTERED INDEX [IX_b] ON [dbo].[a] ([b] ASC) INCLUDE ([c]) WHERE ([b] IS NOT NULL)\n\
               EXEC sp_rename 'dbo.a.b', 'd', 'COLUMN'\n\
               EXEC sp_rename N'[dbo].[a]', N'z'\n\
               DROP TABLE #work\nGO\n";
    assert_eq!(
        file(sql),
        [
            "create dbo.Order Lines [\
             Id int ! auto; Name nvarchar(50) ?; Total ? auto; Qty decimal(10, 2) ! =((0)); CustomerId int ?; \
             foreign(CustomerId) -> dbo.Customers(Id); primary PK_Lines(Id)]",
            "dbo.Order Lines add foreign FK_C(CustomerId) -> dbo.Customers(Id) cascade",
            "a add b int ?",
            "a add c nvarchar(max) !",
            "a change b bigint !",
            "a drop b",
            "a drop c",
            "a change b =(getdate())",
            "dbo.a add index IX_b(b) if ([b] IS NOT NULL)",
            "dbo.a rename b to d",
            "rename dbo.a to dbo.z",
        ]
    );
}

#[test]
fn a_statement_behind_a_condition_is_not_certain() {
    let sql = "CREATE TABLE zero (id int)\n\
               IF OBJECT_ID('one') IS NULL\n    CREATE TABLE one (id int)\n\
               CREATE TABLE two (id int)\n\
               IF COL_LENGTH('two', 'x') IS NULL BEGIN\n  ALTER TABLE two ADD x int\n  ALTER TABLE two ADD y int\nEND\nELSE\n  DROP TABLE two\n\
               CREATE TABLE three (id int)\nGO\n";
    assert_eq!(
        file(sql),
        [
            "create zero [id int ?]",
            "~ create one [id int ?]",
            "create two [id int ?]",
            "~ two add x int ?",
            "~ two add y int ?",
            "~ drop two",
            "create three [id int ?]",
        ]
    );
    // A transaction is no condition.
    assert_eq!(
        file("BEGIN;\nCREATE TABLE a (id int);\nCOMMIT;\nBEGIN TRANSACTION;\nDROP TABLE a;\nEND;\nDROP TABLE b;"),
        ["create a [id int ?]", "drop a", "drop b"]
    );
}

#[test]
fn sqlite_names_in_single_quotes_and_sql_server_text_that_runs() {
    assert_eq!(
        both("CREATE TABLE 'a' ('b' TEXT NOT NULL, c INTEGER)"),
        ["create a [b TEXT !; c INTEGER ?]"]
    );
    assert_eq!(
        file("DECLARE @t int = 1\nEXEC sp_executesql @t\nEXEC('CREATE TABLE a (id int)')\nGO\n"),
        ["~ create a [id int ?]"]
    );
}

#[test]
fn what_is_rolled_back_did_not_happen() {
    assert_eq!(
        both(
            "BEGIN; CREATE TABLE a (id int); ROLLBACK; CREATE TABLE b (id int); BEGIN; DROP TABLE b; COMMIT; ROLLBACK;"
        ),
        ["create b [id int ?]", "drop b"]
    );
    assert_eq!(
        file("BEGIN TRANSACTION\nCREATE TABLE a (id int)\nIF @@ERROR <> 0\nROLLBACK\nGO\n"),
        ["create a [id int ?]"]
    );
    assert_eq!(
        both("START TRANSACTION; CREATE TABLE a (id int); ROLLBACK TO SAVEPOINT x; COMMIT;"),
        ["create a [id int ?]"]
    );
}

#[test]
fn blocks_are_read_and_not_certain() {
    let sql = "DO $$\nBEGIN\n  IF NOT EXISTS (SELECT 1 FROM pg_type WHERE typname = 'mood') THEN\n\
               CREATE TYPE mood AS ENUM ('ok', 'bad');\n  END IF;\n  ALTER TABLE a ADD COLUMN m mood;\n\
               EXECUTE 'ALTER TABLE a ADD COLUMN n text DEFAULT ''x''';\n\
               EXECUTE format('ALTER TABLE %I ADD COLUMN o int', t);\n\
               EXECUTE 'DROP TABLE ' || name;\n\
               EXCEPTION WHEN duplicate_object THEN NULL;\nEND\n$$;\nCREATE TABLE b (id int);";
    assert_eq!(
        both(sql),
        [
            "~ enum mood [ok, bad]",
            "~ a add m mood ?",
            "~ a add n text ? ='x'",
            "~ unread : the name of the table is made at run time",
            "~ unread : the name of the table is made at run time",
            "create b [id int ?]",
        ]
    );
    // Oracle.
    assert_eq!(
        file("BEGIN\n  EXECUTE IMMEDIATE 'CREATE TABLE a (id NUMBER(10) NOT NULL)';\nEXCEPTION WHEN OTHERS THEN\n  IF SQLCODE != -955 THEN RAISE; END IF;\nEND;\n/\nCREATE TABLE b (id VARCHAR2(10 CHAR));\n"),
        ["~ create a [id NUMBER(10) !]", "create b [id VARCHAR2(10 CHAR) ?]"]
    );
    // A procedure runs when it is called, and only then.
    let procedure = "DELIMITER //\nCREATE PROCEDURE add_x()\nBEGIN\n  IF 1 THEN\n    ALTER TABLE a ADD COLUMN x int;\n  END IF;\nEND //\nDELIMITER ;\n";
    assert_eq!(file(procedure), [""; 0]);
    assert_eq!(file(&format!("{procedure}CALL add_x();\n")), ["~ a add x int ?"]);
}

#[test]
fn a_view_is_told_with_the_tables_it_reads() {
    for (sql, wanted) in [
        ("CREATE VIEW v AS SELECT * FROM notes;", "view v over notes"),
        (
            "CREATE OR REPLACE VIEW shop.v (x, y) AS WITH p AS (SELECT * FROM notes) SELECT * FROM p JOIN shop.b ON true; \
             COMMENT ON COLUMN shop.v.x IS 'x';",
            "view shop.v over notes, shop.b",
        ),
        (
            "CREATE MATERIALIZED VIEW IF NOT EXISTS m WITH (fillfactor = 70) AS (SELECT 1 FROM notes, notes AS b); \
             CREATE UNIQUE INDEX i ON m (a);",
            "view m over notes",
        ),
        (
            "CREATE ALGORITHM=MERGE DEFINER=`root`@`localhost` SQL SECURITY DEFINER VIEW `v` AS select 1 from `notes`",
            "view v over notes",
        ),
    ] {
        assert_eq!(both(sql), [wanted], "{sql}");
    }
}

#[test]
fn routines_views_and_temporary_tables_are_no_tables() {
    for sql in [
        "CREATE TEMP VIEW v AS SELECT * FROM a;",
        "CREATE VIEW everybody can read",
        "CREATE TEMP TABLE t AS SELECT 1; CREATE INDEX i ON t (a); ALTER TABLE t ADD b int; DROP TABLE t;",
        "CREATE TEMPORARY TABLE IF NOT EXISTS t (id int);",
        "CREATE GLOBAL TEMPORARY TABLE t (id int) ON COMMIT DELETE ROWS;",
        "CREATE TABLE #t (id int);",
        "CREATE FUNCTION f() RETURNS void AS $$ BEGIN CREATE TABLE x (id int); END $$ LANGUAGE plpgsql;",
        "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'SELECT 1; CREATE TABLE x (id int)';",
        "CREATE TRIGGER t AFTER INSERT ON a BEGIN UPDATE a SET b = 1; DELETE FROM c; END;",
        "CREATE TRIGGER t AFTER INSERT ON a REFERENCING NEW TABLE AS n FOR EACH ROW EXECUTE FUNCTION f();",
        "CREATE SCHEMA s; CREATE SEQUENCE q; DROP VIEW v; DROP FUNCTION f();",
        "CREATE TYPE pair AS (a int, b int); CREATE DOMAIN d AS text; DROP TYPE pair;",
        "ALTER TABLE a ENABLE ROW LEVEL SECURITY, OWNER TO me; ALTER TABLE a VALIDATE CONSTRAINT c;",
        "ALTER TABLE a ALTER COLUMN b SET STATISTICS 100, ALTER COLUMN b SET STORAGE external;",
        "DECLARE @t TABLE (id int); SELECT * INTO #x FROM a;",
        "GRANT SELECT ON TABLE a TO b; INSERT INTO a SELECT 1; SELECT 1;",
    ] {
        assert_eq!(both(sql), [""; 0], "{sql}");
    }
    // What stands behind them is read.
    let sql = "CREATE TRIGGER t AFTER UPDATE ON a WHEN NEW.x = CASE WHEN 1 THEN 2 END BEGIN\n  UPDATE a SET b = CASE WHEN c THEN 1 ELSE 2 END;\nEND;\nCREATE TABLE b (id int);\nCREATE FUNCTION g(a int, OUT b text) LANGUAGE plpgsql AS $f$ BEGIN b := 'x'; END $f$;\nDROP TABLE b;";
    assert_eq!(both(sql), ["create b [id int ?]", "drop b"]);
    // Oracle: the declarations of a procedure stand in front of its BEGIN.
    assert_eq!(
        file("CREATE OR REPLACE PROCEDURE p IS\n  n NUMBER;\nBEGIN\n  n := 1;\n  IF n = 1 THEN NULL; END IF;\nEND;\n/\nDROP TABLE a PURGE;\n"),
        ["drop a"]
    );
}

#[test]
fn a_table_from_somewhere_else_says_so() {
    assert_eq!(
        both("CREATE TABLE b AS SELECT a.id, count(*) AS n, * FROM a;"),
        ["create b [id ~; n ~]", "unread b: its columns come from a query"]
    );
    assert_eq!(
        both("CREATE TABLE b (x, y) AS SELECT 1, 2;"),
        ["create b [x ~; y ~]", "unread b: its columns come from a query"]
    );
    assert_eq!(
        both("CREATE TABLE b (LIKE shop.a INCLUDING ALL, extra int);"),
        [
            "create b [extra int ?] like shop.a",
            "unread b: it has the keys and checks of shop.a too, which are not listed here"
        ]
    );
    assert_eq!(
        both("CREATE TABLE b (LIKE shop.a INCLUDING DEFAULTS);"),
        ["create b [] like shop.a"]
    );
    assert_eq!(
        both(
            "CREATE TABLE b_1 PARTITION OF b FOR VALUES FROM (1) TO (2); CREATE TABLE c (x int) INHERITS (a, shop.b);"
        ),
        ["create b_1 [] like b", "create c [x int ?] like a, shop.b"]
    );
    assert_eq!(
        both("CREATE TABLE b (id int, at date) PARTITION BY RANGE (at);"),
        ["create b [id int ?; at date ?]"]
    );
    assert_eq!(
        both("CREATE VIRTUAL TABLE docs USING fts5(title, body, content='notes', tokenize = 'porter');"),
        ["create docs [title; body]"]
    );
    assert_eq!(
        both("CREATE VIRTUAL TABLE x USING csv(filename='a.csv');"),
        ["create x []", "unread x: the columns of a virtual table (csv)"]
    );
}

#[test]
fn alter_table_has_several_actions() {
    let sql = "ALTER TABLE IF EXISTS ONLY shop.orders\n\
               ADD COLUMN IF NOT EXISTS buyer uuid REFERENCES people(id) ON DELETE CASCADE,\n\
               ADD note text NOT NULL DEFAULT '',\n\
               DROP COLUMN IF EXISTS old CASCADE,\n\
               DROP older,\n\
               ALTER COLUMN total SET NOT NULL,\n\
               ALTER total DROP NOT NULL,\n\
               ALTER COLUMN total SET DEFAULT (1 + 2) * 3,\n\
               ALTER COLUMN total DROP DEFAULT,\n\
               ALTER COLUMN total TYPE numeric(12,2) USING total::numeric,\n\
               ALTER COLUMN total SET DATA TYPE text COLLATE \"C\",\n\
               ADD CONSTRAINT one UNIQUE (note, buyer),\n\
               ADD PRIMARY KEY (id),\n\
               ADD FOREIGN KEY (buyer) REFERENCES people NOT VALID,\n\
               DROP CONSTRAINT IF EXISTS gone RESTRICT;";
    assert_eq!(
        both(sql),
        [
            "shop.orders add buyer uuid ?",
            "shop.orders add foreign(buyer) -> people(id) cascade",
            "shop.orders add note text ! =''",
            "shop.orders drop old",
            "shop.orders drop older",
            "shop.orders change total !",
            "shop.orders change total ?",
            "shop.orders change total =(1 + 2) * 3",
            "shop.orders change total =",
            "shop.orders change total numeric(12, 2)",
            "shop.orders change total text",
            "shop.orders add unique one(note, buyer)",
            "shop.orders add primary(id)",
            "shop.orders add foreign(buyer) -> people()",
            "shop.orders drop key gone",
        ]
    );
    // Each action has its own lines.
    let lines: Vec<(i64, i64)> = statements(sql, 1).iter().map(|s| s.lines).collect();
    assert_eq!(lines[..4], [(1, 2), (1, 2), (3, 3), (4, 4)]);
    assert_eq!(
        both("ALTER TABLE a RENAME TO b; ALTER TABLE s.b RENAME TO c; ALTER TABLE c RENAME COLUMN x TO y; ALTER TABLE c RENAME y TO \"Z\"; ALTER TABLE s.c SET SCHEMA t;"),
        ["rename a to b", "rename s.b to s.c", "c rename x to y", "c rename y to Z", "rename s.c to t.c"]
    );
    // Oracle.
    assert_eq!(
        both("ALTER TABLE a ADD (b VARCHAR2(10), c NUMBER DEFAULT 1 NOT NULL); ALTER TABLE a MODIFY (b NOT NULL, c NUMBER(5)); ALTER TABLE a DROP (b, c);"),
        [
            "a add b VARCHAR2(10) ?",
            "a add c NUMBER ! =1",
            "a change b !",
            "a change c NUMBER(5)",
            "a drop b",
            "a drop c",
        ]
    );
    assert_eq!(
        both("ALTER TABLE a ALTER COLUMN id ADD GENERATED BY DEFAULT AS IDENTITY (START WITH 1);"),
        ["a change id =GENERATED BY DEFAULT AS IDENTITY"]
    );
}

#[test]
fn what_a_statement_changes_and_the_model_has_no_word_for_is_unread() {
    assert_eq!(
        both("ALTER TABLE a RENAME CONSTRAINT x TO y;"),
        ["unread a: renames the key x to y"]
    );
    assert_eq!(
        both("ALTER INDEX x RENAME TO y;"),
        ["unread : renames the index x to y"]
    );
    assert_eq!(
        both("ALTER TYPE mood RENAME VALUE 'ok' TO 'fine';"),
        ["unread : renames the value ok of the enum mood to fine"]
    );
    assert_eq!(
        both("DROP SCHEMA old CASCADE;"),
        ["unread : drops the schema old with all its tables"]
    );
    assert_eq!(
        file("ALTER TABLE a FROB THE KNOB;"),
        ["unread a: ALTER TABLE ... FROB is not known"]
    );
    assert_eq!(
        both("CREATE TABLE a OF person;"),
        ["create a []", "unread a: its columns come from the type person"]
    );
}

#[test]
fn indexes_are_keys_of_their_table() {
    assert_eq!(
        both(
            "CREATE INDEX CONCURRENTLY IF NOT EXISTS i1 ON shop.a USING btree (b DESC NULLS LAST, lower(c), d text_pattern_ops);
             CREATE UNIQUE INDEX i2 ON ONLY a (b COLLATE \"C\", (c ->> 'x')) INCLUDE (d) WITH (fillfactor = 70) WHERE b IS NOT NULL  AND c = 'x;y';
             CREATE INDEX ON a (b);
             CREATE INDEX i3 USING BTREE ON a (b(10));
             CREATE INDEX i4 ON a USING hnsw (v vector_cosine_ops) WITH (m = 16);
             DROP INDEX CONCURRENTLY IF EXISTS shop.i1, i2;"
        ),
        [
            "shop.a add index i1(b, lower(c), d)",
            "a add unique i2(b, (c ->> 'x')) if b IS NOT NULL AND c = 'x;y'",
            "a add index(b)",
            "a add index i3(b)",
            "a add index i4(v)",
            " drop key i1",
            " drop key i2",
        ]
    );
}

#[test]
fn an_index_keeps_its_method_operator_classes_and_settings() {
    let found = statements(
        "CREATE INDEX i1 ON shop.a USING btree (b DESC NULLS LAST, lower(c), d text_pattern_ops);
         CREATE INDEX items_embedding_hnsw ON items USING hnsw (embedding vector_cosine_ops) WITH (m = 16, ef_construction = 64);
         CREATE INDEX ON items USING ivfflat (embedding vector_l2_ops) WITH (lists = 100);
         CREATE INDEX docs_title ON docs USING gin (lower(title) gin_trgm_ops) WHERE NOT deleted;
         CREATE INDEX i3 USING BTREE ON a (b(10));
         CREATE INDEX i5 ON a (b) USING HASH;
         CREATE INDEX i6 ON a (b COLLATE \"C\" varchar_pattern_ops DESC);
         CREATE NONCLUSTERED INDEX i7 ON a (b) WHERE b IS NOT NULL WITH (ONLINE = ON);",
        1,
    );
    let keys: Vec<(String, String, Vec<String>, String, String)> = found
        .iter()
        .filter_map(|s| match &s.op {
            SchemaOp::AddKey { key, .. } => Some((
                key.columns.join(", "),
                key.method.clone(),
                key.ops.clone(),
                key.options.clone(),
                key.condition.clone(),
            )),
            _ => None,
        })
        .collect();
    let ops = |ops: &[&str]| ops.iter().map(|o| o.to_string()).collect::<Vec<_>>();
    let none = String::new;
    assert_eq!(
        keys,
        [
            (
                "b, lower(c), d".into(),
                "btree".into(),
                ops(&["", "", "text_pattern_ops"]),
                none(),
                none()
            ),
            (
                "embedding".into(),
                "hnsw".into(),
                ops(&["vector_cosine_ops"]),
                "m = 16, ef_construction = 64".into(),
                none()
            ),
            (
                "embedding".into(),
                "ivfflat".into(),
                ops(&["vector_l2_ops"]),
                "lists = 100".into(),
                none()
            ),
            (
                "lower(title)".into(),
                "gin".into(),
                ops(&["gin_trgm_ops"]),
                none(),
                "NOT deleted".into()
            ),
            ("b".into(), "btree".into(), ops(&[]), none(), none()),
            ("b".into(), "hash".into(), ops(&[]), none(), none()),
            ("b".into(), none(), ops(&["varchar_pattern_ops"]), none(), none()),
            (
                "b".into(),
                none(),
                ops(&[]),
                "ONLINE = ON".into(),
                "b IS NOT NULL".into()
            ),
        ]
    );
}

#[test]
fn extensions_are_created_and_dropped() {
    assert_eq!(
        both(
            "CREATE EXTENSION IF NOT EXISTS vector;
             CREATE EXTENSION \"uuid-ossp\" WITH SCHEMA extensions VERSION '1.1' CASCADE;
             create extension pg_trgm schema public;
             DROP EXTENSION IF EXISTS vector, pg_trgm CASCADE;"
        ),
        [
            "extension vector",
            "extension uuid-ossp in extensions",
            "extension pg_trgm in public",
            "drop extension vector",
            "drop extension pg_trgm",
        ]
    );
    // A sentence is no statement.
    assert_eq!(read("Create extension points for the plugins"), [""; 0]);
    assert_eq!(read("Drop extension support when the version is old"), [""; 0]);
}

#[test]
fn enums_and_comments() {
    assert_eq!(
        both(
            "CREATE TYPE shop.mood AS ENUM ('ok', 'it''s');
             ALTER TYPE shop.mood ADD VALUE IF NOT EXISTS 'new' BEFORE 'ok';
             DROP TYPE IF EXISTS shop.mood, other CASCADE;
             COMMENT ON TABLE shop.a IS 'All of it';
             COMMENT ON COLUMN shop.a.b IS E'one\\ntwo';
             COMMENT ON COLUMN a.b IS NULL;
             COMMENT ON INDEX i IS 'x';"
        ),
        [
            "enum shop.mood [ok, it's]",
            "enum shop.mood add new",
            "drop enum shop.mood",
            "drop enum other",
            "comment shop.a. 'All of it'",
            "comment shop.a.b 'one\ntwo'",
            "comment a.b ''",
        ]
    );
}

#[test]
fn an_enum_that_is_replaced_keeps_its_name() {
    // What Prisma and Drizzle write to take a value away.
    let sql = r#"CREATE TYPE "Role_new" AS ENUM ('A', 'B');
        ALTER TABLE "User" ALTER COLUMN "role" TYPE "Role_new" USING ("role"::text::"Role_new");
        ALTER TYPE "Role" RENAME TO "Role_old";
        ALTER TYPE "Role_new" RENAME TO "Role";
        DROP TYPE "Role_old";"#;
    assert_eq!(
        both(sql),
        [
            "enum Role_new [A, B]",
            "User change role Role",
            "drop enum Role",
            "drop enum Role_new",
            "enum Role [A, B]",
        ]
    );
    assert_eq!(
        both("ALTER TYPE a RENAME TO b;"),
        ["drop enum a", "unread : the type a is now called b"]
    );
}

#[test]
fn what_sql_server_drops_and_keeps_in_one_statement() {
    assert_eq!(
        both("ALTER TABLE a DROP CONSTRAINT x, y, COLUMN b, c, CONSTRAINT z;"),
        ["a drop key x", "a drop key y", "a drop b", "a drop c", "a drop key z"]
    );
    assert_eq!(
        both(
            "CREATE TABLE a (id int NOT NULL, f datetime2 GENERATED ALWAYS AS ROW START HIDDEN NOT NULL,
             t datetime2 GENERATED ALWAYS AS ROW END NOT NULL, PERIOD FOR SYSTEM_TIME (f, t));"
        ),
        ["create a [id int !; f datetime2 ! auto; t datetime2 ! auto]"]
    );
    // MySQL: an index over an expression.
    assert_eq!(
        both("CREATE TABLE a (b text, INDEX i ((lower(b))), KEY (b), `key` decimal(5, 2));"),
        ["create a [b text ?; key decimal(5, 2) ?; index i((lower(b))); index(b)]"]
    );
}

#[test]
fn other_databases_have_types_in_types() {
    assert_eq!(
        both("CREATE TABLE ks.a (id uuid, v map<text, int>, l list<frozen<address>>, PRIMARY KEY ((id, v), l)) WITH CLUSTERING ORDER BY (l DESC);"),
        ["create ks.a [id uuid; v map<text, int>; l list<frozen<address>>; primary(id, v, l)]"]
    );
    assert_eq!(
        both("CREATE TABLE `p.d.a` (id INT64 NOT NULL, items ARRAY<STRUCT<sku STRING, n INT64>>, n INT64) CLUSTER BY id;"),
        ["create p.d.a [id INT64 !; items ARRAY<STRUCT<sku STRING, n INT64>> ?; n INT64 ?]"]
    );
    assert_eq!(
        both("CREATE TABLE a (id UInt64, b Nullable(String)) ENGINE = ReplacingMergeTree() ORDER BY id;"),
        ["create a [id UInt64 !; b Nullable(String) ?]"]
    );
}

#[test]
fn names_with_holes() {
    // Only the schema is not known: the table is.
    assert_eq!(read("CREATE TABLE ${schema}.a (id int)"), ["create a [id int ?]"]);
    assert_eq!(
        read("CREATE TABLE \"{schema}\".\"a\" (id int)"),
        ["create a [id int ?]"]
    );
    // A prefix is a part of the name.
    assert_eq!(read("ALTER TABLE ${prefix}orders ADD b int"), ["~ orders add b int ?"]);
    assert_eq!(read("DROP TABLE `{$wpdb_prefix}orders`"), ["~ drop orders"]);
    // With a part missing it is no name.
    for table in [
        "${t}",
        "orders_${year}",
        "${t}_log",
        "%s",
        "\"%s\"",
        "{}",
        "$table",
        "orders_$year",
        ":table",
        "{{ t }}",
        "#{table}",
    ] {
        assert_eq!(
            read(&format!("CREATE TABLE {table} (id int)")),
            ["unread : the name of the table is made at run time"],
            "{table}"
        );
    }
    assert_eq!(
        read("CREATE TABLE a (id int, v vector(${dims}), ${more})"),
        [
            "create a [id int ?; v vector(${dims}) ?]",
            "unread a: a part of it is made at run time"
        ]
    );
    assert_eq!(
        read("CREATE TABLE a (v {schema}.vector({dims}) NOT NULL, w {type})"),
        ["create a [v {schema}.vector({dims}) !; w {type} ~]"]
    );
    assert_eq!(
        read("CREATE TABLE a ${columns}"),
        ["create a []", "unread a: a part of it is made at run time"]
    );
    assert_eq!(
        read("ALTER TABLE a ADD COLUMN ${name} text, DROP COLUMN b"),
        ["unread a: a part of it is made at run time", "a drop b"]
    );
    assert_eq!(read("CREATE INDEX ${i} ON a (b)"), ["a add index(b)"]);
}

#[test]
fn the_way_back_is_left_out() {
    let up = "CREATE TABLE a (id int);\n";
    let down = "DROP TABLE a; -- it's gone\n";
    for (before, between) in [
        (
            "-- +goose Up\n-- +goose StatementBegin\n",
            "-- +goose StatementEnd\n\n-- +goose Down\n",
        ),
        ("-- migrate:up\n", "-- migrate:down transaction:false\n"),
        ("-- +migrate Up\n", "-- +migrate Down\n"),
        ("-- // create a\n", "-- //@UNDO\n"),
        ("", "--//@UNDO\n"),
        ("-- Up Migration\n", "-- Down Migration\n"),
        ("-- Up\n", "-- Down\n"),
        ("# --- !Ups\n", "# --- !Downs\n"),
        ("", "---- create above / drop below ----\n"),
    ] {
        assert_eq!(
            both(&format!("{before}{up}{between}{down}")),
            ["create a [id int ?]"],
            "{between}"
        );
    }
    // What comes after the next way forward counts, with its lines.
    let sql = format!("-- +goose Down\n{down}-- +goose Up\n{up}");
    assert_eq!(statements(&sql, 1)[0].lines, (4, 4));
    let liquibase = "--liquibase formatted sql\n--changeset me:1\nCREATE TABLE a (id int);\n--rollback DROP TABLE a;\n--changeset me:2\nCREATE TABLE b (id int);\n--rollback\nDROP TABLE b;\n--changeset me:3\nDROP TABLE a;\n";
    assert_eq!(
        both(liquibase),
        ["create a [id int ?]", "create b [id int ?]", "drop a"]
    );
    // An ordinary comment is none of them.
    assert_eq!(both("-- scale down the rollback\nDROP TABLE a;"), ["drop a"]);
}

#[test]
fn files_that_are_a_way_back_are_told_by_their_name() {
    for path in [
        "db/migrations/0001_orders.down.sql",
        "migrations/2026-01-01-000000_orders/down.sql",
        "sql/U1__orders.sql",
        "sql/U2.1__orders.sql",
        "db/0001.undo.orders.sql",
        "db/0001_orders_down.sql",
        "db/undo/0001_orders.sql",
        "db/revert/orders.sql",
        "db/rollback.sql",
        "db/0001_orders.rollback.sql",
    ] {
        assert!(is_way_back(path), "{path}");
    }
    for path in [
        "db/migrations/0001_orders.up.sql",
        "up.sql",
        "sql/V1__orders.sql",
        "sql/users.sql",
        "db/U1.sql",
        "db/countdown.sql",
        "downloads/0001_orders.sql",
        "db/0003_undo_log.sql",
        "db/rollback_events.sql",
    ] {
        assert!(!is_way_back(path), "{path}");
    }
}

#[test]
fn a_table_whose_text_ends_too_early_is_unread() {
    let unread = ["unread a: its text ends before its columns do"];
    for sql in [
        "CREATE TABLE a (",
        "CREATE TABLE IF NOT EXISTS a (\n id int, b decimal(1",
    ] {
        assert_eq!(read(sql), unread, "{sql}");
        assert_eq!(file(sql), unread, "{sql}");
    }
    assert!(read("create table a (").is_empty());
    assert_eq!(
        read("CREATE TABLE ${x} ("),
        ["unread : the name of the table is made at run time"]
    );
    assert_eq!(
        read("CREATE TYPE mood AS ENUM ("),
        ["unread : the values of the enum mood are made at run time"]
    );
    assert!(read("CREATE INDEX i ON a (b").is_empty());
}

#[test]
fn text_that_is_not_sql_gives_nothing() {
    for text in [
        "",
        "create",
        "Create a new order",
        "Create table",
        "Create table orders",
        "Create table orders for the guests",
        "Create table orders (optional)",
        "Create table layout (with two columns, and a header)",
        "create table of contents",
        "create index on demand",
        "Drop table orders",
        "Drop table orders from the list",
        "Alter table settings to add a row",
        "alter table settings, then drop the cache",
        "ALTER TABLE statement failed: %s",
        "CREATE TABLE statement (see docs) failed",
        "CREATE TABLE orders",
        "Could not run CREATE TABLE orders (id int);",
        "To start again: CREATE TABLE a (id int); DROP TABLE b;",
        "rename a to b",
        "Rename table a to b",
        "The comment on table a is 'x'",
        "comment on the table is missing",
        "create type of account",
        "drop index.html from the build",
        "create or update the table (id int)",
        "don't create table a (b int)",
        "{\"create\": \"table a (id int)\"}",
        "-- CREATE TABLE a (id int);",
        "/* CREATE TABLE a (id int); */",
        "SELECT 'CREATE TABLE a (id int);'",
        "INSERT INTO log VALUES ('DROP TABLE a;')",
        "drop table",
        "ALTER TABLE",
        "create table the (id int)",
    ] {
        assert_eq!(read(text), [""; 0], "{text}");
    }
}

#[test]
fn sql_in_any_letter_case_is_sql() {
    // Without types only what nobody says in a sentence.
    assert_eq!(
        read("create table if not exists a (b, c)"),
        ["create a if missing [b ?; c ?]"]
    );
    assert!(read("create table a (b, c)").is_empty());
    assert_eq!(read("create table a (id integer)"), ["create a [id integer ?]"]);
    assert_eq!(read("Create Table A (Id Int)"), ["create A [Id Int ?]"]);
    assert_eq!(read("drop table a"), ["drop a"]);
    assert_eq!(read("Drop Table a;"), ["drop a"]);
    // SQLite needs no types.
    assert_eq!(
        read("CREATE TABLE a (b, c PRIMARY KEY) WITHOUT ROWID"),
        ["create a [b ?; c; primary(c)]"]
    );
    // A string as it stands in the source of a program.
    assert_eq!(
        read(r#"\n  CREATE TABLE \"a\" (\n \"id\" int,\n\t b text)\n"#),
        ["create a [id int ?; b text ?]"]
    );
}

#[test]
fn commands_of_the_shells_are_stepped_over() {
    let sql = "\\restrict it's\nCOPY public.a (id, t) FROM stdin;\n1\tit's\n2\tCREATE TABLE x (id int);\n\\.\n\n\
               CREATE TABLE b (id int);\n\\connect shop\n.mode column\nPROMPT it's time\nREM don't\nCREATE TABLE c (id int);\n";
    assert_eq!(file(sql), ["create b [id int ?]", "create c [id int ?]"]);
}

#[test]
fn a_broken_text_never_panics_and_never_takes_long() {
    let whole = "CREATE TABLE \"Ä\" (id int DEFAULT (1 + (2)), t text DEFAULT 'é', CONSTRAINT c CHECK (a IN ('x')), \
                 FOREIGN KEY (a) REFERENCES b (c) ON DELETE CASCADE) ENGINE=x; ALTER TABLE a ADD COLUMN b numeric(1,2), \
                 RENAME TO ${x}; DO $$ BEGIN EXECUTE format('CREATE TABLE a (b int)'); END $$; COMMENT ON COLUMN a.b IS 'x'; \
                 CREATE TYPE e AS ENUM ('a', 'b'); CREATE UNIQUE INDEX i ON a (lower(b) DESC) WHERE c; EXEC sp_rename 'a.b', 'c';";
    for (i, _) in whole.char_indices() {
        for part in [&whole[..i], &whole[i..]] {
            statements(part, 1);
            file_statements(part);
        }
    }
    let many = 300_000;
    for piece in [
        "(",
        ")",
        "'",
        "\"",
        "`",
        "[",
        "{",
        "${",
        "$a$ ",
        "$$",
        "/*",
        "\\'",
        "\\",
        "#",
        "%",
        ":",
        "q'[",
        "CREATE ",
        "CREATE TABLE a (",
        "CREATE TABLE a (b int DEFAULT (",
        "IF ",
        "BEGIN ",
        "\nIF\nCREATE TABLE ",
        "ALTER TABLE a ADD ",
        "DO $$",
        "CASE ",
        "a.",
        "a,",
        "-- +goose Down\n",
        "x::",
        "1+",
        "DEFAULT ",
        "\nCREATE TABLE",
        "[a](",
        "é",
        "\nIF x THEN",
        "\nEXEC (",
        "array<",
        "#{",
        "BEGIN; ROLLBACK;",
    ] {
        let text = format!("CREATE TABLE a (b int); {}", piece.repeat(many / piece.len()));
        let found = statements(&text, 1);
        assert_eq!(show(&found[0]), "create a [b int ?]", "{piece}");
        file_statements(&text);
        file_statements(&format!("`ENGINE \\' {text}"));
    }
}

/// The indexes a string in a program adds: `table index(columns) using method
/// ops [a|b] name with options where condition`.
fn indexes(sql: &str) -> Vec<String> {
    let line = |s: &Statement| {
        let SchemaOp::AddKey { table, key: k } = &s.op else {
            return show(s);
        };
        let kind = match k.kind {
            KeyKind::Unique => "unique",
            _ => "index",
        };
        let mut out = format!("{table} {kind}({})", k.columns.join(", "));
        if !k.method.is_empty() {
            out += &format!(" using {}", k.method);
        }
        if !k.ops.is_empty() {
            out += &format!(" ops [{}]", k.ops.join("|"));
        }
        if !k.name.is_empty() {
            out += &format!(" {}", k.name);
        }
        if !k.options.is_empty() {
            out += &format!(" with {}", k.options);
        }
        if !k.condition.is_empty() {
            out += &format!(" where {}", k.condition);
        }
        out
    };
    statements(sql, 1).iter().map(line).collect()
}

#[test]
fn the_details_of_an_index_in_each_spelling() {
    let cases: &[(&str, &str)] = &[
        (
            "CREATE INDEX CONCURRENTLY IF NOT EXISTS items_emb ON ONLY public.items USING hnsw (embedding vector_cosine_ops) WITH (m = 16, ef_construction = 64)",
            "public.items index(embedding) using hnsw ops [vector_cosine_ops] items_emb with m = 16, ef_construction = 64",
        ),
        (
            "CREATE INDEX ON items USING ivfflat (embedding vector_l2_ops) WITH (lists = 100) WHERE category_id = 1",
            "items index(embedding) using ivfflat ops [vector_l2_ops] with lists = 100 where category_id = 1",
        ),
        (
            "CREATE INDEX users_lower_email ON users ((lower(email)))",
            "users index((lower(email))) users_lower_email",
        ),
        (
            "CREATE INDEX ON users (lower(email) text_pattern_ops)",
            "users index(lower(email)) ops [text_pattern_ops]",
        ),
        (
            "CREATE INDEX ON docs USING gin (to_tsvector('english', body))",
            "docs index(to_tsvector('english', body)) using gin",
        ),
        (
            "CREATE INDEX ON docs USING gin (title gin_trgm_ops, body gin_trgm_ops)",
            "docs index(title, body) using gin ops [gin_trgm_ops|gin_trgm_ops]",
        ),
        (
            "CREATE INDEX ON t USING gist (a gist_trgm_ops(siglen=32))",
            "t index(a) using gist ops [gist_trgm_ops(siglen=32)]",
        ),
        (
            "CREATE UNIQUE INDEX IF NOT EXISTS u ON t (a) INCLUDE (b) NULLS NOT DISTINCT WHERE deleted_at IS NULL",
            "t unique(a) u where deleted_at IS NULL",
        ),
        (
            "CREATE INDEX i ON t USING brin (created_at) WITH (pages_per_range = 32)",
            "t index(created_at) using brin i with pages_per_range = 32",
        ),
        ("CREATE INDEX i ON t USING HASH (code)", "t index(code) using hash i"),
        // A sort order and a collation are no operator class.
        ("CREATE INDEX i ON t (a DESC NULLS LAST, b COLLATE \"C\")", "t index(a, b) i"),
        ("CREATE INDEX IF NOT EXISTS i ON t(a COLLATE NOCASE)", "t index(a) i"),
        ("CREATE INDEX i ON t (a) WITH (fillfactor=70)", "t index(a) i with fillfactor = 70"),
        ("CREATE INDEX i ON t (a + b)", "t index(a + b) i"),
        (
            "CREATE INDEX i ON users (name(10)) USING BTREE",
            "users index(name) using btree i",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(indexes(sql), [*want], "{sql}");
    }
}

#[test]
fn extensions_in_dumps_and_in_programs() {
    assert_eq!(
        file(
            "create extension if not exists \"pg_net\" with schema \"extensions\";\n\
             CREATE EXTENSION IF NOT EXISTS vector WITH SCHEMA public;\n\
             COMMENT ON EXTENSION vector IS 'vector data type and ivfflat and hnsw access methods';\n\
             CREATE EXTENSION postgis VERSION '3.4.0';\n\
             CREATE EXTENSION hstore SCHEMA public FROM unpackaged;"
        ),
        [
            "extension pg_net in extensions",
            "extension vector in public",
            "extension postgis",
            "extension hstore in public",
        ]
    );
    assert_eq!(read("create extension if not exists vector"), ["extension vector"]);
    assert_eq!(read("CREATE EXTENSION vector"), ["extension vector"]);
    assert_eq!(read("DROP EXTENSION vector CASCADE"), ["drop extension vector"]);
    let found =
        file("CREATE EXTENSION IF NOT EXISTS vector;\nCREATE TABLE items (id bigserial PRIMARY KEY, embedding vector(1536));");
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0], "extension vector");
    assert!(found[1].starts_with("create items ["), "{found:?}");
}

#[test]
fn odd_indexes_and_extensions_never_panic() {
    for sql in [
        "CREATE INDEX i ON t (COLLATE)",
        "CREATE INDEX i ON t (a COLLATE)",
        "CREATE INDEX i ON t ()",
        "CREATE INDEX i ON t (a b c d)",
        "CREATE INDEX i ON t USING (a)",
        "CREATE INDEX i ON t (a) WITH (",
        "CREATE INDEX i ON t (a) WITH ()",
        "CREATE INDEX i ON t (a) WITH (=)",
        "CREATE INDEX i ON t (a) WHERE b WITH (x",
        "CREATE INDEX i ON t (a) WHERE b WITH",
        "CREATE INDEX i ON t (a ops(",
        "CREATE INDEX i ON t (a NULLS)",
        "CREATE EXTENSION",
        "CREATE EXTENSION IF NOT EXISTS",
        "CREATE EXTENSION x SCHEMA",
        "CREATE EXTENSION x VERSION",
        "CREATE EXTENSION x WITH WITH WITH",
        "DROP EXTENSION",
        "DROP EXTENSION IF EXISTS ,",
        "DROP EXTENSION a,",
    ] {
        read(sql);
        file(sql);
    }
}
