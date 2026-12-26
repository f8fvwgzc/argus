//! Frames of every language against the symbols that the indexer really makes.

use argus_core::SymbolRec;
use argus_profile::{map, read, text_hash, Change, How, Mapped, Place, Profile};
use std::collections::BTreeMap;
use std::path::Path;

/// A repository in a folder of its own.
struct Repository {
    dir: tempfile::TempDir,
    symbols: Vec<SymbolRec>,
}

impl Repository {
    fn new(files: &[(&str, &str)]) -> Repository {
        let mut repository = Repository {
            dir: tempfile::tempdir().unwrap(),
            symbols: Vec::new(),
        };
        for (path, text) in files {
            repository.write(path, text);
        }
        repository
    }

    /// Writes a file and reads its symbols anew.
    fn write(&mut self, path: &str, text: &str) {
        let full = self.root().join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, text).unwrap();
        self.symbols.retain(|s| s.file_path != path);
        if let Ok(Some(parsed)) = argus_index::parse_file(path, "shop", text.as_bytes(), "h") {
            self.symbols.extend(parsed.symbols);
        }
    }

    fn root(&self) -> &Path {
        self.dir.path()
    }

    /// Folded stacks in which `@/` stands for the folder of the repository.
    fn profile(&self, text: &str) -> Profile {
        read(text.replace("@/", &format!("{}/", self.root().display())).as_bytes()).unwrap()
    }

    fn map(&self, text: &str) -> Mapped {
        map(&self.profile(text), &self.symbols, self.root())
    }

    /// What one frame is tied to: `path:first line name how`.
    fn one(&self, frame: &str) -> String {
        found(&self.map(&format!("{frame} 1")), 1)
    }
}

fn found(mapped: &Mapped, frame: usize) -> String {
    let f = &mapped.frames[frame];
    match f.symbol.map(|s| &mapped.symbols[s as usize]) {
        Some(s) => format!("{}:{} {} {:?}", s.path, s.start_line, s.name, f.how.unwrap()),
        None => format!("{:?} {}", f.place, f.shown),
    }
}

const CART_PY: &str = "\
import json


class Cart:
    limit = 3

    def __init__(self, rows):
        self.rows = rows

    @property
    def size(self):
        return len(self.rows)

    @size.setter
    def size(self, value):
        self.rows = self.rows[:value]

    def total(self):
        def price(row):
            return row[\"price\"]

        return sum(price(r) for r in self.rows)


def total(carts):
    return sum(map(lambda c: c.total(), carts))


print(total([]))
";

#[test]
fn python_frames() {
    let r = Repository::new(&[("shop/cart.py", CART_PY), ("shop/__init__.py", "")]);
    for (frame, expected) in [
        ("Cart.total (@/shop/cart.py:22)", "shop/cart.py:18 Cart.total Line"),
        ("total (@/shop/cart.py:22)", "shop/cart.py:18 Cart.total Line"),
        ("total (@/shop/cart.py:26)", "shop/cart.py:25 total Line"),
        (
            "Cart.total.<locals>.price (@/shop/cart.py:20)",
            "shop/cart.py:19 price Line",
        ),
        (
            "Cart.total.<locals>.<genexpr> (@/shop/cart.py:22)",
            "shop/cart.py:18 Cart.total Around",
        ),
        ("<lambda> (@/shop/cart.py:26)", "shop/cart.py:25 total Around"),
        ("__init__ (@/shop/cart.py:8)", "shop/cart.py:7 Cart.__init__ Line"),
        (
            "<module> (@/shop/cart.py:29)",
            "shop/cart.py:1 top level of cart.py Line",
        ),
        // While a class is read its body runs under its name.
        ("Cart (@/shop/cart.py:5)", "shop/cart.py:4 Cart Line"),
        // The graph has one symbol for the getter and the setter: line 16 is the setter.
        ("size (@/shop/cart.py:12)", "shop/cart.py:10 Cart.size Line"),
        ("size (@/shop/cart.py:16)", "Own size"),
        // A name that does not belong to the line and is not in the file.
        ("refund (@/shop/cart.py:22)", "Own refund"),
        (
            "refund.<locals>.<listcomp> (@/shop/cart.py:22)",
            "Own refund.<locals>.<listcomp>",
        ),
        // Two functions of that name, and the line is in neither.
        ("total (@/shop/cart.py:2)", "Own total"),
        // The only one of that name, at another line: the file was changed.
        ("price (@/shop/cart.py:3)", "shop/cart.py:19 price Moved"),
        // As py-spy shortens paths.
        ("total (shop/cart.py:26)", "shop/cart.py:25 total Line"),
        ("total (cart.py:26)", "shop/cart.py:25 total Line"),
        ("refund (shop/cart.py:26)", "Unknown refund"),
        (
            "JSONDecoder.decode (json/decoder.py:337)",
            "Library json.decoder.JSONDecoder.decode",
        ),
        ("run (/usr/lib/python3.12/subprocess.py:505)", "Library subprocess.run"),
        (
            "get (@/.venv/lib/python3.12/site-packages/requests/api.py:73)",
            "Library requests.api.get",
        ),
        ("total (@/shop/other.py:3)", "Own total"),
        ("total (<string>:3)", "Library total"),
        ("total", "Unknown total"),
    ] {
        assert_eq!(r.one(frame), expected, "{frame}");
    }
}

const SHOP_RS: &str = "\
pub mod tax;

use std::fmt;

#[derive(Clone, Debug)]
pub struct Cart {
    rows: Vec<u64>,
}

impl Cart {
    pub fn total(&self) -> u64 {
        fn price(row: u64) -> u64 {
            row
        }
        self.rows.iter().map(|r| price(*r)).sum()
    }
}

impl From<Vec<u64>> for Cart {
    fn from(rows: Vec<u64>) -> Self {
        Cart { rows }
    }
}

impl From<u64> for Cart {
    fn from(row: u64) -> Self {
        Cart { rows: vec![row] }
    }
}

impl fmt::Display for Cart {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, \"{}\", self.total())
    }
}

