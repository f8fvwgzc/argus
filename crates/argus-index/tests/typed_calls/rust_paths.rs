//! Rust: names and paths that are followed through `use`, `pub use` and `mod`.

use super::{calls, links};
use argus_core::EdgeType;

const NONE: [&str; 0] = [];

/// Two modules that have an `open`, so that the name alone says nothing.
const STORE: (&str, &str) = (
    "src/store.rs",
    "pub fn open() {}\npub fn open_all() {}\npub fn load() {}\nfn hidden() {}\npub struct Store;\nimpl Store {\n    pub fn open() {}\n}\n",
);
const OLD: (&str, &str) = (
    "src/old.rs",
    "pub fn open() {}\npub fn open_all() {}\npub fn hidden() {}\npub fn join_all() {}\n",
);
const LIB: (&str, &str) = ("src/lib.rs", "pub mod app;\npub mod old;\npub mod store;\n");
const MANIFEST: (&str, &str) = ("Cargo.toml", "[package]\nname = \"shop\"\n");

/// What the function `run` of `src/app.rs` calls.
fn app(text: &str) -> Vec<String> {
    with(&[], text)
}

/// The same with more files, each of which stands for a usual one with its path.
fn with(more: &[(&str, &str)], text: &str) -> Vec<String> {
    let mut files = vec![MANIFEST, LIB, STORE, OLD, ("src/app.rs", text)];
    files.retain(|usual| more.iter().all(|file| file.0 != usual.0));
    files.extend(more);
    calls(&files, "app.run")
}

#[test]
fn a_name_is_the_one_of_the_module_that_a_use_names() {
    for (uses, call, want) in [
        ("use crate::store::open;", "open();", "static store.open"),
        ("use super::old::open;", "open();", "static old.open"),
        ("use crate::store::open as start;", "start();", "static store.open"),
        (
            "use crate::{old, store::{self, load}};",
            "old::open();",
            "static old.open",
        ),
        (
            "use crate::{old, store::{self, load}};",
            "store::open();",
            "static store.open",
        ),
        ("use crate::store as files;", "files::open();", "static store.open"),
        ("use crate::store;", "store::Store::open();", "static Store.open"),
        ("use crate::store::*;", "open();", "static store.open"),
        ("", "crate::old::open();", "static old.open"),
        ("", "super::store::open();", "static store.open"),
        // The one of the file comes before what a `*` brings in.
        ("use crate::store::*;\nfn open() {}", "open();", "static app.open"),
        ("use crate::store::*;\nfn open() {}", "self::open();", "static app.open"),
    ] {
        let text = format!("{uses}\npub fn run() {{\n    {call}\n}}\n");
        assert_eq!(app(&text), [want], "{uses} {call}");
    }
}

#[test]
fn a_name_of_a_library_is_none_of_the_repository() {
    for text in [
        "use futures::join_all;\npub fn run() {\n    join_all();\n}\n",
        "use futures::future;\npub fn run() {\n    future::join_all();\n}\n",
        "pub fn run() {\n    futures::join_all();\n}\n",
        "pub fn run() {\n    use futures::join_all;\n    join_all();\n}\n",
    ] {
        assert_eq!(app(text), NONE, "{text}");
    }
    // Without a `use` it can be made by a macro.
    let text = "pub fn run() {\n    join_all();\n}\n";
    assert_eq!(app(text), ["inferred old.join_all"]);
    // Nothing says what the name of a crate stands for where no `Cargo.toml` is.
    let files = [
        LIB,
        STORE,
        OLD,
        ("src/app.rs", "pub fn run() {\n    futures::join_all();\n}\n"),
    ];
    assert_eq!(calls(&files, "app.run"), ["inferred old.join_all"]);
}

