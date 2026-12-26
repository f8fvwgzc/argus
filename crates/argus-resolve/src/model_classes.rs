//! The classes that stand for tables, found by the name a query writes:
//! `db.query(Order)`, `JpaRepository<Order, Long>`, `db.select().from(orders)`.

use crate::clients::Told;
use crate::edges::{Evidence, Prov};
use crate::imports::Slot;
use crate::lookup::{At, Resolver};
use crate::near::{Near, Whose, MOST_TIED};
use crate::schema::is_aside;
use crate::symbols::{Index, Lang, Want};
use crate::tables::{Meant, Tables};
use crate::targets::{Named, Targets};
use crate::written::{folder_of, ByName, Fit, Fitting, Place, Written, ITSELF};
use argus_core::schema::{last_part, Relation, SchemaOp, SchemaSite, SchemaSource, TableDef};
use argus_core::{fact, method, FactSite, SymbolRec};
use std::collections::{BTreeMap, HashMap, HashSet};

/// What one place says the table of a class is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TableOf<'a> {
    pub table: Meant<'a>,
    /// False when the name is made from the name of the class, or of the
    /// property that holds its rows, by a rule.
    is_written: bool,
    /// False when the class it is said of was found by its name alone.
    is_found: bool,
}

impl PartialEq for TableOf<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.table.is_same(&other.table)
    }
}

impl TableOf<'_> {
    /// Whether what is said leaves no doubt that this is the table of the class.
    pub fn is_sure(&self) -> bool {
        self.is_written && self.is_found
    }
}

/// The table of a class symbol, and the place that says so.
pub(crate) struct SaidOf<'a> {
    pub of: TableOf<'a>,
    pub prov: Prov,
    pub evidence: Evidence<'a>,
}

/// A property that holds the rows of a table: `Orders` of a context class with
/// `DbSet<Order> Orders`.
#[derive(Clone, Copy)]
struct Property<'a> {
    file: &'a str,
    table: Fitting<TableOf<'a>>,
    /// `Order`, when a file of the repository has it.
    class: Option<&'a SymbolRec>,
}

pub(crate) struct ModelClasses<'a> {
    /// (file, class) -> its table. Several when it is given more than one.
    by_place: HashMap<(&'a str, &'a str), Fitting<TableOf<'a>>>,
    /// The same by name alone. Two classes of one table are one answer.
    by_name: ByName<'a, TableOf<'a>>,
    /// The classes that only a migration or a snapshot has, by their name with a
    /// small first letter, as a client made from a snapshot calls them
    /// (`model OrderItem` of Prisma is `prisma.orderItem`).
    described: HashMap<String, Fitting<TableOf<'a>>>,
    pub clients: Told<'a>,
    /// The models of Prisma, by the property that a client has for each: `orderItem` for
    /// `model OrderItem`.
    of_clients: Near<'a, TableOf<'a>>,
    /// The properties that hold the rows of a table, by the language family and
    /// their name.
    properties: Near<'a, Property<'a>>,
    /// Symbol -> what it says by itself about the tables of the classes it names:
    /// `interface Owners extends JpaRepository<Owner, Long>`.
    said_by: HashMap<&'a str, Vec<&'a FactSite>>,
    /// Class symbol -> its fields that lead to other classes.
    relations: HashMap<&'a str, Vec<&'a Relation>>,
    /// Class symbol -> its tables, for the classes a `table_model` fact is about.
    pub by_symbol: BTreeMap<&'a str, Vec<SaidOf<'a>>>,
}

fn in_family(family: &str, name: &str) -> String {
    format!("{family} {name}")
}