pub fn total(carts: &[Cart]) -> u64 {
    carts.iter().map(Cart::total).sum()
}

#[cfg(unix)]
pub fn pause() {}

#[cfg(windows)]
pub fn pause() {}

pub async fn load() -> Cart {
    Cart { rows: vec![] }
}

mod inner {
    pub fn total() {}
}
";

const TAX_RS: &str = "\
use crate::Cart;

pub trait Taxed {
    fn rate(&self) -> f64;
    fn tax(&self) -> f64 {
        self.rate() * 2.0
    }
}

impl Taxed for Cart {
    fn rate(&self) -> f64 {
        0.2
    }
}

impl Cart {
    pub fn with_tax(&self) -> f64 {
        self.tax()
    }
}

pub trait Scalar {
    fn zero() -> Self;
    fn unit() -> Self;
}

impl Scalar for f64 {
    fn zero() -> Self {
        0.0
    }
    fn unit() -> Self {
        1.0
    }
}

impl Scalar for f32 {
    fn zero() -> Self {
        0.0
    }
}

pub struct Rate(f64);

impl std::fmt::Debug for Rate {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(\"rate\")
    }
}

type Fixed = Rate;

impl std::fmt::Display for Fixed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(\"fixed\")
    }
}

impl Taxed for &Cart {
    fn rate(&self) -> f64 {
        0.1
    }
}

pub trait Coded {
    fn code(&self) -> u8 {
        1
    }
    fn label(&self) -> u8 {
        2
    }
}

macro_rules! coded {
    ($($t:ty)*) => {$(
        impl Coded for $t {
            fn code(&self) -> u8 { 3 }
        }
    )*};
}

coded! { u8 u16 }

impl<T: Scalar> Coded for Vec<T> {}

pub struct Cache;

impl Cache {
    pub fn clear(&self) {}
}

pub mod deep {
    pub struct Cache;

    impl Cache {
        pub fn clear(&self) {}
    }
}
";

fn rust_repository() -> Repository {
    Repository::new(&[
        (
            "core/Cargo.toml",
            "[package]\nname = \"shop-core\"\nversion = \"0.1.0\"\n",
        ),
        ("core/src/lib.rs", SHOP_RS),
        ("core/src/tax.rs", TAX_RS),
        (
            "core/src/main.rs",
            "fn main() {\n    println!(\"{}\", run());\n}\n\nfn run() -> u64 {\n    1\n}\n",
        ),
    ])
}

