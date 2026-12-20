//! Reads and writes through the sets of a `DbContext`:
//! `context.Orders.Where(...)`, `context.Set<Order>().Add(order)`.

use super::syntax::{children, simple_name, Chain, Type};
use super::walk::{Reader, Receiver};
use argus_core::fact;
use std::collections::HashMap;
use tree_sitter::Node;

/// Calls on a set that only read. Each also has a form that ends in `Async`.
const READS: &[&str] = &[
    "Aggregate",
    "All",
    "Any",
    "AsAsyncEnumerable",
    "AsEnumerable",
    "AsNoTracking",
    "AsNoTrackingWithIdentityResolution",
    "AsQueryable",
    "AsSingleQuery",
    "AsSplitQuery",
    "AsTracking",
    "Average",
    "Cast",
    "Concat",
    "Contains",
    "Count",
    "CountBy",
    "Distinct",
    "DistinctBy",
    "ElementAt",
    "ElementAtOrDefault",
    "Except",
    "Find",
    "First",
    "FirstOrDefault",
    "ForEach",
    "FromSql",
    "FromSqlInterpolated",
    "FromSqlRaw",
    "GroupBy",
    "GroupJoin",
    "IgnoreAutoIncludes",
    "IgnoreQueryFilters",
    "Include",
    "Intersect",
    "Join",
    "Last",
    "LastOrDefault",
    "LeftJoin",
    "Load",
    "LongCount",
    "Max",
    "MaxBy",
    "Min",
    "MinBy",
    "OfType",
    "OrderBy",
    "OrderByDescending",
    "Reverse",
    "Select",
    "SelectMany",
    "Single",
    "SingleOrDefault",
    "Skip",
    "SqlQuery",
    "Sum",
    "TagWith",
    "Take",
    "TakeWhile",
    "ToArray",
    "ToDictionary",
    "ToHashSet",
    "ToList",
    "ToLookup",
    "ToPagedList",
    "Union",
    "Where",
];

/// Calls on a set or a context that write.
const WRITES: &[&str] = &[
    "Add",
    "AddOrUpdate",
    "AddRange",
    "Attach",
    "AttachRange",
    "BulkDelete",
    "BulkInsert",
    "BulkUpdate",
    "Remove",
    "RemoveRange",
    "Update",
    "UpdateRange",
];

/// Calls at the end of a query that write what it found.
const WRITES_AT_THE_END: &[&str] = &[
    "BatchDelete",
    "BatchUpdate",
    "DeleteFromQuery",
    "ExecuteDelete",
    "ExecuteUpdate",
    "UpdateFromQuery",
];

/// Members of a `DbContext` that are no sets.
const NO_SETS: &[&str] = &["Database", "ChangeTracker", "Model", "ContextId", "Configuration"];

/// Types called a context that have no tables.
const OTHER_CONTEXTS: &[&str] = &[
    "HttpContext",
    "ServerCallContext",
    "SynchronizationContext",
    "ValidationContext",
    "ConsumeContext",
    "SendContext",
    "PublishContext",
    "SagaConsumeContext",
    "BehaviorContext",
    "TestContext",
    "ActivityContext",
    "PropagationContext",
    "WebHostBuilderContext",
    "HostBuilderContext",
    "IJobExecutionContext",
    "IMessageHandlerContext",
    "IInvocationContext",
    "ModelBindingContext",
    "ModelBinderProviderContext",
    "EndpointFilterInvocationContext",
    "FunctionContext",
    "AssemblyLoadContext",
    "SecurityContext",
    "SslContext",
    "JsonSerializerContext",
    "BsonSerializationContext",
    "BsonDeserializationContext",
    "TriggerContext",
];

/// Calls that give one row of a set.
const ROWS: &[&str] = &[
    "Find",
    "First",
    "FirstOrDefault",
    "Last",
    "LastOrDefault",
    "Single",
    "SingleOrDefault",
];

/// Calls after which the rows are copies that are never saved, or something else.
const NO_ROWS: &[&str] = &[
    "AsNoTracking",
    "AsNoTrackingWithIdentityResolution",
    "GroupBy",
    "Join",
    "Select",
    "SelectMany",
    "ToDictionary",
    "ToDictionaryAsync",
    "ToLookup",
];

