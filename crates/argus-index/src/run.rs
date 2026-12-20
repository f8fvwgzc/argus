//! Tells SQL that runs from SQL that is only text, in Python, TypeScript and
//! JavaScript: `cur.execute("DELETE FROM orders")` writes the table, the same
//! words in an example for a model or in an `assert` do not.
//!
//! A text runs when it gets to a call that runs SQL: as it is, in a variable, or
//! from the function that returns it. Only one file is read, so of a text that
//! another file runs it is not known here.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// Times a name is followed to the next one: `a = "..."`, `b = a`, `execute(b)`.
const MOST_STEPS: usize = 5;

/// Where the value of an expression goes.
#[derive(Clone)]
enum Goes<'a> {
    Nowhere,
    /// To a call that runs SQL.
    ToDatabase,
    /// To the function of this name.
    ToFunction(&'a str),
    /// To a name that is used in these bytes.
    ToName(&'a str, Range<usize>),
}

/// A name or a text, and where it goes.
struct Leaf<'a> {
    what: What<'a>,
    goes: Goes<'a>,
    at: usize,
}

#[derive(Clone, Copy)]
enum What<'a> {
    Name(&'a str),
    Text(usize),
}

struct Function<'a> {
    name: &'a str,
    parameters: Vec<&'a str>,
    bytes: Range<usize>,
}

/// A node around the one that is read.
struct Around<'t, 'a> {
    node: Node<'t>,
    goes: Goes<'a>,
    /// Of a call: what is called, and the arguments that can be a statement.
    call: Option<(&'a str, Vec<usize>)>,
    /// Of a function: its place among the functions.
    function: Option<usize>,
}

/// The nodes of the texts that run.
pub(crate) fn texts_that_run(root: Node, src: &[u8]) -> HashSet<usize> {
    let (mut leaves, functions) = read(root, src);
    let mut names: HashMap<&str, BTreeSet<usize>> = HashMap::new();
    let mut helpers: HashSet<&str> = HashSet::new();
    let mut texts = HashSet::new();
    for _ in 0..MOST_STEPS {
        let before = leaves.len();
        leaves.retain(|leaf| {
            let runs = match &leaf.goes {
                Goes::Nowhere => false,
                Goes::ToDatabase => true,
                Goes::ToFunction(name) => helpers.contains(name),
                Goes::ToName(name, bytes) => is_used(&names, name, bytes),
            };
            if runs {
                match leaf.what {
                    What::Name(name) => drop(names.entry(name).or_default().insert(leaf.at)),
                    What::Text(node) => drop(texts.insert(node)),
                }
            }
            !runs
        });
        if leaves.len() == before {
            break;
        }
        for f in &functions {
            if f.parameters.iter().any(|name| is_used(&names, name, &f.bytes)) {
                helpers.insert(f.name);
            }
        }
    }
    texts
}

fn is_used(names: &HashMap<&str, BTreeSet<usize>>, name: &str, bytes: &Range<usize>) -> bool {
    let places = names.get(name);
    places.is_some_and(|places| places.range(bytes.clone()).next().is_some())
}

fn read<'a>(root: Node, src: &'a [u8]) -> (Vec<Leaf<'a>>, Vec<Function<'a>>) {
    let mut leaves = Vec::new();
    let mut functions: Vec<Function> = Vec::new();
    let mut around: Vec<Around> = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let goes = match around.last() {
            Some(outer) => goes_to(node, cursor.field_name(), outer, &around, &functions, src),
            None => Goes::Nowhere,
        };
        if !matches!(goes, Goes::Nowhere) {
            let what = match node.kind() {
                "identifier" => Some(What::Name(text(node, src))),
                "attribute" | "member_expression" => Some(What::Name(last_name(node, src))),
                "string" | "concatenated_string" | "binary_operator" | "binary_expression" | "template_string" => {
                    Some(What::Text(node.id()))
                }
                _ => None,
            };
            leaves.extend(what.map(|what| Leaf {
                what,
                goes: goes.clone(),
                at: node.start_byte(),
            }));
        }
        let is_function = FUNCTIONS.contains(&node.kind());
        let function = is_function.then(|| {
            functions.push(function(node, around.last().map(|a| a.node), src));
            functions.len() - 1
        });
        around.push(Around {
            node,
            goes,
            call: called(node, src),
            function,
        });
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            around.pop();
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return (leaves, functions);
            }
        }
    }
}

