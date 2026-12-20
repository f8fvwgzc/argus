//! Entity classes with decorators: TypeORM and MikroORM.

use super::{Place, Reader};
use crate::sites::{foreign, join_table, key, on_delete, snake_case, unread};
use crate::typescript::strings::dotted;
use crate::typescript::{
    arguments, children_of_kind, decorator_expr, is_function_value, lines, member_name, text, unwrap,
};
use argus_core::schema::{ColumnDef, Key, KeyKind, Reference, SchemaOp, SchemaSource, TableDef};
use std::collections::HashMap;
use tree_sitter::Node;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Orm {
    Type,
    Mikro,
}

/// The written name of a column of a relation with whether it is certain, and
/// the column it points at.
type Join = (Option<(String, bool)>, Option<String>);

/// `@Column("varchar", { length: 255 })`
struct Decorator<'t, 'a> {
    orm: Orm,
    /// Its name in the package.
    name: &'a str,
    args: Vec<Node<'t>>,
}

/// A field of a class with its decorators.
struct Property<'t, 'a> {
    node: Node<'t>,
    name: String,
    /// The type behind the colon, "" without one.
    annotation: String,
    optional: bool,
    decorators: Vec<Decorator<'t, 'a>>,
}

/// The table of a many-to-many relation, when its name is written.
struct Between {
    table: String,
    /// False when only a part of the name is written.
    certain: bool,
    class: String,
    /// The columns for the class it is written in and for the other, when they
    /// are written. The library makes up the others.
    columns: [Option<String>; 2],
    line: i64,
}

#[derive(Default)]
struct Entity {
    columns: Vec<ColumnDef>,
    keys: Vec<Key>,
    /// Property -> column.
    by_property: HashMap<String, String>,
    /// Columns that a relation brings: an own column of the same name is the same.
    of_relations: Vec<String>,
    many: Vec<String>,
    between: Vec<Between>,
    unread: Vec<((i64, i64), String)>,
    is_document: bool,
}

impl<'t, 'a> Reader<'t, 'a> {
    fn decorator(&self, node: Node<'t>) -> Option<Decorator<'t, 'a>> {
        let expr = decorator_expr(node)?;
        let (callee, args) = match expr.kind() {
            "call_expression" => (expr.child_by_field_name("function")?, arguments(expr)),
            _ => (expr, Vec::new()),
        };
        let (module, name) = match callee.kind() {
            "identifier" => self.imported(text(callee, self.src))?,
            "member_expression" => {
                let object = callee.child_by_field_name("object")?;
                let (module, _) = self.imported(text(object, self.src))?;
                (module, text(callee.child_by_field_name("property")?, self.src))
            }
            _ => return None,
        };
        let orm = match module {
            "typeorm" => Orm::Type,
            _ if module.starts_with("typeorm/") => Orm::Type,
            _ if module.starts_with("@mikro-orm/") || module == "mikro-orm" => Orm::Mikro,
            _ => return None,
        };
        Some(Decorator { orm, name, args })
    }

    fn class_decorators(&self, class: Node<'t>) -> Vec<Decorator<'t, 'a>> {
        let before = self.decorators.get(&class.id()).cloned().unwrap_or_default();
        let nodes = before.into_iter().chain(children_of_kind(class, "decorator"));
        nodes.filter_map(|d| self.decorator(d)).collect()
    }

    /// Finds the entity classes of the file and their tables.
    pub(super) fn find_entities(&mut self) {
        let uses_one = |module: &str| module.starts_with("typeorm") || module.contains("mikro-orm");
        if !self.imports.values().any(|(module, _)| uses_one(module)) {
            return;
        }
        for class in self.classes.clone() {
            let Some(name) = class.child_by_field_name("name") else {
                continue;
            };
            let name = text(name, self.src);
            let decorators = self.class_decorators(class);
            if let Some(entity) = decorators.iter().find(|d| d.name == "Entity") {
                let (table, _) = self.entity_table(entity, name);
                self.entities.insert(name, table);
            }
        }
    }

