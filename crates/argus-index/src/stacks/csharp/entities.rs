//! Entity classes and the sets of a `DbContext`: what the attributes and the
//! rules of Entity Framework say about tables and columns.
//!
//! A class without a table name is given as a [`SchemaOp::Mixin`]: whether it is
//! an entity at all is said in another file, by a `DbSet<Order>` or by
//! `builder.ToTable("orders")`, whose table then names the class in `includes`.

use super::fluent::Draft;
use super::names::{is_interface_name, Class};
use super::syntax::{attributes, child_of_kind, children, modifiers, number, one_line, Args, Attribute, Type};
use super::walk::Reader;
use argus_core::fact;
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, Relation, SchemaOp, SchemaSource, TableDef};
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Types that are one column, and never null without a `?`.
const VALUE_TYPES: &[&str] = &[
    "bool",
    "byte",
    "sbyte",
    "short",
    "ushort",
    "int",
    "uint",
    "long",
    "ulong",
    "float",
    "double",
    "decimal",
    "char",
    "nint",
    "nuint",
    "Boolean",
    "Byte",
    "SByte",
    "Int16",
    "UInt16",
    "Int32",
    "UInt32",
    "Int64",
    "UInt64",
    "Single",
    "Double",
    "Decimal",
    "Char",
    "Guid",
    "DateTime",
    "DateTimeOffset",
    "DateOnly",
    "TimeOnly",
    "TimeSpan",
    "Half",
    "Int128",
    "UInt128",
    "BigInteger",
    "Instant",
    "LocalDate",
    "LocalDateTime",
    "LocalTime",
];

/// Types of which an entity has many: another table, or an array column when
/// their elements are plain values.
const COLLECTIONS: &[&str] = &[
    "ICollection",
    "IList",
    "IEnumerable",
    "IReadOnlyCollection",
    "IReadOnlyList",
    "ISet",
    "List",
    "HashSet",
    "SortedSet",
    "Collection",
    "ObservableCollection",
    "ObservableHashSet",
    "ObservableCollectionListSource",
    "IQueryable",
];

/// Types no database keeps.
const NEVER_COLUMNS: &[&str] = &[
    "object",
    "dynamic",
    "Type",
    "Delegate",
    "Func",
    "Action",
    "Task",
    "ValueTask",
    "CancellationToken",
    "Stream",
    "HttpClient",
    "Exception",
    "Lazy",
    "EventHandler",
    "Expression",
];

/// Classes of frameworks: what derives from them holds no rows.
const NO_ENTITY_BASES: &[&str] = &[
    "Attribute",
    "Exception",
    "EventArgs",
    "Migration",
    "ModelSnapshot",
    "ComponentBase",
    "LayoutComponentBase",
    "PageModel",
    "ViewComponent",
    "TagHelper",
    "Hub",
    "BackgroundService",
    "AuthorizeAttribute",
    "AuthenticationSchemeOptions",
    "MonoBehaviour",
    "ScriptableObject",
    "EditorWindow",
    "JsonSerializerContext",
    "Window",
    "Page",
    "UserControl",
    "Form",
    "Profile",
];

/// Interfaces of requests and messages, which are sent and not kept.
const NO_ENTITY_INTERFACES: &[&str] = &[
    "IRequest",
    "INotification",
    "ICommand",
    "IQuery",
    "IEvent",
    "IHostedService",
    "IActionResult",
    "IResult",
    "IOptions",
];

pub(super) fn is_value_type(name: &str) -> bool {
    VALUE_TYPES.contains(&name)
}

/// What a class says about its columns.
#[derive(Default)]
struct Shape {
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
}