/// Where the value of `node` goes, which is the part `field` of `outer`.
fn goes_to<'a>(
    node: Node,
    field: Option<&str>,
    outer: &Around<'_, 'a>,
    around: &[Around<'_, 'a>],
    functions: &[Function<'a>],
    src: &'a [u8],
) -> Goes<'a> {
    let same = || outer.goes.clone();
    let file = 0..src.len();
    let inside = || around.iter().rev().find_map(|a| a.function).map(|f| &functions[f]);
    match outer.node.kind() {
        // The same text, a part of it, or one of several.
        "parenthesized_expression"
        | "conditional_expression"
        | "ternary_expression"
        | "binary_operator"
        | "binary_expression"
        | "boolean_operator"
        | "concatenated_string"
        | "await"
        | "await_expression"
        | "as_expression"
        | "satisfies_expression"
        | "non_null_expression"
        | "interpolation"
        | "template_substitution"
        | "string"
        | "template_string"
        | "list"
        | "tuple"
        | "array"
        | "spread_element"
        | "object" => same(),
        // `"...".format(table)`
        "attribute" | "member_expression" if field == Some("object") => same(),
        "call" | "call_expression" if field == Some("function") => same(),
        "call" | "call_expression" | "new_expression" if field == Some("arguments") => match &outer.call {
            // sql`SELECT ...`
            Some((name, _)) if node.kind() == "template_string" && runs_sql(name) => Goes::ToDatabase,
            // What each argument is for is told one step further in.
            _ => Goes::Nowhere,
        },
        "arguments" | "argument_list" => {
            let call = around.iter().rev().nth(1);
            let Some((call, (name, statements))) = call.and_then(|a| Some((a, a.call.as_ref()?))) else {
                return Goes::Nowhere;
            };
            if ONLY_REWRITES.contains(name) {
                call.goes.clone()
            } else if !statements.contains(&node.id()) {
                Goes::Nowhere
            } else if runs_sql(name) {
                Goes::ToDatabase
            } else {
                Goes::ToFunction(name)
            }
        }
        // `execute(statement="...")`, `client.query({ text: "..." })`
        "keyword_argument" | "pair" if field == Some("value") => {
            let key = outer.node.child_by_field_name(match outer.node.kind() {
                "pair" => "key",
                _ => "name",
            });
            match key.is_some_and(|key| HOLDS_STATEMENT.contains(&text(key, src))) {
                true => same(),
                false => Goes::Nowhere,
            }
        }
        "return_statement" => inside().map_or(Goes::Nowhere, |f| Goes::ToName(f.name, file)),
        "arrow_function" if field == Some("body") && node.kind() != "statement_block" => {
            inside().map_or(Goes::Nowhere, |f| Goes::ToName(f.name, file))
        }
        _ if matches!(field, Some("right" | "value")) => {
            let target = ["left", "name", "property"];
            let target = target.iter().find_map(|name| outer.node.child_by_field_name(name));
            let Some(target) = target.filter(|_| GIVES_A_NAME.contains(&outer.node.kind())) else {
                return Goes::Nowhere;
            };
            let bytes = match inside() {
                Some(f) if target.kind() == "identifier" => f.bytes.clone(),
                // Of the module, of a class or of an object: every function can use it.
                _ => file,
            };
            Goes::ToName(last_name(target, src), bytes)
        }
        // `for (const statement of [...])` has a name in front of no field.
        _ => Goes::Nowhere,
    }
}

const FUNCTIONS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "method_definition",
    "arrow_function",
    "function_expression",
];