#[test]
fn rust_frames_by_name() {
    let r = rust_repository();
    for (frame, expected) in [
        ("shop_core::total", "core/src/lib.rs:37 total Name"),
        (
            "shop_core::total::<u8>::h0123456789abcdef",
            "core/src/lib.rs:37 total Name",
        ),
        ("<shop_core::Cart>::total", "core/src/lib.rs:11 Cart.total Name"),
        ("shop_core::Cart::total", "core/src/lib.rs:11 Cart.total Name"),
        (
            "<shop_core::Cart>::total::{closure#0}",
            "core/src/lib.rs:11 Cart.total Around",
        ),
        ("<shop_core::Cart>::total::price", "core/src/lib.rs:12 price Name"),
        ("shop_core::inner::total", "core/src/lib.rs:52 total Name"),
        ("shop_core::load::{closure#0}", "core/src/lib.rs:47 load Around"),
        (
            "<shop_core::load::{closure#0} as core::ops::function::FnOnce<()>>::call_once",
            "core/src/lib.rs:47 load Around",
        ),
        (
            "<shop_core::Cart as core::fmt::Display>::fmt",
            "core/src/lib.rs:32 Cart.fmt Name",
        ),
        (
            "<shop_core::Cart as core::clone::Clone>::clone",
            "core/src/lib.rs:6 Cart (derived code) Derived",
        ),
        // Hash is not derived, and there is no code for it here.
        ("<shop_core::Cart as core::hash::Hash>::hash", "Library Cart::hash"),
        // Two blocks with one name each; the graph keeps the first.
        (
            "<shop_core::Cart as core::convert::From<u64>>::from",
            "Own <shop_core::Cart as core::convert::From<u64>>::from",
        ),
        ("shop_core::pause", "Own shop_core::pause"),
        // The block is in another file than the type.
        ("<shop_core::Cart>::with_tax", "core/src/tax.rs:17 Cart.with_tax Name"),
        (
            "<shop_core::Cart as shop_core::tax::Taxed>::rate",
            "core/src/tax.rs:11 Cart.rate Name",
        ),
        (
            "<shop_core::Cart as shop_core::tax::Taxed>::tax",
            "core/src/tax.rs:5 Taxed.tax Name",
        ),
        // The header of the block tells the two `zero` apart, where the graph has both.
        ("<f64 as shop_core::tax::Scalar>::unit", "core/src/tax.rs:31 unit Name"),
        ("<f64 as shop_core::tax::Scalar>::zero", "core/src/tax.rs:28 zero Name"),
        (
            "<u8 as shop_core::tax::Scalar>::zero",
            "Own <u8 as shop_core::tax::Scalar>::zero",
        ),
        // `Debug` and `Display`, the second through another name of the type.
        (
            "<shop_core::tax::Rate as core::fmt::Debug>::fmt",
            "core/src/tax.rs:45 Rate.fmt Name",
        ),
        (
            "<shop_core::tax::Rate as core::fmt::Display>::fmt",
            "Own <shop_core::tax::Rate as core::fmt::Display>::fmt",
        ),
        (
            "<&shop_core::Cart as shop_core::tax::Taxed>::tax",
            "core/src/tax.rs:5 Taxed.tax Name",
        ),
        // A macro writes blocks with `code`, so the one of the trait may not be meant.
        (
            "<u16 as shop_core::tax::Coded>::code",
            "Own <u16 as shop_core::tax::Coded>::code",
        ),
        (
            "<u16 as shop_core::tax::Coded>::label",
            "core/src/tax.rs:68 Coded.label Name",
        ),
        // Two types with one name in one file.
        ("<shop_core::tax::Cache>::clear", "core/src/tax.rs:88 Cache.clear Name"),
        (
            "<shop_core::tax::deep::Cache>::clear",
            "core/src/tax.rs:95 Cache.clear Name",
        ),
        ("shop_core::main", "core/src/main.rs:1 main Name"),
        ("shop_core::gone", "Own shop_core::gone"),
        (
            "shop_core::tax::{impl#1}::with_tax",
            "core/src/tax.rs:17 Cart.with_tax Name",
        ),
        ("shop_core::tax::{impl#1}::gone", "Own shop_core::tax::{impl#1}::gone"),
        // The library's code for a type of this repository stays the library's.
        (
            "core::ptr::drop_in_place::<shop_core::Cart>",
            "Library ptr::drop_in_place",
        ),
        (
            "<alloc::vec::Vec<shop_core::Cart> as core::ops::drop::Drop>::drop",
            "Library Vec::drop",
        ),
        ("<&shop_core::Cart as core::fmt::Display>::fmt", "Library Cart::fmt"),
        (
            "<fn() as core::ops::function::FnOnce<()>>::call_once",
            "Library call_once",
        ),
        ("serde_json::to_string", "Unknown serde_json::to_string"),
    ] {
        assert_eq!(r.one(frame), expected, "{frame}");
    }
}

#[test]
fn rust_frames_with_lines() {
    let r = rust_repository();
    for (frame, expected) in [
        (
            "shop_core::total (@/core/src/lib.rs:38)",
            "core/src/lib.rs:37 total Line",
        ),
        // The line tells the two blocks apart, and the second has no symbol.
        (
            "<shop_core::Cart as core::convert::From<alloc::vec::Vec<u64>>>::from (@/core/src/lib.rs:21)",
            "core/src/lib.rs:20 Cart.from Line",
        ),
        (
            "<shop_core::Cart as core::convert::From<u64>>::from (@/core/src/lib.rs:27)",
            "Own <shop_core::Cart as core::convert::From<u64>>::from",
        ),
        ("shop_core::pause (@/core/src/lib.rs:45)", "Own shop_core::pause"),
        // The line of inlined code of the standard library, and the same crate from the registry.
        (
            "shop_core::total (/rustc/0a1b/library/core/src/num/mod.rs:9)",
            "core/src/lib.rs:37 total Name",
        ),
        (
            "shop_core::total (/home/a/.cargo/registry/src/index-1/shop-core-0.1.0/src/lib.rs:38)",
            "Library shop_core::total",
        ),
        (
            "core::ptr::drop_in_place::<shop_core::Cart> (/rustc/0a1b/library/core/src/ptr/mod.rs:805)",
            "Library ptr::drop_in_place",
        ),
    ] {
        assert_eq!(r.one(frame), expected, "{frame}");
    }
}