impl<'a> Reader<'_, 'a> {
    /// The table or the columns of one class.
    pub(super) fn entity_class(&mut self, index: usize) {
        let class = &self.names.classes[index];
        let table = class.attribute("Table").cloned();
        if !holds_rows(class) || class.attribute("NotMapped").is_some() {
            return;
        }
        let shape = self.shape(class);
        let relations = self.relations(class);
        let lines = self.src.lines(class.node);
        let type_name = class.name.to_string();
        let base = class.base_class().filter(|b| !b.name.is_empty());
        let includes: Vec<String> = base.map(|b| b.name.to_string()).into_iter().collect();
        if let Some(table) = table {
            let name = table.args.get("name", 0).or_else(|| table.args.named("Name"));
            let Some((name, certain)) = name.map(|n| self.name_in(n)) else {
                return;
            };
            let schema = table.args.named("Schema").map(|s| self.name_in(s));
            let certain = certain && schema.as_ref().is_none_or(|s| s.1);
            let full = with_schema(schema.map(|s| s.0).as_deref(), &name);
            let comment = class.attribute("Comment").and_then(|c| c.args.get("comment", 0));
            let comment = comment.and_then(|c| self.text_of(c).whole()).unwrap_or_default();
            self.fact(fact::TABLE_MODEL, &full, "", table.node, certain);
            let table = TableDef {
                name: full,
                type_name,
                columns: shape.columns,
                keys: shape.keys,
                includes,
                if_missing: false,
                comment,
                relations,
            };
            self.site(lines, SchemaSource::Model, certain, SchemaOp::CreateTable(table));
        } else if !shape.columns.is_empty() {
            let mixin = SchemaOp::Mixin {
                type_name,
                columns: shape.columns,
                keys: shape.keys,
                includes,
                relations,
            };
            // Whether it is kept in a database is for the one to say who names it.
            self.site(lines, SchemaSource::Model, true, mixin);
        }
    }

    /// The properties that lead to other classes: `Buyer Buyer`,
    /// `IReadOnlyCollection<Line> Lines => lines`. Whether such a class has a table
    /// stands in its own file.
    fn relations(&self, class: &Class<'a>) -> Vec<Relation> {
        let properties = class.members.iter().filter(|m| m.kind() == "property_declaration");
        properties.filter_map(|p| self.leads_to(*p)).collect()
    }

    fn leads_to(&self, property: Node<'a>) -> Option<Relation> {
        let src = self.src;
        let is_left_out = modifiers(src, property).contains(&"static")
            || attributes(src, property).iter().any(|a| a.name == "NotMapped");
        let ty = Type::of(src, property.child_by_field_name("type")?).unwrapped(src);
        let many = COLLECTIONS.contains(&ty.name);
        let class = if many { Type::of(src, *ty.args.first()?) } else { ty };
        let name = class.name;
        let is_class = !name.is_empty()
            && !class.keyword
            && !is_value_type(name)
            && name != "String"
            && class.args.is_empty()
            && !self.names.enums.contains(name)
            && !NEVER_COLUMNS.contains(&name)
            && !is_interface_name(name);
        (is_class && !is_left_out).then(|| Relation {
            field: src
                .text(property.child_by_field_name("name").unwrap_or(property))
                .to_string(),
            class: name.to_string(),
            holds_key: !many && !class.array,
            ..Relation::default()
        })
    }

    /// The columns and keys of a class.
    fn shape(&self, class: &Class<'a>) -> Shape {
        let src = self.src;
        let mut properties = Vec::new();
        // The parameters of a record are properties.
        let list = Some(class.node).filter(|n| n.kind() == "record_declaration");
        let list = list.and_then(|n| child_of_kind(n, "parameter_list"));
        for parameter in list.map_or_else(Vec::new, children) {
            let attributes = attributes(src, parameter);
            properties.extend(self.mapped(class, parameter, &["public"], &attributes, true));
        }
        for member in class.members.iter().filter(|m| m.kind() == "property_declaration") {
            properties.extend(self.property(class, *member));
        }
        let by_name: HashMap<&str, usize> = properties.iter().enumerate().map(|(i, p)| (p.name, i)).collect();
        // `[ForeignKey("Shop")] public int ShopRef`, by the property it names.
        let values = properties.iter().filter(|p| p.holds == Holds::Value);
        let pointing: HashMap<&str, &str> = values
            .filter_map(|p| Some((p.foreign_key.as_deref()?, p.name)))
            .collect();
        let mut shape = Shape::default();
        // Column names by property.
        let mut named: HashMap<&str, String> = HashMap::new();
        for (i, p) in properties.iter().enumerate() {
            let is_column = match p.holds {
                Holds::Value => true,
                // `public Customer Customer` next to `public int CustomerId`.
                Holds::Unknown => foreign_property(&properties, &by_name, &pointing, i).is_none(),
                Holds::Other => false,
            };
            if is_column {
                named.insert(p.name, p.column.name.clone());
                shape.columns.push(p.column.clone());
            }
        }
        let line_of = |property: &str| Some(properties[*by_name.get(property)?].column.line);
        let column = |property: &str| named.get(property).cloned().unwrap_or_else(|| property.to_string());

        let primary = self.primary_key(class, &properties);
        shape.keys.extend(primary.map(|(columns, guessed)| Key {
            kind: KeyKind::Primary,
            line: columns.first().and_then(|c| line_of(c)).unwrap_or(0),
            columns: columns.iter().map(|c| column(c)).collect(),
            guessed,
            ..Key::default()
        }));
        let mut linked = HashSet::new();
        for (i, p) in properties.iter().enumerate() {
            let target = match p.holds {
                Holds::Value => p.foreign_key.as_deref().and_then(|other| {
                    // `[ForeignKey("Shop")] public int ShopId`
                    let other = &properties[*by_name.get(other)?];
                    Some((vec![p.name.to_string()], other.type_name))
                }),
                Holds::Unknown | Holds::Other if !p.many => foreign_property(&properties, &by_name, &pointing, i)
                    .map(|columns| (columns.iter().map(|c| c.to_string()).collect(), p.type_name)),
                _ => None,
            };
            let Some((columns, to)) = target.filter(|(_, to)| !to.is_empty()) else {
                continue;
            };
            let columns: Vec<String> = columns.iter().map(|c| column(c)).collect();
            if linked.insert(columns.clone()) {
                shape.keys.push(Key {
                    guessed: p.foreign_key.is_none() && !pointing.contains_key(p.name),
                    line: p.column.line,
                    ..foreign(columns, to)
                });
            }
        }
        for attribute in class.attributes.iter().filter(|a| a.name == "Index") {
            let columns = attribute.args.unnamed().flat_map(|a| self.names_in(a));
            let columns: Vec<String> = columns.map(|c| column(&c)).collect();
            let named = attribute.args.named("Name").and_then(|n| self.text_of(n).whole());
            let unique = attribute.args.named("IsUnique").is_some_and(|u| src.text(u) == "true");
            if !columns.is_empty() {
                shape.keys.push(Key {
                    kind: if unique { KeyKind::Unique } else { KeyKind::Index },
                    name: named.unwrap_or_default(),
                    columns,
                    line: src.lines(attribute.node).0,
                    ..Key::default()
                });
            }
        }
        shape
    }

    /// `[Key]`, `[PrimaryKey]`, or the property called `Id` or `OrderId`, which
    /// is a guess: a configuration in another file can name another one.
    fn primary_key(&self, class: &Class<'a>, properties: &[Property<'a>]) -> Option<(Vec<String>, bool)> {
        if class.attribute("Keyless").is_some() {
            return None;
        }
        if let Some(key) = class.attribute("PrimaryKey") {
            let columns = key.args.unnamed().flat_map(|a| self.names_in(a));
            return Some((columns.collect(), false));
        }
        let mut written: Vec<&Property> = properties.iter().filter(|p| p.key).collect();
        if !written.is_empty() {
            written.sort_by_key(|p| p.order);
            return Some((written.iter().map(|p| p.name.to_string()).collect(), false));
        }
        let own = format!("{}Id", class.name);
        let usual = ["Id", own.as_str()].into_iter().find_map(|wanted| {
            let mut values = properties
                .iter()
                .filter(|p| matches!(p.holds, Holds::Value | Holds::Unknown));
            values.find(|p| p.name.eq_ignore_ascii_case(wanted))
        });
        usual.map(|p| (vec![p.name.to_string()], true))
    }

    /// The strings and `nameof`s of an argument: one, or a list of them.
    pub(super) fn names_in(&self, node: Node<'a>) -> Vec<String> {
        let mut found = Vec::new();
        let mut open = vec![node];
        while let Some(node) = open.pop() {
            match node.kind() {
                "collection_expression"
                | "collection_element"
                | "expression_element"
                | "initializer_expression"
                | "array_creation_expression"
                | "implicit_array_creation_expression"
                | "object_creation_expression" => open.extend(children(node).into_iter().rev()),
                _ => found.extend(self.text_of(node).whole()),
            }
        }
        found
    }

    /// A property, when Entity Framework would look at it.
    fn property(&self, class: &Class<'a>, node: Node<'a>) -> Option<Property<'a>> {
        let modifiers = modifiers(self.src, node);
        let attributes = attributes(self.src, node);
        self.mapped(class, node, &modifiers, &attributes, has_setter(self.src, node))
    }

    fn mapped(
        &self,
        class: &Class<'a>,
        node: Node<'a>,
        modifiers: &[&str],
        attributes: &[Attribute<'a>],
        is_set: bool,
    ) -> Option<Property<'a>> {
        let src = self.src;
        let name_node = node.child_by_field_name("name")?;
        let name = src.text(name_node);
        let attribute = |wanted: &str| attributes.iter().find(|a| a.name == wanted);
        if modifiers.contains(&"static") || attribute("NotMapped").is_some() {
            return None;
        }
        let database_words = [
            "Key",
            "Column",
            "ForeignKey",
            "DatabaseGenerated",
            "InverseProperty",
            "Timestamp",
        ];
        let marked = database_words.iter().any(|w| attribute(w).is_some());
        let mapped = modifiers.contains(&"public") && is_set;
        if !mapped && !marked {
            return None;
        }
        let type_node = node.child_by_field_name("type")?;
        let ty = Type::of(src, type_node).unwrapped(src);
        let element = ty.args.first().map(|a| Type::of(src, *a));
        let many = ty.array && ty.name != "byte" || COLLECTIONS.contains(&ty.name);
        let plain = |t: &Type| is_value_type(t.name) || t.name == "string" || t.name == "String";
        let holds = if many {
            let of_values = if ty.array {
                plain(&ty)
            } else {
                element.as_ref().is_some_and(plain)
            };
            if of_values || attribute("Column").is_some() {
                Holds::Value
            } else {
                Holds::Other
            }
        } else if plain(&ty) || ty.array || self.names.enums.contains(ty.name) || attribute("Column").is_some() {
            Holds::Value
        } else if ty.name.is_empty() || NEVER_COLUMNS.contains(&ty.name) || is_interface_name(ty.name) {
            return None;
        } else if attribute("ForeignKey").is_some()
            || attribute("InverseProperty").is_some()
            || modifiers.contains(&"virtual")
            || self.names.class_named(ty.name).is_some()
        {
            Holds::Other
        } else {
            Holds::Unknown
        };
        Some(Property {
            name,
            type_name: ty.name,
            holds,
            many,
            key: attribute("Key").is_some(),
            order: attribute("Column")
                .and_then(|c| c.args.named("Order"))
                .and_then(|o| number(src, o)?.parse().ok())
                .unwrap_or(0),
            foreign_key: attribute("ForeignKey").and_then(|f| self.text_of(f.args.get("name", 0)?).whole()),
            column: self.column(class, name_node, type_node, &ty, attributes),
        })
    }

    fn column(
        &self,
        class: &Class<'a>,
        name_node: Node<'a>,
        type_node: Node<'a>,
        ty: &Type<'a>,
        attributes: &[Attribute<'a>],
    ) -> ColumnDef {
        let src = self.src;
        let args = |wanted: &str| attributes.iter().find(|a| a.name == wanted).map(|a| &a.args);
        let text = |node: Option<Node<'a>>| node.and_then(|n| self.text_of(n).whole());
        let field = src.text(name_node);
        let column = args("Column");
        let written = column.and_then(|c| c.get("name", 0).or_else(|| c.named("Name")));
        let written = written.map(|n| self.name_in(n));
        let (name, certain) = written.unwrap_or_else(|| (field.to_string(), false));

        let length = ["MaxLength", "StringLength"].iter().find_map(|a| args(a));
        let length = length.and_then(|l| number(src, l.get("length", 0).or_else(|| l.get("maximumLength", 0))?));
        let precision = args("Precision").map(|p| numbers(self, p));
        let nullable_type = type_node.kind() == "nullable_type" || ty.optional;
        let mut data_type = one_line(src.text(type_node));
        data_type = data_type.trim_end_matches('?').to_string();
        if !ty.name.is_empty() && data_type.contains("Nullable<") {
            data_type = ty.name.to_string();
        }
        let size = length.map(str::to_string).or(precision).filter(|s| !s.is_empty());
        if let Some(size) = size {
            data_type = format!("{data_type}({size})");
        }
        let data_type = text(column.and_then(|c| c.named("TypeName"))).unwrap_or(data_type);

        let required = ["Required", "Key"].iter().any(|a| args(a).is_some());
        let is_value = !ty.array && (is_value_type(ty.name) || self.names.enums.contains(ty.name));
        let nullable = if required {
            Some(false)
        } else if nullable_type {
            Some(true)
        } else if is_value || class.nullable {
            Some(false)
        } else {
            None
        };
        let generated = args("DatabaseGenerated").and_then(|g| g.get("databaseGeneratedOption", 0));
        let generated = generated.is_some_and(|g| !src.text(g).ends_with("None")) || args("Timestamp").is_some();
        ColumnDef {
            file: String::new(),
            field: if name == field {
                String::new()
            } else {
                field.to_string()
            },
            name,
            data_type,
            nullable,
            default: None,
            generated,
            certain,
            line: src.lines(name_node).0,
            comment: text(args("Comment").and_then(|c| c.get("comment", 0))).unwrap_or_default(),
        }
    }

    /// `public DbSet<Order> Orders { get; set; }`: the table is called like the
    /// property unless something else names it.
    pub(super) fn context_sets(&mut self, index: usize) {
        let src = self.src;
        let class = &self.names.classes[index];
        if class.is_interface() {
            return;
        }
        let mut sets = Vec::new();
        for member in class.members.iter().filter(|m| m.kind() == "property_declaration") {
            let (Some(ty), Some(name)) = (member.child_by_field_name("type"), member.child_by_field_name("name"))
            else {
                continue;
            };
            let ty = Type::of(src, ty);
            let entity = ty.arg(src, 0);
            let is_set = matches!(ty.name, "DbSet" | "IDbSet");
            if is_set && !entity.is_empty() && !self.names.type_parameters.contains(entity) {
                sets.push((src.text(name), entity, *member));
            }
        }
        let owner = self.frame().symbol;
        let of_library = self.identity_sets(class);
        self.drafts.extend(
            sets.into_iter()
                .map(|(name, entity, node)| Draft::of_set(owner, name, entity, node))
                .chain(of_library),
        );
    }
}

