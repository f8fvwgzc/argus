//! The fluent API of Entity Framework: `modelBuilder.Entity<Order>(b => ...)`
//! and `IEntityTypeConfiguration<Order>`.
//!
//! What a file says about one entity is spread over many calls, so it is
//! collected in a [`Draft`] and given when the file is read: the table with the
//! class in `includes`, and then what is different from what the class itself
//! says, as steps on that table (`HasColumnName` renames a column). The class is
//! mostly in another file.

use super::entities::{foreign, numbers, with_schema};
use super::syntax::{children, is_not_false, number, Chain, Link, Type};
use super::walk::{Reader, Role, Var};
use crate::facts::{fact_about, fact_site};
use argus_core::fact;
use argus_core::schema::{ColumnDef, Key, KeyKind, SchemaOp, SchemaSource, TableDef};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// How many types may be owned by each other. Their columns go up step by step,
/// with a longer name each time.
const DEEPEST_OWNED: usize = 8;

/// The entity a builder describes, by its place in `Reader::drafts`.
#[derive(Debug, Clone, Copy)]
pub(super) struct EntityBuilder {
    draft: usize,
}

/// What a file says about one entity.
#[derive(Debug, Default)]
pub(super) struct Draft<'a> {
    owner: &'a str,
    /// The lines from the first to the last statement about it; (0, 0) before any.
    lines: (i64, i64),
    type_name: &'a str,
    /// The table name, with its schema, where one is written.
    name: Option<(String, bool)>,
    /// The `DbSet` property it comes from.
    set: Option<&'a str>,
    columns: Vec<Column>,
    by_field: HashMap<String, usize>,
    keys: Vec<Key>,
    /// The place of the primary key in `keys`.
    primary: Option<usize>,
    ignored: Vec<(String, (i64, i64))>,
    comment: String,
    /// It is read from a view or a query and has no table.
    no_table: bool,
    /// Some of it stands behind a condition.
    conditional: bool,
    /// The entity it is kept in, and the property there (`OwnsOne`).
    inside: Option<(usize, String)>,
    /// How many entities it stands in.
    depth: usize,
    /// It only counts when a table is named for it (`OwnsMany`, `UsingEntity`).
    needs_name: bool,
    /// The name of its table is the one a library gives it. What is written for
    /// the class counts before that.
    is_by_rule: bool,
}

#[derive(Debug, Default)]
struct Column {
    def: ColumnDef,
    /// `40` of `HasMaxLength(40)`, used when no column type is written.
    size: Option<String>,
    /// Its type is written here, or it belongs to an owned type: it stands in the
    /// table itself. All others are columns of the class that are changed.
    is_new: bool,
    /// The type of its property, when the class is in this file.
    in_class: Option<String>,
    /// The type with its size, when the type itself is not written here.
    guess: Option<String>,
}

impl Column {
    /// The type with its size. Without a type in this file it is a guess: a
    /// length is nearly always that of a text, two numbers that of a decimal.
    fn guessed_type(&mut self) -> Option<String> {
        let size = self.size.take()?;
        let guess = if size.contains(',') { "decimal" } else { "string" };
        if self.def.data_type.is_empty() {
            self.def.data_type = self.in_class.take().unwrap_or_default();
        }
        let is_guess = self.def.data_type.is_empty();
        let ty = format!("{}({size})", if is_guess { guess } else { &self.def.data_type });
        if is_guess {
            return Some(ty);
        }
        self.def.data_type = ty;
        None
    }
}

impl<'a> Draft<'a> {
    /// `DbSet<Order> Orders`.
    pub fn of_set(owner: &'a str, name: &'a str, entity: &'a str, node: Node) -> Draft<'a> {
        Draft {
            owner,
            lines: (node.start_position().row as i64 + 1, node.end_position().row as i64 + 1),
            type_name: entity,
            set: Some(name),
            ..Draft::default()
        }
    }

    /// A set that a class has from a library, which says how its table is called.
    pub fn by_rule(owner: &'a str, set: &'a str, entity: &'a str, table: &str, node: Node) -> Draft<'a> {
        Draft {
            name: Some((table.to_string(), false)),
            is_by_rule: true,
            ..Draft::of_set(owner, set, entity, node)
        }
    }
}

/// Where in a chain the next step belongs.
enum At<'a> {
    Entity,
    Column(usize),
    Key(usize),
    Relation(Relation<'a>),
}

/// `HasOne(o => o.Customer).WithMany().HasForeignKey(o => o.CustomerId)`.
#[derive(Default)]
struct Relation<'a> {
    /// It starts with `HasMany`: the key is in the other entity.
    many: bool,
    property: Option<String>,
    /// The type of the other entity, where it is written.
    other: Option<&'a str>,
    with_one: bool,
    /// `HasForeignKey<Address>(...)`: who has the key.
    dependent: Option<&'a str>,
    columns: Vec<String>,
    principal: Vec<String>,
    name: String,
    on_delete: String,
    line: i64,
}

impl<'a> Reader<'_, 'a> {
    /// The role of an `EntityTypeBuilder<T>`.
    pub(super) fn entity_role(&mut self, type_name: &'a str) -> Role {
        self.entity(type_name).map_or(Role::None, Role::Entity)
    }

