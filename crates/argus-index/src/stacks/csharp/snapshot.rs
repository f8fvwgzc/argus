//! The model snapshot that the tools of Entity Framework Core keep beside the
//! migrations: the whole model of the context it names.
//!
//! The migrations say what the tables are. Only here stands which class has
//! which of them, with the schema that the code may set in another file. So no
//! more than that is read: a table with its class and without columns.

use super::entities::with_schema;
use super::fluent::is_lambda;
use super::syntax::{child_of_kind, children, parameters, simple_name, Chain, Link};
use super::walk::Reader;
use crate::stacks::Found;
use argus_core::schema::{SchemaOp, SchemaSource, TableDef};
use tree_sitter::Node;

/// `b => { ... }`, which says what the model knows about one class.
struct Entity<'a> {
    /// The block and the name of the builder in it.
    block: Node<'a>,
    builder: &'a str,
    class: String,
    /// The entity that owns it, as a place in the list of them. Without a table
    /// of its own it is kept in the table of that one.
    owner: Option<usize>,
    table: Option<String>,
}

impl<'a> Reader<'_, 'a> {
    pub(super) fn snapshot(mut self) -> Found {
        let snapshots = self.names.classes.iter();
        let snapshots = snapshots.filter(|c| c.base("ModelSnapshot").is_some() && c.attribute("DbContext").is_some());
        let src = self.src;
        let is_build = |m: &Node| {
            m.child_by_field_name("name")
                .is_some_and(|n| src.text(n) == "BuildModel")
        };
        let builds: Vec<Node> = snapshots.filter_map(|c| c.methods().find(is_build)).collect();
        for build in builds {
            self.whole_model(build);
        }
        self.found
    }

    fn whole_model(&mut self, build: Node<'a>) {
        let list = build.child_by_field_name("parameters");
        let builder = list.and_then(|l| parameters(self.src, l).first().map(|(name, _)| *name));
        let (Some(builder), Some(block)) = (builder, build.child_by_field_name("body")) else {
            return;
        };
        let mut default_schema: Option<String> = None;
        let mut entities = vec![Entity {
            block,
            builder,
            class: String::new(),
            owner: None,
            table: None,
        }];
        // The entities of a block are added behind it, so a table is known before
        // what is kept in it, and the schema of the whole model before all.
        let mut at = 0;
        while at < entities.len() {
            for statement in children(entities[at].block) {
                let Some(call) = children(statement).first().copied() else {
                    continue;
                };
                let chain = Chain::of(self.src, call);
                let builder = chain.root.and_then(|root| simple_name(self.src, root));
                if builder != Some(entities[at].builder) {
                    continue;
                }
                for link in &chain.links {
                    match link.name {
                        "HasDefaultSchema" => default_schema = self.whole_text(link, "schema", 0),
                        "Entity" | "OwnsOne" | "OwnsMany" => entities.extend(self.entity_in(link, at)),
                        "ToTable" if at > 0 => {
                            let Some(name) = self.whole_text(link, "name", 0) else {
                                continue;
                            };
                            let schema = match link.arg("schema", 1).filter(|s| !is_lambda(*s)) {
                                // `(string)null`: in none.
                                Some(_) => self.whole_text(link, "schema", 1),
                                None => default_schema.clone(),
                            };
                            let table = with_schema(schema.as_deref(), &name);
                            let owner = entities[at].owner.and_then(|owner| entities[owner].table.as_ref());
                            if owner != Some(&table) {
                                self.class_of_table(&entities[at].class, &table, link);
                            }
                            entities[at].table = Some(table);
                        }
                        _ => {}
                    }
                }
            }
            at += 1;
        }
    }

    /// The entity of `Entity("Shop.Order", b => { ... })`, in the block of the
    /// one at `owner`.
    fn entity_in(&self, link: &Link<'a>, owner: usize) -> Option<Entity<'a>> {
        let class = self.whole_text(link, "name", 0)?;
        let mut given = link.args.as_ref()?.unnamed();
        let lambda = given.find(|value| is_lambda(*value))?;
        let parameters = parameters(self.src, lambda.child_by_field_name("parameters")?);
        Some(Entity {
            block: lambda.child_by_field_name("body").filter(|b| b.kind() == "block")?,
            builder: parameters.first()?.0,
            // `Shop.Order+Line` is the class `Line` inside of `Order`.
            class: class.replace('+', "."),
            owner: Some(owner).filter(|owner| *owner > 0),
            table: None,
        })
    }

    fn whole_text(&self, link: &Link<'a>, name: &str, position: usize) -> Option<String> {
        let value = link.arg(name, position).filter(|value| !is_lambda(*value))?;
        self.text_of(value).whole().filter(|text| !text.is_empty())
    }

    fn class_of_table(&mut self, class: &str, table: &str, link: &Link<'a>) {
        let call = child_of_kind(link.node, "argument_list").unwrap_or(link.node);
        let def = TableDef {
            name: table.to_string(),
            type_name: class.to_string(),
            includes: vec![class.to_string()],
            ..TableDef::default()
        };
        let owner = self.src.owner(call);
        let lines = self.src.lines(call);
        self.site_of(owner, lines, SchemaSource::Snapshot, true, SchemaOp::CreateTable(def));
    }
}
