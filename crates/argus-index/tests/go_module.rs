//! A made-up Go module, from the source to the edges: `go.mod` gives the path of
//! the module and takes one path from a folder, and that decides which folder each
//! import is, for a call through a package, for a call on a value of a type of
//! another package, and for a group of routes that another package mounts. Every
//! name here is invented.

use argus_core::{kind, EdgeType, NodeLabel, ResolveInput, Resolved, SymbolRec};

const GO_MOD: (&str, &str) = (
    "go.mod",
    "module example.com/shop\n\ngo 1.22\n\nrequire github.com/gin-gonic/gin v1.10.0\n\n\
     replace example.com/money => ./third/money\n",
);

const STORE: (&str, &str) = (
    "store/store.go",
    "package store\n\ntype Store struct{}\n\nfunc Open(path string) *Store { return &Store{} }\n\n\
     func (s *Store) LoadAll() []string { return nil }\n",
);

/// What the `replace` line takes `example.com/money` from.
const MONEY: (&str, &str) = (
    "third/money/money.go",
    "package money\n\nfunc Round(n int) int { return n }\n",
);

/// A folder that is called like the last part of an import, and is not it.
const OTHER_MONEY: (&str, &str) = (
    "money/money.go",
    "package money\n\nfunc Round(n int) int { return n + 1 }\n",
);

/// A second `store` with the same names.
const OLD_STORE: (&str, &str) = (
    "old/store/store.go",
    "package store\n\ntype Store struct{}\n\nfunc Open(path string) *Store { return &Store{} }\n\n\
     func (s *Store) LoadAll() []string { return nil }\n",
);

const ORDERS: (&str, &str) = (
    "orders/orders.go",
    r#"package orders

import (
	"example.com/money"
	"example.com/shop/store"
	"github.com/gin-gonic/gin"
)

func Register(router *gin.RouterGroup) {
	router.GET("/list", List)
}

func List(c *gin.Context) {
	s := store.Open("orders.db")
	s.LoadAll()
	money.Round(1)
}
"#,
);

const MAIN: (&str, &str) = (
    "main.go",
    r#"package main

import (
	"example.com/shop/orders"
	"github.com/gin-gonic/gin"
)

func main() {
	r := gin.New()
	api := r.Group("/api")
	orders.Register(api.Group("/orders"))
	r.Run(":8080")
}
"#,
);

fn read(files: &[(&str, &str)]) -> (ResolveInput, Resolved) {
    let mut input = ResolveInput::default();
    for (path, src) in files {
        let parsed = argus_index::parse_file(path, "shop", src.as_bytes(), "h");
        let parsed = parsed.unwrap().unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
    }
    let resolved = argus_resolve::resolve(&input);
    (input, resolved)
}

/// A symbol as `file name`.
fn symbol(input: &ResolveInput, id: &str) -> String {
    let s = input.symbols.iter().find(|s| s.id == id).expect("a symbol");
    format!("{} {}", s.file_path, s.name)
}

/// What `caller` in `file` calls, as `method file name`, sorted.
fn calls(input: &ResolveInput, res: &Resolved, file: &str, caller: &str) -> Vec<String> {
    let is_it = |s: &&SymbolRec| s.file_path == file && s.name == caller && s.kind != kind::MODULE;
    let from = input.symbols.iter().find(is_it).expect("the caller");
    let edges = res
        .edges
        .iter()
        .filter(|e| e.edge_type == EdgeType::Calls && e.from == from.id);
    let mut found: Vec<String> = edges
        .map(|e| format!("{} {}", e.method, symbol(input, &e.to)))
        .collect();
    found.sort();
    found
}

/// `METHOD route < file handler`, with `?` in front of what is a guess.
fn routes(input: &ResolveInput, res: &Resolved) -> Vec<String> {
    let exposed = res.edges.iter().filter(|e| e.edge_type == EdgeType::ExposesApi);
    let mut found: Vec<String> = exposed
        .map(|e| {
            let is_it = |n: &&argus_core::NodeRec| n.label == NodeLabel::ApiEndpoint && n.id == e.to;
            let endpoint = res.nodes.iter().find(is_it).expect("an endpoint");
            let sure = if e.method == "static" { "" } else { "?" };
            format!("{sure}{} < {}", endpoint.name, symbol(input, &e.from))
        })
        .collect();
    found.sort();
    found
}

#[test]
fn go_mod_decides_the_folder_of_each_import() {
    let (input, res) = read(&[GO_MOD, STORE, MONEY, OTHER_MONEY, OLD_STORE, ORDERS, MAIN]);
    assert_eq!(
        calls(&input, &res, "orders/orders.go", "List"),
        [
            "static store/store.go LoadAll",
            "static store/store.go Open",
            "static third/money/money.go Round",
        ]
    );
    assert_eq!(
        calls(&input, &res, "main.go", "main"),
        ["static orders/orders.go Register"]
    );
    // The group is made in `main` and handed to the other package. A route on a
    // router that a function is handed stays a guess, also within one file.
    assert_eq!(routes(&input, &res), ["?GET /api/orders/list < orders/orders.go List"]);
}