#[test]
fn a_function_is_handed_on_in_more_than_one_step() {
    let api = [
        (
            "src/api.rs",
            "mod inner;\npub use inner::*;\npub use crate::old::open as reopen;\n",
        ),
        (
            "src/api/inner.rs",
            "pub use crate::store::open as start;\npub(super) use crate::old::hidden;\n",
        ),
        (
            "src/lib.rs",
            "pub mod api;\npub mod app;\npub mod old;\npub mod store;\npub use api::start;\n",
        ),
    ];
    let files = |text: &'static str| {
        let mut files = vec![MANIFEST, STORE, OLD, ("src/app.rs", text)];
        files.extend(api);
        calls(&files, "app.run")
    };
    let start = ["static store.open"];
    assert_eq!(
        files("use crate::api::start;\npub fn run() {\n    start();\n}\n"),
        start
    );
    assert_eq!(files("pub fn run() {\n    crate::start();\n}\n"), start);
    assert_eq!(
        files("pub fn run() {\n    crate::api::reopen();\n}\n"),
        ["static old.open"]
    );
}

#[test]
fn the_tests_of_a_module_see_all_that_it_has() {
    let text = "use crate::store::open;\nfn load() {}\nmod tests {\n    use super::*;\n    fn checks() {\n        open();\n        load();\n    }\n}\n";
    let files = [MANIFEST, LIB, STORE, OLD, ("src/app.rs", text)];
    assert_eq!(calls(&files, "tests.checks"), ["static app.load", "static store.open"]);
    // Others do not get what is not `pub`, neither a function nor a `use`.
    let other =
        "use crate::app::*;\nuse crate::old::*;\nuse crate::store::*;\npub fn run() {\n    hidden();\n    load();\n}\n";
    let lib = ("src/lib.rs", "mod app;\nmod old;\nmod other;\nmod store;\n");
    let files = [MANIFEST, lib, STORE, OLD, ("src/app.rs", text), ("src/other.rs", other)];
    assert_eq!(calls(&files, "other.run"), ["static old.hidden", "static store.load"]);
}

#[test]
fn the_tests_of_a_file_see_the_types_that_a_relative_use_brings_into_it() {
    let lib = "mod app;\nmod old;\nmod store;\npub struct Else;\nimpl Else {\n    fn load_it(&self) {}\n    fn keep_it(&self) {}\n    fn join_it(&self) {}\n}\n";
    let store = "pub struct Order;\nimpl Order {\n    pub fn load_it(&self) {}\n}\n";
    let old = "pub struct Order;\nimpl Order {\n    pub fn keep_it(&self) {}\n}\n";
    let text = r#"
use super::old::Order as Old;
use super::store::Order;

mod parts {
    pub struct Order;
    impl Order {
        pub fn join_it(&self) {}
    }
}

mod tests {
    use super::*;

    fn new(order: &Order) {
        order.load_it();
    }
    fn old(order: Old) {
        order.keep_it();
    }
    fn made() {
        Old::keep_it();
    }
    fn part(order: parts::Order) {
        order.join_it();
    }
}
"#;
    let files = [
        MANIFEST,
        ("src/lib.rs", lib),
        ("src/store.rs", store),
        ("src/old.rs", old),
        ("src/app.rs", text),
    ];
    for (by, want) in [
        ("tests.new", "static Order.load_it"),
        ("tests.old", "static Order.keep_it"),
        ("tests.made", "static Order.keep_it"),
        ("tests.part", "static Order.join_it"),
    ] {
        assert_eq!(calls(&files, by), [want], "{by}");
    }
}

#[test]
fn a_module_with_braces_does_not_see_what_is_around_it() {
    let text = "fn open() {}\nmod inner {\n    use crate::store::open;\n    fn first() {\n        open();\n    }\n    mod deep {\n        use crate::store::*;\n        fn second() {\n            open();\n            super::super::open();\n        }\n    }\n}\n";
    let files = [MANIFEST, LIB, STORE, OLD, ("src/app.rs", text)];
    assert_eq!(calls(&files, "inner.first"), ["static store.open"]);
    assert_eq!(calls(&files, "deep.second"), ["static app.open", "static store.open"]);
}