    /// The draft of an entity in the method around; one for all its statements.
    fn entity(&mut self, type_name: &'a str) -> Option<EntityBuilder> {
        if type_name.is_empty() || self.names.type_parameters.contains(type_name) {
            return None;
        }
        let owner = self.frame().symbol;
        let next = self.drafts.len();
        let draft = *self.draft_of.entry((owner, type_name)).or_insert(next);
        if draft == next {
            self.drafts.push(Draft {
                owner,
                type_name,
                ..Draft::default()
            });
        }
        Some(EntityBuilder { draft })
    }

    /// The entity of `Entity<Order>()` or `Entity(typeof(Order))`.
    pub(super) fn entity_of(&mut self, link: &Link<'a>) -> Option<EntityBuilder> {
        let by_value = link.arg("type", 0).filter(|a| a.kind() == "typeof_expression");
        let ty = link
            .types
            .first()
            .copied()
            .or_else(|| by_value?.child_by_field_name("type"))?;
        self.entity(Type::of(self.src, ty).name)
    }

    /// One call on a `ModelBuilder`.
    pub(super) fn model_link(&mut self, link: &Link<'a>) {
        match link.name {
            "Entity" => {
                let Some(entity) = self.entity_of(link) else { return };
                self.touch(entity.draft, link.node);
                self.hand_on(link, Role::Entity(entity));
            }
            "HasDefaultSchema" => {
                let schema = link.arg("schema", 0).and_then(|s| self.text_of(s).whole());
                self.default_schema = schema.or(self.default_schema.take());
            }
            _ => {}
        }
    }

    /// Gives every lambda of a call its builder.
    fn hand_on(&mut self, link: &Link<'a>, role: Role) {
        for (_, value) in link.args.iter().flat_map(|a| &a.0) {
            if is_lambda(*value) {
                self.handed.insert(value.id(), vec![Var::with_role(role.clone())]);
            }
        }
    }

    fn touch(&mut self, draft: usize, node: Node) {
        let conditional = self.frame().conditional;
        let (start, end) = self.src.lines(node);
        let draft = &mut self.drafts[draft];
        draft.conditional |= conditional;
        draft.lines = match draft.lines {
            (0, _) => (start, end),
            (from, to) => (from.min(start), to.max(end)),
        };
    }

    /// Entity Framework 6: `class OrderMap : EntityTypeConfiguration<Order>`
    /// describes its entity in the constructor.
    pub(super) fn old_configuration(&mut self, index: usize) {
        let base = self.names.classes[index].base("EntityTypeConfiguration");
        let entity = base.map_or("", |b| b.arg(self.src, 0));
        // `[EntityTypeConfiguration(typeof(X))]` is an attribute, not a base.
        self.entity(entity);
    }

    pub(super) fn configured_by_class(&self) -> Option<EntityBuilder> {
        let frame = self.frame();
        let class = &self.names.classes[frame.class?];
        if frame.method != class.name {
            return None;
        }
        let entity = class.base("EntityTypeConfiguration")?.arg(self.src, 0);
        let symbol = self.names.symbol(self.src, class.node)?;
        let draft = *self.draft_of.get(&(symbol.id.as_str(), entity))?;
        Some(EntityBuilder { draft })
    }