impl<'a> ModelClasses<'a> {
    /// `facts` are in a fixed order.
    pub fn new(
        targets: &Targets<'_, 'a>,
        known: &'a Tables<'a>,
        facts: &[&'a FactSite],
        sites: &'a [SchemaSite],
    ) -> ModelClasses<'a> {
        let ix = targets.resolver.ix;
        let meant = |name: &'a str, file: &str| known.meant(name, service_of(ix, file), file);
        let mut tables: BTreeMap<(&str, &str), Vec<TableOf>> = BTreeMap::new();
        let mut by_symbol: BTreeMap<&str, Vec<SaidOf>> = BTreeMap::new();
        // (file, class, table without its schema) -> the name with it. A reader
        // can know the one and not the other where the fact is made. `None` when
        // two places say different ones.
        let mut with_schema: HashMap<(&str, &str, &str), Option<&'a str>> = HashMap::new();
        for site in sites {
            if let SchemaOp::CreateTable(def) = &site.op {
                let place = (site.file_path.as_str(), def.type_name.as_str());
                let name = def.name.as_str();
                let known = with_schema
                    .entry((place.0, place.1, last_part(name)))
                    .or_insert(Some(name));
                if *known != Some(name) {
                    *known = None;
                }
            }
        }
        // The properties, each with what its fact says and the place of its class.
        let mut holding: Vec<(&FactSite, TableOf, (&str, &str))> = Vec::new();
        let mut class_at: HashMap<(&str, &str), &SymbolRec> = HashMap::new();
        for f in facts {
            if f.kind != fact::TABLE_MODEL || f.key.trim().is_empty() {
                continue;
            }
            let class = class_of(targets, f);
            let at = match class {
                Named::One(class, _) => (class.file_path.as_str(), class.name.as_str()),
                // The class is in no file of the repository: the name is known here.
                _ => match Written::of(&f.target) {
                    Some(written) => (f.file_path.as_str(), written.name),
                    None => continue,
                },
            };
            let key = with_schema.get(&(f.file_path.as_str(), at.1, f.key.as_str()));
            let of = TableOf {
                table: meant(key.copied().flatten().unwrap_or(&f.key), &f.file_path),
                is_written: f.literal,
                is_found: is_found(&class),
            };
            if let Named::One(class, prov) = class {
                by_symbol.entry(&class.id).or_default().push(SaidOf {
                    of,
                    prov: prov.weaker(Prov::written(f.literal)),
                    evidence: Evidence::lines(&f.file_path, f.line, f.end_line),
                });
            }
            if !f.detail.is_empty() {
                if let Named::One(class, _) = class {
                    class_at.insert(at, class);
                }
                holding.push((f, of, at));
            }
            tables.entry(at).or_default().push(of);
        }
        // A snapshot is no code, so only its path can say that it is of the tests.
        let only_aside = sites.iter().all(|s| is_aside(&s.file_path, false));
        let aside: HashSet<&str> = sites
            .iter()
            .filter(|s| s.source != SchemaSource::Model && !only_aside && is_aside(&s.file_path, false))
            .map(|s| s.file_path.as_str())
            .collect();
        let is_test = |file: &str| aside.contains(file) || ix.module_of(file).is_some_and(|m| m.is_test);
        // (source, file, class, name of the table, place in its file)
        type Order<'o> = (bool, &'o str, &'o str, &'o str, i64, i64, bool);
        let mut classes: Vec<(Order, SchemaSource, &str, &str, TableOf)> = Vec::new();
        let mut relations: HashMap<&str, Vec<&Relation>> = HashMap::new();
        for site in sites {
            if let SchemaOp::Mixin {
                type_name,
                relations: own,
                ..
            } = &site.op
            {
                // Its table is named in another file, or it has none.
                let class = match own.is_empty() {
                    true => None,
                    false => ix.one_in_file(&site.file_path, type_name, Want::Base),
                };
                if let Some(class) = class {
                    relations.entry(&class.id).or_default().extend(own);
                }
            }
            let SchemaOp::CreateTable(def) = &site.op else { continue };
            let Some(written) = Written::of(&def.type_name) else {
                continue;
            };
            if def.name.trim().is_empty() {
                continue;
            }
            let class = class_of_site(targets, site, def, &written);
            let (file, name) = match class {
                Named::One(class, _) => (class.file_path.as_str(), class.name.as_str()),
                _ => (site.file_path.as_str(), written.name),
            };
            let of = TableOf {
                table: meant(&def.name, &site.file_path),
                is_written: site.certain,
                is_found: is_found(&class),
            };
            if let Named::One(class, prov) = class {
                relations.entry(&class.id).or_default().extend(&def.relations);
                // Who says that the class is a model is the fact.
                if let Some(said) = by_symbol.get_mut(class.id.as_str()) {
                    said.push(SaidOf {
                        of,
                        prov: prov.weaker(Prov::written(site.certain)),
                        evidence: Evidence::lines(&site.file_path, site.line, site.end_line),
                    });
                }
            }
            // What the code says first: a migration can hold an old name.
            let is_code = site.source == SchemaSource::Model;
            let order = (
                !is_code,
                file,
                name,
                def.name.as_str(),
                site.line,
                site.seq,
                !site.certain,
            );
            classes.push((order, site.source, file, name, of));
        }
        classes.sort_by_key(|(order, ..)| *order);
        let mut modeled: HashSet<&str> = tables.keys().map(|(_, class)| *class).collect();
        let mut described = HashMap::new();
        let mut of_clients = Near::new();
        for (_, source, file, class, table) in classes {
            if file.ends_with(".prisma") && !is_test(file) {
                let (property, service) = (uncapitalized(class), service_of(ix, file));
                of_clients.add(&property, service, file, table);
                if known.is_shared(service) {
                    of_clients.share(&property, file, table);
                }
            }
            if source == SchemaSource::Model {
                modeled.insert(class);
            } else if modeled.contains(class) {
                continue;
            } else if !is_test(file) {
                let one = Fitting::One(table);
                let known = described.entry(uncapitalized(class)).or_insert(one);
                if *known != one {
                    *known = Fitting::Several;
                }
            }
            tables.entry((file, class)).or_default().push(table);
        }
        let asked = facts.iter().filter(|f| f.key.trim().is_empty());
        let related = relations.values().flatten().map(|r| r.class.as_str());
        let mut by_name = ByName::new(asked.map(|f| f.target.as_str()).chain(related));
        let mut by_place = HashMap::new();
        for ((file, class), said) in tables {
            let counting = that_count(said, |of| of);
            by_place.insert(
                (file, class),
                match counting.as_slice() {
                    [only] => Fitting::One(*only),
                    _ => Fitting::Several,
                },
            );
            for table in counting {
                by_name.add(
                    class,
                    Place {
                        family: ix.family(file),
                        file,
                        scope: "",
                        is_member: false,
                        is_test: is_test(file),
                    },
                    table,
                );
            }
        }
        let mut properties = Near::new();
        for (f, of, at) in holding {
            // A name by the rule for properties gives way to what is written
            // about the class.
            let table = match by_place.get(&at) {
                Some(of_class) if !of.is_written => *of_class,
                _ => Fitting::One(of),
            };
            let file = f.file_path.as_str();
            let name = in_family(ix.family(file), &f.detail);
            let class = class_at.get(&at).copied();
            properties.add(&name, service_of(ix, file), file, Property { file, table, class });
        }
        let mut said_by: HashMap<&str, Vec<&FactSite>> = HashMap::new();
        for f in facts {
            let is_of_table = [fact::DB_READ, fact::DB_WRITE].contains(&f.kind.as_str());
            let is_of_class = f.detail != fact::BY_OBJECT && !f.detail.starts_with(fact::BY_FIELDS);
            if is_of_table && f.key.trim().is_empty() && is_of_class {
                said_by.entry(&f.symbol_id).or_default().push(f);
            }
        }
        for said in by_symbol.values_mut() {
            *said = that_count(std::mem::take(said), |said| &said.of);
        }
        ModelClasses {
            by_place,
            by_name,
            described,
            clients: Told::new(facts, fact::MODEL_CLIENT),
            of_clients,
            properties,
            said_by,
            relations,
            by_symbol,
        }
    }

    /// The fields of `class` that lead to other classes: the one called `name`, or
    /// all of them for `*`.
    pub fn relations(&self, class: &SymbolRec, name: &str) -> impl Iterator<Item = &'a Relation> + '_ {
        let of_class = self.relations.get(class.id.as_str()).map_or(&[][..], Vec::as_slice);
        let name = name.to_string();
        let is_meant = move |r: &&&'a Relation| name == "*" || r.field == name;
        of_class.iter().filter(is_meant).copied()
    }

    /// What `class` itself, and not a method of it, says about the tables of
    /// other classes.
    pub fn said_by(&self, class: &SymbolRec) -> &[&'a FactSite] {
        self.said_by.get(class.id.as_str()).map_or(&[], Vec::as_slice)
    }

    fn at(&self, file: &'a str, class: &'a str, prov: Prov) -> Named<TableOf<'a>> {
        match self.by_place.get(&(file, class)) {
            Some(table) => Named::of(*table, prov),
            None => Named::Nothing,
        }
    }

    /// The tables of the property `name` that a query in `file` is written with
    /// (`context.Orders`), `Nothing` when no class of the code has one. It is
    /// looked for like a table ([`Tables::meant`]). Nothing in the file says which
    /// class `context` is, so when several are equally near:
    ///
    /// * in one folder they are of one project, and each can be meant;
    /// * in different folders they are taken for the contexts of different
    ///   projects, and none is chosen.
    pub fn of_property(&self, ix: &Index<'a>, file: &str, name: &str) -> Named<Vec<TableOf<'a>>> {
        let name = in_family(ix.family(file), name);
        let Some(hit) = self.properties.find(&name, service_of(ix, file), file) else {
            return Named::Nothing;
        };
        let mut found: Vec<TableOf> = Vec::new();
        for property in hit.things {
            match property.table {
                Fitting::One(table) if found.contains(&table) => {}
                Fitting::One(table) => found.push(table),
                _ => return Named::Several,
            }
        }
        let folder = folder_of(hit.things[0].file);
        let is_one_project = hit.things.iter().all(|p| folder_of(p.file) == folder);
        if found.len() > 1 && (!is_one_project || hit.things.len() > MOST_TIED) {
            return Named::Several;
        }
        Named::One(found, Prov::INFERRED_BARE)
    }

    /// The table of the model that a client of Prisma has as `property`, when the client is
    /// made in `file`: that of the nearest schema, or of each when several are equally
    /// near. True when there was nothing to choose from.
    pub fn of_client(&self, ix: &Index<'a>, file: &str, property: &str) -> Option<(&[TableOf<'a>], bool)> {
        let hit = self.of_clients.find(property, service_of(ix, file), file)?;
        let is_only = hit.is_only && hit.whose != Whose::Any;
        (hit.things.len() <= MOST_TIED).then_some((hit.things, is_only))
    }

    /// The class whose rows the property `name` holds, as [`ModelClasses::of_property`]
    /// finds its table.
    pub fn class_of_property(&self, ix: &Index<'a>, file: &str, name: &str) -> Named<&'a SymbolRec> {
        let name = in_family(ix.family(file), name);
        let Some(hit) = self.properties.find(&name, service_of(ix, file), file) else {
            return Named::Nothing;
        };
        let mut classes = hit.things.iter().map(|p| p.class);
        match classes.next().flatten() {
            Some(class) if classes.all(|c| c.is_some_and(|c| c.id == class.id)) => {
                Named::One(class, Prov::INFERRED_BARE)
            }
            Some(_) => Named::Several,
            None => Named::Nothing,
        }
    }

    /// The table of the class that `user` writes as `target` in `file`.
    pub fn table(
        &self,
        resolver: &Resolver<'_, 'a>,
        user: &SymbolRec,
        file: &'a str,
        target: &'a str,
    ) -> Named<TableOf<'a>> {
        let Some(written) = Written::of(target) else {
            return Named::Nothing;
        };
        let Written { prefix, name } = written;
        let (ix, imports) = (resolver.ix, resolver.imports);
        // The line is not known here: a variable called like a package is taken for it.
        let at = At {
            user: &user.id,
            file,
            line: 0,
        };
        let here = if prefix.is_empty() {
            self.at(file, name, Prov::SAME_FILE)
        } else {
            Named::Nothing
        };
        let imported = || {
            let (from, original, prov) = match prefix {
                "" => match imports.name(file, name)? {
                    Slot::One((from, original)) => (from, original, imports.prov(file, name)),
                    Slot::Ambiguous => return Some(Named::Several),
                },
                _ => match imports.module_path(ix, file, prefix)? {
                    Slot::One((module, prov)) => (module, name, prov),
                    Slot::Ambiguous => return Some(Named::Several),
                },
            };
            Some(match imports.exported(ix, from, original, name, Want::Nameable) {
                Some((s, of_way)) => self.at(&s.file_path, &s.name, prov.weaker(of_way)),
                None => {
                    let is_here = |file: &str, name: &str| self.by_place.contains_key(&(file, name));
                    match imports.origin_of(from, original, &is_here) {
                        Some((file, name, of_way)) => self.at(file, name, prov.weaker(of_way)),
                        None => Named::Nothing,
                    }
                }
            })
        };
        here.or_else(|| match imported() {
            Some(found) => found,
            // A class of the file that is no model, or of a library.
            None if prefix.is_empty() && !ix.in_file(file, name, Want::Base).is_empty() => Named::Nothing,
            None if resolver.leaves_repository(at, prefix, name) => Named::Nothing,
            None => self.by_its_name(resolver, user, file, &written),
        })
    }

    fn by_its_name(
        &self,
        resolver: &Resolver<'_, 'a>,
        user: &SymbolRec,
        file: &str,
        written: &Written,
    ) -> Named<TableOf<'a>> {
        let ix = resolver.ix;
        let (family, is_test, name) = (ix.family(file), user.is_test, written.name);
        let guess = Prov::INFERRED_BARE;
        let folder = || match ix.lang(file) {
            // Nothing is in scope there without an import.
            Lang::Python | Lang::Script => Fitting::Nothing,
            Lang::Other => self
                .by_name
                .fitting(name, Fit::InFolder, folder_of(file), family, is_test),
        };
        let anywhere = || self.by_name.fitting(name, Fit::Anywhere, "", family, is_test);
        let found = if written.prefix.is_empty() {
            Named::of(folder(), guess).or_else(|| Named::of(anywhere(), guess))
        } else if ITSELF.contains(&written.prefix) {
            Named::Nothing
        } else {
            let in_place = self.by_name.qualified(written, Fit::InPlace, family, is_test);
            Named::of(in_place, guess).or_else(|| Named::of(anywhere(), Prov::INFERRED_RECEIVER))
        };
        found.or_else(|| match self.described.get(&uncapitalized(name)) {
            Some(table) => Named::of(*table, Prov::INFERRED_RECEIVER),
            None => Named::Nothing,
        })
    }
}