/// The set a query starts on and the first call on it.
struct Source<'a> {
    set: Option<&'a str>,
    entity: Option<&'a str>,
    call: usize,
}

/// The set, or the type, of a row that is in a variable.
#[derive(Debug, Clone, Copy)]
pub(super) struct Row<'a> {
    set: Option<&'a str>,
    entity: Option<&'a str>,
}

/// A use of a set. Its table is known when the whole file is read.
pub(super) struct Use<'a> {
    owner: &'a str,
    write: bool,
    /// `Orders` of `context.Orders`.
    set: Option<&'a str>,
    /// `Order` of `context.Set<Order>()`.
    entity: Option<&'a str>,
    /// The path of properties that leads to the table: `Lines.Product`.
    fields: String,
    /// What is done with it is known.
    certain: bool,
    node: Node<'a>,
}

pub(super) fn without_async(name: &str) -> &str {
    name.strip_suffix("Async").unwrap_or(name)
}

impl<'a> Reader<'_, 'a> {
    pub(super) fn query_chain(&mut self, chain: &Chain<'a>) {
        if self.identity_chain(chain) {
            return;
        }
        let (root, first) = self.start(chain);
        let links = &chain.links;
        let Some(call) = (first..links.len()).find(|i| links[*i].is_call()) else {
            return;
        };
        if links[call].name != "Set" && self.is_context(&self.receiver(chain, call)) {
            return self.called_on_context(chain, call);
        }
        if links[links.len() - 1].name == "SetValues" {
            // `entry.CurrentValues.SetValues(order)`
            return self.row_changed(root, chain_node(chain));
        }
        let Some(source) = self.source_of(chain) else { return };
        let name = |at: usize| without_async(links[at].name);
        let at_end = (source.call..links.len()).any(|at| WRITES_AT_THE_END.contains(&name(at)));
        let write = at_end || WRITES.contains(&name(source.call));
        let known = write || READS.contains(&name(source.call));
        // What follows `Set<Order>()` has to do with orders, whatever it is called.
        if known || source.entity.is_some() && source.set.is_none() {
            self.used(write, source.set, source.entity, known, chain_node(chain));
            self.sets_given(chain, source.call);
            let row = Row {
                set: source.set,
                entity: source.entity,
            };
            for fields in self.fields_of_query(chain, source.call) {
                self.fields_read(row, fields, chain_node(chain));
            }
        }
    }

    /// `from o in context.Orders where o.Buyer.Name == name select o`.
    pub(super) fn query_with_clauses(&mut self, query: Node<'a>) {
        let from = children(query).first().copied();
        let source = from.and_then(|f| children(f).last().copied());
        if let Some(row) = source.and_then(|s| self.row_of_each(s)) {
            for fields in self.fields_of_clauses(query) {
                self.fields_read(row, fields, query);
            }
        }
    }

    /// The set a chain of calls starts on, when it is one of a context.
    fn source_of(&self, chain: &Chain<'a>) -> Option<Source<'a>> {
        let (root, first) = self.start(chain);
        let links = &chain.links;
        let is_entity = |name: &str| !name.is_empty() && !self.names.type_parameters.contains(name);
        // `context.Set<Order>()`, where the type is written. Alone it only gives
        // the set to somebody.
        let set = links
            .iter()
            .position(|l| l.name == "Set" && l.types.len() == 1 && l.args.as_ref().is_some_and(|a| a.len() == 0));
        if let Some(at) = set {
            let entity = Type::of(self.src, links[at].types[0]).name;
            let known = is_entity(entity) && at + 1 < links.len() && self.is_context_or_own(chain, at);
            return known.then_some(Source {
                set: None,
                entity: Some(entity),
                call: at + 1,
            });
        }
        let call = (first..links.len()).find(|i| links[*i].is_call())?;
        if call > first {
            // `context.Orders.Where(...)`
            return self.is_set(chain, call - 1).then(|| Source {
                set: Some(links[call - 1].name),
                entity: None,
                call,
            });
        }
        // `Orders.Where(...)` in the context itself, or a set in a field.
        let variable = root.and_then(|r| self.variable(r))?;
        let entity = variable.ty.arg(self.src, 0);
        let of_set = matches!(variable.ty.name, "DbSet" | "IDbSet") && is_entity(entity);
        of_set.then(|| Source {
            set: root.filter(|r| self.is_own_set(r)),
            entity: Some(entity),
            call,
        })
    }

    /// `context.Add(order)`, `context.FindAsync<Order>(id)`, `context.Entry(order)...`.
    fn called_on_context(&mut self, chain: &Chain<'a>, call: usize) {
        let link = &chain.links[call];
        let name = without_async(link.name);
        match &link.types[..] {
            [ty] if name == "Find" || WRITES.contains(&name) => {
                let entity = Type::of(self.src, *ty).name;
                if !entity.is_empty() && !self.names.type_parameters.contains(entity) {
                    self.used(name != "Find", None, Some(entity), true, chain_node(chain));
                }
            }
            [] if WRITES.contains(&name) => self.entities_written(chain, call),
            [] if name == "Entry" && chain.links[chain.links.len() - 1].name == "SetValues" => {
                let row = link.arg("entity", 0).and_then(|e| simple_name(self.src, e));
                self.row_changed(row, chain_node(chain));
            }
            [] if name == "Entry" => self.loaded_later(chain, call),
            _ => {}
        }
    }

    /// `context.Entry(order).Collection(o => o.Lines).LoadAsync()`.
    fn loaded_later(&mut self, chain: &Chain<'a>, entry: usize) {
        let links = &chain.links;
        let Some(to) = links
            .get(entry + 1)
            .filter(|l| matches!(l.name, "Collection" | "Reference"))
        else {
            return;
        };
        let is_read = links[entry + 2..]
            .iter()
            .any(|l| matches!(without_async(l.name), "Load" | "Query"));
        let fields = to.args.as_ref().and_then(|a| self.field_path(a.0.first()?.1));
        let row = links[entry].arg("entity", 0).and_then(|e| self.row_in_hand(e));
        if let (true, Some(fields), Some(row)) = (is_read, fields, row) {
            self.fields_read(row, fields, chain_node(chain));
        }
    }

    /// The row a value is: by its type, or by the query it came from.
    fn row_in_hand(&self, value: Node<'a>) -> Option<Row<'a>> {
        let ty = self.type_of(value);
        let is_entity = !ty.name.is_empty() && !ty.keyword && !ty.array && ty.args.is_empty();
        if is_entity && !self.names.type_parameters.contains(ty.name) {
            return Some(Row {
                set: None,
                entity: Some(ty.name),
            });
        }
        self.variable(simple_name(self.src, value)?)?.row
    }

    /// The row an expression finds, which is written when it is changed and the
    /// context is saved: `await context.Orders.FindAsync(id)`.
    pub(super) fn row_of(&self, value: Node<'a>) -> Option<Row<'a>> {
        let mut cur = value;
        // `(await ...)`, `... ?? throw ...`
        for _ in 0..4 {
            cur = match cur.kind() {
                "await_expression" | "parenthesized_expression" | "postfix_unary_expression" | "binary_expression" => {
                    children(cur).first().copied()?
                }
                _ => break,
            };
        }
        if cur.kind() != "invocation_expression" {
            return None;
        }
        let chain = Chain::of(self.src, cur);
        let last = chain.links.last()?;
        if last.name == "Entry" {
            let entity = simple_name(self.src, last.arg("entity", 0)?)?;
            return self.variable(entity)?.row;
        }
        if !ROWS.contains(&without_async(last.name)) {
            return None;
        }
        if let ("Find" | "FindAsync", [ty]) = (last.name, &last.types[..]) {
            let entity = Type::of(self.src, *ty).name;
            let on_context = self.is_context(&self.receiver(&chain, chain.links.len() - 1));
            return on_context.then_some(Row {
                set: None,
                entity: Some(entity),
            });
        }
        self.row_in(&chain)
    }

    /// The row a loop over a query has in its variable.
    pub(super) fn row_of_each(&self, source: Node<'a>) -> Option<Row<'a>> {
        let mut cur = source;
        for _ in 0..4 {
            match cur.kind() {
                "await_expression" | "parenthesized_expression" => cur = children(cur).first().copied()?,
                _ => break,
            }
        }
        match cur.kind() {
            "invocation_expression" => self.row_in(&Chain::of(self.src, cur)),
            "member_access_expression" => {
                let chain = Chain::of(self.src, cur);
                let last = chain.links.len().checked_sub(1)?;
                let is_set = !chain.links[last].is_call() && self.is_set(&chain, last);
                is_set.then(|| Row {
                    set: Some(chain.links[last].name),
                    entity: None,
                })
            }
            _ => None,
        }
    }

    /// The rows of a query, unless it makes something else of them.
    fn row_in(&self, chain: &Chain<'a>) -> Option<Row<'a>> {
        let source = self.source_of(chain)?;
        let mut rest = chain.links[source.call..].iter();
        rest.all(|l| !NO_ROWS.contains(&l.name)).then_some(Row {
            set: source.set,
            entity: source.entity,
        })
    }

    /// `order.Name = name` on a row that was found here. Counts once.
    pub(super) fn row_changed(&mut self, variable: Option<&'a str>, node: Node<'a>) {
        if !self.words.saves {
            return;
        }
        let row = variable.and_then(|v| self.variable_mut(v)).and_then(|v| v.row.take());
        if let Some(row) = row {
            // Whether it is saved after that is not looked at.
            self.used(true, row.set, row.entity, false, node);
        }
    }

    /// `context.Orders.Union(context.Archive)` reads the second set too.
    fn sets_given(&mut self, chain: &Chain<'a>, from: usize) {
        let args = chain.links[from..].iter().filter_map(|l| l.args.as_ref());
        let sets: Vec<Node<'a>> = args
            .flat_map(|a| a.unnamed())
            .filter(|a| a.kind() == "member_access_expression")
            .collect();
        for set in sets {
            self.read_set(set);
        }
    }

    /// `context.Add(order)`: the table is the one of the type of `order`.
    fn entities_written(&mut self, chain: &Chain<'a>, call: usize) {
        let Some(args) = &chain.links[call].args else { return };
        for value in args.unnamed() {
            if let Some(row) = self.row_in_hand(value) {
                self.used(true, row.set, row.entity, true, chain_node(chain));
            }
        }
    }

    /// `context.Entry(order).State = EntityState.Modified`.
    pub(super) fn entry_state_set(&mut self, chain: &Chain<'a>) {
        let Some(at) = chain.links.iter().position(|l| l.name == "Entry" && l.is_call()) else {
            return;
        };
        if self.is_context(&self.receiver(chain, at)) {
            self.entities_written(chain, at);
        }
    }

    /// A set where a value stands: `foreach (var o in context.Orders)`.
    pub(super) fn read_set(&mut self, node: Node<'a>) {
        if !matches!(
            node.kind(),
            "member_access_expression" | "conditional_access_expression"
        ) {
            return;
        }
        let chain = Chain::of(self.src, node);
        let (_, first) = self.start(&chain);
        if chain.links.len() <= first || chain.links.iter().any(|l| l.is_call()) {
            return;
        }
        let last = chain.links.len() - 1;
        if self.is_set(&chain, last) {
            self.seen.extend(chain.nodes.iter().copied());
            self.used(false, Some(chain.links[last].name), None, true, node);
        }
    }

    /// `context.Orders`, where the type of `context` is written.
    pub(super) fn is_member_of_context(&self, value: Node<'a>) -> bool {
        if value.kind() != "member_access_expression" {
            return false;
        }
        let chain = Chain::of(self.src, value);
        let (root, first) = self.start(&chain);
        let typed = root
            .and_then(|r| self.variable(r))
            .is_some_and(|v| !v.ty.name.is_empty());
        typed && chain.links.len() == first + 1
    }

    /// True when the member `at` of a chain is a set of a context.
    fn is_set(&self, chain: &Chain<'a>, at: usize) -> bool {
        let name = chain.links[at].name;
        name.starts_with(char::is_uppercase) && !NO_SETS.contains(&name) && self.is_context(&self.receiver(chain, at))
    }

    /// A set the class around declares itself.
    fn is_own_set(&self, name: &str) -> bool {
        let class = self.frame().class.map(|c| &self.names.classes[c]);
        class.is_some_and(|c| c.properties.contains_key(name))
    }

    fn is_context_or_own(&self, chain: &Chain<'a>, at: usize) -> bool {
        let receiver = self.receiver(chain, at);
        let own = matches!(receiver.name, "" | "this" | "base") && !receiver.is_call;
        if own {
            let class = self.frame().class.map(|c| &self.names.classes[c]);
            return class.is_some_and(|c| c.is_context);
        }
        self.is_context(&receiver)
    }

    /// True for something that is a `DbContext`: by its type, or, when the type
    /// is in another file, by its name in a file that uses Entity Framework.
    fn is_context(&self, receiver: &Receiver<'a>) -> bool {
        if receiver.is_call {
            return false;
        }
        let ty = receiver.ty.name;
        if !ty.is_empty() {
            let here = self.names.class_named(ty).map(|c| &self.names.classes[c]);
            if here.is_some_and(|c| c.is_db_context) {
                return true;
            }
            return ty.ends_with("DbContext")
                // `TodoDb db`, as the first examples of minimal APIs call it.
                || (self.words.ef && ty.ends_with("Db"))
                || (self.words.ef
                    && ty.ends_with("Context")
                    && !OTHER_CONTEXTS.contains(&ty)
                    && !ty.ends_with("FilterContext")
                    && !ty.ends_with("HandlerContext")
                    && !ty.ends_with("ExecutingContext")
                    && !ty.ends_with("ExecutedContext"));
        }
        let name = receiver.name.trim_start_matches('_').to_ascii_lowercase();
        self.words.ef
            && (name.ends_with("context") && !name.ends_with("httpcontext") || matches!(name.as_str(), "db" | "ctx"))
    }

    fn used(&mut self, write: bool, set: Option<&'a str>, entity: Option<&'a str>, certain: bool, node: Node<'a>) {
        let owner = self.frame().symbol;
        self.uses.push(Use {
            owner,
            write,
            set,
            entity,
            fields: String::new(),
            certain,
            node,
        });
    }

    /// A row of `entity` is read or written by something else than a context.
    pub(super) fn used_row(&mut self, write: bool, entity: &'a str, node: Node<'a>) {
        self.used(write, None, Some(entity), true, node);
    }

    /// The tables behind properties of the rows of a set are read.
    fn fields_read(&mut self, row: Row<'a>, fields: String, node: Node<'a>) {
        let owner = self.frame().symbol;
        self.uses.push(Use {
            owner,
            write: false,
            set: row.set,
            entity: row.entity,
            fields,
            certain: true,
            node,
        });
    }

    /// Gives the uses of sets as facts. `tables` has the names written in this
    /// file by entity, `sets` the entities of the sets declared in it.
    pub(super) fn set_uses(&mut self, tables: &HashMap<String, (String, bool)>, sets: &HashMap<&'a str, &'a str>) {
        for u in std::mem::take(&mut self.uses) {
            let entity = u.entity.or_else(|| sets.get(u.set?).copied());
            let table = entity.and_then(|e| tables.get(e));
            let kind = if u.write { fact::DB_WRITE } else { fact::DB_READ };
            if !u.fields.is_empty() {
                // The class whose properties they are, or the set that has its rows.
                let set = u.set.filter(|_| entity.is_none()).unwrap_or("");
                let detail = format!("{}{}", fact::BY_FIELDS, u.fields);
                self.fact_of(u.owner, kind, set, &detail, u.node, u.certain, entity.unwrap_or(""));
                continue;
            }
            match (table, u.set) {
                (Some((table, certain)), _) => {
                    self.fact_of(u.owner, kind, table, "", u.node, *certain && u.certain, "");
                }
                // The table is called like the set, unless another file says more.
                (None, Some(set)) => self.fact_of(u.owner, kind, set, "", u.node, false, ""),
                (None, None) => self.fact_of(u.owner, kind, "", "", u.node, u.certain, entity.unwrap_or("")),
            }
        }
    }
}

/// The whole expression of a chain.
fn chain_node<'a>(chain: &Chain<'a>) -> Node<'a> {
    // A chain without a step is never asked for its node.
    chain.links[chain.links.len() - 1].node
}
