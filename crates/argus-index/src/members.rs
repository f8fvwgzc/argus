//! The names of the fields of a type and of the members of an enum ([`fact::MEMBERS`]).
//!
//! They are no symbols, so nobody would find `totalCents` by its name. With them it
//! leads to `interface Order { totalCents: number }`. Only what stands in the
//! declaration of the type itself is taken: no variable of a method, and no parameter.

use crate::facts::{fact_about, fact_site};
use argus_core::{fact, kind, lang, FactSite, ParsedFile, SymbolRec};
use std::collections::{BTreeSet, HashMap, HashSet};
use tree_sitter::Node;

/// More names than a type has that somebody wrote: the settings of a large program are
/// 600. The rest is not kept.
const MOST_NAMES: usize = 2000;

/// How many nodes deep a shape in a shape (`{ address: { city: string } }`) is followed.
const MOST_LEVELS: usize = 20;

/// How a language writes its types, as the kinds of nodes in its syntax tree.
struct Shape {
    /// The declaration of a type, with its name in the field `name`.
    types: &'static [&'static str],
    /// What can stand between a type and its members: its body, a list, a type in a type.
    around: &'static [&'static str],
    /// A field or a member.
    members: &'static [&'static str],
}

fn shape(language: &str) -> Option<Shape> {
    Some(match language {
        lang::TYPESCRIPT | lang::JAVASCRIPT => Shape {
            types: &[
                "abstract_class_declaration",
                "class_declaration",
                "enum_declaration",
                "interface_declaration",
                "type_alias_declaration",
            ],
            around: &[
                "array_type",
                "class_body",
                "enum_body",
                "generic_type",
                "interface_body",
                "intersection_type",
                "object_type",
                "parenthesized_type",
                "type_annotation",
                "type_arguments",
                "union_type",
            ],
            members: &["enum_assignment", "property_signature", "public_field_definition"],
        },
        lang::PYTHON => Shape {
            types: &["class_definition"],
            around: &[],
            members: &[],
        },
        lang::GO => Shape {
            types: &["type_alias", "type_spec"],
            around: &["field_declaration_list", "pointer_type", "slice_type", "struct_type"],
            members: &["field_declaration"],
        },
        lang::RUST => Shape {
            types: &["enum_item", "struct_item", "union_item"],
            around: &["enum_variant_list", "field_declaration_list"],
            members: &["enum_variant", "field_declaration"],
        },
        lang::JAVA => Shape {
            types: &[
                "class_declaration",
                "enum_declaration",
                "interface_declaration",
                "record_declaration",
            ],
            // Of the declarations of a type only that of a record has parameters.
            around: &[
                "class_body",
                "constant_declaration",
                "enum_body",
                "enum_body_declarations",
                "field_declaration",
                "formal_parameters",
                "interface_body",
            ],
            members: &["enum_constant", "formal_parameter", "variable_declarator"],
        },
        lang::KOTLIN => Shape {
            types: &["class_declaration", "object_declaration"],
            around: &[
                "class_body",
                "class_parameters",
                "companion_object",
                "enum_class_body",
                "primary_constructor",
                "property_declaration",
            ],
            members: &["class_parameter", "enum_entry", "variable_declaration"],
        },
        lang::CSHARP => Shape {
            types: &[
                "class_declaration",
                "enum_declaration",
                "interface_declaration",
                "record_declaration",
                "struct_declaration",
            ],
            around: &[
                "declaration_list",
                "enum_member_declaration_list",
                "field_declaration",
                "parameter_list",
                "variable_declaration",
            ],
            members: &[
                "enum_member_declaration",
                "parameter",
                "property_declaration",
                "variable_declarator",
            ],
        },
        lang::PHP => Shape {
            types: &["class_declaration", "enum_declaration", "trait_declaration"],
            // A parameter of the constructor with `private` in front is a property.
            around: &[
                "const_declaration",
                "declaration_list",
                "enum_declaration_list",
                "formal_parameters",
                "method_declaration",
                "property_declaration",
            ],
            members: &[
                "const_element",
                "enum_case",
                "property_element",
                "property_promotion_parameter",
            ],
        },
        _ => return None,
    })
}

