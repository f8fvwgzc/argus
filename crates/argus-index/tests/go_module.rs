//! A made-up Go module, from the source to the edges: `go.mod` gives the path of
//! the module and takes one path from a folder, and that decides which folder each
//! import is, for a call through a package, for a call on a value of a type of
//! another package, and for a group of routes that another package mounts. Every
//! name here is invented.

use argus_core::{kind, EdgeType, NodeLabel, ResolveInput, Resolved, SymbolRec};

const GO_MOD: (&str, &str) = (
    "go.mod",
    "module example.com/shop\n\ngo 1.22\n\nrequire (\n\tgithub.com/gin-gonic/gin v1.10.0\n\texample.com/money v0.0.0\n)\n\n\
     replace example.com/money => ./third/money\n",
);

/// The module that the `replace` line takes from a folder.
const MONEY_MOD: (&str, &str) = ("third/money/go.mod", "module example.com/money\n\ngo 1.22\n");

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
    let all = [GO_MOD, MONEY_MOD, STORE, MONEY, OTHER_MONEY, OLD_STORE, ORDERS, MAIN];
    let (input, res) = read(&all);
    assert_eq!(
        calls(&input, &res, "orders/orders.go", "List"),
        [
            "static store/store.go LoadAll",
            "static store/store.go Open",
            "static third/money/money.go Round",
        ]
    );
    // `go` builds nothing with a `replace` line for a path that the module does not
    // require, or with a folder that has no `go.mod`: the folder stays a guess.
    let untidy = (
        GO_MOD.0,
        "module example.com/shop\n\ngo 1.22\n\nreplace example.com/money => ./third/money\n",
    );
    for files in [
        vec![untidy, MONEY_MOD, STORE, MONEY, ORDERS],
        vec![GO_MOD, STORE, MONEY, ORDERS],
    ] {
        let (input, res) = read(&files);
        let found = calls(&input, &res, "orders/orders.go", "List");
        assert!(
            found.contains(&"inferred third/money/money.go Round".to_string()),
            "{found:?}"
        );
    }
    assert_eq!(
        calls(&input, &res, "main.go", "main"),
        ["static orders/orders.go Register"]
    );
    // The group is made in `main` and handed to the other package. A route on a
    // router that a function is handed stays a guess, also within one file.
    assert_eq!(routes(&input, &res), ["?GET /api/orders/list < orders/orders.go List"]);
}

#[test]
fn a_go_work_joins_the_modules_it_uses() {
    const WORK: (&str, &str) = ("go.work", "go 1.22\n\nuse (\n\t./app\n\t./lib\n)\n");
    const APP_MOD: (&str, &str) = (
        "app/go.mod",
        "module example.com/app\n\ngo 1.22\n\nrequire example.com/lib v0.0.0\n",
    );
    const LIB_MOD: (&str, &str) = ("lib/go.mod", "module example.com/lib\n\ngo 1.22\n");
    const LIB: (&str, &str) = (
        "lib/store/store.go",
        "package store\n\nfunc Open(path string) error { return nil }\n",
    );
    /// A folder of the app called like the package, which is not it.
    const OWN: (&str, &str) = (
        "app/store/store.go",
        "package store\n\nfunc Open(path string) error { return nil }\n",
    );
    const WEB: (&str, &str) = (
        "app/web/web.go",
        "package web\n\nimport \"example.com/lib/store\"\n\nfunc Serve() error { return store.Open(\"x\") }\n",
    );
    let (input, res) = read(&[WORK, APP_MOD, LIB_MOD, LIB, OWN, WEB]);
    assert_eq!(
        calls(&input, &res, "app/web/web.go", "Serve"),
        ["static lib/store/store.go Open"]
    );
    // Without the `go.work` the other module may also be taken from where it is
    // published, in another version.
    let (input, res) = read(&[APP_MOD, LIB_MOD, LIB, OWN, WEB]);
    assert_eq!(
        calls(&input, &res, "app/web/web.go", "Serve"),
        ["inferred lib/store/store.go Open"]
    );
}