    /// The table of `@Entity(...)`, and whether its name is written.
    fn entity_table(&self, entity: &Decorator<'t, 'a>, class: &str) -> (String, bool) {
        let options = entity.args.iter().copied().find(|a| self.value(*a).kind() == "object");
        let option = |name: &str| options.and_then(|o| self.prop(o, name)).and_then(|n| self.word(n));
        let written = match entity.orm {
            Orm::Type => option("name").or_else(|| self.word(*entity.args.first()?)),
            Orm::Mikro => option("tableName").or_else(|| option("collection")),
        };
        let (name, whole) = written.unwrap_or_else(|| (snake_case(class), false));
        match option("schema") {
            Some((schema, known)) => (format!("{schema}.{name}"), whole && known),
            None => (name, whole),
        }
    }

    fn properties(&self, class: Node<'t>) -> Vec<Property<'t, 'a>> {
        let Some(body) = class.child_by_field_name("body") else {
            return Vec::new();
        };
        let mut found = Vec::new();
        let mut c = body.walk();
        for node in body.named_children(&mut c) {
            if !matches!(node.kind(), "public_field_definition" | "field_definition") {
                continue;
            }
            let name = node
                .child_by_field_name("name")
                .or_else(|| node.child_by_field_name("property"));
            let Some(name) = member_name(name, self.src) else {
                continue;
            };
            let decorators: Vec<_> = children_of_kind(node, "decorator")
                .into_iter()
                .filter_map(|d| self.decorator(d))
                .collect();
            if decorators.is_empty() {
                continue;
            }
            let annotation = node.child_by_field_name("type");
            let annotation = annotation.map(|t| self.source(t)).unwrap_or_default();
            let mut c2 = node.walk();
            let optional = node.children(&mut c2).any(|n| n.kind() == "?");
            found.push(Property {
                node,
                name,
                annotation: annotation.trim_start_matches(':').trim().to_string(),
                optional,
                decorators,
            });
        }
        found
    }

    /// The class behind `extends`, and false when that is an expression.
    fn base_class(&self, class: Node<'t>) -> (Option<String>, bool) {
        let Some(heritage) = children_of_kind(class, "class_heritage").first().copied() else {
            return (None, true);
        };
        let clause = children_of_kind(heritage, "extends_clause").first().copied();
        let base = match clause {
            Some(clause) => clause.child_by_field_name("value"),
            None => heritage.named_child(0).filter(|n| n.kind() != "implements_clause"),
        };
        match base {
            Some(base) => {
                let name = dotted(base, self.src);
                let known = name.is_some();
                (name, known)
            }
            None => (None, true),
        }
    }

