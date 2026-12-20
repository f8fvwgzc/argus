//! Properties of entities that a query names: `Include(o => o.Lines)`,
//! `Where(o => o.Buyer.Name == name)`, `Entry(order).Collection(o => o.Lines)`.
//! Which table each of them leads to is found when all files are read.

use super::fluent::is_lambda;
use super::queries::without_async;
use super::strings::is_string;
use super::syntax::{children, parameters, simple_name, Chain};
use super::walk::Reader;
use std::collections::HashSet;
use std::rc::Rc;
use tree_sitter::Node;

/// Calls whose first lambda gets something else than a row of the query.
const OTHER_PARAMETERS: &[&str] = &["Aggregate", "GroupJoin", "Join", "LeftJoin", "RightJoin", "Zip"];

/// Calls after which the rows are something else, or are no query any more.
const ENDS: &[&str] = &[
    "AsAsyncEnumerable",
    "AsEnumerable",
    "GroupBy",
    "GroupJoin",
    "Join",
    "LeftJoin",
    "RightJoin",
    "Select",
    "SelectMany",
    "ToArray",
    "ToDictionary",
    "ToHashSet",
    "ToList",
    "ToLookup",
    "Zip",
];

/// Calls on the rows of a property: `o.Lines.Sum(...)`. `Contains` is one of
/// texts too and left out.
const ON_ROWS: &[&str] = &[
    "All",
    "Any",
    "AsQueryable",
    "Average",
    "Count",
    "Distinct",
    "First",
    "FirstOrDefault",
    "GroupBy",
    "Last",
    "LastOrDefault",
    "LongCount",
    "Max",
    "MaxBy",
    "Min",
    "MinBy",
    "OfType",
    "OrderBy",
    "OrderByDescending",
    "Select",
    "SelectMany",
    "Single",
    "SingleOrDefault",
    "Skip",
    "Sum",
    "Take",
    "ToArray",
    "ToList",
    "Where",
];

/// Calls that go on with what their lambda returns.
const GIVE_ROWS: &[&str] = &["Select", "SelectMany"];

/// How many names of lambdas around it a place in a query can have.
const MOST_NAMES: usize = 16;

/// The names of lambdas, each with the path of the rows it stands for: "" for the
/// rows of the query itself, `None` for anything else.
type Names<'a> = Vec<(&'a str, Option<String>)>;

/// A part of a query that is still to be read.
struct Step<'a> {
    node: Node<'a>,
    names: Rc<Names<'a>>,
    /// For a lambda: the path of the rows its first parameter gets.
    rows: Option<String>,
    /// For a lambda: what it returns is what the query goes on with.
    gives_rows: bool,
}

impl<'a> Step<'a> {
    fn to(node: Node<'a>, names: &Rc<Names<'a>>) -> Step<'a> {
        Step {
            node,
            names: names.clone(),
            rows: None,
            gives_rows: false,
        }
    }
}