/// What gives a value a name.
const GIVES_A_NAME: &[&str] = &[
    "assignment",
    "augmented_assignment",
    "named_expression",
    "for_statement",
    "for_in_clause",
    "default_parameter",
    "typed_default_parameter",
    "variable_declarator",
    "assignment_expression",
    "augmented_assignment_expression",
    "for_in_statement",
    "public_field_definition",
    "field_definition",
];

/// Arguments and properties that are the statement.
const HOLDS_STATEMENT: &[&str] = &["sql", "query", "statement", "stmt", "text", "operation"];

/// Calls that give back the text they get, in another shape.
const ONLY_REWRITES: &[&str] = &[
    "dedent", "cleandoc", "str", "String", "join", "concat", "cast", "freeze",
];

/// Names of functions that send the statement they get to a database, or make a
/// query of it, as the libraries of Python and JavaScript write them: in small
/// letters, without `_` and `$`.
const RUNS_SQL: &[&str] = &[
    "all",
    "any",
    "batch",
    "copy",
    "copyexpert",
    "cursor",
    "declare",
    "each",
    "exec",
    "execdriversql",
    "execquery",
    "execsql",
    "execute",
    "executeasync",
    "executebatch",
    "executemany",
    "executequery",
    "executeraw",
    "executerawunsafe",
    "executescript",
    "executesql",
    "executestatement",
    "executeupdate",
    "executevalues",
    "explain",
    "fetch",
    "fetchall",
    "fetchiter",
    "fetchmany",
    "fetchone",
    "fetchrow",
    "fetchval",
    "get",
    "iterate",
    "literal",
    "manyornone",
    "mogrify",
    "none",
    "one",
    "oneornone",
    "pluck",
    "prepare",
    "query",
    "queryall",
    "queryasync",
    "querymany",
    "queryone",
    "queryraw",
    "queryrawunsafe",
    "queryrow",
    "querystream",
    "raw",
    "rawquery",
    "rawsql",
    "readsql",
    "readsqlquery",
    "run",
    "runquery",
    "runsql",
    "runstatement",
    "scalar",
    "scalars",
    "selectall",
    "selectone",
    "sql",
    "statement",
    "stream",
    "streamscalars",
    "text",
    "unsafe",
];

fn runs_sql(name: &str) -> bool {
    let plain: String = name.chars().filter(|c| !matches!(c, '_' | '$')).collect();
    RUNS_SQL.binary_search(&plain.to_ascii_lowercase().as_str()).is_ok()
}

fn text<'a>(node: Node, src: &'a [u8]) -> &'a str {
    node.utf8_text(src).unwrap_or("")
}

/// `total` of `total`, `self.total` and `this.shop.total`.
fn last_name<'a>(node: Node, src: &'a [u8]) -> &'a str {
    let last = match node.kind() {
        "attribute" => node.child_by_field_name("attribute"),
        "member_expression" => node.child_by_field_name("property"),
        "identifier" | "property_identifier" | "private_property_identifier" => Some(node),
        _ => None,
    };
    last.map_or("", |last| text(last, src))
}

/// What a call calls, and its arguments that can be a statement: the first, or the
/// second when the first is the connection (`execute_values(cur, "...", rows)`).
fn called<'a>(node: Node, src: &'a [u8]) -> Option<(&'a str, Vec<usize>)> {
    if !matches!(node.kind(), "call" | "call_expression" | "new_expression") {
        return None;
    }
    let mut callee = node
        .child_by_field_name("function")
        .or_else(|| node.child_by_field_name("constructor"))?;
    // `await sql<Order[]>` in front of a template is one callee for the grammar.
    while matches!(
        callee.kind(),
        "non_null_expression" | "instantiation_expression" | "await_expression" | "parenthesized_expression"
    ) {
        callee = callee.named_child(0)?;
    }
    let name = last_name(callee, src);
    let is_bare = callee.kind() == "identifier" || matches!(name, "execute_values" | "execute_batch");
    let mut statements = Vec::new();
    if let Some(arguments) = node.child_by_field_name("arguments") {
        let mut cursor = arguments.walk();
        let given = arguments.named_children(&mut cursor);
        for (place, argument) in given.filter(|a| a.kind() != "comment").take(8).enumerate() {
            if place == 0 || (place == 1 && is_bare) || argument.kind() == "keyword_argument" {
                statements.push(argument.id());
            }
        }
    }
    Some((name, statements))
}