    /// Reads a class: an entity, or one that gives its columns to entities.
    pub(super) fn entity(&mut self, class: Node<'t>, place: Place<'a>) {
        let decorators = self.class_decorators(class);
        let entity = decorators.iter().find(|d| d.name == "Entity");
        let properties = self.properties(class);
        if entity.is_none() && properties.is_empty() {
            return;
        }
        if decorators
            .iter()
            .any(|d| d.name == "ViewEntity" || d.name == "Embeddable")
        {
            return;
        }
        let Some(class_name) = class.child_by_field_name("name") else {
            return;
        };
        let class_name = text(class_name, self.src);
        let mut read = Entity::default();
        for property in &properties {
            self.entity_property(property, &mut read);
        }
        if read.is_document {
            return;
        }
        self.settle_relations(&mut read);
        for decorator in &decorators {
            self.class_key(decorator, &mut read);
        }
        let at = lines(class);
        let certain = !place.conditional && !place.in_function;
        let (base, base_known) = self.base_class(class);
        let base = base.and_then(|b| match self.imported(b.split('.').next().unwrap_or(&b)) {
            Some((module, _)) if module.starts_with("typeorm") || module.contains("mikro-orm") => None,
            Some((_, name)) if !b.contains('.') && !matches!(name, "*" | "default") => Some(name.to_string()),
            _ => Some(b),
        });
        if decorators.iter().any(|d| d.name == "ChildEntity") {
            self.child_entity(class_name, base, read, at, certain);
            return;
        }
        let includes: Vec<String> = base.into_iter().collect();
        let mut primary: Vec<Key> = Vec::new();
        let mut keys: Vec<Key> = Vec::new();
        for k in read.keys {
            match (k.kind, primary.first_mut()) {
                (KeyKind::Primary, Some(first)) => first.columns.extend(k.columns),
                (KeyKind::Primary, None) => primary.push(k),
                _ => keys.push(k),
            }
        }
        primary.extend(keys);
        let keys = primary;
        let is_abstract = |d: &&Decorator<'t, 'a>| {
            let options = d.args.first().copied();
            self.is(options, "abstract") != Some(true)
        };
        let Some(entity) = entity.filter(is_abstract) else {
            let op = SchemaOp::Mixin {
                type_name: class_name.to_string(),
                columns: read.columns,
                keys,
                includes,
                relations: Vec::new(),
            };
            self.sites.add(at, SchemaSource::Model, certain && base_known, op);
            return;
        };
        let (name, whole) = self.entity_table(entity, class_name);
        let options = entity.args.iter().copied().find(|a| self.value(*a).kind() == "object");
        let comment = options
            .and_then(|o| self.prop(o, "comment"))
            .and_then(|c| self.plain(c));
        let op = SchemaOp::CreateTable(TableDef {
            name: name.clone(),
            type_name: class_name.to_string(),
            columns: read.columns,
            keys,
            includes,
            if_missing: false,
            comment: comment.into_iter().chain(read.many).collect::<Vec<_>>().join("; "),
            relations: Vec::new(),
        });
        self.sites
            .add(at, SchemaSource::Model, certain && whole && base_known, op);
        for (at, why) in read.unread {
            self.sites.add(at, SchemaSource::Model, false, unread(&name, why));
        }
        for between in read.between {
            let at = (between.line, between.line);
            let own = Reference {
                table: name.clone(),
                ..Reference::default()
            };
            let other = Reference {
                table: between.class,
                by_type: true,
                ..Reference::default()
            };
            let sides = between.columns.into_iter().zip([own, other]);
            let known: Vec<(String, Reference)> = sides.filter_map(|(column, to)| Some((column?, to))).collect();
            let why = (known.len() < 2).then(|| unread(&between.table, "the names of its columns are not written"));
            let mut table = join_table(between.table, between.line, known);
            table.columns.iter_mut().for_each(|c| c.certain = true);
            let op = SchemaOp::CreateTable(table);
            self.sites.add(at, SchemaSource::Model, certain && between.certain, op);
            if let Some(why) = why {
                self.sites.add(at, SchemaSource::Model, false, why);
            }
        }
    }

    /// `@ChildEntity()`: its columns are in the table of the class it extends.
    fn child_entity(&mut self, class: &str, base: Option<String>, read: Entity, at: (i64, i64), certain: bool) {
        for (at, why) in read.unread {
            self.sites.add(at, SchemaSource::Model, false, unread("", why));
        }
        let Some(base) = base else {
            let op = unread(
                "",
                format!("the columns of {class} are in the table of the class it extends"),
            );
            self.sites.add(at, SchemaSource::Model, false, op);
            return;
        };
        if read.columns.is_empty() && read.keys.is_empty() {
            return;
        }
        let columns = read.columns.into_iter().map(|column| ColumnDef {
            // The rows of the other classes have no value there.
            nullable: Some(true),
            ..column
        });
        let op = SchemaOp::OfType {
            type_name: base,
            columns: columns.collect(),
            keys: read.keys,
        };
        self.sites.add(at, SchemaSource::Model, certain, op);
    }

    /// Takes out the column a relation brings when the class has it too, and
    /// takes over what the relation says about it.
    fn settle_relations(&self, read: &mut Entity) {
        if read.of_relations.is_empty() {
            return;
        }
        let mut count: HashMap<&str, usize> = HashMap::new();
        for c in &read.columns {
            *count.entry(c.name.as_str()).or_insert(0) += 1;
        }
        let twice: Vec<String> = count
            .into_iter()
            .filter(|(_, n)| *n > 1)
            .map(|(name, _)| name.to_string())
            .collect();
        let of_relations = std::mem::take(&mut read.of_relations);
        for name in of_relations.iter().filter(|name| twice.contains(name)) {
            let at = read
                .columns
                .iter()
                .position(|c| c.name == *name && c.data_type.is_empty());
            if let Some(at) = at {
                read.columns.remove(at);
            }
        }
    }

