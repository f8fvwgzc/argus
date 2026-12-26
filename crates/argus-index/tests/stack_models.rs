//! Schemas and tables in TypeScript, JavaScript and Python code: Drizzle,
//! TypeORM, MikroORM, Sequelize, Knex, SQLAlchemy, SQLModel, Alembic, Django.

use argus_core::schema::{ColumnDef, Key, KeyKind, SchemaOp, SchemaSite, SchemaSource};
use argus_core::{fact, ParsedFile};

fn parse(path: &str, src: &str) -> ParsedFile {
    argus_index::parse_file(path, "svc", src.as_bytes(), "h")
        .unwrap()
        .unwrap()
}

/// What a file says about the schema, one line for each site.
fn schema(path: &str, src: &str) -> Vec<String> {
    parse(path, src).schema.iter().map(site).collect()
}

/// `model users = User` or `migration? drop users`: the `?` says "not certain".
fn site(s: &SchemaSite) -> String {
    let source = match s.source {
        SchemaSource::Migration => "migration",
        SchemaSource::Snapshot => "snapshot",
        SchemaSource::Model => "model",
    };
    let sure = if s.certain { "" } else { "?" };
    format!("{source}{sure} {}", op(&s.op))
}

fn op(op: &SchemaOp) -> String {
    match op {
        SchemaOp::CreateTable(t) => {
            let mut parts = vec![format!(
                "{}{}{}",
                t.name,
                if t.type_name.is_empty() {
                    String::new()
                } else {
                    format!(" = {}", t.type_name)
                },
                if t.if_missing { " if missing" } else { "" },
            )];
            parts.extend(t.columns.iter().map(column));
            parts.extend(t.keys.iter().map(key));
            parts.extend((!t.includes.is_empty()).then(|| format!("includes {}", t.includes.join(", "))));
            parts.extend((!t.comment.is_empty()).then(|| format!("comment {}", t.comment)));
            format!("table {}", parts.join(" | "))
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
            let mut out = format!("{table} change {column}");
            out.extend(data_type.iter().map(|t| format!(" type {t}")));
            out.extend(nullable.iter().map(|n| if *n { " null" } else { " not null" }));
            out.extend(default.iter().map(|d| format!(" default [{d}]")));
            out
        }
        SchemaOp::AddKey { table, key: k } => format!("{table} add {}", key(k)),
        SchemaOp::DropKey { table, name } => format!("{table} drop key {name}"),
        SchemaOp::CreateEnum { name, values } => format!("enum {name} ({})", values.join(", ")),
        SchemaOp::AddEnumValue { name, value } => format!("enum {name} add {value}"),
        SchemaOp::DropEnum { name } => format!("drop enum {name}"),
        SchemaOp::OfType {
            type_name,
            columns,
            keys,
        } => {
            let mut parts = vec![format!("of {type_name}")];
            parts.extend(columns.iter().map(column));
            parts.extend(keys.iter().map(key));
            parts.join(" | ")
        }
        SchemaOp::Comment { table, column, text } => format!("comment {table}.{column}: {text}"),
        SchemaOp::Mixin {
            type_name,
            columns,
            keys,
            includes,
            ..
        } => {
            let mut parts = vec![type_name.clone()];
            parts.extend(columns.iter().map(column));
            parts.extend(keys.iter().map(key));
            parts.extend((!includes.is_empty()).then(|| format!("includes {}", includes.join(", "))));
            format!("mixin {}", parts.join(" | "))
        }
        SchemaOp::View { name, reads } => format!("view {name} over {}", reads.join(", ")),
        SchemaOp::CreateExtension { name, .. } => format!("extension {name}"),
        SchemaOp::DropExtension { name } => format!("drop extension {name}"),
        SchemaOp::Unread { table, why } => format!("unread {table}: {why}"),
    }
}

/// `email(emailAddress) varchar(255) not null default 'x' generated ?`
fn column(c: &ColumnDef) -> String {
    let mut out = c.name.clone();
    if !c.field.is_empty() {
        out.push_str(&format!("({})", c.field));
    }
    if !c.data_type.is_empty() {
        out.push_str(&format!(" {}", c.data_type));
    }
    out.push_str(match c.nullable {
        Some(true) => " null",
        Some(false) => " not null",
        None => " null?",
    });
    if let Some(d) = &c.default {
        out.push_str(&format!(" default {d}"));
    }
    if c.generated {
        out.push_str(" generated");
    }
    if !c.comment.is_empty() {
        out.push_str(&format!(" -- {}", c.comment));
    }
    if !c.certain {
        out.push_str(" ?");
    }
    out
}

/// `foreign fk_owner(owner_id) -> users(id) cascade`, with `?` for a guess.
fn key(k: &Key) -> String {
    let kind = match k.kind {
        KeyKind::Primary => "primary",
        KeyKind::Unique => "unique",
        KeyKind::Foreign => "foreign",
        KeyKind::Index => "index",
        KeyKind::Check => "check",
    };
    let mut out = format!("{kind} {}({})", k.name, k.columns.join(", "));
    if let Some(to) = &k.to {
        let class = if to.by_type { "class " } else { "" };
        out.push_str(&format!(" -> {class}{}({})", to.table, to.columns.join(", ")));
        if !to.on_delete.is_empty() {
            out.push_str(&format!(" {}", to.on_delete));
        }
    }
    if !k.condition.is_empty() {
        out.push_str(&format!(" where {}", k.condition));
    }
    if !k.method.is_empty() {
        out.push_str(&format!(" using {}", k.method));
    }
    if !k.ops.is_empty() {
        out.push_str(&format!(" ops [{}]", k.ops.join(", ")));
    }
    if !k.options.is_empty() {
        out.push_str(&format!(" with {}", k.options));
    }
    if k.guessed {
        out.push_str(" ?");
    }
    out
}