#[test]
fn of_two_that_can_be_meant_none_is_chosen() {
    let unresolved = ["unresolved unresolved:open_all"];
    let two = "use crate::old::*;\nuse crate::store::*;\npub fn run() {\n    open_all();\n}\n";
    assert_eq!(app(two), unresolved);
    let by_system = r#"
#[cfg(unix)]
use crate::old::open_all;
#[cfg(windows)]
use crate::store::open_all;
pub fn run() {
    open_all();
}
"#;
    assert_eq!(app(by_system), unresolved);
    let by_file = r#"
#[cfg_attr(unix, path = "old.rs")]
#[cfg_attr(windows, path = "store.rs")]
mod system;
pub fn run() {
    system::open_all();
}
"#;
    assert_eq!(app(by_file), unresolved);
    // The two lead to one.
    let one = r#"
use crate::store::*;
#[cfg(unix)]
use crate::store::open_all;
#[cfg(windows)]
use super::store::open_all;
pub fn run() {
    open_all();
}
"#;
    assert_eq!(app(one), ["static store.open_all"]);
}

#[test]
fn a_use_in_a_function_comes_before_those_of_the_file() {
    for (body, want) in [
        ("use crate::store::open;\n    open();", "static store.open"),
        ("use crate::store;\n    store::open();", "static store.open"),
        (
            "use crate::store::{self as files};\n    files::Store::open();",
            "static Store.open",
        ),
        ("use crate::store::open;\n    assert!(open());", "static store.open"),
        (
            "use crate::store;\n    assert!(store::Store::open());",
            "static Store.open",
        ),
        ("use crate::store::*;\n    open();", "static store.open"),
        (
            "{\n        use crate::store::open;\n    }\n    open();",
            "static old.open",
        ),
        ("fn open() {}\n    open();", "static run.open"),
        ("open();", "static old.open"),
        // What it does not have is of the module, as far as it is known what it has.
        ("use crate::other::*;\n    open();", "static old.open"),
        (
            "use crate::store::Store as _;\n    use tokio::*;\n    open();",
            "inferred old.open",
        ),
    ] {
        let text = format!("use crate::old::open;\npub fn run() {{\n    {body}\n}}\n");
        let more = [
            (
                "src/lib.rs",
                "pub mod app;\npub mod old;\npub mod other;\npub mod store;\n",
            ),
            ("src/other.rs", "pub fn load() {}\n"),
        ];
        assert_eq!(with(&more, &text), [want], "{body}");
    }
    // A parameter hides both, and only the function itself has what it brings in.
    let text = "use crate::old::open;\npub fn run(open: fn()) {\n    use crate::store::open as start;\n    open();\n}\nfn other() {\n    start();\n}\n";
    assert_eq!(app(text), NONE);
    let files = [MANIFEST, LIB, STORE, OLD, ("src/app.rs", text)];
    assert_eq!(calls(&files, "app.other"), NONE);
}

#[test]
fn of_two_uses_in_a_function_that_cfg_chooses_between_none_is_taken() {
    let either =
        "#[cfg(unix)]\n    use crate::store::open;\n    #[cfg(not(unix))]\n    use crate::old::open;\n    open();";
    let text = format!("pub fn run() {{\n    {either}\n}}\n");
    assert_eq!(app(&text), ["unresolved unresolved:open"]);
    // The same path twice is one.
    let same = either.replace("crate::old", "crate::store");
    assert_eq!(
        app(&format!("pub fn run() {{\n    {same}\n}}\n")),
        ["static store.open"]
    );
    let types = either.replace("open", "Store").replace("Store();", "Store::open();");
    let text = format!("pub fn run() {{\n    {types}\n}}\n");
    assert_eq!(app(&text), ["inferred Store.open"]);
}

#[test]
fn a_function_that_brings_in_the_variants_of_an_enum_does_not_make_the_struct_of_that_name() {
    let text = r#"pub struct Circle(u32);
pub enum Shape {
    Circle(u32),
}
pub fn run() -> Shape {
    use Shape::*;
    Circle(3)
}
pub fn own() -> u32 {
    use Shape::*;
    struct Circle(u32);
    Circle(3).0
}
pub fn other() -> Circle {
    Circle(3)
}
"#;
    assert_eq!(app(text), NONE);
    let files = [MANIFEST, LIB, STORE, OLD, ("src/app.rs", text)];
    assert_eq!(calls(&files, "app.own"), ["static own.Circle"]);
    assert_eq!(calls(&files, "app.other"), ["static app.Circle"]);
}