    fn entity_property(&self, property: &Property<'t, 'a>, read: &mut Entity) {
        let mut column = ColumnDef {
            line: lines(property.node).0,
            nullable: Some(false),
            ..ColumnDef::default()
        };
        let Some(main) = property
            .decorators
            .iter()
            .find(|d| !matches!(d.name, "Index" | "Unique" | "Check"))
        else {
            return;
        };
        let options = main.args.iter().copied().find(|a| self.value(*a).kind() == "object");
        let option = |name: &str| options.and_then(|o| self.prop(o, name));
        let word = |name: &str| option(name).and_then(|n| self.word(n));
        let first = main.args.first().copied();
        match main.name {
            "ManyToOne" | "OneToOne" => return self.relation(property, main, options, read),
            "ManyToMany" => return self.many_to_many(property, main, read),
            "OneToMany" | "TreeChildren" | "RelationId" | "Formula" | "ViewColumn" | "VirtualColumn" | "JoinColumn"
            | "JoinTable" => return,
            "ObjectIdColumn" | "SerializedPrimaryKey" => {
                read.is_document = true;
                return;
            }
            "TreeParent" | "TreeLevelColumn" | "Embedded" => {
                let why = format!("{} of @{}", property.name, main.name);
                read.unread.push((lines(property.node), why));
                return;
            }
            "Column"
            | "PrimaryColumn"
            | "PrimaryGeneratedColumn"
            | "CreateDateColumn"
            | "UpdateDateColumn"
            | "DeleteDateColumn"
            | "VersionColumn"
            | "Property"
            | "PrimaryKey"
            | "Enum"
            | "Generated" => {}
            _ => return,
        }
        // `@Column(() => Name)`: the columns of another class.
        if main.orm == Orm::Type && first.is_some_and(|f| is_function_value(unwrap(f))) {
            let why = format!("{} has the columns of another class", property.name);
            read.unread.push((lines(property.node), why));
            return;
        }
        if main.orm == Orm::Mikro && self.is(options, "persist") == Some(false) {
            return;
        }
        let written = match main.orm {
            Orm::Type => word("name"),
            Orm::Mikro => word("fieldName").or_else(|| word("name")),
        };
        (column.name, column.certain) = written.unwrap_or_else(|| match main.orm {
            Orm::Type => (property.name.clone(), false),
            Orm::Mikro => (snake_case(&property.name), false),
        });
        column.data_type = self.entity_type(property, main, options);
        let primary = matches!(main.name, "PrimaryColumn" | "PrimaryGeneratedColumn" | "PrimaryKey")
            || self.is(options, "primary") == Some(true);
        let said = self.is(options, "nullable");
        column.nullable = match said {
            _ if primary => Some(false),
            Some(nullable) => Some(nullable),
            None if main.name == "DeleteDateColumn" => Some(true),
            // MikroORM can take it from the type, when it is set up to.
            None if main.orm == Orm::Mikro && property.optional => None,
            None => Some(false),
        };
        column.generated = main.name == "PrimaryGeneratedColumn"
            || property.decorators.iter().any(|d| d.name == "Generated")
            || self.is(options, "autoincrement") == Some(true)
            || option("asExpression").is_some()
            || option("generated").is_some_and(|g| g.kind() != "false");
        column.default = self.entity_default(main, option("default"), option("defaultRaw"));
        column.comment = word("comment").map(|w| w.0).unwrap_or_default();
        if column.name != property.name {
            column.field.clone_from(&property.name);
        }
        let own = || vec![column.name.clone()];
        if primary {
            read.keys.push(key(KeyKind::Primary, "", own()));
        }
        let named = |name: &str| {
            let name = option(name).and_then(|n| self.word(n));
            name.map(|w| w.0).unwrap_or_default()
        };
        let set = |name: &str| option(name).is_some_and(|n| n.kind() != "false");
        if set("unique") {
            read.keys.push(key(KeyKind::Unique, &named("unique"), own()));
        }
        if main.orm == Orm::Mikro && set("index") {
            read.keys.push(key(KeyKind::Index, &named("index"), own()));
        }
        self.property_keys(property, own(), read);
        read.by_property.insert(property.name.clone(), column.name.clone());
        read.columns.push(column);
    }