fn function<'a>(node: Node, outer: Option<Node>, src: &'a [u8]) -> Function<'a> {
    let declared = || {
        outer
            .filter(|o| o.kind() == "variable_declarator")?
            .child_by_field_name("name")
    };
    let name = node.child_by_field_name("name").or_else(declared);
    let mut parameters = Vec::new();
    let list = node
        .child_by_field_name("parameters")
        .or_else(|| node.child_by_field_name("parameter"));
    if let Some(list) = list {
        let mut cursor = list.walk();
        for parameter in list.named_children(&mut cursor) {
            let name = ["name", "pattern"]
                .iter()
                .find_map(|f| parameter.child_by_field_name(f));
            let name = name.or_else(|| parameter.named_child(0)).unwrap_or(parameter);
            parameters.push(last_name(name, src));
        }
        parameters.push(last_name(list, src));
    }
    parameters.retain(|name| !matches!(*name, "" | "self" | "this"));
    Function {
        name: name.map_or("", |name| text(name, src)),
        parameters,
        bytes: node.byte_range(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tree_sitter::{Language, Parser};

    /// The first words of the statements that run, in the order of the source.
    fn running(language: Language, src: &str) -> Vec<String> {
        let mut parser = Parser::new();
        parser.set_language(&language).unwrap();
        let tree = parser.parse(src, None).unwrap();
        let running = texts_that_run(tree.root_node(), src.as_bytes());
        let mut found = Vec::new();
        let mut open = vec![tree.root_node()];
        while let Some(node) = open.pop() {
            if running.contains(&node.id()) {
                let text = text(node, src.as_bytes());
                found.extend(
                    text.find("FROM ")
                        .map(|at| (node.start_byte(), text[at + 5..].to_string())),
                );
                continue;
            }
            let mut cursor = node.walk();
            open.extend(node.children(&mut cursor));
        }
        found.sort();
        let table = |text: &str| text.split(|c: char| !c.is_alphanumeric()).next().unwrap().to_string();
        found.iter().map(|(_, text)| table(text)).collect()
    }

    fn python(src: &str) -> String {
        running(tree_sitter_python::LANGUAGE.into(), src).join(" ")
    }

    fn script(src: &str) -> String {
        running(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), src).join(" ")
    }

    #[test]
    fn a_text_that_a_call_gets_runs() {
        for line in [
            "cur.execute('SELECT 1 FROM orders')",
            "cur.execute('SELECT 1 ' 'FROM orders', (1,))",
            "cur.execute('SELECT 1 ' + 'FROM orders' + tail)",
            "cur.execute('SELECT %s FROM orders' % name)",
            "cur.execute('SELECT {} FROM orders'.format(name).strip())",
            "cur.execute(f'SELECT {name} FROM orders')",
            "cur.execute(dedent('''SELECT 1 FROM orders'''))",
            "session.execute(text('SELECT 1 FROM orders'), {'id': 1})",
            "session.scalars(statement=text('SELECT 1 FROM orders'))",
            "rows = pd.read_sql('SELECT 1 FROM orders', connection)",
            "execute_values(cur, 'SELECT 1 FROM orders', rows)",
            "cur.execute('SELECT 1 FROM orders' if all else other)",
            "Order.objects.raw('SELECT 1 FROM orders')",
            "for s in ['SELECT 1 FROM orders', other]:\n    cur.execute(s)",
            "[cur.execute(s) for s in ('SELECT 1 FROM orders',)]",
        ] {
            assert_eq!(python(line), "orders", "{line}");
        }
        for line in [
            "await db.query('SELECT 1 FROM orders', [id]);",
            "client.query({ text: 'SELECT 1 FROM orders', values: [id] });",
            "const rows = await sql<Order[]>`SELECT 1 FROM orders`;",
            "await prisma.$queryRaw`SELECT 1 FROM orders WHERE id = ${id}`;",
            "db.prepare('SELECT 1 FROM orders').all();",
            "db.query(['SELECT 1', 'FROM orders'].join(' '));",
            "db.query(`SELECT 1 FROM orders` as string);",
            "for (const s of ['SELECT 1 FROM orders']) db.run(s);",
            "new Query('SELECT 1 FROM orders');",
        ] {
            assert_eq!(script(line), "orders", "{line}");
        }
    }

    #[test]
    fn a_text_in_a_variable_runs_when_the_variable_does() {
        let src = "\
ORDERS = 'SELECT 1 FROM orders'
REFUNDS = 'SELECT 1 FROM refunds'
STEPS = ['SELECT 1 FROM steps']
class Shop:
    VIPS = 'SELECT 1 FROM vips'
    def __init__(self):
        self.last = 'SELECT 1 FROM last'
    def load(self, cur):
        cur.execute(ORDERS)
        cur.execute(self.VIPS)
        cur.execute(self.last)
        for step in STEPS:
            cur.execute(step)
        sql = 'SELECT 1 FROM parts'
        sql += ' JOIN b'
        query = sql + ' WHERE id = 1'
        cur.execute(query)
        self.send('SELECT 1 FROM sent')
        cur.execute(customers_sql())
    def show(self):
        sql = 'SELECT 1 FROM shown'
        return sql
    def send(self, statement):
        self.cur.execute(statement)
def customers_sql():
    return 'SELECT 1 FROM customers'
";
        assert_eq!(python(src), "orders steps vips last parts sent customers");
        let src = "\
export const ORDERS = 'SELECT 1 FROM orders';
export const REFUNDS = 'SELECT 1 FROM refunds';
const customersSql = () => 'SELECT 1 FROM customers';
class Shop {
  private last = 'SELECT 1 FROM last';
  async load(id: string) {
    await this.db.query(ORDERS);
    await this.db.query(this.last);
    let sql = 'SELECT 1 FROM parts';
    sql += ' JOIN b';
    await this.db.query(sql);
    await send('SELECT 1 FROM sent');
    await this.db.query(customersSql());
  }
  show() { const sql = 'SELECT 1 FROM shown'; return sql; }
}
const send = (statement: string) => pool.query(statement);
";
        assert_eq!(script(src), "orders customers last parts sent");
    }

    #[test]
    fn a_text_that_is_only_data_does_not_run() {
        let src = "\
EXAMPLES = [{'tool': 'db', 'sql': 'SELECT 1 FROM users'}]
def prompt():
    return {'sql': 'SELECT 1 FROM users'}
def check(cur):
    assert classify('DELETE FROM users') == 'sql'
    assert 'SELECT 1 FROM users' in seen
    print('SELECT 1 FROM users')
    cur.execute('INSERT INTO audit VALUES (?)', ('DELETE FROM users',))
    cur.execute('INSERT INTO audit VALUES (?)', note='DELETE FROM users')
    parse_query('SELECT 1 FROM users')
";
        assert_eq!(python(src), "");
        let src = "\
export function sample() { return { input: { sql: 'SELECT 1 FROM users' } }; }
expect(format('SELECT 1 FROM users')).toBe('SELECT 1 FROM users');
const doc = gql`SELECT 1 FROM users`;
db.query('INSERT INTO audit VALUES (?)', ['DELETE FROM users']);
";
        assert_eq!(script(src), "");
    }

    #[test]
    fn many_texts_and_deep_ones_are_read_in_one_go() {
        let many = format!("cur.executemany([{}])", "'SELECT 1 FROM a', ".repeat(60_000));
        assert_eq!(running(tree_sitter_python::LANGUAGE.into(), &many).len(), 60_000);
        let deep = format!("cur.execute({}'SELECT 1 FROM a')", "'x' + ".repeat(3_000));
        assert_eq!(python(&deep), "a");
        assert!(
            RUNS_SQL.windows(2).all(|pair| pair[0] < pair[1]),
            "a search needs the order"
        );
    }
}