/// True for a class that could be a row: not a service, a message or a page.
fn holds_rows(class: &Class) -> bool {
    let kind = class.node.kind();
    let of_framework = |name: &str| {
        NO_ENTITY_BASES.contains(&name)
            || name.ends_with("DbContext")
            || name.ends_with("Controller")
            || name.ends_with("ControllerBase")
            || name.ends_with("Attribute")
            || name.ends_with("Exception")
            || name.ends_with("EventArgs")
            || name == "AbstractValidator"
    };
    matches!(kind, "class_declaration" | "record_declaration")
        && !class.has("static")
        && !class.has("private")
        && !class
            .bases
            .iter()
            .any(|b| of_framework(b.name) || NO_ENTITY_INTERFACES.contains(&b.name))
}

/// What a property is for Entity Framework.
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    Value,
    /// Another entity, a list of them, or nothing that is kept.
    Other,
    /// A type of another file: an enum, an owned type or an entity.
    Unknown,
}

struct Property<'a> {
    name: &'a str,
    type_name: &'a str,
    holds: Holds,
    many: bool,
    key: bool,
    /// `[Column(Order = 1)]`, for a key over several.
    order: i64,
    foreign_key: Option<String>,
    column: ColumnDef,
}

/// The columns that hold the key of the entity in property `at`: the ones
/// `[ForeignKey]` names, or the property called like it with `Id` behind.
fn foreign_property<'p>(
    properties: &'p [Property],
    by_name: &HashMap<&str, usize>,
    pointing: &HashMap<&str, &'p str>,
    at: usize,
) -> Option<Vec<&'p str>> {
    let p = &properties[at];
    if p.many || p.holds == Holds::Value {
        return None;
    }
    let value = |name: &str| {
        let found = &properties[*by_name.get(name)?];
        (found.holds == Holds::Value).then_some(found.name)
    };
    if let Some(written) = &p.foreign_key {
        return written.split(',').map(|n| value(n.trim())).collect();
    }
    // `[ForeignKey("Shop")] public int ShopRef` says it on the other side.
    let found = pointing.get(p.name).copied();
    let found = found.or_else(|| value(&format!("{}Id", p.name)));
    found.or_else(|| value(&format!("{}Id", p.type_name))).map(|n| vec![n])
}