/// Adds the names that the types of a file have, one fact for each type. `root` is
/// the syntax tree of the whole file.
pub(crate) fn add(parsed: &mut ParsedFile, path: &str, language: &str, root: Node, src: &[u8]) {
    let Some(shape) = shape(language) else { return };
    let mut called: HashMap<&str, Vec<&SymbolRec>> = HashMap::new();
    let mut starts = BTreeSet::new();
    for s in parsed.symbols.iter().filter(|s| is_type(s)) {
        called.entry(&s.name).or_default().push(s);
        starts.insert(s.start_line);
    }
    let facts: Vec<FactSite> = declarations(root, &shape, &starts)
        .into_iter()
        .filter_map(|declaration| {
            let name = declaration.child_by_field_name("name")?;
            let line = line_of(name);
            // Of two types of one name, one in the other, the inner one.
            let owner = called
                .get(text(name, src))?
                .iter()
                .filter(|s| s.start_line <= line && line <= s.end_line)
                .max_by_key(|s| s.start_line)?;
            let names = Names::of(declaration, language, &shape, src);
            (!names.found.is_empty()).then(|| names.fact(path, &owner.id, line))
        })
        .collect();
    parsed.facts.extend(facts);
}

fn is_type(s: &SymbolRec) -> bool {
    matches!(s.kind.as_str(), kind::CLASS | kind::INTERFACE | kind::TYPE | kind::ENUM)
}

/// Every declaration of a type, also one inside a function or another type. `starts` are
/// the lines on which the types of the file start: only what has one of them in it is
/// looked into, which leaves out nearly all of the code.
fn declarations<'t>(root: Node<'t>, shape: &Shape, starts: &BTreeSet<i64>) -> Vec<Node<'t>> {
    let mut found = Vec::new();
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        if shape.types.contains(&node.kind()) {
            found.push(node);
        }
        let lines = line_of(node)..=node.end_position().row as i64 + 1;
        if starts.range(lines).next().is_some() && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
}

/// The names of one type with their lines, each once, in the order of the file.
struct Names<'s> {
    src: &'s [u8],
    seen: HashSet<&'s str>,
    found: Vec<(&'s str, i64)>,
    /// Those that hold no function, and those that can.
    data: BTreeSet<&'s str>,
    others: HashSet<&'s str>,
}

impl<'s> Names<'s> {
    fn of(declaration: Node, language: &str, shape: &Shape, src: &'s [u8]) -> Names<'s> {
        let mut names = Names {
            src,
            seen: HashSet::new(),
            found: Vec::new(),
            data: BTreeSet::new(),
            others: HashSet::new(),
        };
        match language {
            lang::PYTHON => names.of_python(declaration),
            _ => names.inside(declaration, shape, declaration.kind(), MOST_LEVELS),
        }
        names
    }

    /// The members among what stands in `node`, and in those the ones of their own shape.
    fn inside(&mut self, node: Node, shape: &Shape, of: &str, levels: usize) {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            let is_member = shape.members.contains(&child.kind()) && is_kept(child, of);
            if is_member {
                self.add_names_of(child);
                self.add_type_of(child);
            } else if node.kind() == "enum_body" && child.kind() == "property_identifier" {
                self.add(child);
            }
            if levels > 0 && (is_member || shape.around.contains(&child.kind())) {
                self.inside(child, shape, of, levels - 1);
            }
        }
    }

    /// `total_cents: int` and `PAID = "paid"` in the body of a class, and what its
    /// `__init__` puts on `self`.
    fn of_python(&mut self, class: Node) {
        for statement in statements_of(class) {
            let is_init = |n: &Node| {
                n.child_by_field_name("name")
                    .is_some_and(|n| text(n, self.src) == "__init__")
            };
            if statement.kind() == "function_definition" && is_init(&statement) {
                for set in statements_of(statement).into_iter().filter_map(assigned) {
                    let of = set.child_by_field_name("object").map(|n| text(n, self.src));
                    if let Some(name) = set.child_by_field_name("attribute").filter(|_| of == Some("self")) {
                        self.add(name);
                    }
                }
            } else if let Some(name) = assigned(statement).filter(|n| n.kind() == "identifier") {
                self.add(name);
            }
        }
    }