#[test]
fn a_crate_is_known_by_its_manifest_only() {
    let mut r = rust_repository();
    std::fs::remove_file(r.root().join("core/Cargo.toml")).unwrap();
    assert_eq!(r.one("shop_core::total"), "Unknown shop_core::total");
    r.write("core/Cargo.toml", "this is not toml [");
    assert_eq!(r.one("shop_core::total"), "Unknown shop_core::total");
}

const CART_GO: &str = "\
package cart

import \"strings\"

type Cart struct{ rows []string }

type List struct{ rows []string }

func (c *Cart) Find(key string) int {
	for i, r := range c.rows {
		if strings.Compare(r, key) == 0 {
			return i
		}
	}
	return -1
}

func (l List) Find(key string) int {
	return 0
}

func Map[T, U any](in []T, f func(T) U) []U {
	var out []U
	for _, v := range in {
		out = append(out, f(v))
	}
	return out
}

func All(c *Cart) []int {
	return Map(c.rows, func(s string) int { return c.Find(s) })
}

func init() {
}

func init() {
}

var lower = func(s string) string {
	return strings.ToLower(s)
}

func (l List) Map() {}
";

#[test]
fn go_frames() {
    let r = Repository::new(&[
        ("server/go.mod", "module example.com/shop\n"),
        ("server/cart/cart.go", CART_GO),
    ]);
    for (frame, expected) in [
        (
            "example.com/shop/cart.(*Cart).Find (@/server/cart/cart.go:11)",
            "server/cart/cart.go:9 Cart.Find Line",
        ),
        (
            "example.com/shop/cart.List.Find (@/server/cart/cart.go:19)",
            "server/cart/cart.go:18 List.Find Line",
        ),
        // The receiver does not agree with the line.
        (
            "example.com/shop/cart.List.Find (@/server/cart/cart.go:11)",
            "server/cart/cart.go:18 List.Find Moved",
        ),
        (
            "example.com/shop/cart.Map[go.shape.string,go.shape.int] (@/server/cart/cart.go:25)",
            "server/cart/cart.go:22 Map Line",
        ),
        (
            "example.com/shop/cart.All.func1 (@/server/cart/cart.go:31)",
            "server/cart/cart.go:30 All Around",
        ),
        // The closure of `All` after `All` was inlined into `main`.
        (
            "main.main.All.func1 (@/server/cart/cart.go:31)",
            "server/cart/cart.go:30 All Around",
        ),
        (
            "example.com/shop/cart.init.1 (@/server/cart/cart.go:38)",
            "server/cart/cart.go:1 top level of cart.go Around",
        ),
        (
            "example.com/shop/cart.init.func1 (@/server/cart/cart.go:41)",
            "server/cart/cart.go:1 top level of cart.go Around",
        ),
        (
            "example.com/shop/cart.glob..func1 (@/server/cart/cart.go:41)",
            "server/cart/cart.go:1 top level of cart.go Around",
        ),
        // Without paths, as `go build -trimpath` writes it, and without any file.
        (
            "example.com/shop/cart.(*Cart).Find (example.com/shop/cart/cart.go:11)",
            "server/cart/cart.go:9 Cart.Find Line",
        ),
        (
            "example.com/shop/cart.(*Cart).Find",
            "server/cart/cart.go:9 Cart.Find Name",
        ),
        (
            "example.com/shop/cart.(*Cart).Find-fm (<autogenerated>:1)",
            "server/cart/cart.go:9 Cart.Find Name",
        ),
        ("example.com/shop/cart.init", "Own example.com/shop/cart.init"),
        // A function, and not the method of the same name.
        ("example.com/shop/cart.Map", "server/cart/cart.go:22 Map Name"),
        ("example.com/shop/cart.Find", "Own example.com/shop/cart.Find"),
        (
            "example.com/shop/cart.(*Cart).Gone",
            "Own example.com/shop/cart.(*Cart).Gone",
        ),
        (
            "strings.Compare (/usr/local/go/src/strings/compare.go:14)",
            "Library strings.Compare",
        ),
        (
            "github.com/acme/web.(*Server).Serve (github.com/acme/web@v1.2.0/server.go:9)",
            "Library web.Server.Serve",
        ),
    ] {
        assert_eq!(r.one(frame), expected, "{frame}");
    }
}