    /// `@Index()` and `@Unique()` on a property.
    fn property_keys(&self, property: &Property<'t, 'a>, columns: Vec<String>, read: &mut Entity) {
        for d in &property.decorators {
            let options = d.args.iter().copied().find(|a| self.value(*a).kind() == "object");
            let unique = d.name == "Unique" || self.is(options, "unique") == Some(true);
            let kind = match d.name {
                "Index" | "Unique" if unique => KeyKind::Unique,
                "Index" => KeyKind::Index,
                _ => continue,
            };
            let name = d.args.first().and_then(|n| self.word(*n));
            let name = name.or_else(|| self.word(self.prop(options?, "name")?));
            let mut k = key(kind, &name.map(|w| w.0).unwrap_or_default(), columns.clone());
            let condition = options.and_then(|o| self.prop(o, "where")).and_then(|w| self.word(w));
            k.condition = condition.map(|w| w.0).unwrap_or_default();
            read.keys.push(k);
        }
    }

    /// The type that is written, with its length: `varchar(255)`. Without one,
    /// the type of the property.
    fn entity_type(&self, property: &Property<'t, 'a>, main: &Decorator<'t, 'a>, options: Option<Node<'t>>) -> String {
        let option = |name: &str| options.and_then(|o| self.prop(o, name));
        let first = main.args.first().and_then(|n| self.word(*n)).map(|w| w.0);
        if main.name == "PrimaryGeneratedColumn" {
            return match first.as_deref() {
                Some("uuid") => "uuid".to_string(),
                _ => option("type")
                    .and_then(|t| self.word(t))
                    .map_or_else(|| "integer".to_string(), |w| w.0),
            };
        }
        let named = |n: Node<'t>| self.word(n).map_or_else(|| self.source(n), |w| w.0);
        let written = first
            .or_else(|| option("columnType").map(named))
            .or_else(|| option("type").map(named));
        let Some(mut written) = written else {
            return match option("enum") {
                Some(_) => "enum".to_string(),
                None => property.annotation.clone(),
            };
        };
        let size = |name: &str| option(name).map(|n| self.word(n).map_or_else(|| self.source(n), |w| w.0));
        if !written.contains('(') {
            match (size("length"), size("precision"), size("scale")) {
                (Some(length), ..) => written.push_str(&format!("({length})")),
                (_, Some(precision), Some(scale)) => written.push_str(&format!("({precision}, {scale})")),
                (_, Some(precision), None) => written.push_str(&format!("({precision})")),
                _ => {}
            }
        }
        if self.is(options, "array") == Some(true) {
            written.push_str("[]");
        }
        written
    }

    fn entity_default(&self, main: &Decorator, value: Option<Node<'t>>, raw: Option<Node<'t>>) -> Option<String> {
        if let Some(raw) = raw {
            return Some(self.word(raw).map_or_else(|| self.source(raw), |w| w.0));
        }
        let Some(value) = value else {
            let dated = main.orm == Orm::Type && matches!(main.name, "CreateDateColumn" | "UpdateDateColumn");
            return dated.then(|| "now()".to_string());
        };
        if is_function_value(value) {
            // `default: () => "now()"` is SQL.
            let sql = self
                .returned(value)
                .map(|r| self.word(r).map_or_else(|| self.source(r), |w| w.0));
            return sql;
        }
        self.literal(value)
            .or_else(|| (value.kind() != "null").then(|| self.source(value)))
    }

    /// The class a relation points at.
    fn target(
        &self,
        property: &Property<'t, 'a>,
        main: &Decorator<'t, 'a>,
        options: Option<Node<'t>>,
    ) -> Option<String> {
        let written = options
            .and_then(|o| self.prop(o, "entity"))
            .or_else(|| main.args.first().copied());
        let written = written.map(unwrap).filter(|w| w.kind() != "object");
        let class = match written {
            Some(f) if is_function_value(f) => dotted(self.returned(f)?, self.src),
            Some(n) => self.word(n).map(|w| w.0).or_else(|| dotted(n, self.src)),
            None => {
                // `customer!: Ref<Customer>`
                let inner = property.annotation.split(['<', '>', '|', '[']).map(str::trim);
                let wrappers = [
                    "Ref",
                    "Rel",
                    "IdentifiedReference",
                    "Reference",
                    "Relation",
                    "Promise",
                    "null",
                    "",
                ];
                inner.into_iter().find(|w| !wrappers.contains(w)).map(str::to_string)
            }
        }?;
        let name = class.rsplit('.').next().unwrap_or(&class);
        let original = self.imported(name).map(|(_, original)| original);
        let original = original.filter(|o| !matches!(*o, "*" | "default"));
        Some(original.unwrap_or(name).to_string())
    }