#[test]
fn a_variable_is_not_the_module_that_is_called_so() {
    let text = "use crate::store;\npub struct Rows;\nimpl Rows {\n    pub fn open(&self) {}\n}\npub fn run(store: &Rows) {\n    store.open();\n}\n";
    assert_eq!(app(text), ["static Rows.open"]);
    let text = text.replace("store.open()", "store::open()");
    assert_eq!(app(&text), ["static store.open"]);
}

#[test]
fn a_method_is_no_function_of_the_module() {
    let text = "pub struct Rows;\nfn load() {}\nimpl Rows {\n    fn load(&self) {}\n    fn make() {}\n    pub fn run(&self) {\n        self.load();\n        self::load();\n        Self::make();\n        load();\n    }\n}\n";
    let files = [MANIFEST, LIB, STORE, OLD, ("src/app.rs", text)];
    let want = ["static Rows.load", "static Rows.make", "static app.load"];
    assert_eq!(calls(&files, "Rows.run"), want);
}

#[test]
fn a_path_starts_with_a_module_and_else_with_a_crate() {
    let core = [
        ("core/Cargo.toml", "[package]\nname = \"shop-core\"\n"),
        ("core/src/lib.rs", "pub mod store;\npub use store::open;\n"),
        ("core/src/store.rs", "pub fn open() {}\n"),
    ];
    let run = "pub fn run() {\n    shop_core::open();\n}\n";
    assert_eq!(with(&core, run), ["static store.open"]);
    let own = "mod shop_core {\n    pub fn open() {}\n}\n";
    assert_eq!(with(&core, &format!("{own}{run}")), ["static shop_core.open"]);
    // `::` stands in front of a crate only.
    let run = run.replace("shop_core", "::shop_core");
    assert_eq!(with(&core, &format!("{own}{run}")), ["static store.open"]);
}

#[test]
fn a_program_and_the_library_beside_it_are_two_crates() {
    let main = "mod store;\nfn run() {}\nfn main() {\n    run();\n    shop::run();\n    store::open();\n    crate::store::load();\n}\n";
    let files = [
        MANIFEST,
        ("src/lib.rs", "pub mod store;\npub fn run() {}\n"),
        ("src/main.rs", main),
        STORE,
        (
            "src/bin/import.rs",
            "fn run() {}\nfn main() {\n    crate::run();\n    shop::store::open();\n}\n",
        ),
    ];
    let want = [
        "static lib.run",
        "static main.run",
        "static store.load",
        "static store.open",
    ];
    assert_eq!(calls(&files, "main.main"), want);
    assert_eq!(calls(&files, "import.main"), ["static import.run", "static store.open"]);
}

#[test]
fn each_file_of_the_tests_folder_is_a_crate() {
    let orders = "mod common;\nfn help() {}\nfn ships() {\n    common::start();\n    crate::help();\n    shop::store::open();\n}\n";
    let stock = "mod common;\nfn help() {}\nfn counts() {\n    common::start();\n    help();\n}\n";
    let files = [
        MANIFEST,
        LIB,
        STORE,
        ("tests/orders.rs", orders),
        ("tests/stock.rs", stock),
        ("tests/common/mod.rs", "pub fn start() {}\n"),
    ];
    let want = ["static mod.start", "static orders.help", "static store.open"];
    assert_eq!(calls(&files, "orders.ships"), want);
    assert_eq!(calls(&files, "stock.counts"), ["static mod.start", "static stock.help"]);
}