const CART_JS: &str = "\
\"use strict\";
class Cart {
  constructor(rows) {
    this.rows = rows;
  }
  get size() { return this.rows.length; }
  set size(n) { this.rows.length = n; }
  total() {
    return this.rows.map((r) => r.price).reduce((a, b) => a + b, 0);
  }
}
class Empty {
  rows = [];
}
const tax = (n) => [n].map((x) => x * 2)[0]; [1].forEach((x) => tax(x));
function scorer(weight) {
  return function score(row) {
    return row * weight;
  };
}
const routes = {
  list: async (req) => {
    return new Cart(req.rows).total();
  },
};
[1, 2].forEach((x) => {
  scorer(x)(2);
});
const mixed = (base) => class Priced extends base {
  constructor() { super(); }
};
const waiting = () => {
  return [1].map(retry => retry + 1);
};
module.exports = { Cart, Empty, scorer, routes };
";

/// A `.cpuprofile` in which each function (name, url, line from 1, column) calls the next.
fn cpuprofile(frames: &[(&str, &str, i64, i64)], ticks: &str) -> Vec<u8> {
    let mut nodes = vec![r#"{"id":1,"callFrame":{"functionName":"(root)","scriptId":"0","url":"","lineNumber":-1,"columnNumber":-1},"children":[2]}"#.to_string()];
    for (i, (name, url, line, column)) in frames.iter().enumerate() {
        let next = if i + 1 < frames.len() {
            format!(",\"children\":[{}]", i + 3)
        } else {
            ticks.to_string()
        };
        nodes.push(format!(
            r#"{{"id":{},"callFrame":{{"functionName":"{name}","scriptId":"7","url":"{url}","lineNumber":{},"columnNumber":{column}}},"hitCount":1{next}}}"#,
            i + 2,
            line - 1
        ));
    }
    format!(r#"{{"nodes":[{}]}}"#, nodes.join(",")).into_bytes()
}

#[test]
fn javascript_frames() {
    let r = Repository::new(&[("src/cart.js", CART_JS)]);
    let url = format!("file://{}/src/cart.js", r.root().display());
    let column = |line: usize, text: &str| CART_JS.lines().nth(line - 1).unwrap().find(text).unwrap() as i64;
    let one = |name: &str, url: &str, line: i64, column: i64| {
        let p = read(&cpuprofile(&[(name, url, line, column)], "")).unwrap();
        found(&map(&p, &r.symbols, r.root()), 1)
    };
    for (name, line, at, expected) in [
        ("", 1, 0, "src/cart.js:1 top level of cart.js Line"),
        ("Cart", 3, 13, "src/cart.js:3 Cart.constructor Line"),
        ("Empty", 12, 6, "src/cart.js:12 Empty Line"),
        ("get size", 6, column(6, "()"), "src/cart.js:6 Cart.size Line"),
        // The graph has one symbol for the pair, and it is the getter.
        ("set size", 7, column(7, "(n)"), "src/cart.js:2 Cart Around"),
        ("total", 8, 7, "src/cart.js:8 Cart.total Line"),
        ("", 9, column(9, "(r)"), "src/cart.js:8 Cart.total Around"),
        ("tax", 15, column(15, "(n)"), "src/cart.js:15 tax Line"),
        // Two functions without a name on one line: only the column tells whose they are.
        ("", 15, column(15, "(x) => x * 2"), "src/cart.js:15 tax Around"),
        (
            "",
            15,
            column(15, "(x) => tax"),
            "src/cart.js:1 top level of cart.js Around",
        ),
        ("scorer", 16, 15, "src/cart.js:16 scorer Line"),
        ("", 26, column(26, "(x)"), "src/cart.js:1 top level of cart.js Around"),
        // A class without a symbol, and a name that V8 made up.
        ("Priced", 30, column(30, "()"), "src/cart.js:29 mixed Around"),
        ("Priced", 33, column(33, "retry =>"), "Own Priced"),
        (
            "waiting.again",
            33,
            column(33, "retry =>"),
            "src/cart.js:32 waiting Around",
        ),
        ("waiting.again", 33, 3, "Own waiting.again"),
        ("gone", 18, 4, "Own gone"),
    ] {
        assert_eq!(one(name, &url, line, at), expected, "{name} {line}:{at}");
    }
    assert_eq!(one("readFileSync", "node:fs", 441, 0), "Library node:fs.readFileSync");
    assert_eq!(one("(garbage collector)", "", 0, -1), "Library (garbage collector)");
    let express = format!("file://{}/node_modules/express/lib/router.js", r.root().display());
    assert_eq!(one("handle", &express, 9, 1), "Library express.handle");
    // From a server: the lines may be others, so only a name that is there once counts.
    let served = "http://localhost:5173/src/cart.js?t=17";
    assert_eq!(one("scorer", served, 900, 1), "src/cart.js:16 scorer Name");
    assert_eq!(one("", served, 9, 25), "Own (anonymous)");
    assert_eq!(one("size", served, 6, 1), "Own size");
}

#[test]
fn a_function_without_a_name_belongs_to_the_constant_it_is_written_in() {
    let text = "\
import { withUser } from \"./user\";
export const list = withUser(async (req) => {
  return req.rows.map((r) => r.id);
});
export const routes = createRoutes({
  first: publicRoute.query(async (req) => {
    return req.rows[0];
  }),
}); setTimeout(() => list());
export const MOST = 50; export const pick = pipe((rows) => rows[0]);
[1].forEach((x) => list(x));
function total(rows) { return rows.length; }
";
    let r = Repository::new(&[("src/api.ts", text)]);
    let url = format!("file://{}/src/api.ts", r.root().display());
    let column = |line: usize, start: &str| text.lines().nth(line - 1).unwrap().find(start).unwrap() as i64;
    let one = |line: usize, start: &str| {
        let p = read(&cpuprofile(&[("", &url, line as i64, column(line, start))], "")).unwrap();
        found(&map(&p, &r.symbols, r.root()), 1)
    };
    assert_eq!(one(2, "async"), "src/api.ts:2 list Around");
    assert_eq!(one(3, "(r)"), "src/api.ts:2 list Around");
    assert_eq!(one(6, "async"), "src/api.ts:5 routes Around");
    assert_eq!(one(10, "(rows)"), "src/api.ts:10 pick Around");
    // Behind a constant, and outside of all of them.
    assert_eq!(one(9, "() =>"), "src/api.ts:1 top level of api.ts Around");
    assert_eq!(one(11, "(x)"), "src/api.ts:1 top level of api.ts Around");
    // What runs in a constant is named on the way, and what runs in the file itself is not.
    for (line, start, way) in [(2, "async", &["list", "total"][..]), (11, "(x)", &["total"])] {
        let total = ("total", url.as_str(), 12, column(12, "(rows)"));
        let calls = [("", url.as_str(), line as i64, column(line, start)), total, total];
        let p = read(&cpuprofile(&calls, "")).unwrap();
        assert_eq!(map(&p, &r.symbols, r.root()).way, way);
    }
}

#[test]
fn a_named_function_without_a_symbol_belongs_to_the_one_around_it() {
    let r = Repository::new(&[("src/cart.js", CART_JS)]);
    let has = |name: &str| r.symbols.iter().any(|s| s.name == name);
    let url = format!("file://{}/src/cart.js", r.root().display());
    let one = |name: &str, line: i64, at: i64| {
        let p = read(&cpuprofile(&[(name, &url, line, at)], "")).unwrap();
        found(&map(&p, &r.symbols, r.root()), 1)
    };
    let expected = if has("score") {
        "src/cart.js:17 score Line"
    } else {
        "src/cart.js:16 scorer Around"
    };
    assert_eq!(one("score", 17, 23), expected);
}

const CART_JAVA: &str = "\
package com.acme.shop;

public class Cart {
    private int rows;

    public Cart(int rows) {
        this.rows = rows;
    }

    public int total() {
        return price(rows) + price(rows, 2);
    }

    private int price(int row) {
        return row;
    }

    private int price(int row, int times) {
        return row * times;
    }
}
";

#[test]
fn names_of_the_virtual_machine() {
    let r = Repository::new(&[("app/src/main/java/com/acme/shop/Cart.java", CART_JAVA)]);
    let path = "app/src/main/java/com/acme/shop/Cart.java";
    for (frame, expected) in [
        ("com.acme.shop.Cart.total", format!("{path}:10 Cart.total Name")),
        ("com/acme/shop/Cart.total_[j]", format!("{path}:10 Cart.total Name")),
        (
            "com.acme.shop.Cart.lambda$total$0",
            format!("{path}:10 Cart.total Around"),
        ),
        // Two methods with one name.
        ("com.acme.shop.Cart.price", "Own com.acme.shop.Cart.price".into()),
        ("com.acme.shop.Cart.gone", "Own com.acme.shop.Cart.gone".into()),
        // Another package, and a name that says too little.
        ("org.other.shop.Cart.total", "Unknown org.other.shop.Cart.total".into()),
        ("Cart.total", "Unknown Cart.total".into()),
        ("java.util.HashMap.get", "Unknown java.util.HashMap.get".into()),
    ] {
        assert_eq!(r.one(frame), expected, "{frame}");
    }
}

#[test]
fn a_profile_from_another_machine_finds_the_files_under_their_folder() {
    let mut r = Repository::new(&[
        ("shop/cart.py", CART_PY),
        ("shop/api/tax.py", "def tax(n):\n    return n\n"),
    ]);
    let text = "<module> (/app/shop/api/tax.py:1);total (/app/shop/cart.py:26);tax (/app/shop/api/tax.py:2);run (/usr/lib/python3.12/subprocess.py:5) 4";
    let mapped = r.map(text);
    assert_eq!(mapped.recorded_root.as_deref(), Some("/app"));
    assert_eq!(found(&mapped, 2), "shop/cart.py:25 total Line");
    assert_eq!(found(&mapped, 4), "Library subprocess.run");
    // One file at the top says nothing: many projects have a `main.py`.
    r.write("main.py", "def total():\n    return 1\n");
    let mapped = r.map("total (/elsewhere/main.py:2) 4");
    assert_eq!(
        (mapped.recorded_root.as_deref(), found(&mapped, 1).as_str()),
        (None, "Library main.total")
    );
    // Two folders that fit equally well.
    let mapped = r.map("total (/a/shop/api/tax.py:2);total (/b/shop/api/tax.py:2) 4");
    assert_eq!(mapped.recorded_root, None);
}

#[test]
fn shares_of_functions_and_their_library_calls() {
    let r = Repository::new(&[("shop/cart.py", CART_PY)]);
    let mapped = r.map(
        "<module> (@/shop/cart.py:29);total (@/shop/cart.py:26);<lambda> (@/shop/cart.py:26);Cart.total (@/shop/cart.py:22) 40
<module> (@/shop/cart.py:29);total (@/shop/cart.py:26);<lambda> (@/shop/cart.py:26);Cart.total (@/shop/cart.py:22);Cart.total.<locals>.price (@/shop/cart.py:20) 10
<module> (@/shop/cart.py:29);total (@/shop/cart.py:26);run (/usr/lib/python3.12/subprocess.py:5);read (/usr/lib/python3.12/codecs.py:5) 30
<module> (@/shop/cart.py:29);total (@/shop/cart.py:26);gone (@/shop/cart.py:26) 15
<module> (/usr/lib/python3.12/runpy.py:3) 5
",
    );
    let rows: Vec<(&str, f64, f64, f64)> = mapped
        .symbols
        .iter()
        .map(|s| (s.name.as_str(), s.own, s.here, s.total))
        .collect();
    assert_eq!(
        rows,
        [
            ("Cart.total", 40.0, 40.0, 50.0),
            ("total", 0.0, 30.0, 95.0),
            ("price", 10.0, 10.0, 10.0),
            ("top level of cart.py", 0.0, 0.0, 95.0)
        ]
    );
    assert_eq!((mapped.total, mapped.own, mapped.mapped), (100.0, 95.0, 80.0));
    assert_eq!((mapped.own_lines, mapped.mapped_lines), (65.0, 50.0));
    assert!((mapped.mapped_share().unwrap() - 80.0 / 95.0).abs() < 1e-9);
    let total = &mapped.symbols[1];
    assert_eq!(
        total
            .library
            .iter()
            .map(|l| (l.name.as_str(), l.weight))
            .collect::<Vec<_>>(),
        [("subprocess.run", 30.0)]
    );
    assert_eq!(
        total.lines.iter().map(|l| (l.line, l.weight)).collect::<Vec<_>>(),
        [(26, 30.0)]
    );
    let first = &mapped.symbols[0];
    assert_eq!(
        first
            .callers
            .iter()
            .map(|l| (l.name.as_str(), l.weight))
            .collect::<Vec<_>>(),
        [("total", 40.0)]
    );
    assert_eq!(first.lines[0].text, "return sum(price(r) for r in self.rows)");
    assert_eq!(mapped.way, ["total", "Cart.total"]);
    assert_eq!(mapped.source.len(), 5);
}

#[test]
fn recursion_counts_each_sample_once() {
    let r = Repository::new(&[(
        "a.py",
        "def walk(n):\n    return walk(n - 1)\n\n\ndef other():\n    return walk(2)\n",
    )]);
    let mapped = r.map("walk (@/a.py:2);walk (@/a.py:2);other (@/a.py:6);walk (@/a.py:2) 6\nwalk (@/a.py:2) 1\n");
    let rows: Vec<(&str, f64, f64)> = mapped
        .symbols
        .iter()
        .map(|s| (s.name.as_str(), s.here, s.total))
        .collect();
    assert_eq!(rows, [("walk", 7.0, 7.0), ("other", 0.0, 6.0)]);
}

#[test]
fn a_change_of_the_text_is_seen_and_a_shift_is_not_a_change() {
    let mut r = Repository::new(&[("shop/cart.py", CART_PY)]);
    let before: BTreeMap<String, String> = r
        .symbols
        .iter()
        .filter_map(|s| Some((s.id.clone(), text_hash(r.root(), s)?)))
        .collect();
    let mut mapped = r.map("Cart.total (@/shop/cart.py:22) 3\ntotal (@/shop/cart.py:26) 2\n");
    assert!(mapped.symbols.iter().all(|s| s.change == Change::Unknown));
    mapped.recorded_texts(&before);
    assert!(mapped.symbols.iter().all(|s| s.change == Change::Same));

    let edited = CART_PY
        .replace("import json\n", "import json\nimport os\n")
        .replace("lambda c:", "lambda cart:");
    r.write("shop/cart.py", &edited);
    let root = r.root().to_path_buf();
    mapped.compare(&r.symbols, |s| text_hash(&root, s));
    let state = |m: &Mapped| {
        m.symbols
            .iter()
            .map(|s| (s.name.clone(), s.change, s.start_line, s.lines[0].line))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        state(&mapped),
        [
            ("Cart.total".into(), Change::Same, 19, 23),
            ("total".into(), Change::Changed, 26, 27)
        ]
    );

    r.write("shop/cart.py", "x = 1\n");
    mapped.compare(&r.symbols, |s| text_hash(&root, s));
    assert!(mapped.symbols.iter().all(|s| s.change == Change::Gone));
}

#[test]
fn a_file_written_after_the_recording_may_have_changed() {
    let r = Repository::new(&[("shop/cart.py", CART_PY)]);
    let mut profile = r.profile("total (@/shop/cart.py:26) 2\nprice (@/shop/cart.py:3) 1\n");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    profile.recorded_at = Some(now - 3_600_000);
    let mapped = map(&profile, &r.symbols, r.root());
    assert!(mapped.symbols.iter().all(|s| s.change == Change::Maybe));
    assert_eq!(found(&mapped, 2), "shop/cart.py:19 price Moved");
    profile.recorded_at = Some(now + 3_600_000);
    let mapped = map(&profile, &r.symbols, r.root());
    assert_eq!(mapped.symbols[0].change, Change::Same);
    // The file is the one that was recorded, so a line that does not fit is no move.
    assert_eq!(found(&mapped, 2), "Own price");
}

#[test]
fn nothing_private_is_left_for_a_store() {
    let r = Repository::new(&[("shop/cart.py", CART_PY)]);
    let profile = r.profile("total (@/shop/cart.py:26);run (/home/someone/.pyenv/lib/python3.12/subprocess.py:5) 2\nprocess 7:\"pay --key abc\" 1\n");
    let mapped = map(&profile, &r.symbols, r.root());
    let clean = mapped.without_paths(&profile);
    for text in [
        serde_json::to_string(&clean).unwrap(),
        serde_json::to_string(&mapped).unwrap(),
    ] {
        assert!(!text.contains("someone") && !text.contains("abc"), "{text}");
        assert!(!text.contains(r.root().to_str().unwrap()), "{text}");
    }
    assert_eq!(clean.frames[1].file.as_deref(), Some("shop/cart.py"));
    assert_eq!(clean.frames[2].name, "subprocess.run");
    assert_eq!(
        serde_json::from_str::<Profile>(&serde_json::to_string(&clean).unwrap()).unwrap(),
        clean
    );
    assert_eq!(
        serde_json::from_str::<Mapped>(&serde_json::to_string(&mapped).unwrap()).unwrap(),
        mapped
    );
}

#[test]
fn the_cap_of_a_text_is_the_one_of_the_indexer() {
    assert_eq!(argus_index::BODY_CAP, 4000, "map.rs: BODY_CAP");
}

#[test]
fn empty_graphs_and_folders_do_no_harm() {
    let p = read(b"main (/srv/a.py:3);f;shop::g 2\n").unwrap();
    let mapped = map(&p, &[], Path::new("/nowhere/at/all"));
    assert_eq!(
        (mapped.own, mapped.symbols.len(), mapped.mapped_share()),
        (0.0, 0, None)
    );
    let odd = SymbolRec {
        kind: "function".into(),
        file_path: "a.py".into(),
        start_line: 9,
        end_line: -4,
        ..SymbolRec::default()
    };
    let p = read(b" (/nowhere/a.py:9) 2\nf (/nowhere/a.py:4294967295) 1\n").unwrap();
    map(&p, &[odd], Path::new("/nowhere"));
}

/// Place and How are part of the result a store keeps; their names must stay.
#[test]
fn stored_words() {
    assert_eq!(
        serde_json::to_string(&(Place::Own, How::Around, Change::Gone)).unwrap(),
        r#"["own","around","gone"]"#
    );
}