    /// The names a member declares: `a` and `b` of `a, b int`.
    fn add_names_of(&mut self, member: Node) {
        let mut cursor = member.walk();
        let named: Vec<Node> = member.children_by_field_name("name", &mut cursor).collect();
        if !named.is_empty() {
            named.into_iter().for_each(|name| self.add(name));
            return;
        }
        let mut cursor = member.walk();
        let name = member
            .named_children(&mut cursor)
            .find(|n| matches!(n.kind(), "identifier" | "name"));
        if let Some(name) = name {
            self.add(name);
        }
    }

    /// Notes whether the member of a type of TypeScript can be a function.
    fn add_type_of(&mut self, member: Node) {
        if let ("property_signature" | "public_field_definition", Some(name)) =
            (member.kind(), member.child_by_field_name("name"))
        {
            let written = member
                .child_by_field_name("type")
                .and_then(|written| written.named_child(0));
            let name = text(name, self.src);
            if written.is_some_and(|written| is_data(written, self.src, MOST_LEVELS)) {
                self.data.insert(name);
            } else {
                self.others.insert(name);
            }
        }
    }

    /// Adds a name that a request can have: `totalCents`, not `[key]` or `__slots__`.
    fn add(&mut self, node: Node) {
        let name = text(node, self.src).trim_matches(|c| matches!(c, '"' | '\'' | '$' | '#' | '`'));
        let is_name = name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-'))
            && !name.starts_with("__");
        if is_name && self.found.len() < MOST_NAMES && self.seen.insert(name) {
            self.found.push((name, line_of(node)));
        }
    }

    fn fact(&self, path: &str, owner: &str, line: i64) -> FactSite {
        let names: Vec<&str> = self.found.iter().map(|(name, _)| *name).collect();
        let lines: Vec<String> = self.found.iter().map(|(_, line)| line.to_string()).collect();
        let is_data = |name: &&str| self.data.contains(name) && !self.others.contains(name);
        let data: Vec<&str> = names.iter().copied().filter(is_data).collect();
        let said = fact_site(
            path,
            owner,
            fact::MEMBERS,
            &names.join(" "),
            &lines.join(" "),
            (line, line),
            true,
        );
        fact_about(&data.join(" "), said)
    }
}

/// Whether a written type of TypeScript has no function in it: `number`, `string | null`,
/// `Order[]`, `{ id: string }`.
fn is_data(written: Node, src: &[u8], levels: usize) -> bool {
    let all = |written: Node| {
        let mut cursor = written.walk();
        let mut parts = written.named_children(&mut cursor).filter(|n| n.kind() != "comment");
        levels > 0 && parts.all(|part| is_data(part, src, levels - 1))
    };
    match written.kind() {
        "array_type" | "literal_type" | "template_literal_type" | "tuple_type" => true,
        "predefined_type" => !matches!(text(written, src), "any" | "object" | "unknown"),
        "object_type" => {
            let mut cursor = written.walk();
            let mut parts = written.named_children(&mut cursor);
            parts.all(|part| part.kind() != "call_signature")
        }
        "generic_type" => written
            .child_by_field_name("name")
            .is_some_and(|name| BUILT_IN.contains(&text(name, src))),
        "type_identifier" => BUILT_IN.contains(&text(written, src)),
        "parenthesized_type" | "readonly_type" | "union_type" => all(written),
        _ => false,
    }
}

/// Types of the language that nobody can call.
const BUILT_IN: [&str; 14] = [
    "Array",
    "Buffer",
    "Date",
    "Error",
    "Map",
    "Promise",
    "ReadonlyArray",
    "ReadonlyMap",
    "ReadonlySet",
    "Record",
    "RegExp",
    "Set",
    "URL",
    "Uint8Array",
];

/// Not every parameter in the head of a type is a field of it: in Kotlin one with
/// `val` or `var`, in C# one of a record.
fn is_kept(member: Node, of: &str) -> bool {
    match member.kind() {
        "class_parameter" => {
            let mut cursor = member.walk();
            let is_property = member.children(&mut cursor).any(|n| matches!(n.kind(), "val" | "var"));
            is_property
        }
        "parameter" => of == "record_declaration",
        _ => true,
    }
}

/// The statements in the body of a class or a function of Python.
fn statements_of(node: Node) -> Vec<Node> {
    let Some(body) = node.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut cursor = body.walk();
    let statements: Vec<Node> = body.named_children(&mut cursor).collect();
    statements
}