#[test]
fn a_module_is_read_from_the_file_that_it_names() {
    let text = "fn open() {}\n#[cfg(test)]\n#[path = \"checks/of_app.rs\"]\nmod tests;\n";
    let tests =
        "use super::*;\nmod more;\nfn checks() {\n    open();\n    more::start();\n    crate::store::open();\n}\n";
    let files = [
        MANIFEST,
        LIB,
        STORE,
        OLD,
        ("src/app.rs", text),
        ("src/checks/of_app.rs", tests),
        ("src/checks/more.rs", "pub fn start() {}\n"),
    ];
    let want = ["static app.open", "static more.start", "static store.open"];
    assert_eq!(calls(&files, "of_app.checks"), want);
}

#[test]
fn a_function_called_like_the_file_beside_it_is_not_in_that_file() {
    let text = "mod old;\nmod store;\npub fn old() {\n    old::open();\n    help();\n}\nfn help() {}\n";
    let files = [MANIFEST, ("src/lib.rs", text), STORE, OLD];
    assert_eq!(calls(&files, "lib.old"), ["static lib.help", "static old.open"]);
}

#[test]
fn a_type_that_a_macro_makes_is_where_its_impl_is() {
    let theme = "settings! {\n    pub struct Theme {\n        pub dark: bool,\n    }\n}\nimpl Theme {\n    pub fn load_all() {}\n    pub fn show_it(&self) {}\n}\nmod tests {\n    use super::*;\n    fn checks(theme: &Theme) {\n        Theme::load_all();\n        theme.show_it();\n    }\n    fn makes() {\n        assert_eq!(1, Theme::default());\n    }\n}\n";
    let run =
        "use crate::theme::Theme;\npub fn run(theme: &Theme) {\n    Theme::load_all();\n    theme.show_it();\n}\n";
    // Another `Theme` that has both.
    let other = "pub struct Theme;\nimpl Theme {\n    pub fn load_all() {}\n    pub fn show_it(&self) {}\n}\n";
    let files = [
        MANIFEST,
        ("src/lib.rs", "pub mod app;\npub mod other;\npub mod theme;\n"),
        ("src/app.rs", run),
        ("src/other.rs", other),
        ("src/theme.rs", theme),
    ];
    let found = calls(&files, "app.run");
    assert_eq!(found, ["static Theme.load_all", "static Theme.show_it"]);
    assert_eq!(calls(&files, "tests.checks"), found);
    assert_eq!(calls(&files, "tests.makes"), ["static theme.Theme"]);
    // The name of a block for every type is that of none.
    let text = "impl<'a, T: Clone> Shows for T {\n    fn show_it(&self) {}\n}\npub fn run<T>(one: &T) {\n    T::show_it(one);\n}\n";
    assert_eq!(app(text), ["inferred T.show_it"]);
}

#[test]
fn a_type_is_the_one_of_its_module_also_where_a_macro_is_called_so() {
    let error =
        "use thiserror::Error;\n#[derive(Error)]\npub enum Error {\n    Plain,\n}\nimpl Error {\n    pub fn show_it(self) {}\n}\n";
    let run = "use crate::error::Error;\npub fn run(error: Error) {\n    error.show_it();\n}\n";
    let lib = ("src/lib.rs", "pub mod app;\npub mod error;\npub mod other;\n");
    let other = ("src/other.rs", error);
    let found = calls(
        &[MANIFEST, lib, ("src/error.rs", error), other, ("src/app.rs", run)],
        "app.run",
    );
    assert_eq!(found, ["static Error.show_it"]);
    // Here the system says which one it is.
    let chosen = error.replace(
        "use thiserror::Error;",
        "#[cfg(unix)]\nuse crate::other::Error;\n#[cfg(windows)]",
    );
    let found = calls(
        &[MANIFEST, lib, ("src/error.rs", &chosen), other, ("src/app.rs", run)],
        "app.run",
    );
    assert_eq!(found, ["unresolved unresolved:show_it"]);
}