    /// `@ManyToOne(() => Customer) @JoinColumn({ name: "customer_id" })`.
    fn relation(
        &self,
        property: &Property<'t, 'a>,
        main: &Decorator<'t, 'a>,
        options: Option<Node<'t>>,
        read: &mut Entity,
    ) {
        let option = |name: &str| options.and_then(|o| self.prop(o, name));
        let join = property.decorators.iter().find(|d| d.name == "JoinColumn");
        let one_to_one = main.name == "OneToOne";
        let owner = match main.orm {
            Orm::Type => !one_to_one || join.is_some(),
            Orm::Mikro => {
                let mapped =
                    option("mappedBy").is_some() || main.args.get(1).is_some_and(|a| is_function_value(unwrap(*a)));
                !one_to_one || self.is(options, "owner") == Some(true) || !mapped
            }
        };
        if !owner || self.is(options, "persist") == Some(false) {
            return;
        }
        let Some(class) = self.target(property, main, options) else {
            let why = format!("{} points at a class that is not named here", property.name);
            read.unread.push((lines(property.node), why));
            return;
        };
        // One column, or several for a key of several columns.
        let mut joins: Vec<Join> = Vec::new();
        match main.orm {
            Orm::Type => {
                let written = join.and_then(|j| j.args.first().copied());
                let objects = match written {
                    Some(list) if self.value(list).kind() == "array" => self.items(list).unwrap_or_default().0,
                    Some(one) => vec![one],
                    None => Vec::new(),
                };
                for object in objects {
                    let name = self.prop(object, "name").and_then(|n| self.word(n));
                    let target = self.prop(object, "referencedColumnName").and_then(|n| self.plain(n));
                    joins.push((name, target));
                }
            }
            Orm::Mikro => {
                let name = ["fieldName", "joinColumn", "name"]
                    .iter()
                    .find_map(|o| option(o))
                    .and_then(|n| self.word(n));
                let target = option("referencedColumnName").and_then(|n| self.plain(n));
                joins.push((name, target));
            }
        }
        if joins.is_empty() {
            joins.push((None, None));
        }
        let primary = self.is(options, "primary") == Some(true);
        let said = self.is(options, "nullable");
        let mut names = Vec::new();
        let mut targets = Vec::new();
        let by_rule = joins.iter().any(|(name, _)| name.is_none());
        for (name, target) in joins {
            let reached = target.clone().unwrap_or_else(|| "id".to_string());
            let (name, certain) = name.unwrap_or_else(|| match main.orm {
                Orm::Type => (format!("{}{}", property.name, upper_first(&reached)), false),
                Orm::Mikro => (
                    format!("{}_{}", snake_case(&property.name), snake_case(&reached)),
                    false,
                ),
            });
            targets.extend(target);
            names.push(name.clone());
            read.of_relations.push(name.clone());
            let field = if name == property.name {
                String::new()
            } else {
                property.name.clone()
            };
            read.columns.push(ColumnDef {
                name,
                field,
                nullable: match (primary, said, main.orm) {
                    (true, ..) => Some(false),
                    (_, Some(nullable), _) => Some(nullable),
                    (_, None, Orm::Type) => Some(true),
                    (_, None, Orm::Mikro) => (!property.optional).then_some(false),
                },
                certain,
                line: lines(property.node).0,
                ..ColumnDef::default()
            });
        }
        if let [only] = names.as_slice() {
            read.by_property.insert(property.name.clone(), only.clone());
        }
        let rule = option("onDelete").or_else(|| option("deleteRule"));
        let to = Reference {
            table: class,
            by_type: true,
            columns: targets,
            on_delete: rule
                .and_then(|r| self.plain(r))
                .map(|r| on_delete(&r))
                .unwrap_or_default(),
        };
        if primary {
            read.keys.push(key(KeyKind::Primary, "", names.clone()));
        }
        let line = lines(property.node).0;
        read.keys.push(Key {
            guessed: by_rule,
            line,
            ..foreign(names.clone(), to)
        });
        if one_to_one {
            // Nobody writes it, and the library makes it.
            read.keys.push(Key {
                guessed: true,
                line,
                ..key(KeyKind::Unique, "", names.clone())
            });
        }
        self.property_keys(property, names, read);
    }