/// The service of the file at `path`, "" when it is not known.
fn service_of<'a>(ix: &Index<'a>, path: &str) -> &'a str {
    ix.file(path).map_or("", |f| &f.service)
}

fn uncapitalized(name: &str) -> String {
    let mut letters = name.chars();
    match letters.next() {
        Some(first) => first.to_lowercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// The class a `table_model` fact is about: the one it names, or the one it
/// belongs to.
pub(crate) fn class_of<'a>(targets: &Targets<'_, 'a>, f: &FactSite) -> Named<&'a SymbolRec> {
    let ix = targets.resolver.ix;
    if f.target.trim().is_empty() {
        return ix
            .sym(&f.symbol_id)
            .map_or(Named::Nothing, |s| Named::One(s, Prov::SAME_FILE));
    }
    match ix.sym(&f.symbol_id).or_else(|| ix.module_of(&f.file_path)) {
        Some(user) => targets.class(user, At::fact(user, f), &f.target),
        None => Named::Nothing,
    }
}

/// The class a site is about: the one it is written in, the one of its file, or
/// one of another file that a configuration names
/// (`Entity<Order>().ToTable("orders")`). The table of such a site takes its
/// columns from the class it stands for.
fn class_of_site<'a>(
    targets: &Targets<'_, 'a>,
    site: &SchemaSite,
    def: &TableDef,
    written: &Written,
) -> Named<&'a SymbolRec> {
    let ix = targets.resolver.ix;
    let within = ix.sym(&site.symbol_id);
    if let Some(class) = within.filter(|s| s.name == written.name && Want::Base.admits(&s.kind)) {
        return Named::One(class, Prov::SAME_FILE);
    }
    if let Some(class) = ix.one_in_file(&site.file_path, written.name, Want::Base) {
        return Named::One(class, Prov::SAME_FILE);
    }
    if !def.includes.contains(&def.type_name) {
        return Named::Nothing;
    }
    let Some(user) = within.or_else(|| ix.module_of(&site.file_path)) else {
        return Named::Nothing;
    };
    let at = At {
        user: &user.id,
        file: &site.file_path,
        line: site.line,
    };
    targets.class(user, at, &def.type_name)
}