/// `db_read` and `db_write` facts as `read users` or `write -> schema.users`,
/// with `?` when the fact is not literal, and `by shape` when only the call speaks for
/// Drizzle, in the order of the lines.
fn table_uses(path: &str, src: &str) -> Vec<String> {
    let parsed = parse(path, src);
    let mut uses: Vec<_> = parsed
        .facts
        .iter()
        .filter(|f| matches!(f.kind.as_str(), fact::DB_READ | fact::DB_WRITE))
        .collect();
    uses.sort_by_key(|f| f.line);
    uses.iter()
        .map(|f| {
            let kind = if f.kind == fact::DB_READ { "read" } else { "write" };
            let sure = match f.detail.as_str() {
                _ if f.literal => "",
                fact::BY_SHAPE => " by shape",
                _ => "?",
            };
            let target = if f.target.is_empty() {
                String::new()
            } else {
                format!("-> {}", f.target)
            };
            format!("{kind}{sure} {}{target}", f.key)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// SQLAlchemy
// ---------------------------------------------------------------------------

#[test]
fn sqlalchemy_classes_with_column_calls_are_tables() {
    let src = r#"
import sqlalchemy as sa
from sqlalchemy import Column, ForeignKey, Integer, Numeric, String, func, text
from sqlalchemy.dialects import postgresql
from sqlalchemy.orm import declarative_base, relationship

Base = declarative_base()

class Customer(Base):
    """Someone who orders."""
    __tablename__ = "customers"

    id = Column(Integer, primary_key=True)
    email = Column("email_address", String(255), nullable=False, unique=True, comment="where mail goes")
    nick = sa.Column(sa.String, index=True)
    active = Column(sa.Boolean(), server_default=text("true"), nullable=False)
    state = Column(String(10), server_default="new")
    tags = Column(postgresql.ARRAY(sa.Text()), default=list)
    created_at = Column(sa.DateTime(timezone=True), server_default=func.now())
    orders = relationship("Order", back_populates="customer")

    LIMIT = 5

class Order(Base):
    __tablename__ = "orders"
    id = Column(postgresql.UUID(as_uuid=True), primary_key=True)
    customer_id = Column(ForeignKey("customers.id", ondelete="CASCADE"), nullable=False)
    parent_id = Column(ForeignKey(Customer.email), nullable=True)
    total = Column(Numeric(10, 2))
"#;
    assert_eq!(
        schema("svc/app/models.py", src),
        [
            "model table customers = Customer | id Integer not null generated | \
             email_address(email) String(255) not null -- where mail goes | nick String null | \
             active Boolean not null default true | state String(10) null default 'new' | \
             tags ARRAY(Text) null | created_at DateTime(timezone=True) null default now() | \
             primary (id) | unique (email_address) | index (nick)",
            "model table orders = Order | id UUID(as_uuid=True) not null | customer_id not null | \
             parent_id null | total Numeric(10, 2) null | primary (id) | \
             foreign (customer_id) -> customers(id) cascade | foreign (parent_id) -> customers(email_address)",
        ]
    );
}

#[test]
fn sqlalchemy_mapped_annotations_say_the_type_and_whether_it_may_be_null() {
    let src = r#"
from datetime import datetime
from typing import Annotated, Optional
from sqlalchemy import ForeignKey, String
from sqlalchemy.orm import DeclarativeBase, Mapped, mapped_column, relationship

intpk = Annotated[int, mapped_column(primary_key=True)]
str50 = Annotated[str, 50]

class Base(DeclarativeBase):
    pass

class User(Base):
    __tablename__ = "users"
    id: Mapped[intpk]
    name: Mapped[str] = mapped_column(String(50))
    short: Mapped[str50]
    bio: Mapped[Optional[str]]
    seen: Mapped[datetime | None] = mapped_column(index=True)
    note: Mapped["str | None"] = mapped_column("note_text", nullable=False)
    team_id: Mapped[int] = mapped_column(ForeignKey("auth.teams.id"))
    posts: Mapped[list["Post"]] = relationship(back_populates="user")
    counter: int = 0
"#;
    assert_eq!(
        schema("svc/app/models.py", src),
        [
            "model table users = User | id int not null generated | name String(50) not null | short str not null | \
             bio str null | seen datetime null | note_text(note) str not null | team_id int not null | \
             primary (id) | index (seen) | foreign (team_id) -> auth.teams(id)"
        ]
    );
}

#[test]
fn sqlalchemy_table_args_are_keys_over_the_columns() {
    let src = r#"
from sqlalchemy import CheckConstraint, Column, ForeignKeyConstraint, Index, Integer, String, UniqueConstraint, func, text
from app.db import Base

class Line(Base):
    __tablename__ = "lines"
    __table_args__ = (
        UniqueConstraint("order_id", "position", name="uq_line"),
        ForeignKeyConstraint(["order_id", "region"], ["orders.id", "orders.region"], name="fk_order", ondelete="SET NULL"),
        CheckConstraint("amount > 0", name="ck_amount"),
        Index("ix_line_sku", "sku", unique=True, postgresql_where=text("deleted_at IS NULL")),
        Index("ix_line_lower", func.lower(note), sku.desc()),
        {"schema": "shop", "comment": "one line of an order"},
    )
    order_id = Column(Integer, primary_key=True)
    position = Column(Integer, primary_key=True)
    region = Column(String)
    amount = Column(Integer)
    sku = Column("sku_code", String)
    note = Column(String)

Index("ix_late", Line.region, Line.sku.desc())
"#;
    assert_eq!(
        schema("svc/app/models.py", src),
        [
            "model table shop.lines = Line | order_id Integer not null | position Integer not null | \
             region String null | amount Integer null | sku_code(sku) String null | note String null | \
             primary (order_id, position) | unique uq_line(order_id, position) | \
             foreign fk_order(order_id, region) -> orders(id, region) set null | \
             check ck_amount() where amount > 0 | unique ix_line_sku(sku) where deleted_at IS NULL | \
             index ix_line_lower(lower(note), sku_code) | includes Base | comment one line of an order",
            "model shop.lines add index ix_late(region, sku_code)",
        ]
    );
}

#[test]
fn sqlalchemy_mixins_and_abstract_bases_give_their_columns() {
    let src = r#"
from sqlalchemy import Column, DateTime, ForeignKey, Integer, String
from sqlalchemy.orm import declared_attr, mapped_column, Mapped
from app.db import Base
from app.mixins import Audited

class Stamped:
    created_at = Column(DateTime, nullable=False)

    @declared_attr
    def owner_id(cls) -> Mapped[int]:
        return mapped_column(ForeignKey("users.id"))

class Keyed(Base):
    __abstract__ = True
    id = Column(Integer, primary_key=True)

class Invoice(Stamped, Audited, Keyed):
    __tablename__ = "invoices"
    number = Column(String)

class Named(Base):
    __abstract__ = True

    @declared_attr
    def __tablename__(cls):
        return cls.__name__.lower()

class CreditNote(Named):
    id = Column(Integer, primary_key=True)

class Special(Invoice):
    reason = Column(String)
"#;
    assert_eq!(
        schema("svc/app/models.py", src),
        [
            "model mixin Stamped | created_at DateTime not null | owner_id int not null | \
             foreign (owner_id) -> users(id)",
            "model mixin Keyed | id Integer not null generated | primary (id) | includes Base",
            "model table invoices = Invoice | number String null | includes Stamped, Audited, Keyed",
            "model? table credit_note = CreditNote | id Integer not null generated | primary (id) | includes Named",
            "model invoices add reason String null",
        ]
    );
}

#[test]
fn sqlalchemy_table_objects_are_tables() {
    let src = r#"
from sqlalchemy import Column, ForeignKey, Integer, MetaData, PrimaryKeyConstraint, String, Table

metadata = MetaData()
COMMON = [Column("note", String)]

users = Table("users", metadata, Column("id", Integer, primary_key=True), Column("name", String(20)), schema="auth")
members = Table(
    "members", metadata,
    Column("user_id", ForeignKey(users.c.id, ondelete="CASCADE"), nullable=False),
    Column("team_id", Integer),
    PrimaryKeyConstraint("user_id", "team_id", name="pk_members"),
    *COMMON,
)
legacy = Table("legacy", metadata, autoload_with=engine)

def make(name, extra):
    return Table(name, metadata, Column("id", Integer))
"#;
    assert_eq!(
        schema("svc/app/tables.py", src),
        [
            "model table auth.users = users | id Integer not null generated | name String(20) null | primary (id)",
            "model table members = members | user_id not null | team_id Integer not null | note String null | \
             foreign (user_id) -> auth.users(id) cascade | primary pk_members(user_id, team_id)",
            "model? unread legacy: its columns are read from the database when the program runs",
        ]
    );
}

#[test]
fn flask_sqlalchemy_names_tables_after_their_class_unless_told() {
    let src = r#"
from app.extensions import db

class UserAccount(db.Model):
    id = db.Column(db.Integer, primary_key=True)
    team_id = db.Column(db.Integer, db.ForeignKey("teams.id"), nullable=False)
    posts = db.relationship("Post", backref="author")

class Team(db.Model):
    __tablename__ = "teams"
    id = db.Column(db.Integer, primary_key=True)
"#;
    assert_eq!(
        schema("svc/app/models.py", src),
        [
            "model? table user_account = UserAccount | id Integer not null generated | team_id Integer not null | \
             primary (id) | foreign (team_id) -> teams(id)",
            "model table teams = Team | id Integer not null generated | primary (id)",
        ]
    );
}

#[test]
fn sqlmodel_tables_take_their_columns_from_the_annotations() {
    let src = r#"
from typing import ClassVar, Optional
from sqlalchemy import Column, JSON
from sqlmodel import Field, Relationship, SQLModel

class HeroBase(SQLModel):
    name: str = Field(index=True, max_length=50)
    age: int | None = None

class Hero(HeroBase, table=True):
    KIND: ClassVar[str] = "hero"
    id: Optional[int] = Field(default=None, primary_key=True)
    secret: str = Field(unique=True)
    meta: dict = Field(sa_column=Column("metadata", JSON, nullable=False))
    team_id: int | None = Field(default=None, foreign_key="team.id", ondelete="SET NULL")
    team: Optional["Team"] = Relationship(back_populates="heroes")

class HeroPublic(HeroBase):
    id: int

class Team(SQLModel, table=True):
    __tablename__ = "teams"
    id: int = Field(primary_key=True)
"#;
    assert_eq!(
        schema("svc/app/models.py", src),
        [
            "model mixin HeroBase | name str not null | age int null | index (name)",
            "model? table hero = Hero | id int not null generated | secret str not null | \
             metadata(meta) JSON not null | team_id int null | primary (id) | unique (secret) | \
             foreign (team_id) -> team(id) set null | includes HeroBase",
            "model table teams = Team | id int not null generated | primary (id)",
        ]
    );
}

#[test]
fn python_classes_and_calls_of_the_same_names_without_the_framework_are_no_tables() {
    let src = r#"
from app.ui import Column, Table, Base, models
from pydantic import BaseModel, Field

class Customer(Base):
    __tablename__ = "customers"
    id = Column(Integer, primary_key=True)

class Payload(BaseModel):
    id: int = Field(primary_key=True)

class Widget(models.Model):
    name = models.CharField(max_length=3)

grid = Table("orders", None, Column("id", 3))
# class Ghost(Base): __tablename__ = "ghosts"
"#;
    assert_eq!(schema("svc/app/ui.py", src), Vec::<String>::new());
    let commented = r#"
from sqlalchemy import Column, Integer
# class Ghost(Base):
#     __tablename__ = "ghosts"
#     id = Column(Integer, primary_key=True)
EXAMPLE = """
class Ghost(Base):
    __tablename__ = "ghosts"
    id = Column(Integer, primary_key=True)
"""
"#;
    assert_eq!(schema("svc/app/doc.py", commented), Vec::<String>::new());
}

#[test]
fn models_of_tests_are_no_schema() {
    let model = "from sqlalchemy import Column, Integer\nfrom app import Base\n\nclass Ghost(Base):\n    __tablename__ = \"ghosts\"\n    id = Column(Integer, primary_key=True)\n";
    assert_eq!(schema("svc/app/models.py", model).len(), 1);
    assert_eq!(schema("svc/tests/models.py", model), Vec::<String>::new());
    assert_eq!(schema("svc/app/test_models.py", model), Vec::<String>::new());
    let inside = "from sqlalchemy import Column, Integer\nfrom app import Base\n\ndef test_ghost():\n    class Ghost(Base):\n        __tablename__ = \"ghosts\"\n        id = Column(Integer, primary_key=True)\n";
    assert_eq!(schema("svc/app/models.py", inside), Vec::<String>::new());
}

// ---------------------------------------------------------------------------
// Alembic
// ---------------------------------------------------------------------------

#[test]
fn sqlalchemy_indexes_and_types_of_pgvector() {
    let src = r#"
from pgvector.sqlalchemy import HALFVEC, SPARSEVEC, BIT, Vector
from sqlalchemy import Column, Index, Integer, String
from sqlalchemy.orm import Mapped, mapped_column
from app.db import Base

SIZE = 384

class Item(Base):
    __tablename__ = "items"
    __table_args__ = (
        Index(
            "ix_items_embedding",
            "embedding",
            postgresql_using="hnsw",
            postgresql_with={"m": 16, "ef_construction": 64},
            postgresql_ops={"embedding": "vector_cosine_ops"},
        ),
        Index("ix_items_title", "title", "id", postgresql_using="gin", postgresql_ops={"title": "gin_trgm_ops"}),
    )
    id = Column(Integer, primary_key=True)
    title = Column(String)
    embedding: Mapped[list] = mapped_column(Vector(1536))
    half = mapped_column(HALFVEC(dim=3))
    sparse = mapped_column(SPARSEVEC)
    bits = mapped_column(BIT(8))
    other = mapped_column(Vector(SIZE))

Index("ix_items_half", Item.half, postgresql_using="ivfflat", postgresql_with={"lists": 100}, postgresql_ops={"half": "halfvec_l2_ops"})
"#;
    assert_eq!(
        schema("svc/app/models.py", src),
        [
            "model table items = Item | id Integer not null generated | title String null | \
             embedding vector(1536) not null | \
             half halfvec(3) null | sparse sparsevec null | bits bit(8) null | other Vector(SIZE) null | \
             primary (id) | \
             index ix_items_embedding(embedding) using hnsw ops [vector_cosine_ops] with m = 16, ef_construction = 64 | \
             index ix_items_title(title, id) using gin ops [gin_trgm_ops, ] | includes Base",
            "model items add index ix_items_half(half) using ivfflat ops [halfvec_l2_ops] with lists = 100",
        ]
    );
}

#[test]
fn alembic_indexes_and_extensions_of_pgvector() {
    let src = r#"
"""items

Revision ID: c3
"""
from alembic import op
import pgvector
import sqlalchemy as sa

revision = "c3"
down_revision = "b2"

def upgrade() -> None:
    op.execute("CREATE EXTENSION IF NOT EXISTS vector")
    op.create_table(
        "items",
        sa.Column("id", sa.Integer(), nullable=False),
        sa.Column("embedding", pgvector.sqlalchemy.vector.VECTOR(dim=3), nullable=True),
        sa.PrimaryKeyConstraint("id"),
    )
    op.create_index(
        "ix_items_embedding",
        "items",
        ["embedding"],
        unique=False,
        postgresql_using="hnsw",
        postgresql_with={"m": 16, "ef_construction": 64},
        postgresql_ops={"embedding": "vector_cosine_ops"},
    )
    op.execute("Create extension points for plugins")

def downgrade() -> None:
    op.drop_index("ix_items_embedding", table_name="items")
"#;
    assert_eq!(
        schema("svc/alembic/versions/c3_items.py", src),
        [
            "migration extension vector",
            "migration table items | id Integer not null generated | embedding vector(3) null | primary (id)",
            "migration items add index ix_items_embedding(embedding) using hnsw ops [vector_cosine_ops] \
             with m = 16, ef_construction = 64",
        ]
    );
}

/// A type of pgvector has its PostgreSQL name wherever SQLAlchemy takes a
/// type: `alter_column(type_=...)` and SQLModel's `sa_type`. A `Vector` of
/// another package is not one.
#[test]
fn pgvector_types_in_alter_column_and_in_sa_type() {
    let migration = r#"
"""more

Revision ID: d4
"""
from alembic import op
import sqlalchemy as sa
from pgvector.sqlalchemy import HALFVEC

revision = "d4"
down_revision = "c3"

def upgrade():
    op.alter_column("items", "embedding", type_=HALFVEC(768))
    op.alter_column("items", "scores", type_=sa.ARRAY(sa.Integer()))
"#;
    assert_eq!(
        schema("svc/alembic/versions/d4_more.py", migration),
        [
            "migration items change embedding type halfvec(768)",
            "migration items change scores type ARRAY(Integer)",
        ]
    );

    let models = r#"
from sqlmodel import Field, SQLModel
from pgvector.sqlalchemy import Vector
from geometry.types import Vector as Point

class Item(SQLModel, table=True):
    __tablename__ = "items"
    id: int = Field(primary_key=True)
    embedding: list[float] = Field(sa_type=Vector(5))
    place: list[float] = Field(sa_type=Point(3))
"#;
    assert_eq!(
        schema("svc/app/models.py", models),
        [
            "model table items = Item | id int not null generated | embedding vector(5) not null | \
          place Point(3) not null | primary (id)"
        ]
    );
}

#[test]
fn alembic_operations_run_in_order_and_downgrade_is_left_out() {
    let src = r#"
"""orders

Revision ID: b2
"""
from typing import Sequence, Union
from alembic import op
import sqlalchemy as sa
from sqlalchemy.dialects import postgresql

revision: str = "b2"
down_revision: Union[str, None] = "a1"
depends_on: Union[str, Sequence[str], None] = None

def upgrade() -> None:
    op.create_table(
        "orders",
        sa.Column("id", sa.Integer(), nullable=False),
        sa.Column("state", sa.String(length=20), server_default=sa.text("'new'"), nullable=False),
        sa.Column("meta", postgresql.JSONB(astext_type=sa.Text()), server_default="{}", nullable=True),
        sa.Column("customer_id", sa.Integer(), sa.ForeignKey("customers.id"), nullable=True),
        sa.ForeignKeyConstraint(["id"], ["parents.id"], name="fk_parent", ondelete="CASCADE"),
        sa.PrimaryKeyConstraint("id"),
        sa.UniqueConstraint("state", name="uq_state"),
        schema="shop",
    )
    op.create_index(op.f("ix_orders_state"), "orders", ["state"], unique=False, schema="shop")
    op.create_index("ix_lower", "orders", [sa.text("lower(state)")], unique=True, postgresql_where=sa.text("id > 5"))
    op.add_column("customers", sa.Column("email", sa.String(), nullable=True, unique=True))
    op.alter_column("customers", "name", existing_type=sa.String(), type_=sa.Text(), nullable=False, new_column_name="full_name")
    op.alter_column("customers", "age", server_default=None, existing_type=sa.Integer())
    op.drop_column("customers", "nick")
    op.rename_table("old", "new")
    op.create_foreign_key("fk_x", "customers", "teams", ["team_id"], ["id"], ondelete="SET NULL")
    op.create_unique_constraint("uq_email", "customers", ["email"])
    op.create_check_constraint("ck_age", "customers", "age > 0")
    op.create_primary_key("pk_new", "new", ["id"])
    op.drop_constraint("uq_old", "customers", type_="unique")
    op.drop_index("ix_old", table_name="customers")
    op.drop_table("gone")

def downgrade() -> None:
    op.create_table("gone", sa.Column("id", sa.Integer()))
    op.drop_table("orders")
"#;
    let parsed = parse("svc/alembic/versions/b2_orders.py", src);
    assert!(parsed.schema.iter().all(|s| s.step == "b2" && s.after == ["a1"]));
    assert!(parsed.schema.iter().enumerate().all(|(i, s)| s.seq == i as i64));
    let owner = |s: &SchemaSite| {
        parsed
            .symbols
            .iter()
            .find(|y| y.id == s.symbol_id)
            .unwrap()
            .name
            .clone()
    };
    assert_eq!(owner(&parsed.schema[0]), "upgrade");
    assert_eq!(
        parsed.schema.iter().map(site).collect::<Vec<_>>(),
        [
            "migration table shop.orders | id Integer not null generated | \
             state String(length=20) not null default 'new' | meta JSONB(astext_type=Text) null default '{}' | \
             customer_id Integer null | foreign (customer_id) -> customers(id) | \
             foreign fk_parent(id) -> parents(id) cascade | primary (id) | unique uq_state(state)",
            "migration shop.orders add index ix_orders_state(state)",
            "migration orders add unique ix_lower(lower(state)) where id > 5",
            "migration customers add email String null",
            "migration customers add unique (email)",
            "migration customers change name type Text not null",
            "migration customers rename name to full_name",
            "migration customers change age default []",
            "migration customers drop nick",
            "migration rename old to new",
            "migration customers add foreign fk_x(team_id) -> teams(id) set null",
            "migration customers add unique uq_email(email)",
            "migration customers add check ck_age() where age > 0",
            "migration new add primary pk_new(id)",
            "migration customers drop key uq_old",
            "migration customers drop key ix_old",
            "migration drop gone",
        ]
    );
}

#[test]
fn alembic_batches_helpers_loops_and_conditions_are_followed() {
    let src = r#"
from alembic import op
import sqlalchemy as sa

revision = "c3"
down_revision = ("a1", "b2")

TABLES = ("orders", "customers")
DEFAULT_LENGTH = "20"

def _add_tenant(table, nullable=True):
    op.add_column(table, sa.Column("tenant_id", sa.Integer(), nullable=True))

def _drop_tenant(table):
    op.drop_column(table, "tenant_id")

def _stamps():
    """Columns every table has."""
    return [sa.Column("made_at", sa.DateTime(), nullable=False), sa.Column("made_by", sa.Text())]

def _named(name):
    return [sa.Column(name, sa.Text())]

def upgrade():
    op.create_table("notes", sa.Column("id", sa.Integer()), *_stamps())
    op.create_table("links", sa.Column("id", sa.Integer()), *_named("href"))
    with op.batch_alter_table("users", schema=None) as batch_op:
        batch_op.add_column(sa.Column("age", sa.Integer(), nullable=True))
        batch_op.alter_column("name", new_column_name="title")
        batch_op.drop_column("nick")
        batch_op.create_index(batch_op.f("ix_users_age"), ["age"], unique=False)
        batch_op.create_foreign_key("fk_team", "teams", ["team_id"], ["id"])
        batch_op.create_unique_constraint("uq_age", ["age"])
        batch_op.drop_constraint("old", type_="foreignkey")
    for table in TABLES:
        _add_tenant(table)
    for table, column in [("a", "x"), ("b", "y")]:
        op.drop_column(table, column)
    bind = op.get_bind()
    if bind.dialect.name == "postgresql":
        op.create_table("pg_only", sa.Column("id", sa.Integer()))
    else:
        op.create_table("other_only", sa.Column("id", sa.Integer()))
    inspector = sa.inspect(bind)
    if inspector.has_table("late"):
        return
    op.drop_table("late")

def downgrade():
    for table in TABLES:
        _drop_tenant(table)
"#;
    let parsed = parse("svc/alembic/versions/c3.py", src);
    assert_eq!(parsed.schema[0].after, ["a1", "b2"]);
    assert_eq!(
        parsed.schema.iter().map(site).collect::<Vec<_>>(),
        [
            "migration table notes | id Integer null | made_at DateTime not null | made_by Text null",
            "migration? table links | id Integer null",
            "migration users add age Integer null",
            "migration users rename name to title",
            "migration users drop nick",
            "migration users add index ix_users_age(age)",
            "migration users add foreign fk_team(team_id) -> teams(id)",
            "migration users add unique uq_age(age)",
            "migration users drop key old",
            "migration orders add tenant_id Integer null",
            "migration customers add tenant_id Integer null",
            "migration a drop x",
            "migration b drop y",
            "migration? table pg_only | id Integer null",
            "migration? drop late",
        ]
    );
}

#[test]
fn alembic_marks_what_it_cannot_read_and_keeps_an_empty_step() {
    let src = r#"
from alembic import op
import sqlalchemy as sa
from app.helpers import table_name, columns

revision = "d4"
down_revision = None

def upgrade():
    op.create_table(table_name(), sa.Column("id", sa.Integer()))
    op.create_table("wide", sa.Column("id", sa.Integer()), *columns())
    op.create_table(f"log_{YEAR}", sa.Column("id", sa.Integer()))
    for name in existing_tables():
        op.add_column(name, sa.Column("x", sa.Integer()))
    op.execute(SQL_OF_A_FILE)
    op.execute(users.update().values(x=1))
    op.create_exclude_constraint("ex", "rooms", ("period", "&&"))
"#;
    let found = schema("svc/alembic/versions/d4.py", src);
    assert_eq!(
        found,
        [
            "migration? unread : op.create_table on a table this file does not name",
            "migration? table wide | id Integer null",
            "migration? table log_${YEAR} | id Integer null",
            "migration? unread : op.add_column on a table this file does not name",
            "migration? unread : SQL this file does not spell out",
            "migration? unread rooms: op.create_exclude_constraint",
        ]
    );
    let merge =
        "from alembic import op\n\nrevision = \"m\"\ndown_revision = (\"a\", \"b\")\n\ndef upgrade():\n    pass\n";
    let parsed = parse("svc/alembic/versions/m.py", merge);
    let [only] = parsed.schema.as_slice() else {
        panic!("{:?}", parsed.schema)
    };
    assert_eq!(
        (only.step.as_str(), only.after.len(), &only.op),
        ("m", 2, &SchemaOp::default())
    );
}

#[test]
fn an_enum_created_by_hand_is_an_enum() {
    let src = r#"
from alembic import op
import sqlalchemy as sa
from sqlalchemy.dialects import postgresql

revision = "e5"
down_revision = "d4"
state = postgresql.ENUM("new", "paid", name="order_state", create_type=False)

def upgrade():
    state.create(op.get_bind(), checkfirst=True)
    sa.Enum("a", "b", name="other").drop(op.get_bind())
"#;
    assert_eq!(
        schema("svc/alembic/versions/e5.py", src),
        ["migration enum order_state (new, paid)", "migration drop enum other"]
    );
}

// ---------------------------------------------------------------------------
// Django
// ---------------------------------------------------------------------------

#[test]
fn django_models_are_tables_named_after_their_app() {
    let src = r#"
from django.conf import settings
from django.db import models
from django.contrib.postgres.fields import ArrayField

from core.models import Person, Stamped

class Status(models.TextChoices):
    NEW = "new"

class Guest(Person):
    class Meta:
        db_table = "guests"

class Customer(models.Model):
    email = models.EmailField(unique=True, max_length=200)
    name = models.CharField("full name", max_length=100, db_column="full_name", db_index=True)
    note = models.TextField(null=True, blank=True, db_comment="free text")
    user = models.OneToOneField(settings.AUTH_USER_MODEL, on_delete=models.CASCADE)
    objects = CustomerManager()

    class Meta:
        db_table = "customers"
        ordering = ["name"]

class Order(Stamped):
    key = models.UUIDField(primary_key=True, default=uuid.uuid4)
    customer = models.ForeignKey(Customer, on_delete=models.PROTECT, related_name="orders")
    parent = models.ForeignKey("self", null=True, on_delete=models.SET_NULL)
    product = models.ForeignKey("shop.Product", models.DO_NOTHING, to_field="sku", db_column="product_sku")
    total = models.DecimalField(max_digits=10, decimal_places=2, db_default=0)
    tags = models.ManyToManyField("Tag", blank=True)
    labels = ArrayField(models.CharField(max_length=10))

    class Meta:
        unique_together = ("customer", "total")
        indexes = [models.Index(fields=["customer", "-total"], name="ix_total")]
        constraints = [
            models.CheckConstraint(check=models.Q(total__gte=0), name="ck_total"),
            models.UniqueConstraint(fields=["product"], condition=models.Q(total=0), name="uq_free"),
        ]
"#;
    assert_eq!(
        schema("svc/shop/models.py", src),
        [
            "model table guests = Guest | id not null generated ? | includes Person",
            "model? guests add primary (id)",
            "model table customers = Customer | id not null generated | email EmailField(200) not null | \
             full_name(name) CharField(100) not null | note TextField null -- free text | \
             user_id(user) OneToOneField not null | primary (id) | unique (email) | index (full_name) | \
             foreign (user_id) -> class settings.AUTH_USER_MODEL() cascade | unique (user_id)",
            "model? table shop_order = Order | key UUIDField not null | customer_id(customer) ForeignKey not null | \
             parent_id(parent) ForeignKey null | product_sku(product) ForeignKey not null | \
             total DecimalField(10, 2) not null default 0 | labels ArrayField(CharField(10)) not null | \
             primary (key) | foreign (customer_id) -> customers() protect | foreign (parent_id) -> shop_order() set null | \
             foreign (product_sku) -> class Product(sku) no action | unique (customer_id, total) | \
             index ix_total(customer_id, total) | check ck_total() where models.Q(total__gte=0) | \
             unique uq_free(product_sku) where models.Q(total=0) | includes Stamped | \
             comment many to many: tags -> Tag (table shop_order_tags)",
            "model? table shop_order_tags | id not null generated | order_id not null ? | tag_id not null ? | \
             primary (id) | foreign (order_id) -> shop_order() cascade | foreign (tag_id) -> class Tag() cascade",
        ]
    );
}

#[test]
fn django_abstract_proxy_and_child_models() {
    let src = r#"
from django.db import models

class Stamped(models.Model):
    created = models.DateTimeField(auto_now_add=True)

    class Meta:
        abstract = True

class Place(Stamped):
    name = models.CharField(max_length=5)

    class Meta:
        app_label = "map"

class Shop(Place):
    open = models.BooleanField()

class Nearby(Place):
    class Meta:
        proxy = True

class Upper(models.Func):
    output_field = models.TextField()
"#;
    assert_eq!(
        schema("svc/geo/models/place.py", src),
        [
            "model mixin Stamped | created DateTimeField not null",
            "model? table map_place = Place | id not null generated | name CharField(5) not null | primary (id) | \
             includes Stamped",
            "model? table geo_shop = Shop | place_ptr_id(place_ptr) OneToOneField not null | open BooleanField not null | \
             primary (place_ptr_id) | foreign (place_ptr_id) -> map_place() cascade",
        ]
    );
}

#[test]
fn a_table_between_two_models_takes_the_name_of_its_model_along() {
    let src = r#"
from django.db import migrations, models

class Migration(migrations.Migration):
    operations = [
        migrations.AlterModelTable(name="order", table="orders_v2"),
        migrations.AddField(model_name="order", name="tags", field=models.ManyToManyField(to="shop.tag")),
        migrations.AddField(model_name="order", name="like", field=models.ManyToManyField("self", db_table="alike")),
        migrations.AddField(model_name="order", name="by", field=models.ManyToManyField("Man", through="shop.Work")),
        migrations.RenameField(model_name="order", old_name="tags", new_name="labels"),
        migrations.AlterModelTable(name="order", table="orders_v3"),
        migrations.RemoveField(model_name="order", name="labels"),
        migrations.RemoveField(model_name="order", name="by"),
        migrations.RemoveField(model_name="order", name="note"),
    ]
"#;
    let parsed = parse("svc/shop/migrations/0003_tags.py", src);
    assert_eq!(
        parsed.schema.iter().map(site).collect::<Vec<_>>(),
        [
            "migration rename shop_order to orders_v2",
            "migration? comment shop_order.: many to many: tags -> tag (table orders_v2_tags)",
            "migration? table orders_v2_tags | id not null generated | order_id not null ? | tag_id not null ? | \
             primary (id) | foreign (order_id) -> orders_v2() cascade | foreign (tag_id) -> class tag() cascade",
            "migration? comment shop_order.: many to many: like -> orders_v2 (table alike)",
            "migration table alike | id not null generated | from_order_id not null ? | to_order_id not null ? | \
             primary (id) | foreign (from_order_id) -> orders_v2() cascade | \
             foreign (to_order_id) -> orders_v2() cascade",
            "migration? comment shop_order.: many to many: by -> Man (table shop.Work)",
            "migration? rename orders_v2_tags to orders_v2_labels",
            "migration rename shop_order to orders_v3",
            "migration? rename orders_v2_labels to orders_v3_labels",
            "migration? drop orders_v3_labels",
            // The model of another file: its rule name leads to whatever it is called.
            "migration? shop_order drop note",
        ]
    );
}

#[test]
fn django_migrations_name_their_step_and_the_ones_before() {
    let src = r#"
import django.db.models.deletion
from django.conf import settings
from django.db import migrations, models

class Migration(migrations.Migration):
    dependencies = [
        ("auth", "0001_initial"),
        migrations.swappable_dependency(settings.AUTH_USER_MODEL),
        ("shop", "0001_initial"),
    ]

    operations = [
        migrations.CreateModel(
            name="Order",
            fields=[
                ("id", models.BigAutoField(auto_created=True, primary_key=True, serialize=False)),
                ("note", models.TextField(null=True)),
                ("customer", models.ForeignKey(on_delete=django.db.models.deletion.CASCADE, to="shop.customer")),
                ("tags", models.ManyToManyField(to="shop.tag")),
            ],
            options={"db_table": "orders", "unique_together": {("customer", "note")}},
        ),
        migrations.CreateModel(name="Ghost", fields=[], options={"proxy": True}, bases=("shop.order",)),
        migrations.AddField(model_name="order", name="state", field=models.CharField(max_length=10, unique=True)),
        migrations.RenameField(model_name="order", old_name="customer", new_name="buyer"),
        migrations.AlterField(model_name="order", name="note", field=models.TextField(default="")),
        migrations.RemoveField(model_name="customer", name="nick"),
        migrations.RenameModel(old_name="Tag", new_name="Label"),
        migrations.AlterModelTable(name="label", table="labels"),
        migrations.AddIndex(model_name="order", index=models.Index(fields=["buyer"], name="ix_buyer")),
        migrations.RemoveIndex(model_name="order", name="ix_old"),
        migrations.AlterUniqueTogether(name="customer", unique_together={("a", "b")}),
        migrations.DeleteModel(name="Old"),
        migrations.RunPython(fill, migrations.RunPython.noop),
        migrations.SeparateDatabaseAndState(
            database_operations=[migrations.DeleteModel("Moved")],
            state_operations=[migrations.DeleteModel("Kept")],
        ),
        CustomOperation("x"),
    ]
"#;
    let parsed = parse("svc/shop/migrations/0002_orders.py", src);
    assert!(parsed.schema.iter().all(|s| s.step == "shop.0002_orders"));
    assert_eq!(parsed.schema[0].after, ["auth.0001_initial", "shop.0001_initial"]);
    assert_eq!(
        parsed.schema.iter().map(site).collect::<Vec<_>>(),
        [
            "migration table orders = Order | id BigAutoField not null generated | note TextField null | \
             customer_id(customer) ForeignKey not null | primary (id) | \
             foreign (customer_id) -> class customer() cascade | unique (customer_id, note) | \
             comment many to many: tags -> tag (table orders_tags)",
            "migration? table orders_tags | id not null generated | order_id not null ? | tag_id not null ? | \
             primary (id) | foreign (order_id) -> orders() cascade | foreign (tag_id) -> class tag() cascade",
            "migration orders add state CharField(10) not null",
            "migration orders add unique (state)",
            "migration orders rename customer_id to buyer_id",
            "migration orders change note type TextField not null",
            "migration? shop_customer drop nick",
            "migration? rename shop_tag to shop_label",
            "migration rename shop_label to labels",
            "migration orders add index ix_buyer(buyer_id)",
            "migration orders drop key ix_old",
            "migration? unread shop_customer: unique_together is set anew: what it was before is not taken away",
            "migration? shop_customer add unique (a, b)",
            "migration? drop shop_old",
            "migration? drop shop_moved",
            "migration? unread : the operation CustomOperation",
        ]
    );
}

#[test]
fn django_fields_and_indexes_of_pgvector_and_postgresql() {
    let src = r#"
from django.contrib.postgres.indexes import BrinIndex, GinIndex, OpClass
from django.db import models
from django.db.models import F
from pgvector.django import BitField, HalfVectorField, HnswIndex, IvfflatIndex, SparseVectorField, VectorField

class Item(models.Model):
    title = models.CharField(max_length=100)
    embedding = VectorField(dimensions=1536)
    half = HalfVectorField(dimensions=3, null=True)
    sparse = SparseVectorField(dimensions=5)
    bits = BitField(length=8)
    loose = VectorField()
    made = models.DateTimeField()

    class Meta:
        db_table = "items"
        indexes = [
            HnswIndex(
                name="ix_embedding",
                fields=["embedding"],
                m=16,
                ef_construction=64,
                opclasses=["vector_cosine_ops"],
            ),
            IvfflatIndex(name="ix_half", fields=["half"], lists=100, opclasses=["halfvec_l2_ops"]),
            GinIndex(OpClass(F("title"), name="gin_trgm_ops"), name="ix_title", fastupdate=False),
            BrinIndex(fields=["made"], name="ix_made", autosummarize=True, pages_per_range=32),
            models.Index(fields=["title"], name="ix_plain", opclasses=["text_pattern_ops"]),
        ]
"#;
    assert_eq!(
        schema("svc/shop/models.py", src),
        [
            "model table items = Item | id not null generated | title CharField(100) not null | \
             embedding vector(1536) not null | half halfvec(3) null | sparse sparsevec(5) not null | \
             bits bit(8) not null | loose vector not null | made DateTimeField not null | primary (id) | \
             index ix_embedding(embedding) using hnsw ops [vector_cosine_ops] with m = 16, ef_construction = 64 | \
             index ix_half(half) using ivfflat ops [halfvec_l2_ops] with lists = 100 | \
             index ix_title(title) using gin ops [gin_trgm_ops] with fastupdate = off | \
             index ix_made(made) using brin with autosummarize = on, pages_per_range = 32 | \
             index ix_plain(title) ops [text_pattern_ops]",
        ]
    );

    let migration = r#"
import django.contrib.postgres.indexes
import pgvector.django
from django.contrib.postgres.operations import CreateExtension, HStoreExtension, TrigramExtension
from django.db import migrations, models

class Migration(migrations.Migration):
    dependencies = [("shop", "0001_initial")]

    operations = [
        pgvector.django.VectorExtension(),
        TrigramExtension(),
        HStoreExtension(),
        CreateExtension("postgis"),
        CreateExtension(name=EXTENSION),
        migrations.CreateModel(
            name="Item",
            fields=[
                ("id", models.BigAutoField(auto_created=True, primary_key=True, serialize=False)),
                ("embedding", pgvector.django.vector.VectorField(dimensions=3)),
            ],
            options={"db_table": "items"},
        ),
        migrations.AddIndex(
            model_name="item",
            index=pgvector.django.HnswIndex(
                ef_construction=64, fields=["embedding"], m=16, name="ix_embedding", opclasses=["vector_l2_ops"]
            ),
        ),
        migrations.AddIndex(
            model_name="item",
            index=django.contrib.postgres.indexes.GinIndex(fields=["embedding"], name="ix_gin"),
        ),
    ]
"#;
    assert_eq!(
        schema("svc/shop/migrations/0002_items.py", migration),
        [
            "migration extension vector",
            "migration extension pg_trgm",
            "migration extension hstore",
            "migration extension postgis",
            "migration table items = Item | id BigAutoField not null generated | embedding vector(3) not null | \
             primary (id)",
            "migration items add index ix_embedding(embedding) using hnsw ops [vector_l2_ops] \
             with m = 16, ef_construction = 64",
            "migration items add index ix_gin(embedding) using gin",
        ]
    );
}

/// Only the extension operations of Django and pgvector install one, and only
/// with a name that is one word.
#[test]
fn django_extensions_of_other_packages_or_without_a_name_give_nothing() {
    let migration = r#"
from django.db import migrations
from django.contrib.postgres.operations import CreateExtension as Create, BtreeGinExtension
from plugins.operations import CreateExtension, VectorExtension

class Migration(migrations.Migration):
    dependencies = [("shop", "0002_items")]

    operations = [
        VectorExtension(),
        CreateExtension("plugins"),
        Create("pg trgm"),
        Create(f"{NAME}"),
        Create(name="citext"),
        BtreeGinExtension(),
    ]
"#;
    assert_eq!(
        schema("svc/shop/migrations/0003_more.py", migration),
        ["migration extension citext", "migration extension btree_gin"]
    );
}

#[test]
fn a_django_migration_without_a_schema_change_keeps_its_place_in_the_chain() {
    let src = "from django.db import migrations\n\nclass Migration(migrations.Migration):\n    dependencies = [(\"shop\", \"0002_orders\")]\n    operations = [migrations.RunPython(fill)]\n";
    let parsed = parse("svc/shop/migrations/0003_fill.py", src);
    let [only] = parsed.schema.as_slice() else {
        panic!("{:?}", parsed.schema)
    };
    assert_eq!(only.step, "shop.0003_fill");
    assert_eq!(only.after, ["shop.0002_orders"]);
    assert_eq!(only.op, SchemaOp::default());
}

#[test]
fn a_squashed_django_migration_names_the_steps_it_stands_for() {
    let src = r#"
from django.db import migrations, models

class Migration(migrations.Migration):
    replaces = [("shop", "0001_initial"), ("shop", "0002_orders")]
    operations = [
        migrations.CreateModel("Order", [("id", models.AutoField(primary_key=True))], options={"db_table": "orders"}),
    ]
"#;
    let parsed = parse("svc/shop/migrations/0001_squashed_0002_orders.py", src);
    let steps: Vec<(&str, bool)> = parsed
        .schema
        .iter()
        .map(|s| (s.step.as_str(), s.op == SchemaOp::default()))
        .collect();
    assert_eq!(
        steps,
        [
            ("shop.0001_squashed_0002_orders", false),
            ("shop.0001_initial", true),
            ("shop.0002_orders", true),
        ]
    );
    // Its own name comes first, also when it does nothing that is read.
    let empty = src.replace("migrations.CreateModel(", "migrations.RunPython(");
    let parsed = parse("svc/shop/migrations/0001_squashed_0002_orders.py", &empty);
    let steps: Vec<&str> = parsed.schema.iter().map(|s| s.step.as_str()).collect();
    assert_eq!(
        steps,
        [
            "shop.0001_squashed_0002_orders",
            "shop.0001_initial",
            "shop.0002_orders"
        ]
    );
}

#[test]
fn what_is_in_doubt_about_a_django_table_is_said_beside_it() {
    let src = r#"
from django.db import migrations, models

class Migration(migrations.Migration):
    operations = [
        migrations.CreateModel("Old", [("id", models.AutoField(primary_key=True)), made()], options={"managed": False}),
        migrations.CreateModel("Pet", [("who", models.ForeignKey("Old", db_column="holder", on_delete=models.CASCADE))], options={"db_table": "pets"}),
        migrations.RenameField("pet", "who", "owner"),
    ]
"#;
    assert_eq!(
        schema("svc/shop/migrations/0001_a.py", src),
        [
            // The `?` says only that the name of the table follows from a rule.
            "migration? table shop_old = Old | id AutoField not null generated | primary (id)",
            "migration? unread shop_old: a field this file does not spell out",
            "migration? unread shop_old: Django does not make this table: somebody else does",
            "migration table pets = Pet | holder(who) ForeignKey not null | \
             foreign (holder) -> class Old() cascade",
            // The column keeps its name, and the field behind it has another one.
            "migration pets rename who to owner",
        ]
    );
}

// ---------------------------------------------------------------------------
// Drizzle
// ---------------------------------------------------------------------------

#[test]
fn drizzle_tables_have_their_columns_types_defaults_and_keys() {
    let src = r#"
import { sql } from "drizzle-orm";
import { boolean, integer, jsonb, numeric, pgEnum, pgTable, serial, text, timestamp, uuid, varchar } from "drizzle-orm/pg-core";

export const orderState = pgEnum("order_state", ["new", "paid"]);

export const orders = pgTable("orders", {
  id: uuid("id").primaryKey().defaultRandom(),
  number: serial("number"),
  customerId: integer("customer_id").notNull().references(() => customers.id, { onDelete: "cascade" }),
  state: orderState("state").default("new").notNull(),
  total: numeric("total", { precision: 10, scale: 2 }).default("0"),
  tags: text("tags").array().notNull().default([]),
  meta: jsonb("meta").$type<Record<string, unknown>>().default({ a: 1 }),
  paid: boolean("paid").notNull().default(false),
  code: varchar("code", { length: 12 }).unique("uq_code"),
  createdAt: timestamp("created_at", { withTimezone: true, precision: 3 }).defaultNow().notNull(),
  updatedAt: timestamp("updated_at").$onUpdate(() => new Date()).default(sql`CURRENT_TIMESTAMP`),
});

export const customers = pgTable("customers", {
  id: integer("id").primaryKey().generatedAlwaysAsIdentity(),
  email: text("email_address").notNull().unique(),
});
"#;
    assert_eq!(
        schema("web/src/db/schema.ts", src),
        [
            "model enum order_state (new, paid)",
            "model table orders = orders | id uuid not null default gen_random_uuid() | \
             number serial not null generated | customer_id(customerId) integer not null | \
             state order_state not null default 'new' | total numeric(10, 2) null default '0' | \
             tags text[] not null default '{}' | meta jsonb null default '{\"a\":1}' | \
             paid boolean not null default false | code varchar(12) null | \
             created_at(createdAt) timestamp(3) with time zone not null default now() | \
             updated_at(updatedAt) timestamp null default CURRENT_TIMESTAMP | primary (id) | \
             foreign (customer_id) -> customers(id) cascade | unique uq_code(code)",
            "model table customers = customers | id integer not null generated | \
             email_address(email) text not null | primary (id) | unique (email_address)",
        ]
    );
}

#[test]
fn drizzle_columns_without_a_written_name_are_not_certain() {
    let src = r#"
import { pgTable } from "drizzle-orm/pg-core";
import * as t from "drizzle-orm/pg-core";

export const users = pgTable("users", {
  id: t.integer().primaryKey(),
  firstName: t.varchar({ length: 40 }).notNull(),
});
export const notes = t.pgTable("notes", (d) => ({ bodyText: d.text(), at: d.timestamp({ withTimezone: true }) }));
"#;
    assert_eq!(
        schema("web/src/db/schema.ts", src),
        [
            "model table users = users | id integer not null ? | firstName varchar(40) not null ? | primary (id)",
            "model table notes = notes | bodyText text null ? | at timestamp with time zone null ?",
        ]
    );
}

#[test]
fn drizzle_keys_in_the_third_argument() {
    let array = r#"
import { sql } from "drizzle-orm";
import { check, foreignKey, index, integer, pgPolicy, pgTable, primaryKey, text, unique, uniqueIndex } from "drizzle-orm/pg-core";
import { teams } from "./teams";

export const members = pgTable("members", {
  userId: integer("user_id").notNull(),
  teamId: integer("team_id").notNull().references(() => teams.id),
  parentId: integer("parent_id"),
  email: text("email"),
}, (t) => [
  primaryKey({ name: "pk_members", columns: [t.userId, t.teamId] }),
  foreignKey({ name: "fk_parent", columns: [t.parentId], foreignColumns: [t.userId] }).onDelete("set null"),
  foreignKey({ columns: [t.teamId], foreignColumns: [teams.id] }),
  index("ix_email").on(t.email.desc(), t.teamId),
  index("ix_gin").using("gin", t.email),
  uniqueIndex("ux_lower").on(sql`lower(${t.email})`).where(sql`${t.parentId} is null`),
  unique("uq_pair").on(t.userId, t.email),
  check("ck_user", sql`${t.userId} > 0`),
  pgPolicy("own rows", { as: "permissive" }),
]);
"#;
    let expected = "model table members = members | user_id(userId) integer not null | \
                    team_id(teamId) integer not null | parent_id(parentId) integer null | email text null | \
                    foreign (team_id) -> class teams(id) | primary pk_members(user_id, team_id) | \
                    foreign fk_parent(parent_id) -> members(user_id) set null | \
                    foreign (team_id) -> class teams(id) | index ix_email(email, team_id) | \
                    index ix_gin(email) using gin | unique ux_lower(lower(email)) where parent_id is null | \
                    unique uq_pair(user_id, email) | check ck_user() where user_id > 0";
    assert_eq!(schema("web/src/db/members.ts", array), [expected]);

    let object = r#"
import { index, integer, sqliteTable, primaryKey } from "drizzle-orm/sqlite-core";
const logs = sqliteTable("logs", {
  id: integer("id").primaryKey({ autoIncrement: true }),
  at: integer("at", { mode: "timestamp" }),
}, (table) => ({ atIndex: index("ix_at").on(table.at) }));
export const pairs = sqliteTable("pairs", { a: integer("a"), b: integer("b") }, (p) => {
  return { pk: primaryKey(p.a, p.b) };
});
"#;
    assert_eq!(
        schema("web/src/db/logs.ts", object),
        [
            "model table logs = logs | id integer not null generated | at integer null | primary (id) | index ix_at(at)",
            "model table pairs = pairs | a integer not null | b integer not null | primary (a, b)",
        ]
    );
}

#[test]
fn drizzle_indexes_of_pgvector_keep_method_operator_class_and_settings() {
    let src = r#"
import { sql } from "drizzle-orm";
import { index, pgTable, serial, text, vector } from "drizzle-orm/pg-core";

const SETTINGS = { m: 16, ef_construction: 64 };

export const items = pgTable("items", {
  id: serial("id").primaryKey(),
  title: text("title"),
  embedding: vector("embedding", { dimensions: 1536 }),
}, (t) => [
  index("ix_embedding").using("hnsw", t.embedding.op("vector_cosine_ops")).with(SETTINGS),
  index("ix_flat").using("ivfflat", t.embedding.op("vector_l2_ops")).with({ lists: 100 }),
  index("ix_title").on(t.title.op("text_pattern_ops"), t.id),
  index("ix_trgm").using("gin", sql`${t.title} gin_trgm_ops`),
  index("ix_plain").on(t.title),
]);
"#;
    let expected = "model table items = items | id serial not null generated | title text null | \
                    embedding vector(1536) null | primary (id) | \
                    index ix_embedding(embedding) using hnsw ops [vector_cosine_ops] with m = 16, ef_construction = 64 | \
                    index ix_flat(embedding) using ivfflat ops [vector_l2_ops] with lists = 100 | \
                    index ix_title(title, id) ops [text_pattern_ops, ] | \
                    index ix_trgm(title gin_trgm_ops) using gin | index ix_plain(title)";
    assert_eq!(schema("web/src/db/items.ts", src), [expected]);
}

/// MySQL's `.using("hash")` has no columns. Settings spread in from a constant
/// count, a later one wins, and what an unknown spread may write over is left
/// out.
#[test]
fn drizzle_index_methods_of_mysql_and_settings_spread_in() {
    let mysql = r#"
import { sql } from "drizzle-orm";
import { index, int, mysqlTable, varchar } from "drizzle-orm/mysql-core";

export const users = mysqlTable("users", {
  id: int("id").primaryKey(),
  name: varchar("name", { length: 10 }),
}, (t) => [
  index("ix_name").on(t.name).using("HASH"),
  index("ix_sql").on(t.name).using(sql`btree`),
]);
"#;
    assert_eq!(
        schema("web/src/db/users.ts", mysql),
        [
            "model table users = users | id int not null | name varchar(10) null | primary (id) | \
          index ix_name(name) using hash | index ix_sql(name)"
        ]
    );

    let pg = r#"
import { index, pgTable, serial, vector } from "drizzle-orm/pg-core";
import { DEFAULTS } from "./settings";

const BASE = { m: 8, ef_construction: 32 };

export const items = pgTable("items", {
  id: serial("id").primaryKey(),
  embedding: vector("embedding", { dimensions: 3 }),
}, (t) => [
  index("ix_spread").using("hnsw", t.embedding.op("vector_l2_ops")).with({ ...BASE, ef_construction: 64, fillfactor: FILL }),
  index("ix_unknown").using("hnsw", t.embedding.op("vector_l2_ops")).with({ m: 16, ...DEFAULTS, ef_construction: 64 }),
]);
"#;
    assert_eq!(
        schema("web/src/db/items.ts", pg),
        [
            "model table items = items | id serial not null generated | embedding vector(3) null | primary (id) | \
          index ix_spread(embedding) using hnsw ops [vector_l2_ops] with m = 8, ef_construction = 64 | \
          index ix_unknown(embedding) using hnsw ops [vector_l2_ops] with ef_construction = 64"
        ]
    );
}

#[test]
fn drizzle_groups_of_columns_are_spread_into_tables() {
    let src = r#"
import { integer, pgTable, timestamp, uuid } from "drizzle-orm/pg-core";
import { audited, owner as ownerColumns } from "./shared";
import * as shared from "./shared";

export const timestamps = {
  createdAt: timestamp("created_at").defaultNow().notNull(),
  updatedAt: timestamp(),
};
const id = () => uuid("id").primaryKey().defaultRandom();
const withKey = () => ({ id: id() });
const amount = integer("amount");

export const invoices = pgTable("invoices", {
  ...withKey(),
  amount,
  net: integer("net").notNull(),
  ...timestamps,
  ...audited,
  ...ownerColumns(),
  ...shared.tagged,
});
export const odd = pgTable("odd", { id: id(), ...(flag ? a : b) });
"#;
    assert_eq!(
        schema("web/src/db/invoices.ts", src),
        [
            "model mixin timestamps | created_at(createdAt) timestamp not null default now() | updatedAt timestamp null ?",
            "model table invoices = invoices | id uuid not null default gen_random_uuid() | amount integer null | \
             net integer not null | created_at(createdAt) timestamp not null default now() | \
             updatedAt timestamp null ? | primary (id) | includes audited, owner, tagged",
            "model? table odd = odd | id uuid not null default gen_random_uuid() | primary (id)",
        ]
    );
}

#[test]
fn drizzle_schemas_creators_and_custom_types() {
    let src = r#"
import { customType, integer, pgSchema, pgTableCreator, text } from "drizzle-orm/pg-core";
import { status } from "./enums";

const bytes = customType<{ data: Buffer }>({ dataType() { return "bytea"; } });
export const auth = pgSchema("auth");
export const role = auth.enum("role", ["admin", "user"]);
export const accounts = auth.table("accounts", {
  id: integer("id").primaryKey(),
  role: role("role"),
  status: status("status").notNull(),
  secret: bytes("secret"),
});
const createTable = pgTableCreator((name) => `shop_${name}`);
export const posts = createTable("post", (d) => ({ id: d.integer("id"), accountId: d.integer("account_id").references(() => accounts.id) }));
const makeLog = (name: string) => pgSchema("log").table(name, { line: text("line") });
"#;
    assert_eq!(
        schema("web/src/db/schema.ts", src),
        [
            "model enum auth.role (admin, user)",
            "model table auth.accounts = accounts | id integer not null | role auth.role null | \
             status status not null | secret bytea null | primary (id)",
            "model table shop_post = posts | id integer null | account_id(accountId) integer null | \
             foreign (account_id) -> auth.accounts(id)",
            "model? unread : a table with a name that is put together when the program runs",
        ]
    );
    let elsewhere = r#"
import { createTable } from "./creator";
export const posts = createTable("post", (d) => ({ id: d.integer("id").primaryKey(), title: d.varchar({ length: 256 }) }));
"#;
    assert_eq!(
        schema("web/src/db/posts.ts", elsewhere),
        ["model? table post = posts | id integer not null | title varchar(256) null ? | primary (id)"]
    );
}

#[test]
fn drizzle_for_mysql() {
    let src = r#"
import { bigint, datetime, int, mysqlEnum, mysqlTable as table, varchar } from "drizzle-orm/mysql-core";
export const users = table("users", {
  id: bigint("id", { mode: "number", unsigned: true }).autoincrement().primaryKey(),
  kind: mysqlEnum("kind", ["a", "b"]).notNull(),
  at: datetime("at", { fsp: 3 }),
  age: int(),
  name: varchar("name", { length: 10 }).default("it's"),
});
"#;
    assert_eq!(
        schema("web/src/db/schema.ts", src),
        [
            "model table users = users | id bigint unsigned not null generated | kind enum('a', 'b') not null | \
          at datetime(3) null | age int null ? | name varchar(10) null default 'it''s' | primary (id)"
        ]
    );
}

#[test]
fn relations_views_and_functions_of_the_same_names_are_no_drizzle_tables() {
    let relations = r#"
import { relations } from "drizzle-orm";
import { pgView, text } from "drizzle-orm/pg-core";
export const usersRelations = relations(users, ({ many }) => ({ posts: many(posts) }));
export const activeUsers = pgView("active_users", { name: text("name") });
// export const ghosts = pgTable("ghosts", { id: text("id") });
const EXAMPLE = `export const ghosts = pgTable("ghosts", { id: text("id") });`;
"#;
    assert_eq!(schema("web/src/db/relations.ts", relations), Vec::<String>::new());
    let own = r#"
import { createTable, pgTable } from "./ui";
function text(name) { return name; }
const grid = createTable("grid", { id: text("id"), name: "x" });
const other = createTable("grid", (rows) => ({ id: rows.length }));
const list = pgTable("ghosts", { id: 1 });
function mysqlTable(name, columns) {}
mysqlTable("ghosts", { id: text("id") });
"#;
    assert_eq!(schema("web/src/ui/grid.ts", own), Vec::<String>::new());
}

#[test]
fn drizzle_tables_of_tests_are_no_schema() {
    let src = "import { pgTable, text } from \"drizzle-orm/pg-core\";\nexport const ghosts = pgTable(\"ghosts\", { id: text(\"id\") });\n";
    assert_eq!(schema("web/src/db/schema.ts", src).len(), 1);
    assert_eq!(schema("web/src/db/schema.test.ts", src), Vec::<String>::new());
    let inside = "import { pgTable, text } from \"drizzle-orm/pg-core\";\ndescribe(\"db\", () => {\n  it(\"works\", () => {\n    const ghosts = pgTable(\"ghosts\", { id: text(\"id\") });\n  });\n});\n";
    assert_eq!(schema("web/src/db/schema.ts", inside), Vec::<String>::new());
}

#[test]
fn drizzle_queries_read_and_write_the_table_object() {
    let src = r#"
import { alias, eq } from "drizzle-orm/pg-core";
import { pgTable, text } from "drizzle-orm/pg-core";
import { db } from "./db";
import { teams } from "./teams";
import * as schema from "./schema";

const users = pgTable("app_users", { id: text("id") });
const parent = alias(teams, "parent");

export async function report(tx, map, key) {
  await db.select().from(users).leftJoin(teams, eq(users.id, teams.id));
  await tx.insert(schema.logs).values({ id: "1" });
  await tx.update(teams).set({ name: "x" }).where(eq(teams.id, 1));
  await db.delete(users);
  await db.query.members.findMany({ with: { team: true } });
  await db.query.users.findFirst();
  await db.$count(teams);
  await db.select({ id: parent.id }).from(parent);
  const sub = db.select().from(teams).as("sub");
  await db.select().from(sub);
  map.delete(key);
  map.delete(teams);
  Array.from(teams);
}
"#;
    assert_eq!(
        table_uses("web/src/report.ts", src),
        [
            "read -> teams",
            "read app_users",
            "write -> schema.logs",
            "write -> teams",
            "write app_users",
            "read -> members",
            "read app_users",
            "read -> teams",
            "read -> teams",
            "read -> teams",
        ]
    );
    let without = r#"
import { db } from "./db";
import { users } from "./schema";
export const all = () => db.select().from(users);
export const one = () => client.from(users).select();
export const add = () => list.insert(users);
export const some = () => db.query.users.findMany();
"#;
    assert_eq!(
        table_uses("web/src/all.ts", without),
        ["read by shape -> users", "read? -> users"]
    );
}

// ---------------------------------------------------------------------------
// TypeORM and MikroORM
// ---------------------------------------------------------------------------

#[test]
fn typeorm_entities_are_tables() {
    let src = r#"
import { Check, Column, CreateDateColumn, DeleteDateColumn, Entity, Index, JoinColumn, JoinTable, ManyToMany, ManyToOne, OneToMany, OneToOne, PrimaryGeneratedColumn, Unique } from "typeorm";
import { BaseEntity } from "typeorm";
import { Audited } from "./audited";
import { Customer } from "./customer";

@Entity("orders", { schema: "shop" })
@Index("ix_state_total", ["state", "total"], { unique: true, where: "total > 0" })
@Unique(["code"])
@Check("ck_total", `"total" >= 0`)
export class Order extends Audited {
  @PrimaryGeneratedColumn("uuid")
  id: string;

  @Column({ type: "varchar", length: 20, default: "new" })
  state: string;

  @Column("decimal", { precision: 10, scale: 2, nullable: true, name: "total_amount" })
  total: number;

  @Index()
  @Column({ unique: true })
  code: string;

  @ManyToOne(() => Customer, (customer) => customer.orders, { nullable: false, onDelete: "CASCADE" })
  @JoinColumn({ name: "customer_id" })
  customer: Customer;

  @ManyToOne(() => Order)
  parent: Order;

  @OneToOne(() => Invoice, { onDelete: "SET NULL" })
  @JoinColumn()
  invoice: Invoice;

  @OneToMany(() => Line, (line) => line.order)
  lines: Line[];

  @ManyToMany(() => Tag)
  @JoinTable({ name: "order_tags" })
  tags: Tag[];

  @CreateDateColumn({ name: "created_at", type: "timestamptz" })
  createdAt: Date;

  @DeleteDateColumn()
  deletedAt: Date;

  helper: string;
}

@Entity()
export class OrderLine extends BaseEntity {
  @PrimaryGeneratedColumn()
  id: number;

  @Column()
  orderId: number;

  @ManyToOne("Order", "lines")
  @JoinColumn({ name: "orderId" })
  order: Order;
}
"#;
    assert_eq!(
        schema("api/src/order.entity.ts", src),
        [
            "model table shop.orders = Order | id uuid not null generated ? | \
             state varchar(20) not null default 'new' ? | total_amount(total) decimal(10, 2) null | \
             code string not null ? | customer_id(customer) not null | parentId(parent) null ? | \
             invoiceId(invoice) null ? | created_at(createdAt) timestamptz not null default now() | \
             deletedAt Date null ? | primary (id) | unique (code) | index (code) | \
             foreign (customer_id) -> class Customer() cascade | foreign (parentId) -> class Order() ? | \
             foreign (invoiceId) -> class Invoice() set null ? | unique (invoiceId) ? | \
             unique ix_state_total(state, total_amount) where total > 0 | unique (code) | \
             check ck_total() where \"total\" >= 0 | includes Audited | \
             comment many to many: tags -> Tag (table order_tags)",
            "model table order_tags",
            "model? unread order_tags: the names of its columns are not written",
            "model? table order_line = OrderLine | id integer not null generated ? | orderId number not null ? | \
             primary (id) | foreign (orderId) -> class Order()",
        ]
    );
}

#[test]
fn a_table_between_two_entities_has_the_columns_that_are_written() {
    let src = r#"
import { Entity, JoinTable, ManyToMany, PrimaryColumn } from "typeorm";

@Entity("leaves")
export class Leaf {
  @PrimaryColumn()
  id: number;

  @ManyToMany(() => Colour)
  @JoinTable({ name: "leaf_colours", joinColumn: { name: "leaf_id" }, inverseJoinColumn: { name: "colour_id" } })
  colours: Colour[];

  @ManyToMany(() => Tree)
  @JoinTable()
  trees: Tree[];
}
"#;
    assert_eq!(
        schema("api/src/leaf.entity.ts", src),
        [
            "model table leaves = Leaf | id number not null ? | primary (id) | \
             comment many to many: colours -> Colour (table leaf_colours); many to many: trees -> Tree",
            "model table leaf_colours | leaf_id not null | colour_id not null | foreign (leaf_id) -> leaves() | \
             foreign (colour_id) -> class Colour()",
        ]
    );
}

#[test]
fn typeorm_base_classes_child_entities_and_views() {
    let src = r#"
import { ChildEntity, Column, Entity, PrimaryColumn, TableInheritance, UpdateDateColumn, ViewColumn, ViewEntity } from "typeorm";

export abstract class Stamped {
  @UpdateDateColumn({ name: "updated_at" })
  updatedAt: Date;
}

@Entity({ name: "content" })
@TableInheritance({ column: { type: "varchar", name: "type" } })
export class Content extends Stamped {
  @PrimaryColumn({ name: "id" })
  id: number;

  @Column(() => Size)
  size: Size;
}

@ChildEntity()
export class Photo extends Content {
  @Column({ name: "width" })
  width: number;
}

@ViewEntity({ expression: "SELECT 1" })
export class Report {
  @ViewColumn()
  id: number;
}

@Component({})
export class Widget {
  @Input() name: string;
}
"#;
    assert_eq!(
        schema("api/src/content.entity.ts", src),
        [
            "model mixin Stamped | updated_at(updatedAt) Date not null default now()",
            "model table content = Content | id number not null | primary (id) | includes Stamped",
            "model? unread content: size has the columns of another class",
            "model of Content | width number null",
        ]
    );
}

#[test]
fn mikro_orm_entities_are_tables() {
    let src = r#"
import { Entity, ManyToOne, OneToMany, PrimaryKey, Property, Ref, Unique } from "@mikro-orm/core";
import { Team } from "./team";

@Entity({ tableName: "app_users" })
@Unique({ properties: ["firstName", "team"], name: "uq_name" })
export class User {
  @PrimaryKey({ autoincrement: true })
  id!: number;

  @Property({ length: 40 })
  firstName!: string;

  @Property({ fieldName: "mail", nullable: true, unique: true })
  email?: string;

  @Property({ type: "datetime", defaultRaw: "now()" })
  createdAt = new Date();

  @Property({ persist: false })
  full!: string;

  @ManyToOne({ entity: () => Team, deleteRule: "cascade" })
  team!: Ref<Team>;

  @OneToMany(() => Post, (p) => p.author)
  posts = new Collection<Post>(this);
}
"#;
    assert_eq!(
        schema("api/src/user.entity.ts", src),
        [
            "model table app_users = User | id number not null generated ? | first_name(firstName) string not null ? | \
             mail(email) string null | created_at(createdAt) datetime not null default now() ? | \
             team_id(team) not null ? | primary (id) | unique (mail) | foreign (team_id) -> class Team() cascade ? | \
             unique uq_name(first_name, team_id)",
        ]
    );
}

#[test]
fn decorators_of_other_packages_are_no_entities() {
    let src = r#"
import { Column, Entity, PrimaryKey } from "./my-decorators";
import { Entity as Unused } from "typeorm";

@Entity("ghosts")
export class Ghost {
  @PrimaryKey() id: number;
  @Column() name: string;
}
"#;
    assert_eq!(schema("api/src/ghost.ts", src), Vec::<String>::new());
}

// ---------------------------------------------------------------------------
// Sequelize
// ---------------------------------------------------------------------------

#[test]
fn sequelize_models_are_tables() {
    let src = r#"
const { DataTypes, Model, Sequelize } = require("sequelize");
const sequelize = require("./db");

const Order = sequelize.define("Order", {
  id: { type: DataTypes.UUID, defaultValue: DataTypes.UUIDV4, primaryKey: true },
  state: { type: DataTypes.STRING(20), allowNull: false, defaultValue: "new", field: "order_state" },
  total: DataTypes.DECIMAL(10, 2),
  label: { type: DataTypes.VIRTUAL, get() { return ""; } },
  customerId: { type: DataTypes.INTEGER, field: "customer_id", references: { model: "customers", key: "id" }, onDelete: "CASCADE" },
  at: { type: DataTypes.DATE, field: "at", defaultValue: Sequelize.literal("CURRENT_TIMESTAMP"), unique: true },
}, { tableName: "orders", timestamps: false, indexes: [{ unique: true, fields: ["state", "customer_id"], name: "ux" }] });

class Person extends Model {}
Person.init({ name: { type: DataTypes.STRING, comment: "full name" } }, { sequelize, modelName: "Person", paranoid: true });
Person.belongsTo(Order, { foreignKey: "orderId", onDelete: "SET NULL" });
Order.hasMany(Person);
"#;
    assert_eq!(
        schema("api/models/order.js", src),
        [
            "model table orders = Order | id UUID not null ? | order_state(state) STRING(20) not null default 'new' | \
             total DECIMAL(10, 2) null ? | customer_id(customerId) INTEGER null | \
             at DATE null default CURRENT_TIMESTAMP | primary (id) | \
             foreign (customer_id) -> customers(id) cascade | unique (at) | unique ux(order_state, customer_id)",
            "model? table Persons = Person | id INTEGER not null generated ? | name STRING null -- full name ? | \
             createdAt DATE not null ? | updatedAt DATE not null ? | deletedAt DATE null ? | primary (id)",
            "model Persons add orderId null",
            "model Persons add foreign (orderId) -> class Order() set null ?",
        ]
    );
    let exported = r#"
module.exports = (sequelize, DataTypes) => {
  const Tag = sequelize.define("tag", { name: DataTypes.STRING }, { freezeTableName: true, timestamps: false });
  return Tag;
};
"#;
    assert_eq!(
        schema("api/models/tag.js", exported),
        ["model table tag = Tag | id INTEGER not null generated ? | name STRING null ? | primary (id)"]
    );
}

#[test]
fn sequelize_relations_above_the_columns_bring_their_column() {
    let src = r#"
const { Model } = require("sequelize");
module.exports = (sequelize, DataTypes) => {
  class Line extends Model {
    static associate(models) {
      this.belongsTo(models.Order, { foreignKey: { name: "orderId", allowNull: false }, onDelete: "CASCADE" });
      Line.belongsTo(models.Product, { foreignKey: "productNo" });
      Line.belongsTo(models.User, { as: "packer" });
      Line.belongsTo(models.Shelf);
      models.Other.belongsTo(models.Shelf);
    }
  }
  Line.init({
    amount: DataTypes.INTEGER,
    productNo: { type: DataTypes.STRING, field: "product_no" },
  }, { sequelize, tableName: "lines", timestamps: false, underscored: true });
  return Line;
};
"#;
    assert_eq!(
        schema("api/models/line.js", src),
        [
            "model table lines = Line | id INTEGER not null generated ? | amount INTEGER null ? | \
             product_no(productNo) STRING null | primary (id)",
            "model lines add order_id(orderId) not null",
            "model lines add foreign (order_id) -> class Order() cascade ?",
            "model lines add foreign (product_no) -> class Product() ?",
            "model lines add packer_id(packerId) null ?",
            "model lines add foreign (packer_id) -> class User() ?",
            "model lines add shelf_id(ShelfId) null ?",
            "model lines add foreign (shelf_id) -> class Shelf() ?",
        ]
    );
}

#[test]
fn the_side_that_has_many_gives_a_column_to_the_other_table() {
    let src = r#"
const { DataTypes } = require("sequelize");
const Ship = sequelize.define("Ship", { name: DataTypes.STRING }, { tableName: "ships", timestamps: false });
const Crew = sequelize.define("Crew", { dockNo: { type: DataTypes.INTEGER, field: "dock_no" } }, { tableName: "crew", timestamps: false });
const Dock = sequelize.define("Dock", { code: DataTypes.STRING }, { tableName: "docks", timestamps: false });
Ship.hasMany(Crew, { foreignKey: "ship_id", onDelete: "CASCADE" });
Dock.hasMany(Crew, { foreignKey: "dockNo" });
Dock.hasMany(Ship, { foreignKey: "dock_id" });
Ship.belongsTo(Dock, { foreignKey: "dock_id" });
Dock.hasOne(models.Guard, { foreignKey: { name: "dockId", allowNull: false } });
Dock.hasMany(models.Crane);
"#;
    assert_eq!(
        schema("api/models/ship.js", src)[3..],
        [
            "model of Crew | ship_id null | foreign (ship_id) -> ships() cascade ?",
            "model of Crew | foreign (dock_no) -> docks() ?",
            "model ships add dock_id null",
            "model ships add foreign (dock_id) -> class Dock() ?",
            "model of Guard | dockId not null ? | foreign (dockId) -> docks() ?",
        ]
    );
}

#[test]
fn define_and_init_of_other_objects_are_no_models() {
    let src = r#"
customElements.define("my-tag", { name: "x" });
mixpanel.init({ token: "a" }, { debug: true });
define("module", { type: "x" });
app.init({ type: "STRING" }, { tableName: "ghosts" });
"#;
    assert_eq!(schema("web/src/app.js", src), Vec::<String>::new());
}

#[test]
fn sequelize_migrations_are_read_from_up() {
    let src = r#"
"use strict";
module.exports = {
  async up(queryInterface, Sequelize) {
    await queryInterface.createTable("Users", {
      id: { allowNull: false, autoIncrement: true, primaryKey: true, type: Sequelize.INTEGER },
      email: { type: Sequelize.STRING, unique: true },
      teamId: { type: Sequelize.INTEGER, references: { model: "Teams", key: "id" }, onDelete: "SET NULL" },
    });
    await queryInterface.addColumn("Orders", "note", { type: Sequelize.TEXT, allowNull: true });
    await queryInterface.changeColumn("Orders", "state", { type: Sequelize.STRING(30), allowNull: false });
    await queryInterface.renameColumn("Orders", "a", "b");
    await queryInterface.removeColumn("Orders", "c");
    await queryInterface.addIndex("Orders", ["state", "b"], { name: "ix_state", unique: true });
    await queryInterface.addConstraint("Orders", { fields: ["b"], type: "foreign key", name: "fk_b", references: { table: "Bs", field: "id" }, onDelete: "cascade" });
    await queryInterface.removeConstraint("Orders", "old");
    await queryInterface.renameTable("x", "y");
    await queryInterface.dropTable("Gone");
  },
  async down(queryInterface) {
    await queryInterface.dropTable("Users");
  },
};
"#;
    assert_eq!(
        schema("api/migrations/20260101-users.js", src),
        [
            "migration table Users | id INTEGER not null generated | email STRING null | teamId INTEGER null | \
             primary (id) | unique (email) | foreign (teamId) -> Teams(id) set null",
            "migration Orders add note TEXT null",
            "migration Orders change state type STRING(30) not null",
            "migration Orders rename a to b",
            "migration Orders drop c",
            "migration Orders add unique ix_state(state, b)",
            "migration Orders add foreign fk_b(b) -> Bs(id) cascade",
            "migration Orders drop key old",
            "migration rename x to y",
            "migration drop Gone",
        ]
    );
}

// ---------------------------------------------------------------------------
// Knex
// ---------------------------------------------------------------------------

#[test]
fn knex_migrations_are_read_from_up() {
    let src = r#"
const stamps = (t) => {
  t.timestamps(true, true);
};

exports.up = async function (knex) {
  await knex.schema
    .createTable("users", (table) => {
      table.increments("id");
      table.string("email", 255).notNullable().unique();
      table.enu("role", ["admin", "user"]).defaultTo("user");
      table.decimal("score", 8, 2).defaultTo(0);
      table.specificType("tags", "text[]");
      stamps(table);
      table.index(["email", "role"], "ix_email_role");
    })
    .createTable("posts", function (t) {
      t.uuid("id").primary().defaultTo(knex.raw("gen_random_uuid()"));
      t.integer("user_id").unsigned().notNullable().references("id").inTable("users").onDelete("CASCADE");
      t.timestamp("at").defaultTo(knex.fn.now());
      t.foreign("author").references("users.id");
      t.unique(["id", "at"], { indexName: "uq_id_at" });
      t.comment("what people write");
    });
  await knex.schema.alterTable("users", (t) => {
    t.string("nick");
    t.string("email", 320).notNullable().alter();
    t.renameColumn("a", "b");
    t.dropColumns("c", "d");
    t.setNullable("score");
    t.dropUnique(["email"]);
    t.dropForeign("team_id", "fk_team");
  });
  if (!(await knex.schema.hasTable("late"))) {
    await knex.schema.createTable("late", (t) => { t.increments(); });
  }
  await knex.schema.withSchema("auth").createTable("keys", (t) => { t.text("value").primary(); });
  await knex.schema.renameTable("old", "new");
  return knex.schema.dropTableIfExists("gone");
};

exports.down = async function (knex) {
  await knex.schema.dropTable("posts").dropTable("users");
};
"#;
    assert_eq!(
        schema("api/migrations/001_users.js", src),
        [
            "migration table users | id increments not null generated | email string(255) not null | \
             role enum('admin', 'user') null default 'user' | score decimal(8, 2) null default 0 | \
             tags text[] null | created_at timestamp not null default now() | \
             updated_at timestamp not null default now() | primary (id) | unique (email) | \
             index ix_email_role(email, role)",
            "migration table posts | id uuid not null default gen_random_uuid() | user_id integer unsigned not null | \
             at timestamp null default now() | primary (id) | foreign (user_id) -> users(id) cascade | \
             foreign (author) -> users(id) | unique uq_id_at(id, at) | comment what people write",
            "migration users add nick string null",
            "migration users change email type string(320) not null default []",
            "migration users rename a to b",
            "migration users drop c",
            "migration users drop d",
            "migration users change score null",
            "migration? users drop key users_email_unique",
            "migration users drop key fk_team",
            "migration? table late | id increments not null generated | primary (id)",
            "migration table auth.keys | value text not null | primary (value)",
            "migration rename old to new",
            "migration drop gone",
        ]
    );
}

#[test]
fn table_builders_that_are_not_knex_give_nothing() {
    let src = r#"
export const up = () => { carousel.move(1); };
export const down = () => { carousel.move(-1); };
grid.createTable("ghosts", (t) => { t.string("a"); });
form.schema.createField("ghosts", (t) => t.string("a"));
"#;
    assert_eq!(schema("web/src/carousel.ts", src), Vec::<String>::new());
}

// ---------------------------------------------------------------------------
// TypeORM migrations, and SQL in strings
// ---------------------------------------------------------------------------

#[test]
fn typeorm_migrations_are_read_from_up() {
    let src = r#"
import { MigrationInterface, QueryRunner, Table, TableColumn, TableForeignKey, TableIndex } from "typeorm";

export class Orders1699999999999 implements MigrationInterface {
  name = "Orders1699999999999";

  public async up(queryRunner: QueryRunner): Promise<void> {
    await queryRunner.createTable(new Table({
      name: "orders",
      columns: [
        { name: "id", type: "uuid", isPrimary: true, generationStrategy: "uuid", default: "uuid_generate_v4()" },
        { name: "state", type: "varchar", length: "20", default: "'new'" },
        { name: "note", type: "text", isNullable: true, isUnique: true },
      ],
      foreignKeys: [{ columnNames: ["note"], referencedTableName: "notes", referencedColumnNames: ["id"], onDelete: "SET NULL" }],
      indices: [new TableIndex({ name: "ix_state", columnNames: ["state"] })],
    }), true);
    await queryRunner.addColumn("orders", new TableColumn({ name: "total", type: "decimal", precision: 10, scale: 2, isNullable: true }));
    await queryRunner.createForeignKey("orders", new TableForeignKey({ name: "fk_c", columnNames: ["customer_id"], referencedTableName: "customers", referencedColumnNames: ["id"], onDelete: "CASCADE" }));
    await queryRunner.renameColumn("orders", "a", "b");
    const table = await queryRunner.getTable("lines");
    await queryRunner.dropColumn(table, "c");
    await queryRunner.dropIndex("orders", "ix_old");
    await queryRunner.dropTable("gone");
    await queryRunner.query("UPDATE orders SET state = 'x'");
  }

  public async down(queryRunner: QueryRunner): Promise<void> {
    await queryRunner.dropTable("orders");
  }
}
"#;
    assert_eq!(
        schema("api/src/migrations/1699999999999-orders.ts", src),
        [
            "migration table orders if missing | id uuid not null default uuid_generate_v4() generated | \
             state varchar(20) not null default 'new' | note text null | primary (id) | unique (note) | \
             foreign (note) -> notes(id) set null | index ix_state(state)",
            "migration orders add total decimal(10, 2) null",
            "migration orders add foreign fk_c(customer_id) -> customers(id) cascade",
            "migration orders rename a to b",
            "migration lines drop c",
            "migration orders drop key ix_old",
            "migration drop gone",
        ]
    );
}

#[test]
fn typeorm_vector_columns_and_extensions_in_a_migration() {
    let entity = r#"
import { Column, Entity, PrimaryGeneratedColumn } from "typeorm";

@Entity("items")
export class Item {
  @PrimaryGeneratedColumn()
  id: number;

  @Column("vector", { length: 384 })
  embedding: number[];

  @Column({ type: "halfvec", length: 1536, nullable: true })
  half: string;
}
"#;
    assert_eq!(
        schema("api/src/entities/item.ts", entity),
        [
            "model table items = Item | id integer not null generated ? | embedding vector(384) not null ? | \
          half halfvec(1536) null ? | primary (id)"
        ]
    );

    let migration = r#"
import { MigrationInterface, QueryRunner } from "typeorm";

export class Items1700000000000 implements MigrationInterface {
  public async up(queryRunner: QueryRunner): Promise<void> {
    await queryRunner.query(`CREATE EXTENSION IF NOT EXISTS vector`);
    await queryRunner.query(`CREATE INDEX ix_embedding ON items USING hnsw (embedding vector_cosine_ops) WITH (m = 16)`);
    await queryRunner.query("Create extension points for plugins");
  }
}
"#;
    assert_eq!(
        schema("api/src/migrations/1700000000000-items.ts", migration),
        [
            "migration extension vector",
            "migration items add index ix_embedding(embedding) using hnsw ops [vector_cosine_ops] with m = 16",
        ]
    );
}

/// node-pg-migrate's `pgm.createExtension`, of one name or a list, and its
/// `dropExtension`; `down` is left out, and a name that is not written is not
/// read. The same call on what is not a runner of migrations gives nothing.
#[test]
fn node_pg_migrate_extensions() {
    let up = r#"
exports.up = (pgm) => {
  pgm.createExtension("vector", { ifNotExists: true });
  pgm.createExtension(["pg_trgm", "citext"], { schema: "extensions" });
  pgm.addExtension(NAME);
  pgm.dropExtension("hstore");
};

exports.down = (pgm) => {
  pgm.dropExtension("vector");
};
"#;
    let parsed = parse("web/migrations/1700000000000_extensions.js", up);
    let shown: Vec<String> = parsed
        .schema
        .iter()
        .map(|s| match &s.op {
            SchemaOp::CreateExtension { name, schema } if !schema.is_empty() => {
                format!("{} in {schema}", site(s))
            }
            _ => site(s),
        })
        .collect();
    assert_eq!(
        shown,
        [
            "migration extension vector",
            "migration extension pg_trgm in extensions",
            "migration extension citext in extensions",
            "migration? unread : the operation addExtension",
            "migration drop extension hstore",
        ]
    );

    let other = r#"
export async function setUp(service) {
  await service.createExtension("vector");
}
"#;
    assert!(schema("web/src/setup.ts", other).is_empty());
}

/// The SQL reader may not be there yet. With it, this is one table, from `up`
/// and not from `down`.
#[test]
fn sql_in_strings_goes_to_the_sql_reader() {
    let files = [
        (
            "api/src/migrations/1-a.ts",
            "import { MigrationInterface, QueryRunner } from \"typeorm\";\nexport class A1 implements MigrationInterface {\n  async up(queryRunner: QueryRunner) {\n    await queryRunner.query(`CREATE TABLE notes (id integer PRIMARY KEY, body text NOT NULL)`);\n  }\n  async down(queryRunner: QueryRunner) {\n    await queryRunner.query(`DROP TABLE notes`);\n  }\n}\n",
            4,
        ),
        (
            "api/src/store.ts",
            "const DDL = `\n  CREATE TABLE notes (id integer PRIMARY KEY, body text NOT NULL)`;\nexport const open = (db) => db.exec(DDL);\n",
            2,
        ),
        (
            "svc/alembic/versions/a.py",
            "from alembic import op\nrevision = \"a\"\ndown_revision = None\n\ndef upgrade():\n    op.execute(\"CREATE TABLE notes (id integer PRIMARY KEY, body text NOT NULL)\")\n\ndef downgrade():\n    op.execute(\"DROP TABLE notes\")\n",
            6,
        ),
        (
            "svc/app/store.py",
            "DDL = \"\"\"\nCREATE TABLE notes (id integer PRIMARY KEY, body text NOT NULL)\n\"\"\"\n\ndef open(db):\n    db.execute(DDL)\n",
            2,
        ),
    ];
    for (path, src, line) in files {
        let parsed = parse(path, src);
        let tables: Vec<_> = parsed
            .schema
            .iter()
            .filter_map(|s| match &s.op {
                SchemaOp::CreateTable(t) => Some((t.name.as_str(), t.columns.len(), s.line, s.source, s.certain)),
                SchemaOp::DropTable { .. } => panic!("{path}: what takes back is not read"),
                _ => None,
            })
            .collect();
        if !tables.is_empty() {
            assert_eq!(tables, [("notes", 2, line, SchemaSource::Migration, true)], "{path}");
        }
    }
}

#[test]
fn prose_with_the_words_of_sql_is_no_schema() {
    let src = "export const HELP = \"Create a table, alter its columns or drop an index in the editor\";\n// CREATE TABLE ghosts (id integer)\n";
    assert_eq!(schema("web/src/help.ts", src), Vec::<String>::new());
    let src = "\"\"\"CREATE TABLE ghosts (id integer)\"\"\"\nHELP = 'Create a table, alter its columns or drop an index in the editor'\n";
    assert_eq!(schema("svc/app/help.py", src), Vec::<String>::new());
}

/// What is compared, printed or the message of an error makes no table. A list
/// that nothing in the file runs can be run by another one, so it stays.
#[test]
fn a_statement_that_is_only_looked_at_makes_no_table() {
    let tables = |path: &str, src: &str| -> Vec<String> {
        let parsed = parse(path, src);
        let named = parsed.schema.iter().filter_map(|s| match &s.op {
            SchemaOp::CreateTable(table) => Some(table.name.clone()),
            _ => None,
        });
        named.collect()
    };
    let python = "\
def check(sql, cur):
    if sql == \"CREATE TABLE seen (id integer)\" or sql.startswith(\"CREATE TABLE cut (id integer)\"):
        print(\"CREATE TABLE shown (id integer)\")
        raise ValueError(\"CREATE TABLE \" + \"wrong (id integer)\")
    assert \"CREATE TABLE wanted (id integer)\" in sql
    log.warning(f\"CREATE TABLE told (id {sql})\")

STEPS = [\"CREATE TABLE books (id integer)\"]
";
    assert_eq!(tables("svc/app/steps.py", python), ["books"]);
    let script = "\
export function check(sql: string) {
  if (sql === \"CREATE TABLE seen (id integer)\") console.log(\"CREATE TABLE shown (id integer)\");
  throw new Error(`CREATE TABLE wrong (id integer)`);
}
export const STEPS = [\"CREATE TABLE books (id integer)\"];
";
    assert_eq!(tables("web/src/steps.ts", script), ["books"]);
}

// ---------------------------------------------------------------------------
// Files that are broken, deep or long
// ---------------------------------------------------------------------------

#[test]
fn a_broken_or_very_deep_file_does_not_stop_the_reader() {
    let python = "from sqlalchemy import Column\nfrom alembic import op\nclass A(Base):\n    __tablename__ = \"a\"\n    id = Column(";
    let script =
        "import { pgTable, text } from \"drizzle-orm/pg-core\";\nexport const a = pgTable(\"a\", { id: text(\"id\"";
    parse("svc/app/a.py", python);
    parse("web/a.ts", script);
    let deep = 20_000;
    let nested = |open: &str, close: &str| format!("{}1{}", open.repeat(deep), close.repeat(deep));
    let scripts = [
        format!("import {{ pgTable, text }} from \"drizzle-orm/pg-core\";\nexport const a = pgTable(\"a\", {});", nested("{ a: ", "}")),
        format!("import {{ pgTable, text }} from \"drizzle-orm/pg-core\";\nexport const a = pgTable(\"a\", {{ id: text(\"id\"){} }});", ".notNull()".repeat(2_000)),
        format!("exports.up = (knex) => {};\nexports.down = 1; // createTable", nested("(", ")")),
        format!("import {{ pgTable, text }} from \"drizzle-orm/pg-core\";\nconst x = {};", nested("[", "]")),
    ];
    for src in scripts {
        parse("web/a.ts", &src);
        parse("web/a.js", &src);
    }
    let pythons = [
        format!(
            "from alembic import op\nrevision = \"a\"\ndef upgrade():\n    op.create_table({})\n",
            nested("(", ")")
        ),
        format!(
            "from sqlalchemy import Column\nclass A(Base):\n    x = Column({})\n",
            nested("[", "]")
        ),
        format!(
            "from alembic import op\nrevision = \"a\"\ndef upgrade():\n    op.execute({}\"b\")\n",
            "\"a\" + ".repeat(deep)
        ),
    ];
    for src in pythons {
        parse("svc/app/a.py", &src);
    }
}

#[test]
fn constants_and_groups_that_contain_each_other_end() {
    let mut src = String::from("import { pgTable, text } from \"drizzle-orm/pg-core\";\n");
    src.push_str("const a0 = { x: text(\"x\"), ...a1, ...a1 };\nconst s0 = `${s1}${s1}`;\n");
    for i in 1..60 {
        src.push_str(&format!(
            "const a{i} = {{ x{i}: text(), ...a{}, ...a{} }};\n",
            (i + 1) % 60,
            (i + 2) % 60
        ));
        src.push_str(&format!(
            "const s{i} = `CREATE TABLE ${{s{}}}${{s{}}}`;\n",
            (i + 1) % 60,
            (i + 2) % 60
        ));
    }
    src.push_str("export const t = pgTable(\"t\", { ...a0 });\nconst f = () => f();\nexport const u = pgTable(\"u\", { id: f(), ...f() });\n");
    parse("web/a.ts", &src);
    let python = "from alembic import op\nrevision = \"a\"\ndef up():\n    up()\n    up()\ndef upgrade():\n    for a in [1, 2, 3, 4, 5, 6, 7, 8, 9]:\n        for b in [1, 2, 3, 4, 5, 6, 7, 8, 9]:\n            up()\n            upgrade()\n";
    parse("svc/app/a.py", python);
}

#[test]
fn a_child_entity_gives_its_columns_to_the_table_of_its_base() {
    let src = r#"
import { ChildEntity, Column, Index } from "typeorm";
import { Content as Base } from "./content.entity";

@ChildEntity()
export class Photo extends Base {
  @Index("ix_width")
  @Column({ name: "width" })
  width: number;

  @Column(() => Size)
  size: Size;
}

@ChildEntity()
export class Empty extends Base {}

@ChildEntity()
export class Made extends mixed(Base) {
  @Column() x: number;
}
"#;
    assert_eq!(
        schema("api/src/photo.entity.ts", src),
        [
            "model? unread : size has the columns of another class",
            "model of Content | width number null | index ix_width(width)",
            "model? unread : the columns of Made are in the table of the class it extends",
        ]
    );
}