#[test]
fn a_type_of_a_module_in_the_file_is_not_the_one_that_is_imported() {
    let text = "use crate::store::Store;\npub fn run(store: &Store) {\n    Store::open_all();\n    store.load_all();\n}\npub mod inner {\n    pub struct Store;\n    impl Store {\n        pub fn open_all() {}\n        pub fn load_all(&self) {}\n    }\n    pub fn start(store: &Store) {\n        Store::open_all();\n        store.load_all();\n    }\n}\n";
    let store =
        "pub struct Store;\nimpl Store {\n    pub fn open_all() {\n        join_all();\n    }\n}\nfn join_all() {}\n";
    let files = [MANIFEST, LIB, OLD, ("src/store.rs", store), ("src/app.rs", text)];
    // The one of the store has no `load_all`.
    assert_eq!(calls(&files, "app.run"), ["static Store.open_all"]);
    let of_module = ["static Store.load_all", "static Store.open_all"];
    assert_eq!(calls(&files, "inner.start"), of_module);
    let text = text.replace("use crate::store::Store;", "use kvstore::Store;");
    assert_eq!(app(&text), NONE);
}

#[test]
fn a_block_in_another_file_is_of_the_type_that_its_file_names() {
    // Two types of one name, each with a second block below it.
    let store = "mod more;\npub struct Order {\n    pub lines: Lines,\n}\npub struct Lines;\nimpl Lines {\n    pub fn count_all(&self) {}\n}\n";
    let block = "use super::Order;\nuse crate::app::Shows;\nimpl Order {\n    pub fn show_it(&self) {\n        self.keep_it();\n        self.lines.count_all();\n    }\n}\nimpl Shows for Order {\n    fn keep_it(&self) {}\n}\n";
    let run = "use crate::{old, store};\npub trait Shows {\n    fn keep_it(&self);\n}\npub fn run(order: &store::Order, past: &old::Order) {\n    order.show_it();\n    past.keep_it();\n}\n";
    let mut files = vec![
        MANIFEST,
        LIB,
        ("src/app.rs", run),
        ("src/store.rs", store),
        ("src/old.rs", store),
        ("src/store/more.rs", block),
        ("src/old/more.rs", block),
    ];
    let found = calls(&files, "app.run");
    assert_eq!(found, ["static Order.keep_it", "static Order.show_it"]);
    let of_both = [
        "static Lines.count_all",
        "static Lines.count_all",
        "static Order.keep_it",
        "static Order.keep_it",
    ];
    assert_eq!(calls(&files, "Order.show_it"), of_both);
    // One that does not say of which it is can be of each of the two.
    let block = block.replace("use super::Order;", "include!(\"uses.in\");");
    files.pop();
    files.push(("src/old/more.rs", &block));
    assert_eq!(
        calls(&files, "app.run"),
        ["static Order.show_it", "unresolved unresolved:keep_it"]
    );
}

#[test]
fn a_macro_of_the_file_needs_no_use() {
    let text = "macro_rules! open_all {\n    () => {};\n}\npub fn run() {\n    open_all!();\n}\nmod tests {\n    fn checks() {\n        open_all!();\n        open_all!(1);\n    }\n}\n";
    assert_eq!(app(text), ["static app.open_all"]);
    let files = [MANIFEST, LIB, STORE, OLD, ("src/app.rs", text)];
    assert_eq!(calls(&files, "tests.checks"), ["static app.open_all"]);
    // Not one of a module beside it.
    let text = "mod inner {\n    macro_rules! start_all {\n        () => {};\n    }\n}\nmod tests {\n    fn checks() {\n        start_all!();\n    }\n}\n";
    let files = [MANIFEST, LIB, ("src/app.rs", text)];
    assert_eq!(calls(&files, "tests.checks"), ["inferred inner.start_all"]);
}

#[test]
fn self_is_the_type_that_its_block_names_with_a_path() {
    let of = |name: &str| format!("pub struct {name};\nimpl {name} {{\n    pub fn rows(&self) {{}}\n}}\n");
    let (store, old) = (of("Store"), of("Old"));
    let text = "impl super::store::Store {\n    pub fn run(next: Self) {\n        next.rows();\n    }\n}\n";
    let files = [
        MANIFEST,
        LIB,
        ("src/store.rs", store.as_str()),
        ("src/old.rs", old.as_str()),
        ("src/app.rs", text),
    ];
    assert_eq!(calls(&files, "Store.run"), ["static Store.rows"]);
}