/// What an assignment of Python sets: `total` of `total: int = 0`.
fn assigned(statement: Node) -> Option<Node> {
    let assignment = statement.named_child(0).filter(|n| n.kind() == "assignment")?;
    assignment.child_by_field_name("left")
}

fn line_of(node: Node) -> i64 {
    node.start_position().row as i64 + 1
}

fn text<'s>(node: Node, src: &'s [u8]) -> &'s str {
    node.utf8_text(src).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use argus_core::fact;

    /// `Order: id:2 totalCents:3` for each type of a file.
    fn members(path: &str, code: &str) -> Vec<String> {
        let parsed = crate::parse_file(path, "shop", code.as_bytes(), "h").unwrap().unwrap();
        let of = |id: &str| parsed.symbols.iter().find(|s| s.id == id).unwrap().name.clone();
        let facts = parsed.facts.iter().filter(|f| f.kind == fact::MEMBERS);
        facts
            .map(|f| {
                let names = f.key.split(' ').zip(f.detail.split(' '));
                let names: Vec<String> = names.map(|(name, line)| format!("{name}:{line}")).collect();
                format!("{}: {}", of(&f.symbol_id), names.join(" "))
            })
            .collect()
    }

    #[test]
    fn it_is_noted_which_fields_of_typescript_nobody_can_call() {
        let code =
            "type Page = { id: string; rows: Row[]; at?: Date | null; open: () => void; size: Size; more: any;\n  \
                    of: { rows: number; id(): void; open: string } };\n";
        let parsed = crate::parse_file("src/page.ts", "shop", code.as_bytes(), "h")
            .unwrap()
            .unwrap();
        let said = parsed.facts.iter().find(|f| f.kind == fact::MEMBERS).unwrap();
        // One `open` holds a function, and nothing is known of `Size`.
        assert_eq!(said.key, "id rows at open size more of");
        assert_eq!(said.target, "id rows at of");
    }

    #[test]
    fn a_type_of_typescript_has_its_fields_and_an_enum_its_members() {
        let code = "\
export interface Order {
  id: string;
  totalCents: number;
  readonly buyer?: { mail: string };
  lines: Array<{ sku: string }>;
  refund(reason: string): void;
  onChange: (event: { value: string }) => void;
  [key: string]: unknown;
}
export type Coupon = Base & { percentOff: number } | { \"valid-until\": string };
export enum OrderStatus { Open, Paid = \"paid\" }
export class Cart {
  #count = 0;
  private owner: string;
  total(discount: { rate: number }) { const sum = 1; return sum; }
}
";
        assert_eq!(
            members("web/types.ts", code),
            [
                "Order: id:2 totalCents:3 buyer:4 mail:4 lines:5 sku:5 onChange:7",
                "Coupon: percentOff:10 valid-until:10",
                "OrderStatus: Open:11 Paid:11",
                "Cart: count:13 owner:14",
            ]
        );
    }

    #[test]
    fn a_class_of_python_has_what_its_body_and_its_init_set() {
        let code = "\
class Order(Base):
    __tablename__ = \"orders\"
    total_cents: int
    status: str = \"open\"
    OPEN = \"open\"

    class Meta:
        ordering = [\"id\"]

    def __init__(self, buyer):
        self.buyer = buyer
        self.voucher: str | None = None
        other.mail = 1
        rate = 2

    def total(self):
        self.cached = 1
        return self.cached
";
        assert_eq!(
            members("shop/models.py", code),
            [
                "Order: total_cents:3 status:4 OPEN:5 buyer:11 voucher:12",
                "Meta: ordering:8",
            ]
        );
    }

    #[test]
    fn a_struct_of_go_and_the_types_of_rust_have_their_fields() {
        let go = "\
package shop

type Order struct {
\tBase
\tID, Buyer string
\tTotalCents int `json:\"total_cents\"`
\tLines []struct{ Sku string }
}

type Store interface{ Find(id string) Order }
";
        assert_eq!(
            members("shop/order.go", go),
            ["Order: ID:5 Buyer:5 TotalCents:6 Lines:7 Sku:7"]
        );
        let rust = "\
struct Order { total_cents: u64, lines: Vec<Line> }
struct Line(u32);
enum Status { Open, Refunded { reason: String } }
fn total(order: &Order) -> u64 { let sum = 0; sum }
";
        assert_eq!(
            members("shop/order.rs", rust),
            ["Order: total_cents:1 lines:1", "Status: Open:3 Refunded:3 reason:3",]
        );
    }

    #[test]
    fn the_types_of_java_kotlin_csharp_and_php_have_their_fields() {
        let java = "\
class Order {
  private long totalCents, tax;
  Order(long given) { long sum = given; }
  static class Line { String sku; }
}
record Refund(String reason, long cents) { long half(long by) { return cents / by; } }
enum Status { OPEN, PAID; private int rank; }
interface Limits { int MOST = 5; void check(int count); }
";
        assert_eq!(
            members("shop/Order.java", java),
            [
                "Order: totalCents:2 tax:2",
                "Line: sku:4",
                "Refund: reason:6 cents:6",
                "Status: OPEN:7 PAID:7 rank:7",
                "Limits: MOST:8",
            ]
        );
        let kotlin = "\
data class Order(val totalCents: Long, given: Int) {
  var buyer: String = \"\"
  companion object { const val MOST = 5 }
  fun total(by: Int): Long { val sum = 1L; return sum }
}
enum class Status { OPEN, PAID }
";
        assert_eq!(
            members("shop/Order.kt", kotlin),
            ["Order: totalCents:1 buyer:2 MOST:3", "Status: OPEN:6 PAID:6"]
        );
        let csharp = "\
public class Order(IStore store) {
  public decimal TotalCents { get; set; }
  private readonly int rank, tax;
  public int Half(int by) { var sum = 1; return sum; }
}
public record Refund(string Reason);
enum Status { Open, Paid = 2 }
";
        assert_eq!(
            members("Shop/Order.cs", csharp),
            [
                "Order: TotalCents:2 rank:3 tax:3",
                "Refund: Reason:6",
                "Status: Open:7 Paid:7",
            ]
        );
        let php = "\
<?php
class Order {
  const MOST = 5;
  private int $totalCents = 0;
  public function __construct(private string $buyer, int $given) { $sum = 1; }
}
enum Status: string { case Open = 'open'; case Paid = 'paid'; }
";
        assert_eq!(
            members("shop/Order.php", php),
            ["Order: MOST:3 totalCents:4 buyer:5", "Status: Open:7 Paid:7",]
        );
    }

    #[test]
    fn a_type_is_found_wherever_it_stands() {
        let code = "\
const order = {
  total() { return 1; },
};
@sealed()
export default class Cart {
  owner = 1;
}
declare module \"shop\" {
  interface Row { sku: string }
}
";
        assert_eq!(members("web/cart.ts", code), ["Cart: owner:6", "Row: sku:9"]);
        let code = "\
def make():
    return 1