    /// `t.HasCheckConstraint("ck", "total > 0")`.
    pub(super) fn table_options(&mut self, draft: usize, links: &[Link<'a>]) {
        for link in links {
            self.table_option(draft, link);
        }
    }

    fn table_option(&mut self, draft: usize, link: &Link<'a>) {
        let text = |at: usize, name: &str| link.arg(name, at).and_then(|n| self.text_of(n).whole());
        match link.name {
            "HasCheckConstraint" => {
                let key = Key {
                    kind: KeyKind::Check,
                    name: text(0, "name").unwrap_or_default(),
                    condition: text(1, "sql").unwrap_or_default(),
                    line: self.line_of(link),
                    ..Key::default()
                };
                self.drafts[draft].keys.push(key);
            }
            "HasComment" => self.drafts[draft].comment = text(0, "comment").unwrap_or_default(),
            _ => {}
        }
    }

    /// The calls on the builder of one entity.
    pub(super) fn entity_links(&mut self, entity: &EntityBuilder, links: &[Link<'a>]) {
        let mut draft = entity.draft;
        let mut at = At::Entity;
        if let Some(last) = links.last() {
            self.touch(draft, last.node);
        }
        for link in links.iter().filter(|l| l.is_call()) {
            let starts_anew = matches!(
                link.name,
                "ToTable"
                    | "HasKey"
                    | "HasAlternateKey"
                    | "HasIndex"
                    | "Property"
                    | "IndexerProperty"
                    | "PrimitiveCollection"
                    | "HasDiscriminator"
                    | "HasOne"
                    | "HasMany"
                    | "HasRequired"
                    | "HasOptional"
                    | "OwnsOne"
                    | "OwnsMany"
            );
            if starts_anew {
                if let At::Relation(relation) = std::mem::replace(&mut at, At::Entity) {
                    self.relation(draft, relation);
                }
            }
            match link.name {
                "ToTable" => self.table_named(draft, link),
                "ToView" | "ToSqlQuery" | "ToFunction" => self.drafts[draft].no_table = true,
                // It is kept in the table of its base class, unless it names one.
                "HasBaseType" => {
                    let first = link.args.iter().flat_map(|a| &a.0).next();
                    self.drafts[draft].no_table |= first.is_none_or(|(_, v)| v.kind() != "null_literal");
                }
                "Ignore" => {
                    let lines = self.src.lines(link.node);
                    let fields = self.fields_of(link);
                    self.drafts[draft]
                        .ignored
                        .extend(fields.into_iter().map(|f| (f, lines)));
                }
                "HasKey" | "HasAlternateKey" | "HasIndex" => at = self.key_started(draft, link),
                "Property" | "IndexerProperty" | "PrimitiveCollection" | "HasDiscriminator" => {
                    at = self.column_started(draft, link).map_or(At::Entity, At::Column);
                }
                "HasOne" | "HasMany" | "HasRequired" | "HasOptional" => {
                    let written = link.types.first().map(|t| Type::of(self.src, *t).name);
                    let property = self.fields_of(link).into_iter().next();
                    let other = written.or_else(|| self.property_type(draft, property.as_deref()?));
                    at = At::Relation(Relation {
                        many: link.name == "HasMany",
                        property,
                        other,
                        line: self.line_of(link),
                        ..Relation::default()
                    });
                }
                "OwnsOne" | "OwnsMany" => {
                    let owned = self.owned(draft, link);
                    let has_lambda = link.args.iter().flat_map(|a| &a.0).skip(1).any(|(_, v)| is_lambda(*v));
                    if has_lambda {
                        self.hand_on(link, Role::Entity(EntityBuilder { draft: owned }));
                    } else {
                        draft = owned;
                    }
                }
                "UsingEntity" => {
                    let joined = self.join_table(draft, link);
                    self.hand_on(link, Role::Entity(EntityBuilder { draft: joined }));
                    at = At::Entity;
                }
                _ => match &mut at {
                    At::Entity => self.table_option(draft, link),
                    At::Column(column) => self.column_link(draft, *column, link),
                    At::Key(key) => self.key_link(draft, *key, link),
                    At::Relation(relation) => self.relation_link(relation, link),
                },
            }
        }
        if let At::Relation(relation) = at {
            self.relation(draft, relation);
        }
    }

    fn table_named(&mut self, draft: usize, link: &Link<'a>) {
        self.hand_on(link, Role::TableOptions(draft));
        let Some(name) = link.arg("name", 0).filter(|n| !is_lambda(*n)) else {
            return;
        };
        if self.src.text(name).ends_with("null") {
            self.drafts[draft].no_table = true;
            return;
        }
        let (table, certain) = self.name_in(name);
        let schema = link.arg("schema", 1).filter(|s| !is_lambda(*s));
        let schema = schema.map(|s| self.name_in(s));
        let certain = certain && schema.as_ref().is_none_or(|s| s.1);
        let full = with_schema(schema.map(|s| s.0).as_deref(), &table);
        self.drafts[draft].name = Some((full, certain));
    }

    /// The line of the first argument of a call: the call itself begins where the
    /// whole chain does.
    fn line_of(&self, link: &Link<'a>) -> i64 {
        let first = link.args.iter().flat_map(|a| &a.0).next();
        self.src.lines(first.map_or(link.node, |(_, value)| *value)).0
    }

    /// The properties an argument names: `o => o.Id`, `o => new { o.A, o.B }`,
    /// `"A", "B"`, `nameof(Order.A)`. A path of two is written with a dot.
    fn fields_of(&self, link: &Link<'a>) -> Vec<String> {
        let args = link.args.iter().flat_map(|a| a.unnamed());
        let mut args = args.filter(|a| !is_block_lambda(*a));
        let Some(first) = args.next() else { return Vec::new() };
        if is_lambda(first) {
            return self.lambda_fields(first);
        }
        let mut fields = self.names_in(first);
        // `HasIndex(new[] { "A" }, "name")`: the second one is no column.
        if super::strings::is_string(first) || first.kind() == "invocation_expression" {
            fields.extend(args.flat_map(|a| self.names_in(a)));
        }
        fields
    }

    fn lambda_fields(&self, lambda: Node<'a>) -> Vec<String> {
        let Some(body) = lambda.child_by_field_name("body") else {
            return Vec::new();
        };
        let path = |node: Node<'a>| {
            let chain = Chain::of(self.src, node);
            let names: Vec<&str> = chain.links.iter().map(|l| l.name).collect();
            let plain = chain.root.is_some() && !names.is_empty() && !chain.links.iter().any(|l| l.is_call());
            plain.then(|| names.join("."))
        };
        if body.kind() == "anonymous_object_creation_expression" {
            let parts = children(body).into_iter().filter(|p| p.kind() != "identifier");
            return parts.filter_map(path).collect();
        }
        path(body).into_iter().collect()
    }

    /// The type of a property of the entity, when its class is in this file.
    fn property_node(&self, draft: usize, property: &str) -> Option<Node<'a>> {
        let class = self.names.class_named(self.drafts[draft].type_name)?;
        self.names.classes[class].properties.get(property).copied()
    }