pub(super) fn foreign(columns: Vec<String>, to: &str) -> Key {
    Key {
        kind: KeyKind::Foreign,
        columns,
        to: Some(Reference {
            table: to.to_string(),
            by_type: true,
            ..Reference::default()
        }),
        ..Key::default()
    }
}

pub(super) fn with_schema(schema: Option<&str>, table: &str) -> String {
    match schema.filter(|s| !s.is_empty()) {
        Some(schema) => format!("{schema}.{table}"),
        None => table.to_string(),
    }
}

/// `18, 2` of `[Precision(18, 2)]` or `HasPrecision(18, 2)`.
pub(super) fn numbers<'a>(reader: &Reader<'_, 'a>, args: &Args<'a>) -> String {
    let numbers = args.0.iter().filter_map(|(_, v)| number(reader.src, *v));
    numbers.collect::<Vec<_>>().join(", ")
}

/// True when a value can be written to the property: `{ get; set; }`,
/// `{ get; init; }`. A `get` alone is computed.
fn has_setter(src: &crate::stacks::Source, property: Node) -> bool {
    let Some(accessors) = child_of_kind(property, "accessor_list") else {
        return false;
    };
    children(accessors).iter().any(|a| {
        let name = a.child_by_field_name("name");
        name.is_some_and(|n| matches!(src.text(n), "set" | "init"))
    })
}