#[test]
fn a_call_on_what_a_type_makes_is_one_of_the_type_that_is_imported() {
    let steps = "pub enum Step {\n    First,\n}\nimpl Step {\n    pub fn make() -> Step {\n        Step::First\n    }\n    pub fn show_it(&self) {}\n}\npub struct Id(u8);\nimpl Id {\n    pub fn show_it(&self) {}\n}\n";
    let other = steps.replace("Step", "Stop").replace("Id", "Step");
    for (call, want) in [
        ("Step::First.show_it();", "static Step.show_it"),
        ("assert!(Step::First.show_it());", "static Step.show_it"),
        ("Id(7).show_it();", "static Id.show_it, static steps.Id"),
        ("assert!(Id(7).show_it());", "static Id.show_it, static steps.Id"),
        (
            "Step::make()\n        .show_it();",
            "static Step.make, static Step.show_it",
        ),
        (
            "assert!(Step::make()\n        .show_it());",
            "static Step.make, static Step.show_it",
        ),
        ("Id(7)\n        .show_it();", "static Id.show_it, static steps.Id"),
        (
            "assert!(Id(7)\n        .show_it());",
            "static Id.show_it, static steps.Id",
        ),
    ] {
        let run = format!("use crate::steps::{{Id, Step}};\npub fn run() {{\n    {call}\n}}\n");
        let files = [
            MANIFEST,
            ("src/lib.rs", "pub mod app;\npub mod other;\npub mod steps;\n"),
            ("src/app.rs", &run),
            ("src/other.rs", &other),
            ("src/steps.rs", steps),
        ];
        assert_eq!(calls(&files, "app.run").join(", "), want, "{call}");
    }
}

#[test]
fn modules_that_hand_on_each_other_end() {
    let files = [
        MANIFEST,
        ("src/lib.rs", "pub mod a;\npub mod app;\npub mod b;\n"),
        ("src/a.rs", "pub use crate::b::*;\npub use crate::b::lost;\npub use a as itself;\n"),
        ("src/b.rs", "pub use crate::a::*;\npub use crate::a::lost;\npub fn open() {}\n"),
        (
            "src/app.rs",
            "use crate::a::{lost, nothing, open};\npub fn run() {\n    open();\n    lost();\n    nothing();\n    crate::a::itself::itself::open();\n}\n",
        ),
        ("src/unused.rs", "pub fn lost() {}\n"),
    ];
    let want = ["inferred unused.lost", "static b.open"];
    assert_eq!(calls(&files, "app.run"), want);
}

#[test]
fn what_a_macro_can_have_made_is_a_guess() {
    // `include!` and other macros bring in functions that are not seen, so that a name
    // which a module does not have is still looked for by the name.
    let text = "use crate::store::join_all;\npub fn run() {\n    join_all();\n}\n";
    assert_eq!(app(text), ["inferred old.join_all"]);
    let text = "pub fn run() {\n    crate::store::join_all();\n}\n";
    assert_eq!(app(text), ["inferred old.join_all"]);
}

#[test]
fn only_a_trait_is_implemented() {
    // `Write` comes from the library through the glob. That another file has a struct of the
    // name says nothing.
    let plan = "pub struct Write { pub uri: String }\npub trait Show { fn show(&self); }\n";
    let out = "use super::*;\npub struct Output;\nimpl Write for Output {\n    fn flush(&mut self) {}\n}\nimpl Show for Output {\n    fn show(&self) {}\n}\n";
    let files = [
        ("Cargo.toml", "[package]\nname = \"app\"\n"),
        (
            "src/lib.rs",
            "mod plan;\nmod out;\nuse plan::Show;\nuse std::io::Write;\n",
        ),
        ("src/plan.rs", plan),
        ("src/out.rs", out),
    ];
    assert_eq!(links(&files, "out.Output", EdgeType::Implements), ["static plan.Show"]);
}