/// Whether more than the name says which class is meant. A class that no file
/// of the repository has is known by what is said of it and nothing else.
fn is_found(class: &Named<&SymbolRec>) -> bool {
    match class {
        Named::One(_, prov) => prov.method == method::STATIC,
        _ => true,
    }
}

/// What counts among all that is said about the table of a class: a name that
/// is written somewhere before one that is made by a rule, and what is said of
/// the class itself before what is said of a class of its name. Each table once,
/// as the surest and then the first place says it.
fn that_count<'a, T>(said: Vec<T>, of: impl Fn(&T) -> &TableOf<'a>) -> Vec<T> {
    let weight = |of: &TableOf| (of.is_written, of.is_found);
    let Some(most) = said.iter().map(|s| weight(of(s))).max() else {
        return said;
    };
    let mut counting: Vec<T> = Vec::new();
    let mut places: HashMap<(&[usize], String), usize> = HashMap::new();
    for one in said {
        let table = of(&one);
        if weight(table) != most {
            continue;
        }
        match places.get(&table.table.key()) {
            Some(&at) => {
                if table.table.is_sure() && !of(&counting[at]).table.is_sure() {
                    counting[at] = one;
                }
            }
            None => {
                places.insert(table.table.key(), counting.len());
                counting.push(one);
            }
        }
    }
    counting
}