impl<'a> Reader<'_, 'a> {
    /// The paths of properties the calls of a query name, each once. `from` is
    /// the first call on the rows.
    pub(super) fn fields_of_query(&self, chain: &Chain<'a>, from: usize) -> Vec<String> {
        let mut found = Found::default();
        let mut included = String::new();
        for link in chain.links.get(from..).unwrap_or_default() {
            let name = without_async(link.name);
            let first = link.args.as_ref().and_then(|a| a.0.first()).map(|(_, v)| *v);
            if matches!(name, "Include" | "ThenInclude") {
                let path = first.and_then(|f| self.field_path(f)).unwrap_or_default();
                included = match name {
                    "ThenInclude" => joined(&included, &path),
                    _ => path,
                };
                found.add(&included);
            } else if let Some(lambda) = first.filter(|f| is_lambda(*f) && !OTHER_PARAMETERS.contains(&name)) {
                let step = Step {
                    rows: Some(String::new()),
                    gives_rows: GIVE_ROWS.contains(&name),
                    ..Step::to(lambda, &Rc::default())
                };
                self.follow(vec![step], &mut found);
            }
            if ENDS.contains(&name) {
                break;
            }
        }
        found.paths
    }

    /// The same for a query written with clauses:
    /// `from o in context.Orders from l in o.Lines where l.Units > 1 select o.Buyer`.
    pub(super) fn fields_of_clauses(&self, query: Node<'a>) -> Vec<String> {
        let mut found = Found::default();
        let steps = self.clauses(query, Names::new(), true, &mut found);
        self.follow(steps, &mut found);
        found.paths
    }

    /// What is to be read in the clauses of a query, each with the names it can
    /// use. `is_first` when the first name stands for the rows of the query.
    fn clauses(&self, query: Node<'a>, mut names: Names<'a>, is_first: bool, found: &mut Found) -> Vec<Step<'a>> {
        let mut steps = Vec::new();
        for (at, clause) in children(query).into_iter().enumerate() {
            let parts = children(clause);
            let ty = clause.child_by_field_name("type");
            let name = parts.iter().find(|p| p.kind() == "identifier" && Some(**p) != ty);
            let last = parts.last().copied();
            // The path of what a name is given, and whether it is one of rows.
            let path = |names: &Names<'a>| {
                let chain = Chain::of(self.src, last?);
                let of = self.rows_of(&chain, names)?;
                Some(joined(&of, &before_calls(&chain).join(".")))
            };
            let before = Rc::new(names.clone());
            match clause.kind() {
                "from_clause" if at == 0 && is_first => {
                    names.extend(name.map(|n| (self.src.text(*n), Some(String::new()))));
                    continue;
                }
                "from_clause" | "let_clause" => {
                    let path = path(&names);
                    if let Some(path) = path.as_deref().filter(|_| clause.kind() == "from_clause") {
                        found.add(path);
                    }
                    names.extend(name.map(|n| (self.src.text(*n), path)));
                }
                "join_clause" => {
                    names.extend(name.map(|n| (self.src.text(*n), None)));
                    let into = parts.iter().find(|p| p.kind() == "join_into_clause");
                    let into = into.and_then(|i| children(*i).first().copied());
                    names.extend(into.map(|n| (self.src.text(n), None)));
                }
                "select_clause" => found.add(&path(&names).unwrap_or_default()),
                // `into totals`: the names before it are gone.
                "identifier" => names = vec![(self.src.text(clause), None)],
                _ => {}
            }
            if names.len() > MOST_NAMES {
                break;
            }
            let names = match clause.kind() {
                "join_clause" => Rc::new(names.clone()),
                _ => before,
            };
            steps.extend(parts.into_iter().map(|part| Step::to(part, &names)));
        }
        steps
    }

    /// `o => o.Lines`, `o => o.Lines.Where(...)`, `"Lines.Product"`.
    pub(super) fn field_path(&self, argument: Node<'a>) -> Option<String> {
        if is_string(argument) {
            return self.text_of(argument).whole().filter(|p| is_path(p));
        }
        let body = argument.child_by_field_name("body").filter(|_| is_lambda(argument))?;
        let chain = Chain::of(self.src, body);
        chain.root.and_then(|r| simple_name(self.src, r))?;
        Some(before_calls(&chain).join(".")).filter(|p| !p.is_empty())
    }

    /// Looks through parts of a query and everything in them.
    fn follow(&self, mut open: Vec<Step<'a>>, found: &mut Found) {
        while let Some(step) = open.pop() {
            let node = step.node;
            if is_lambda(node) {
                let Some(body) = node.child_by_field_name("body") else {
                    continue;
                };
                let list = node.child_by_field_name("parameters");
                let mut names = Names::clone(&step.names);
                for (name, _) in list.map_or_else(Vec::new, |l| parameters(self.src, l)) {
                    let is_first = names.len() == step.names.len();
                    names.push((name, step.rows.clone().filter(|_| is_first)));
                }
                if names.len() > MOST_NAMES {
                    continue;
                }
                if step.gives_rows {
                    // `Select(o => o.Buyer)`: here the last one is no column.
                    let chain = Chain::of(self.src, body);
                    let before = before_calls(&chain);
                    if let Some(of) = self
                        .rows_of(&chain, &names)
                        .filter(|_| before.len() == chain.links.len())
                    {
                        found.add(&joined(&of, &before.join(".")));
                        continue;
                    }
                }
                open.push(Step::to(body, &Rc::new(names)));
                continue;
            }
            if node.kind() == "query_expression" {
                open.extend(self.clauses(node, Names::clone(&step.names), false, found));
                continue;
            }
            let is_chain = matches!(
                node.kind(),
                "invocation_expression" | "member_access_expression" | "conditional_access_expression"
            );
            if !is_chain {
                open.extend(children(node).into_iter().map(|n| Step::to(n, &step.names)));
                continue;
            }
            let chain = Chain::of(self.src, node);
            let mut rows = None;
            match self.rows_of(&chain, &step.names) {
                Some(of) => {
                    let mut fields = before_calls(&chain);
                    let call = chain.links.get(fields.len()).map(|l| without_async(l.name));
                    let is_on_rows = call.is_some_and(|c| ON_ROWS.contains(&c));
                    if !is_on_rows {
                        // The last one is a column.
                        fields.pop();
                    }
                    // Without fields it is a name that a `let` gave to a property.
                    let path = joined(&of, &fields.join("."));
                    if !path.is_empty() {
                        found.add(&path);
                        rows = is_on_rows.then_some(path);
                    }
                }
                None => {
                    let root = chain
                        .root
                        .filter(|r| simple_name(self.src, *r).is_none() && r.id() != node.id());
                    open.extend(root.map(|r| Step::to(r, &step.names)));
                }
            }
            for link in &chain.links {
                let name = without_async(link.name);
                let gets_row = !OTHER_PARAMETERS.contains(&name);
                for (at, (_, value)) in link.args.iter().flat_map(|a| &a.0).enumerate() {
                    open.push(Step {
                        rows: rows.clone().filter(|_| at == 0 && gets_row),
                        gives_rows: rows.is_some() && GIVE_ROWS.contains(&name),
                        ..Step::to(*value, &step.names)
                    });
                }
                if ENDS.contains(&name) {
                    rows = None;
                }
            }
        }
    }

    /// The path of the rows a chain starts on, when that is a name of a lambda
    /// that gets some.
    fn rows_of(&self, chain: &Chain<'a>, names: &Names<'a>) -> Option<String> {
        let root = simple_name(self.src, chain.root?)?;
        names.iter().rev().find(|(name, _)| *name == root)?.1.clone()
    }
}

/// The paths of one query, each once.
#[derive(Default)]
struct Found {
    paths: Vec<String>,
    known: HashSet<String>,
}

impl Found {
    fn add(&mut self, path: &str) {
        if !path.is_empty() && self.known.insert(path.to_string()) {
            self.paths.push(path.to_string());
        }
    }
}

/// The members a chain names before its first call.
fn before_calls<'a>(chain: &Chain<'a>) -> Vec<&'a str> {
    let links = chain.links.iter().take_while(|l| !l.is_call());
    links.map(|l| l.name).collect()
}

fn joined(before: &str, after: &str) -> String {
    match (before, after) {
        ("", path) | (path, "") => path.to_string(),
        _ => format!("{before}.{after}"),
    }
}

/// `Lines.Product`.
fn is_path(text: &str) -> bool {
    let is_name = |name: &str| !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    text.split('.').all(is_name)
}