if make():
    @frozen
    @dataclass
    class Order:
        total_cents: int

        class Line:
            sku: str
";
        assert_eq!(
            members("shop/orders.py", code),
            ["Order: total_cents:8", "Line: sku:11"]
        );
        let code = "\
type (
\tOrder struct{ ID string }
\tLine  struct{ Sku string }
)
";
        assert_eq!(
            members("shop/types.go", &format!("package shop\n\n{code}")),
            ["Order: ID:4", "Line: Sku:5"]
        );
        let code = "\
mod kept {
    #[derive(Debug)]
    pub struct Order { pub id: u32 }
    impl Order { fn id(&self) -> u32 { self.id } }
}
";
        assert_eq!(members("shop/kept.rs", code), ["Order: id:3"]);
    }

    #[test]
    fn a_type_without_names_has_no_fact_and_a_deep_shape_ends() {
        assert_eq!(
            members("web/empty.ts", "export interface Empty {}\nexport type Id = string;\n"),
            [""; 0]
        );
        assert_eq!(
            members("shop/errors.py", "class NotFound(Exception):\n    pass\n"),
            [""; 0]
        );
        let deep = format!("type Deep = {}string{};\n", "{ a: ".repeat(3000), " }".repeat(3000));
        assert_eq!(members("web/deep.ts", &deep), ["Deep: a:1"]);
    }
}
