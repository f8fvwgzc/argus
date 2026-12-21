//! Go: parameters, receivers, fields, results, packages and interfaces.

use super::{calls, facts};
use argus_core::fact;

const STORE: (&str, &str) = (
    "shop/store/store.go",
    r#"package store

type Files struct{}

func (f *Files) LoadAll() {}

type Base struct{}

func (b *Base) KeepAll() {}

type Store struct {
	Base
	Files *Files
}

func (s *Store) LoadAll() {}
func (s *Store) Rows() *Files { return s.Files }
func (s *Store) Find() (*Files, error) { return nil, nil }

func Open(path string) (*Store, error) { return nil, nil }
"#,
);

const CACHE: (&str, &str) = (
    "shop/cache/cache.go",
    "package cache\n\ntype Cache struct{}\n\nfunc (c *Cache) LoadAll() {}\nfunc (c *Cache) KeepAll() {}\n",
);

/// A `Store` too, in another package.
const OLD: (&str, &str) = (
    "shop/old/store.go",
    "package old\n\ntype Store struct{}\n\nfunc (s *Store) LoadAll() {}\nfunc (s *Store) OldRows() {}\n",
);

/// A package called like one of the standard library.
const HTTP: (&str, &str) = (
    "http/client.go",
    "package http\n\ntype Client struct{}\n\nfunc (c *Client) OldRows() {}\nfunc Serve() {}\n",
);

const SOURCE: (&str, &str) = (
    "shop/store/source.go",
    "package store\n\ntype Source interface {\n\tReadRows() int\n}\n",
);

fn disk(path: &str, class: &str) -> (String, String) {
    (
        path.to_string(),
        format!("package store\n\ntype {class} struct{{}}\n\nfunc (d *{class}) ReadRows() int {{ return 1 }}\n"),
    )
}

fn go(body: &str) -> Vec<String> {
    with(&[], body)
}

/// What `body` calls in a method `Run` of a type that has a `Store`.
fn with(more: &[(String, String)], body: &str) -> Vec<String> {
    let text = format!(
        r#"package web

import (
	"example.com/shop/store"
	"github.com/lib/redis"
	"net/http"
)

type Page struct {{
	store  *store.Store
	client *http.Client
}}

func (p *Page) Run(s *store.Store, client *http.Client, source store.Source, any []interface{{}}) {{
{body}
}}
"#
    );
    let mut files = vec![STORE, CACHE, OLD, HTTP, SOURCE, ("shop/web/page.go", text.as_str())];
    files.extend(more.iter().map(|(path, text)| (path.as_str(), text.as_str())));
    calls(&files, "Page.Run")
}

#[test]
fn the_type_says_which_one_is_called() {
    assert_eq!(go("\ts.LoadAll()"), ["static Store.LoadAll"]);
    assert_eq!(go("\tp.store.LoadAll()"), ["static Store.LoadAll"]);
    // What is embedded is called as if it were its own.
    assert_eq!(go("\ts.KeepAll()"), ["static Base.KeepAll"]);
    assert_eq!(go("\ts.Files.LoadAll()"), ["static Files.LoadAll"]);
    assert_eq!(go("\tp.store.Files.LoadAll()"), ["static Files.LoadAll"]);
    assert_eq!(
        go("\ts.Rows().LoadAll()"),
        ["static Files.LoadAll", "static Store.Rows"]
    );
    assert_eq!(
        go("\tfound, err := s.Find()\n\tfound.LoadAll()"),
        ["static Files.LoadAll", "static Store.Find"]
    );
    assert_eq!(
        go("\topened, err := store.Open(\"x\")\n\topened.LoadAll()"),
        ["static Store.LoadAll", "static store.Open"]
    );
    assert_eq!(
        go("\tmade := &store.Store{}\n\tmade.LoadAll()"),
        ["static Store.LoadAll"]
    );
}

#[test]
fn a_variable_can_be_called_like_the_package_it_comes_from() {
    assert_eq!(
        go("\tstore, err := store.Open(\"x\")\n\tstore.LoadAll()"),
        ["static Store.LoadAll", "static store.Open"]
    );
    assert_eq!(
        go("\tstore := store.Store{}\n\tstore.LoadAll()"),
        ["static Store.LoadAll"]
    );
}

#[test]
fn an_interface_leads_to_the_one_type_that_has_it() {
    let one = disk("shop/store/disk.go", "Disk");
    let two = disk("shop/store/net.go", "Net");
    assert_eq!(
        with(std::slice::from_ref(&one), "\tsource.ReadRows()"),
        ["inferred Disk.ReadRows"]
    );
    assert_eq!(
        with(&[one, two], "\tsource.ReadRows()"),
        ["unresolved unresolved:ReadRows"]
    );
}

#[test]
fn a_type_that_embeds_an_interface_does_not_lead_around_in_a_circle() {
    let text = "package store\n\ntype Logged struct {\n\tSource\n}\n\nfunc Run(l *Logged, s Source) {\n\tl.ReadRows()\n\ts.ReadRows()\n}\n";
    let with = |more: &[(&str, &str)]| {
        let mut files = vec![SOURCE, ("shop/store/logged.go", text)];
        files.extend(more);
        calls(&files, "logged.Run")
    };
    assert_eq!(with(&[]), [""; 0]);
    let (path, disk) = disk("shop/store/disk.go", "Disk");
    assert_eq!(with(&[(&path, &disk)]), ["inferred Disk.ReadRows"]);
}

#[test]
fn what_has_another_type_is_not_called() {
    assert_eq!(go("\ts.OldRows()"), [""; 0]);
    // `net/http` is of the standard library, whatever folders there are.
    assert_eq!(go("\tclient.OldRows()"), [""; 0]);
    assert_eq!(go("\tp.client.OldRows()"), [""; 0]);
    assert_eq!(go("\thttp.Serve()"), [""; 0]);
    assert_eq!(go("\tredis.Serve()"), [""; 0]);
    // A shadowed name.
    assert_eq!(
        go("\tfor _, s := range any {\n\t\ts.OldRows()\n\t}"),
        ["unresolved unresolved:OldRows"]
    );
    assert_eq!(
        go("\tfor _, s := range any {\n\t\ts.LoadAll()\n\t}"),
        ["unresolved unresolved:LoadAll"]
    );
}

#[test]
fn a_variable_hides_the_package_of_its_name() {
    let store = ("shop/store/store.go", "package store\n\nfunc Open() int { return 1 }\n");
    let go = |body: &str| {
        let text = format!(
            "package web\n\nimport (\n\t\"example.com/shop/store\"\n\t\"fmt\"\n)\n\nfunc Run(all []any) {{\n{body}\n\tfmt.Println(store.Open)\n}}\n"
        );
        (
            calls(&[store, ("shop/web/run.go", &text)], "run.Run"),
            facts("shop/web/run.go", &text, fact::BOUND),
        )
    };
    let is = |call: &str, fact: &[&str]| (vec![call.to_string()], fact.iter().map(|f| f.to_string()).collect());
    assert_eq!(go("\tstore.Open()"), is("static store.Open", &[]));
    // Also where it is handed on without a call, in the line below.
    assert_eq!(
        go("\tstore := all[0]\n\tstore.Open()"),
        is("inferred store.Open", &["10 store value", "11 store value"])
    );
    assert_eq!(
        go("\tfor _, store := range all {\n\t\tstore.Open()\n\t}"),
        is("inferred store.Open", &["10 store value"])
    );
    // It is one in its block only.
    assert_eq!(
        go("\tif store := find(all); store != nil {\n\t}\n\tstore.Open()"),
        is("static store.Open", &[])
    );
}