    /// The entity in a property: `Line` for `Line` and `List<Line>`.
    fn property_type(&self, draft: usize, property: &str) -> Option<&'a str> {
        let ty = Type::of(self.src, self.property_node(draft, property)?);
        let one = if ty.args.len() == 1 {
            ty.arg(self.src, 0)
        } else {
            ty.name
        };
        Some(one).filter(|n| !n.is_empty())
    }

    // -----------------------------------------------------------------------
    // Columns
    // -----------------------------------------------------------------------

    fn column_started(&mut self, draft: usize, link: &Link<'a>) -> Option<usize> {
        let field = self.fields_of(link).into_iter().next()?;
        let line = self.src.lines(link.args.as_ref()?.0.first()?.1).0;
        let ty = link.types.first().map(|t| Type::of(self.src, *t).unwrapped(self.src));
        let in_class = self
            .property_node(draft, &field)
            .map(|t| super::syntax::one_line(self.src.text(t)));
        let next = self.drafts[draft].columns.len();
        let column = *self.drafts[draft].by_field.entry(field.clone()).or_insert(next);
        if column == next {
            let mut def = ColumnDef {
                name: field.replace('.', "_"),
                field: if field.contains('.') { field } else { String::new() },
                line,
                ..ColumnDef::default()
            };
            let mut is_new = false;
            // `Property<int>("CustomerId")` is a column no property stands for.
            if let Some(ty) = ty.filter(|t| !t.name.is_empty()) {
                is_new = true;
                def.data_type = format!("{}{}", ty.name, if ty.array { "[]" } else { "" });
                def.nullable = match ty.optional {
                    true => Some(true),
                    false => (super::entities::is_value_type(ty.name) && !ty.array).then_some(false),
                };
            }
            self.drafts[draft].columns.push(Column {
                def,
                size: None,
                is_new,
                guess: None,
                in_class: in_class.map(|t| t.trim_end_matches('?').to_string()),
            });
        }
        Some(column)
    }

    fn column_link(&mut self, draft: usize, column: usize, link: &Link<'a>) {
        let args = link.args.clone().unwrap_or_default();
        let first = args.0.first().map(|(_, v)| *v);
        let text = first.and_then(|n| self.text_of(n).whole());
        let written = first.map(|n| self.name_in(n));
        let value = first.map(|n| self.default_text(n));
        // `HasConversion<string>()` keeps an enum as a text.
        let kept_as = link.types.first().map(|t| Type::of(self.src, *t).name);
        let size = match link.name {
            "HasMaxLength" => first.and_then(|n| number(self.src, n)).map(str::to_string),
            "HasPrecision" => Some(numbers(self, &args)).filter(|s| !s.is_empty()),
            _ => None,
        };
        let not_false = is_not_false(self.src, first);
        let column = &mut self.drafts[draft].columns[column];
        let def = &mut column.def;
        match link.name {
            "HasColumnName" => {
                if let Some((name, certain)) = written {
                    if def.field.is_empty() && name != def.name {
                        def.field = std::mem::take(&mut def.name);
                    }
                    def.name = name;
                    def.certain = certain;
                }
            }
            "HasColumnType" => {
                if let Some(text) = text {
                    def.data_type = text;
                    column.size = None;
                }
            }
            "HasConversion" => {
                let kept_as = kept_as.filter(|k| *k == "string" || super::entities::is_value_type(k));
                def.data_type = kept_as.map_or_else(|| std::mem::take(&mut def.data_type), str::to_string);
            }
            "HasMaxLength" | "HasPrecision" => column.size = size,
            "IsRequired" => def.nullable = Some(!not_false),
            "IsOptional" => def.nullable = Some(true),
            "HasDefaultValue" => def.default = value.or(Some(String::new())),
            "HasDefaultValueSql" => def.default = text.or(Some(String::new())),
            "HasComputedColumnSql"
            | "ValueGeneratedOnAdd"
            | "ValueGeneratedOnAddOrUpdate"
            | "UseIdentityColumn"
            | "UseIdentityAlwaysColumn"
            | "UseIdentityByDefaultColumn"
            | "UseMySqlIdentityColumn"
            | "UseSerialColumn"
            | "IsRowVersion" => def.generated = true,
            "ValueGeneratedNever" => def.generated = false,
            "HasComment" => def.comment = text.unwrap_or_default(),
            _ => {}
        }
    }

    /// The value of `HasDefaultValue(0)` or `defaultValue: ""`, as it is written;
    /// a text in single quotes, as SQL has it.
    pub(super) fn default_text(&self, node: Node<'a>) -> String {
        match self.text_of(node).whole() {
            Some(text) => format!("'{}'", text.replace('\'', "''")),
            None => super::syntax::one_line(self.src.text(node)),
        }
    }

    // -----------------------------------------------------------------------
    // Keys
    // -----------------------------------------------------------------------

    fn key_started(&mut self, draft: usize, link: &Link<'a>) -> At<'a> {
        let columns = self.fields_of(link);
        if columns.is_empty() {
            return At::Entity;
        }
        let kind = match link.name {
            "HasKey" => KeyKind::Primary,
            "HasAlternateKey" => KeyKind::Unique,
            _ => KeyKind::Index,
        };
        let first = link.args.iter().flat_map(|a| &a.0).next().map(|(_, v)| *v);
        let names_one = first.is_some_and(|f| !super::strings::is_string(f) && f.kind() != "invocation_expression");
        let name = link
            .arg("name", 1)
            .filter(|n| names_one && super::strings::is_string(*n));
        let name = name.and_then(|n| self.text_of(n).whole()).unwrap_or_default();
        let key = Key {
            kind,
            name,
            columns,
            line: self.line_of(link),
            ..Key::default()
        };
        let draft = &mut self.drafts[draft];
        let next = draft.keys.len();
        // The last primary key that is written counts.
        let at = match kind {
            KeyKind::Primary => *draft.primary.get_or_insert(next),
            _ => next,
        };
        if at == next {
            draft.keys.push(key);
        } else {
            draft.keys[at] = key;
        }
        At::Key(at)
    }

    fn key_link(&mut self, draft: usize, key: usize, link: &Link<'a>) {
        let first = link.args.iter().flat_map(|a| &a.0).next().map(|(_, v)| *v);
        let text = first.and_then(|n| self.text_of(n).whole()).unwrap_or_default();
        let unique = is_not_false(self.src, first);
        let key = &mut self.drafts[draft].keys[key];
        match link.name {
            "HasName" | "HasDatabaseName" => key.name = text,
            "IsUnique" if key.kind == KeyKind::Index && unique => key.kind = KeyKind::Unique,
            "HasFilter" => key.condition = text,
            _ => {}
        }
    }

    fn relation_link(&mut self, relation: &mut Relation<'a>, link: &Link<'a>) {
        let first = link.args.iter().flat_map(|a| &a.0).next().map(|(_, v)| *v);
        match link.name {
            "WithOne" | "WithRequiredDependent" | "WithRequiredPrincipal" => relation.with_one = true,
            "WithMany" if relation.many => relation.many_to_many(),
            "HasForeignKey" => {
                relation.columns = self.fields_of(link);
                relation.dependent = link.types.first().map(|t| Type::of(self.src, *t).name);
            }
            "HasPrincipalKey" => relation.principal = self.fields_of(link),
            "HasConstraintName" => {
                relation.name = first.and_then(|n| self.text_of(n).whole()).unwrap_or_default();
            }
            "OnDelete" => {
                let behaviour = first.map_or("", |n| self.src.text(n));
                relation.on_delete = on_delete(behaviour.rsplit('.').next().unwrap_or("")).to_string();
            }
            "WillCascadeOnDelete" if is_not_false(self.src, first) => relation.on_delete = "cascade".to_string(),
            _ => {}
        }
    }

    /// Puts the key of a relation into the entity that has it.
    fn relation(&mut self, draft: usize, relation: Relation<'a>) {
        let own = self.drafts[draft].type_name;
        let dependent = relation.dependent.filter(|d| *d != own);
        let keys = |columns: Vec<String>, to: &str, guessed: bool| {
            let mut key = foreign(columns, to);
            key.name = relation.name.clone();
            (key.guessed, key.line) = (guessed, relation.line);
            if let Some(to) = &mut key.to {
                to.columns = relation.principal.clone();
                to.on_delete = relation.on_delete.clone();
            }
            // One row on each side: the index over such a key is a unique one.
            let unique = (relation.with_one && !relation.many).then(|| Key {
                kind: KeyKind::Unique,
                columns: key.columns.clone(),
                guessed: true,
                line: relation.line,
                ..Key::default()
            });
            [Some(key), unique].into_iter().flatten()
        };
        if relation.many || dependent.is_some() {
            // The other entity points here.
            let Some(other) = dependent.or(relation.other) else {
                return;
            };
            if relation.columns.is_empty() || own.is_empty() {
                return;
            }
            let Some(other) = self.entity(other) else { return };
            let lines = self.drafts[draft].lines;
            let at = &mut self.drafts[other.draft];
            if at.lines.0 == 0 {
                at.lines = lines;
            }
            at.keys.extend(keys(relation.columns.clone(), own, false));
            return;
        }
        // Without a written key nobody can say here which of the two has it.
        if relation.with_one && relation.columns.is_empty() {
            return;
        }
        let guessed = relation.property.as_ref().map(|p| vec![format!("{p}Id")]);
        let columns = if relation.columns.is_empty() {
            guessed
        } else {
            Some(relation.columns.clone())
        };
        let (Some(columns), Some(to)) = (columns, relation.other.or(relation.property.as_deref())) else {
            return;
        };
        // The name of the property can be another one than that of its class.
        let guessed = relation.other.is_none() || relation.columns.is_empty();
        self.drafts[draft].keys.extend(keys(columns, to, guessed));
    }

    // -----------------------------------------------------------------------
    // Entities inside entities
    // -----------------------------------------------------------------------

    fn owned(&mut self, draft: usize, link: &Link<'a>) -> usize {
        let property = self.fields_of(link).into_iter().next().unwrap_or_default();
        let one = link.name == "OwnsOne";
        let depth = self.drafts[draft].depth + 1;
        let owned = Draft {
            owner: self.frame().symbol,
            type_name: link.types.first().map_or("", |t| Type::of(self.src, *t).name),
            inside: (one && !property.is_empty() && depth <= DEEPEST_OWNED).then_some((draft, property)),
            depth,
            needs_name: true,
            ..Draft::default()
        };
        self.drafts.push(owned);
        let owned = self.drafts.len() - 1;
        self.touch(owned, link.node);
        owned
    }

    /// The table between two entities: `UsingEntity(j => j.ToTable("order_tags"))`.
    fn join_table(&mut self, _draft: usize, link: &Link<'a>) -> usize {
        let written = link.types.first().map_or("", |t| Type::of(self.src, *t).name);
        let name = link.arg("joinEntityName", 0).filter(|n| super::strings::is_string(*n));
        self.drafts.push(Draft {
            owner: self.frame().symbol,
            type_name: if written == "Dictionary" { "" } else { written },
            name: name.map(|n| (self.name_in(n).0, false)),
            needs_name: true,
            ..Draft::default()
        });
        let joined = self.drafts.len() - 1;
        self.touch(joined, link.node);
        joined
    }

    // -----------------------------------------------------------------------
    // The sites
    // -----------------------------------------------------------------------

    /// Gives what was collected about the entities of the file, and the reads
    /// and writes of their sets.
    pub(super) fn model_sites(&mut self) {
        let mut drafts = std::mem::take(&mut self.drafts);
        for draft in &mut drafts {
            draft.settle();
        }
        // An owned type without a table of its own is kept in its owner's. The
        // inner ones come after the outer ones.
        for i in (0..drafts.len()).rev() {
            if drafts[i].name.is_some() {
                continue;
            }
            if let Some((owner, property)) = drafts[i].inside.take() {
                let inner = std::mem::take(&mut drafts[i].columns);
                drafts[owner].take_in(&property, inner);
            }
        }
        let named: HashSet<&str> = drafts
            .iter()
            .filter(|d| d.name.is_some() && !d.is_by_rule)
            .map(|d| d.type_name)
            .collect();
        for draft in drafts.iter_mut().filter(|d| d.is_by_rule) {
            if named.contains(draft.type_name) {
                draft.name = None;
            }
        }
        // The names written for the classes of this file, from `[Table]` too.
        let mut written: HashMap<String, (String, bool)> = HashMap::new();
        let mut described: HashSet<String> = HashSet::new();
        for site in &self.found.schema {
            if let (SchemaSource::Model, SchemaOp::CreateTable(table)) = (site.source, &site.op) {
                described.insert(table.type_name.clone());
                written.insert(table.type_name.clone(), (table.name.clone(), site.certain));
            }
        }
        let mut no_table: HashSet<&str> = HashSet::new();
        let mut sets: HashMap<&str, &str> = HashMap::new();
        for draft in drafts.iter().filter(|d| !d.type_name.is_empty()) {
            if let Some((name, certain)) = &draft.name {
                let name = self.in_default_schema(name);
                written.insert(draft.type_name.to_string(), (name, *certain && !draft.conditional));
            }
            if draft.no_table && draft.name.is_none() {
                no_table.insert(draft.type_name);
            }
            match draft.set {
                Some(set) => {
                    sets.entry(draft.type_name).or_insert(set);
                }
                None if draft.lines.0 > 0 => {
                    described.insert(draft.type_name.to_string());
                }
                None => {}
            }
        }
        self.set_uses(&written, &sets_by_name(&drafts));

        drafts.sort_by_key(|d| d.lines);
        for draft in drafts {
            let ty = draft.type_name;
            let known = written.get(ty).filter(|_| !ty.is_empty());
            let skipped = no_table.contains(ty) && !ty.is_empty();
            if draft.lines.0 == 0 || skipped || (draft.needs_name && draft.name.is_none()) {
                continue;
            }
            let own = draft
                .name
                .as_ref()
                .map(|(n, c)| (self.in_default_schema(n), *c && !draft.conditional));
            let name = own.or_else(|| known.cloned());
            let by_rule = draft.set.or(sets.get(ty).copied()).unwrap_or(ty);
            let (name, certain) = name.unwrap_or_else(|| (self.in_default_schema(by_rule), false));
            if draft.name.is_some() || draft.set.is_some() {
                self.model_fact(&draft, &name, certain);
            }
            // The fluent calls or the class itself say more about it.
            if draft.set.is_some() && described.contains(ty) {
                continue;
            }
            self.draft_sites(draft, name, certain);
        }
    }

    fn model_fact(&mut self, draft: &Draft<'a>, name: &str, certain: bool) {
        // The name of the set is what queries in other files are written with.
        let set = draft.set.unwrap_or("");
        let fact = fact_site(
            self.src.path,
            draft.owner,
            fact::TABLE_MODEL,
            name,
            set,
            draft.lines,
            certain,
        );
        self.found.facts.push(fact_about(draft.type_name, fact));
    }

    fn draft_sites(&mut self, draft: Draft<'a>, name: String, certain: bool) {
        let Draft {
            owner,
            lines,
            type_name,
            columns,
            keys,
            ignored,
            comment,
            conditional,
            ..
        } = draft;
        let model = SchemaSource::Model;
        let of_class = columns.iter().filter(|c| !c.is_new && !c.def.field.is_empty());
        let renamed: HashSet<String> = of_class.map(|c| c.def.name.clone()).collect();
        let (late, keys): (Vec<Key>, Vec<Key>) = keys
            .into_iter()
            .partition(|k| k.columns.iter().any(|c| renamed.contains(c)));
        let (new, changed): (Vec<Column>, Vec<Column>) = columns.into_iter().partition(|c| c.is_new);
        let table = TableDef {
            name: name.clone(),
            type_name: type_name.to_string(),
            columns: new.into_iter().map(|c| c.def).collect(),
            keys,
            includes: Some(type_name.to_string())
                .filter(|t| !t.is_empty())
                .into_iter()
                .collect(),
            if_missing: false,
            comment,
            relations: Vec::new(),
        };
        self.site_of(owner, lines, model, certain, SchemaOp::CreateTable(table));
        // The table is found by its class, so a doubt about its name is none
        // about what is said of it.
        let certain = !conditional;
        for column in changed {
            self.changed_column(owner, &name, column, certain);
        }
        for key in late {
            let op = SchemaOp::AddKey {
                table: name.clone(),
                key,
            };
            self.site_of(owner, lines, model, certain, op);
        }
        for (column, lines) in ignored {
            let op = SchemaOp::DropColumn {
                table: name.clone(),
                column,
            };
            self.site_of(owner, lines, model, certain, op);
        }
    }

    /// What the file says about a column of the class. A step that changes
    /// nothing only says that the property is a column.
    fn changed_column(&mut self, owner: &str, table: &str, column: Column, certain: bool) {
        let Column { mut def, guess, .. } = column;
        let lines = (def.line, def.line);
        let model = SchemaSource::Model;
        let table = || table.to_string();
        let renamed = !def.field.is_empty();
        if renamed {
            let op = SchemaOp::RenameColumn {
                table: table(),
                column: std::mem::take(&mut def.field),
                to: def.name.clone(),
            };
            self.site_of(owner, lines, model, certain && def.certain, op);
        }
        let name = def.name;
        let change = |data_type: Option<String>, nullable, default| SchemaOp::ChangeColumn {
            table: table(),
            column: name.clone(),
            data_type,
            nullable,
            default,
        };
        let data_type = Some(def.data_type).filter(|t| !t.is_empty());
        if !(renamed || guess.is_some()) || data_type.is_some() || def.nullable.is_some() || def.default.is_some() {
            let op = change(data_type, def.nullable, def.default);
            self.site_of(owner, lines, model, certain, op);
        }
        if guess.is_some() {
            self.site_of(owner, lines, model, false, change(guess, None, None));
        }
        if !def.comment.is_empty() {
            let op = SchemaOp::Comment {
                table: table(),
                column: name.clone(),
                text: def.comment,
            };
            self.site_of(owner, lines, model, certain, op);
        }
    }

    fn in_default_schema(&self, name: &str) -> String {
        match &self.default_schema {
            Some(schema) if !name.contains('.') => with_schema(Some(schema), name),
            _ => name.to_string(),
        }
    }
}