    /// The rows of a many-to-many relation are in a table of their own, which
    /// is named in the comment of the side that owns it.
    fn many_to_many(&self, property: &Property<'t, 'a>, main: &Decorator<'t, 'a>, read: &mut Entity) {
        let options = main.args.iter().copied().find(|a| self.value(*a).kind() == "object");
        let join = property.decorators.iter().find(|d| d.name == "JoinTable");
        let owns = match main.orm {
            Orm::Type => join.is_some(),
            Orm::Mikro => options.is_none_or(|o| self.prop(o, "mappedBy").is_none()),
        };
        if !owns {
            return;
        }
        let table = match main.orm {
            Orm::Type => join.and_then(|j| self.prop(*j.args.first()?, "name")),
            Orm::Mikro => options.and_then(|o| self.prop(o, "pivotTable")),
        };
        let table = table.and_then(|t| self.word(t));
        let class = self.target(property, main, options).unwrap_or_default();
        let column = |name: &str| match main.orm {
            Orm::Type => {
                let side = self.prop(*join?.args.first()?, name)?;
                self.word(self.prop(side, "name")?).map(|w| w.0)
            }
            Orm::Mikro => self.word(self.prop(options?, name)?).map(|w| w.0),
        };
        if let Some((name, certain)) = table.clone().filter(|_| !class.is_empty()) {
            let schema = join.and_then(|j| self.prop(*j.args.first()?, "schema"));
            let schema = schema.and_then(|s| self.word(s)).map(|w| format!("{}.", w.0));
            read.between.push(Between {
                table: format!("{}{name}", schema.unwrap_or_default()),
                certain,
                class: class.clone(),
                columns: [column("joinColumn"), column("inverseJoinColumn")],
                line: lines(property.node).0,
            });
        }
        let table = table.map(|w| format!(" (table {})", w.0));
        read.many.push(format!(
            "many to many: {} -> {class}{}",
            property.name,
            table.unwrap_or_default()
        ));
    }

    /// `@Index("name", ["a", "b"], { unique: true })`, `@Unique(["a", "b"])`,
    /// `@Check("a > 0")` and MikroORM's `@Index({ properties: [...] })` on a class.
    fn class_key(&self, d: &Decorator<'t, 'a>, read: &mut Entity) {
        let kind = match d.name {
            "Index" => KeyKind::Index,
            "Unique" => KeyKind::Unique,
            "Check" => KeyKind::Check,
            _ => return,
        };
        let options = d.args.iter().copied().find(|a| self.value(*a).kind() == "object");
        let option = |name: &str| options.and_then(|o| self.prop(o, name));
        let words: Vec<String> = d.args.iter().filter_map(|a| self.word(*a)).map(|w| w.0).collect();
        let name = option("name").and_then(|n| self.word(n)).map(|w| w.0);
        let mut k = key(kind, "", Vec::new());
        if kind == KeyKind::Check {
            k.condition = words
                .last()
                .cloned()
                .or_else(|| option("expression").map(|e| self.source(e)))
                .unwrap_or_default();
            k.name = name
                .or_else(|| words.first().filter(|_| words.len() > 1).cloned())
                .unwrap_or_default();
            read.keys.push(k);
            return;
        }
        k.name = name.or_else(|| words.first().cloned()).unwrap_or_default();
        if self.is(options, "unique") == Some(true) {
            k.kind = KeyKind::Unique;
        }
        let list = option("properties").or_else(|| {
            let mut lists = d.args.iter().map(|a| self.value(*a));
            lists.find(|a| a.kind() == "array" || is_function_value(*a))
        });
        let properties: Vec<String> = match list {
            Some(f) if is_function_value(f) => {
                // `(order) => [order.state, order.total]`
                let result = self.returned(f).and_then(|r| self.items(r)).unwrap_or_default().0;
                let names = result.iter().filter_map(|n| dotted(*n, self.src));
                names.map(|n| n.rsplit('.').next().unwrap_or("").to_string()).collect()
            }
            Some(list) => self.words(list).unwrap_or_default().0,
            None => Vec::new(),
        };
        if properties.is_empty() {
            return;
        }
        k.columns = properties
            .into_iter()
            .map(|p| read.by_property.get(&p).cloned().unwrap_or(p))
            .collect();
        k.condition = option("where")
            .and_then(|w| self.word(w))
            .map(|w| w.0)
            .unwrap_or_default();
        read.keys.push(k);
    }
}

/// `id` as `Id`, for `customerId`.
fn upper_first(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