/// The entities of the sets, by the name of the set.
fn sets_by_name<'a>(drafts: &[Draft<'a>]) -> HashMap<&'a str, &'a str> {
    let sets = drafts.iter().filter_map(|d| Some((d.set?, d.type_name)));
    sets.collect()
}

impl Relation<'_> {
    /// `HasMany().WithMany()`: neither of the two has a key.
    fn many_to_many(&mut self) {
        self.other = None;
        self.dependent = None;
    }
}

impl Draft<'_> {
    /// Writes sizes into the types and column names into the keys.
    fn settle(&mut self) {
        for column in &mut self.columns {
            column.guess = column.guessed_type();
        }
        let (columns, by_field) = (&self.columns, &self.by_field);
        for key in &mut self.keys {
            for name in &mut key.columns {
                if let Some(column) = by_field.get(name.as_str()) {
                    *name = columns[*column].def.name.clone();
                }
            }
        }
    }

    /// Adds the columns of a type that is kept in the property `property`.
    fn take_in(&mut self, property: &str, columns: Vec<Column>) {
        for mut column in columns {
            let def = &mut column.def;
            let field = if def.field.is_empty() { &def.name } else { &def.field };
            let field = format!("{property}.{field}");
            if !def.certain {
                def.name = format!("{}_{}", property.replace('.', "_"), def.name);
            }
            def.field = field;
            column.is_new = true;
            if let Some(guess) = column.guess.take() {
                column.def.data_type = guess;
            }
            self.columns.push(column);
        }
    }
}

pub(super) fn is_lambda(node: Node) -> bool {
    matches!(node.kind(), "lambda_expression" | "anonymous_method_expression")
}

/// `b => { ... }`, which configures and names nothing.
fn is_block_lambda(node: Node) -> bool {
    let body = node.child_by_field_name("body").filter(|_| is_lambda(node));
    body.is_some_and(|b| b.kind() == "block")
}

/// What the database does when the row a key points to goes, from the name of a
/// `DeleteBehavior` or a `ReferentialAction`. The `Client...` ones are done by
/// the program.
pub(super) fn on_delete(behaviour: &str) -> &'static str {
    match behaviour {
        "Cascade" => "cascade",
        "SetNull" => "set null",
        "SetDefault" => "set default",
        "Restrict" => "restrict",
        "NoAction" | "ClientSetNull" | "ClientCascade" | "ClientNoAction" => "no action",
        _ => "",
    }
}
