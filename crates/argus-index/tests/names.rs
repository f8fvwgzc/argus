//! What a bare name means at the place where it is called: from the source to the
//! edge. A static edge must go to the function the language finds there, and to
//! no other one that happens to have the name.

use argus_core::{EdgeType, ParsedFile, ResolveInput, Resolved};
use std::collections::HashMap;

struct Graph {
    res: Resolved,
    names: HashMap<String, String>,
}

/// Parses and resolves files given as (path, source).
fn graph(files: &[(&str, &str)]) -> Graph {
    let mut input = ResolveInput::default();
    for (path, src) in files {
        let service = path.split('/').next().unwrap_or("");
        let parsed: ParsedFile = argus_index::parse_file(path, service, src.as_bytes(), "h")
            .unwrap()
            .unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
        input.schema.extend(parsed.schema);
    }
    let names = input
        .symbols
        .iter()
        .map(|s| (s.id.clone(), s.qualified_name.clone()))
        .collect();
    Graph {
        res: argus_resolve::resolve(&input),
        names,
    }
}

impl Graph {
    /// The targets of `caller`'s edges of one type, as `method qualified_name`, sorted.
    fn edges(&self, edge_type: EdgeType, caller: &str) -> Vec<String> {
        let name = |id: &String| self.names.get(id).cloned().unwrap_or_else(|| id.clone());
        let mut found: Vec<String> = self
            .res
            .edges
            .iter()
            .filter(|e| e.edge_type == edge_type && name(&e.from) == caller)
            .map(|e| format!("{} {}", e.method, name(&e.to)))
            .collect();
        found.sort();
        found
    }

    fn calls(&self, caller: &str) -> Vec<String> {
        self.edges(EdgeType::Calls, caller)
    }

    /// Who handles a route, as `method qualified_name`, sorted.
    fn handlers(&self) -> Vec<String> {
        let exposed = self.res.edges.iter().filter(|e| e.edge_type == EdgeType::ExposesApi);
        let name = |id: &String| self.names.get(id).cloned().unwrap_or_else(|| id.clone());
        let mut found: Vec<String> = exposed.map(|e| format!("{} {}", e.method, name(&e.from))).collect();
        found.sort();
        found
    }
}

// ---------------------------------------------------------------------------
// Python
// ---------------------------------------------------------------------------

#[test]
fn python_an_import_is_not_a_nested_function_of_the_same_name() {
    let g = graph(&[(
        "app/make.py",
        "from json import dumps\n\n\ndef make():\n    def dumps(x):\n        return x\n    return dumps(1)\n\n\ndef writer(x):\n    return dumps(x)\n",
    )]);
    assert_eq!(g.calls("app.make.writer"), [""; 0]);
    // Inside `make` the nested one is meant.
    assert_eq!(g.calls("app.make.make"), ["static app.make.make.dumps"]);
}

#[test]
fn python_a_parameter_hides_a_function_of_the_file() {
    let g = graph(&[(
        "app/run.py",
        "def load():\n    return 1\n\n\ndef run(load):\n    return load()\n\n\ndef run_all(items, load=None):\n    return [load(i) for i in items]\n\n\ndef plain():\n    return load()\n",
    )]);
    for caller in ["app.run.run", "app.run.run_all"] {
        assert!(
            !g.calls(caller).iter().any(|c| c.starts_with("static")),
            "{caller}: {:?}",
            g.calls(caller)
        );
    }
    assert_eq!(g.calls("app.run.plain"), ["static app.run.load"]);
}

#[test]
fn python_every_way_to_bind_a_name_hides_a_function() {
    for (what, body) in [
        ("assignment", "    load = pick()\n    return load()\n"),
        ("tuple", "    load, other = pick()\n    return load()\n"),
        ("loop", "    for load in loaders:\n        load()\n"),
        ("with", "    with pick() as load:\n        load()\n"),
        ("lambda", "    return lambda load: load()\n"),
        ("comprehension", "    return [load() for load in loaders]\n"),
        ("walrus", "    if (load := pick()):\n        load()\n"),
        ("import", "    from outside import load\n    return load()\n"),
        ("with a tuple", "    with pick() as (_, load):\n        load()\n"),
        ("with a list", "    with pick() as [_, load]:\n        load()\n"),
        ("with parentheses", "    with pick() as (load):\n        load()\n"),
        (
            "with two of them",
            "    with pick() as _, pick() as (load, (_, _)):\n        load()\n",
        ),
        (
            "with a tuple in one",
            "    with pick() as (_, (_, load)):\n        load()\n",
        ),
        (
            "except",
            "    try:\n        pass\n    except pick() as load:\n        load()\n",
        ),
        ("star", "    return (lambda *load: load())()\n"),
    ] {
        hides_load(what, body);
    }
    for pattern in [
        "load",
        "[load]",
        "(_, load)",
        "[1, *load]",
        "[1, *_] as load",
        "{\"key\": load}",
        "{\"key\": 1, **load}",
        "Order(load)",
        "Order(run=load)",
        "Order(run=[1, load])",
        "Order(run=Order(run=load))",
        "Order() | Order(run=load)",
        "Order(run=(1 | 2) as load)",
    ] {
        hides_load(
            pattern,
            &format!("    match loaders:\n        case {pattern}:\n            load()\n"),
        );
    }
}

/// Checks that `load()` in a function with this `body` is not the function `load`, and
/// neither is `load` where it is handed over.
fn hides_load(what: &str, body: &str) {
    let head = "def load():\n    return 1\n\n\ndef pick():\n    return load\n\n\ndef run(loaders):\n";
    for body in [body.to_string(), body.replace("load()", "keep(load)")] {
        let g = graph(&[("app/run.py", &format!("{head}{body}"))]);
        let found = [g.calls("app.run.run"), g.edges(EdgeType::References, "app.run.run")].concat();
        assert!(
            !found.contains(&"static app.run.load".to_string()),
            "{what}: {found:?}\n{body}"
        );
    }
}

#[test]
fn python_what_a_pattern_only_names_is_the_function() {
    // `case shop.load:` compares with it, and `run=` is a field of the order.
    for pattern in ["shop.load", "Order(load=1)", "{\"load\": 1}", "Order(load=shop.load)"] {
        let body = format!("    match loaders:\n        case {pattern}:\n            load()\n");
        let src = format!("import shop\n\n\ndef load():\n    return 1\n\n\ndef run(loaders):\n{body}");
        let g = graph(&[("app/run.py", &src)]);
        assert!(
            g.calls("app.run.run").contains(&"static app.run.load".to_string()),
            "{pattern}"
        );
    }
}

#[test]
fn python_a_name_bound_for_a_part_of_a_function_is_the_function_elsewhere() {
    // The target of a comprehension and the parameter of a lambda end with it.
    let src = "def load():\n    return 1\n\n\ndef run(loaders):\n    found = [load for load in loaders]\n    key = lambda load: 1\n    return load()\n";
    let g = graph(&[("app/run.py", src)]);
    assert_eq!(g.calls("app.run.run"), ["static app.run.load"]);
}

#[test]
fn python_a_class_body_is_no_scope_for_its_methods() {
    let src = "class Meta:\n    pass\n\n\nclass Order:\n    class Meta:\n        pass\n\n    made = Meta()\n\n    def run(self):\n        return Meta()\n";
    let g = graph(&[("app/order.py", src)]);
    assert_eq!(g.calls("app.order.Order"), ["static app.order.Order.Meta"]);
    assert_eq!(g.calls("app.order.Order.run"), ["static app.order.Meta"]);
}

#[test]
fn python_the_nearest_definition_is_meant() {
    let src = "def load():\n    return 1\n\n\ndef a():\n    def load():\n        return 2\n    return load()\n\n\ndef b():\n    return load()\n";
    let g = graph(&[("app/run.py", src)]);
    assert_eq!(g.calls("app.run.a"), ["static app.run.a.load"]);
    assert_eq!(g.calls("app.run.b"), ["static app.run.load"]);
}

#[test]
fn python_a_function_nested_elsewhere_is_not_in_reach() {
    let src = "def a():\n    def load():\n        return 2\n    return load\n\n\ndef b():\n    return load()\n";
    let g = graph(&[("app/run.py", src)]);
    assert_eq!(g.calls("app.run.b"), [""; 0]);
}

#[test]
fn python_a_fallback_for_an_import_is_not_certain() {
    let files = |fallback: &str| {
        let src = format!("try:\n    from app.fast import parse\nexcept ImportError:\n    {fallback}\n\n\ndef run():\n    return parse(1)\n");
        graph(&[("app/fast.py", "def parse(x):\n    return x\n"), ("app/run.py", &src)])
    };
    let either = files("def parse(x):\n        return x");
    assert!(
        either.calls("app.run.run").iter().all(|c| !c.starts_with("static")),
        "{:?}",
        either.calls("app.run.run")
    );
    assert!(!either.calls("app.run.run").is_empty(), "one of the two is called");
    // `None` cannot be called: what is called is the import.
    assert_eq!(files("parse = None").calls("app.run.run"), ["static app.fast.parse"]);
}

#[test]
fn python_a_fallback_for_a_library_is_a_maybe() {
    let src = "try:\n    from rapidjson import parse\nexcept ImportError:\n    def parse(x):\n        return x\n\n\ndef run():\n    return parse(1)\n";
    let g = graph(&[("app/run.py", src)]);
    assert_eq!(g.calls("app.run.run"), ["inferred app.run.parse"]);
}

#[test]
fn python_an_import_with_a_value_in_its_place_is_a_maybe() {
    let src = "try:\n    from app.fast import load as _load\nexcept ImportError:\n    _load = lambda: 1\n\n\ndef run():\n    return _load()\n";
    let g = graph(&[("app/fast.py", "def load():\n    return 1\n"), ("app/run.py", src)]);
    assert_eq!(g.calls("app.run.run"), ["inferred app.fast.load"]);
}

#[test]
fn python_a_function_that_is_wrapped_again_is_still_that_function() {
    let src = "def load():\n    return 1\n\n\nload = cached(load)\n\n\ndef run():\n    return load()\n";
    let g = graph(&[("app/run.py", src)]);
    assert_eq!(g.calls("app.run.run"), ["static app.run.load"]);
}

#[test]
fn python_an_import_inside_one_function_is_not_seen_by_another() {
    let g = graph(&[
        ("app/fast.py", "def load():\n    return 1\n"),
        (
            "app/run.py",
            "def load():\n    return 2\n\n\ndef a():\n    from app.fast import load\n    return load()\n\n\ndef b():\n    return load()\n",
        ),
    ]);
    assert_eq!(g.calls("app.run.a"), ["static app.fast.load"]);
    assert_eq!(g.calls("app.run.b"), ["static app.run.load"]);
}

#[test]
fn python_each_function_has_the_import_that_it_writes() {
    let files = [
        ("app/things.py", "def load(x):\n    return x\n"),
        ("app/other.py", "def load(x):\n    return x\n"),
        (
            "app/run.py",
            r#"def of_a_library(x):
    from json import loads as load
    return load(x)


def of_the_project(x):
    from app.things import load
    return load(x)


def of_another_file(x):
    from .other import load

    def inside():
        return load(x)

    return inside


def of_a_module(x):
    import app.things as load
    return load.load(x)


def of_either(x):
    try:
        from json import loads as load
    except ImportError:
        from app.things import load
    return load(x)
"#,
        ),
        // The one of the module is not the one of a function in it.
        (
            "app/top.py",
            "from app.things import load\n\n\ndef top(x):\n    return load(x)\n\n\ndef own(x):\n    from json import loads as load\n    return load(x)\n",
        ),
        // Nothing says which of the two is in effect.
        (
            "app/twice.py",
            "from app.things import load\n\n\ndef run(x):\n    return load(x)\n\n\nfrom json import loads as load\n",
        ),
    ];
    let g = graph(&files);
    assert_eq!(g.calls("app.run.of_a_library"), [""; 0]);
    assert_eq!(g.calls("app.run.of_the_project"), ["static app.things.load"]);
    assert_eq!(g.calls("app.run.of_another_file.inside"), ["static app.other.load"]);
    assert_eq!(g.calls("app.run.of_a_module"), ["static app.things.load"]);
    assert_eq!(g.calls("app.run.of_either"), ["inferred app.things.load"]);
    assert_eq!(g.calls("app.top.top"), ["static app.things.load"]);
    assert_eq!(g.calls("app.top.own"), [""; 0]);
    assert_eq!(g.calls("app.twice.run"), ["inferred app.things.load"]);
}

#[test]
fn python_an_imported_name_is_a_top_level_one_of_its_module() {
    let g = graph(&[
        (
            "app/fast.py",
            "def make():\n    def load():\n        return 1\n    return load\n\n\nload = make()\n",
        ),
        (
            "app/run.py",
            "from app.fast import load\n\n\ndef run():\n    return load()\n",
        ),
    ]);
    assert!(
        g.calls("app.run.run").iter().all(|c| !c.starts_with("static")),
        "{:?}",
        g.calls("app.run.run")
    );
}

#[test]
fn python_a_parameter_in_front_of_a_subscript_is_not_the_class_of_that_name() {
    let g = graph(&[
        ("app/things.py", "class Order:\n    rows = {}\n"),
        (
            "app/run.py",
            r#"from app.things import Order


def a(Order):
    return Order.rows["new"].send()


def b(Order):
    raise Order.kinds["new"].Failed()


def c():
    return Order.rows["new"].send()
"#,
        ),
    ]);
    assert_eq!(g.edges(EdgeType::References, "app.run.a"), [""; 0]);
    assert_eq!(g.edges(EdgeType::References, "app.run.b"), [""; 0]);
    assert_eq!(g.edges(EdgeType::References, "app.run.c"), ["static app.things.Order"]);
}

#[test]
fn python_a_parameter_called_like_an_import_is_not_the_module() {
    let g = graph(&[
        ("app/util.py", "def slug(x):\n    return x\n"),
        (
            "app/run.py",
            "from app import util\n\n\ndef a(util):\n    return util.slug(1)\n\n\ndef b():\n    return util.slug(1)\n",
        ),
    ]);
    assert!(
        g.calls("app.run.a").iter().all(|c| !c.starts_with("static")),
        "{:?}",
        g.calls("app.run.a")
    );
    assert_eq!(g.calls("app.run.b"), ["static app.util.slug"]);
}

#[test]
fn python_a_name_passed_on_follows_the_same_rules() {
    let src = "from outside import load\n\n\ndef make():\n    def load():\n        return 1\n    return start(load)\n\n\ndef run():\n    return start(load)\n";
    let g = graph(&[("app/run.py", src)]);
    assert_eq!(g.edges(EdgeType::References, "app.run.run"), [""; 0]);
    assert_eq!(
        g.edges(EdgeType::References, "app.run.make"),
        ["static app.run.make.load"]
    );
}

#[test]
fn python_a_base_class_is_the_one_in_reach() {
    let src = "from outside import Base\n\n\ndef make():\n    class Base:\n        pass\n\n    class Inner(Base):\n        pass\n    return Inner\n\n\nclass Order(Base):\n    pass\n";
    let g = graph(&[("app/run.py", src)]);
    assert_eq!(g.edges(EdgeType::Inherits, "app.run.Order"), [""; 0]);
    assert_eq!(
        g.edges(EdgeType::Inherits, "app.run.make.Inner"),
        ["static app.run.make.Base"]
    );
}

#[test]
fn python_a_function_replaced_through_global_is_not_certain() {
    let src = "def load():\n    return 1\n\n\ndef patch(other):\n    global load\n    load = other\n\n\ndef run():\n    return load()\n";
    let g = graph(&[("app/run.py", src)]);
    assert!(
        g.calls("app.run.run").iter().all(|c| !c.starts_with("static")),
        "{:?}",
        g.calls("app.run.run")
    );
}

#[test]
fn python_a_variable_that_holds_a_function_of_the_file_is_that_function() {
    let maker = "def make():\n    def load():\n        return 1\n\n    def save():\n        return 2\n    return load, save\n\n\n";
    for (what, run, want) in [
        (
            "tuple",
            "    _, keep = make()\n    return keep()\n",
            "app.run.make.save",
        ),
        (
            "same name",
            "    load, _ = make()\n    return load()\n",
            "app.run.make.load",
        ),
        ("alias", "    start = other\n    return start()\n", "app.run.other"),
        (
            "taken twice",
            "    _, keep = make()\n    keep()\n    _, keep = make()\n    return keep()\n",
            "app.run.make.save",
        ),
    ] {
        let src = format!("{maker}def other():\n    return 3\n\n\ndef run():\n{run}");
        let g = graph(&[("app/run.py", &src)]);
        assert!(
            g.calls("app.run.run").contains(&format!("static {want}")),
            "{what}: {:?}",
            g.calls("app.run.run")
        );
    }
}

#[test]
fn python_a_module_that_a_function_hands_back_is_that_module() {
    let src = "def setup():\n    import app.fast as fast\n    return fast, 1\n\n\ndef run():\n    fast, _ = setup()\n    return fast.load()\n\n\ndef other(fast):\n    return fast.load()\n";
    let g = graph(&[("app/fast.py", "def load():\n    return 1\n"), ("app/run.py", src)]);
    assert!(
        g.calls("app.run.run").contains(&"static app.fast.load".to_string()),
        "{:?}",
        g.calls("app.run.run")
    );
    assert_eq!(g.calls("app.run.other"), ["inferred app.fast.load"]);
}

#[test]
fn python_what_a_function_hands_back_is_followed_only_when_it_is_sure() {
    for (what, maker) in [
        (
            "two results",
            "def make(a):\n    def load():\n        return 1\n    if a:\n        return a\n    return load\n",
        ),
        (
            "decorated",
            "@cached\ndef make(a):\n    def load():\n        return 1\n    return load\n",
        ),
        (
            "not awaited",
            "async def make(a):\n    def load():\n        return 1\n    return load\n",
        ),
        (
            "generator",
            "def make(a):\n    def load():\n        return 1\n    yield a\n    return load\n",
        ),
        (
            "replaced",
            "def make(a):\n    def load():\n        return 1\n    load = a\n    return load\n",
        ),
        (
            "called",
            "def make(a):\n    def load():\n        return 1\n    return load()\n",
        ),
    ] {
        let src = format!("{maker}\n\ndef run():\n    load = make(1)\n    return load()\n");
        let g = graph(&[("app/run.py", &src)]);
        let bad = "static app.run.make.load".to_string();
        assert!(
            !g.calls("app.run.run").contains(&bad),
            "{what}: {:?}",
            g.calls("app.run.run")
        );
    }
    // A variable that is set twice holds either of the two.
    let src = "def load():\n    return 1\n\n\ndef run(a):\n    start = load\n    if a:\n        start = a\n    return start()\n";
    let g = graph(&[("app/run.py", src)]);
    assert!(
        g.calls("app.run.run").iter().all(|c| !c.starts_with("static")),
        "{:?}",
        g.calls("app.run.run")
    );
}

#[test]
fn python_names_set_to_none_together_keep_their_import() {
    let src = "try:\n    from app.fast import load, save\nexcept ImportError:\n    load = save = None\n\n\ndef run():\n    return load()\n";
    let g = graph(&[
        (
            "app/fast.py",
            "def load():\n    return 1\n\n\ndef save():\n    return 2\n",
        ),
        ("app/run.py", src),
    ]);
    assert_eq!(g.calls("app.run.run"), ["static app.fast.load"]);
}

/// What `USE` mentions, when it hands over the name `NAME` in each of these
/// places: `NAME` is a symbol of the file and `LIB` one that it imports.
const PY_PLACES: [(&str, &str, bool); 9] = [
    ("plain", "def run(out):\n    USE(NAME)\n", true),
    ("imported", "def run(out):\n    USE(LIB)\n", true),
    ("a parameter", "def run(out, NAME):\n    USE(NAME)\n", false),
    (
        "a local",
        "def run(out):\n    NAME = out.pick()\n    USE(NAME)\n",
        false,
    ),
    (
        "a parameter called like the import",
        "def run(out, LIB):\n    USE(LIB)\n",
        false,
    ),
    (
        "a local called like the import",
        "def run(out):\n    LIB = out.LIB\n    USE(LIB)\n",
        false,
    ),
    (
        "bound in the function around",
        "def run(out, NAME):\n    def inner():\n        USE(NAME)\n    return inner\n",
        false,
    ),
    // Bound for a part of the function only: elsewhere it is the symbol.
    (
        "a lambda with that parameter",
        "def run(out):\n    out.sort(key=lambda NAME: NAME.age)\n    USE(NAME)\n",
        true,
    ),
    (
        "a comprehension with that variable",
        "def run(out):\n    out.x = [NAME.age for NAME in out]\n    USE(NAME)\n",
        true,
    ),
];

#[test]
fn python_a_name_handed_over_means_what_it_means_when_called() {
    let other = "class Item:\n    pass\n\n\ndef shared():\n    return 1\n";
    let head = "from app.other import Item, shared\n\n\nclass Order:\n    pass\n\n\ndef load():\n    return 1\n\n\n";
    for (using, name, lib) in [
        ("out.register", "load", "shared"),
        ("out.add_api_route", "load", "shared"),
        ("out.query", "Order", "Item"),
        ("Depends", "load", "shared"),
    ] {
        for (what, body, is_symbol) in PY_PLACES {
            let body = body.replace("USE", using).replace("NAME", name).replace("LIB", lib);
            let g = graph(&[("app/other.py", other), ("app/run.py", &format!("{head}{body}"))]);
            let expected = match (is_symbol, body.contains(&format!("({lib})"))) {
                (false, _) => vec![],
                (true, true) => vec![format!("static app.other.{lib}")],
                (true, false) => vec![format!("static app.run.{name}")],
            };
            for user in ["app.run.run", "app.run.run.inner"] {
                let found = g.edges(EdgeType::References, user);
                let expected = if user == "app.run.run" {
                    expected.clone()
                } else {
                    vec![]
                };
                assert_eq!(found, expected, "{using}: {what}\n{body}");
            }
        }
    }
}

#[test]
fn python_another_name_for_a_function_is_handed_over_as_that_function() {
    let head = "def load():\n    return 1\n\n\nclass Order:\n    pass\n\n\n";
    for (what, body, expected) in [
        ("a variable", "def run(out):\n    start = load\n    out.register(start)\n", &["static app.run.load"][..]),
        (
            "handed back",
            "def make():\n    def inner():\n        return 1\n    return inner, 2\n\n\ndef run(out):\n    start, _ = make()\n    out.register(start)\n",
            &["static app.run.make.inner"],
        ),
        // `user.load` is a value of the user.
        ("a member", "def run(out, user):\n    load = user.load\n    out.register(load)\n", &[]),
        ("a match", "def run(out, x):\n    match x:\n        case [load]:\n            out.register(load)\n", &[]),
        (
            "None or a function",
            "def run(out, x):\n    check = None\n    if x:\n        def check(): pass\n    out.register(check)\n",
            &["static app.run.run.check"],
        ),
    ] {
        let g = graph(&[("app/run.py", &format!("{head}{body}"))]);
        assert_eq!(g.edges(EdgeType::References, "app.run.run"), expected, "{what}");
    }
    // The class is known to its base by another name.
    let g = graph(&[(
        "app/run.py",
        &format!("{head}Base = Order\n\n\nclass Late(Base):\n    pass\n"),
    )]);
    assert_eq!(g.edges(EdgeType::Inherits, "app.run.Late"), ["static app.run.Order"]);
}

#[test]
fn python_a_name_that_is_only_set_to_none_is_a_variable() {
    let other = "class Client:\n    pass\n\n\ndef load():\n    return 1\n";
    let src = "Client = None\nload: object = None\n\n\ndef run(out):\n    out.register(Client)\n    out.register(load)\n    return load()\n";
    let g = graph(&[("app/other.py", other), ("app/run.py", src)]);
    assert_eq!(g.edges(EdgeType::References, "app.run.run"), [""; 0]);
}

// ---------------------------------------------------------------------------
// TypeScript and JavaScript
// ---------------------------------------------------------------------------

#[test]
fn script_an_import_is_not_a_property_of_the_same_name() {
    let src = "import { read, write } from 'claude-code'\n\nexport function use() {\n  return read('x')\n}\n\nexport function port() {\n  const local = {\n    read: () => 1,\n    write() { return write('x') },\n  }\n  return local\n}\n";
    let g = graph(&[("web/register.ts", src)]);
    assert_eq!(g.calls("web.register.use"), [""; 0]);
    assert_eq!(g.calls("web.register.port.local.write"), [""; 0]);
}

#[test]
fn script_a_method_that_calls_the_function_of_its_own_name() {
    let src = "function load() { return 1 }\n\nexport const api = {\n  load() { return load() },\n  reload: () => load(),\n}\n";
    let g = graph(&[("web/api.ts", src)]);
    assert_eq!(g.calls("web.api.api.load"), ["static web.api.load"]);
    assert_eq!(g.calls("web.api.api.reload"), ["static web.api.load"]);
}

#[test]
fn script_every_way_to_bind_a_name_hides_a_function() {
    for (what, run) in [
        ("parameter", "function run(load) { return load() }"),
        ("destructured parameter", "function run({ load }) { return load() }"),
        (
            "renamed parameter",
            "function run({ other: load = null }) { return load() }",
        ),
        ("rest parameter", "function run(...load) { return load() }"),
        ("const", "function run() { const load = pick(); return load() }"),
        (
            "array",
            "function run() { const [value, load] = useState(0); return load() }",
        ),
        ("var below", "function run() { load(); if (1) { var load = pick() } }"),
        ("loop", "function run(all) { for (const load of all) load() }"),
        ("callback", "function run(all) { return all.map(load => load()) }"),
        ("catch", "function run() { try { pick() } catch (load) { load() } }"),
    ] {
        for ext in ["ts", "js"] {
            let src = format!("function load() {{ return 1 }}\nfunction pick() {{ return load }}\n{run}\n");
            let g = graph(&[(&format!("web/run.{ext}"), &src)]);
            let bad = "static web.run.load".to_string();
            assert!(
                !g.calls("web.run.run").contains(&bad),
                "{what}: {:?}",
                g.calls("web.run.run")
            );
        }
    }
}

#[test]
fn script_a_name_bound_in_one_block_is_the_function_in_another() {
    let src = "function load() { return 1 }\nexport function run(all) {\n  if (all) { const load = all.pick; all.go(load) }\n  all.map(load => 1)\n  return load()\n}\n";
    let g = graph(&[("web/run.ts", src)]);
    assert_eq!(g.calls("web.run.run"), ["static web.run.load"]);
}

#[test]
fn script_the_nearest_definition_is_meant() {
    let src = "const load = () => 1\nexport function a() {\n  function load() { return 2 }\n  return load()\n}\nexport function b() { return load() }\nexport function c() {\n  const inner = () => load()\n  return inner()\n}\n";
    let g = graph(&[("web/run.ts", src)]);
    assert_eq!(g.calls("web.run.a"), ["static web.run.a.load"]);
    assert_eq!(g.calls("web.run.b"), ["static web.run.load"]);
    assert_eq!(g.calls("web.run.c"), ["static web.run.c.inner"]);
    assert_eq!(g.calls("web.run.c.inner"), ["static web.run.load"]);
}

#[test]
fn script_a_function_that_is_replaced_is_not_certain() {
    let src =
        "let load = () => 1\nexport function patch(other) { load = other }\nexport function run() { return load() }\n";
    let g = graph(&[("web/run.ts", src)]);
    assert!(
        g.calls("web.run.run").iter().all(|c| !c.starts_with("static")),
        "{:?}",
        g.calls("web.run.run")
    );
}

#[test]
fn script_exports_and_wrappers_keep_their_calls() {
    let src = "const load = exports.load = () => 1\nfunction run() { return load() }\nconst tree = function walk(n) { return walk(n) }\n";
    let g = graph(&[("web/run.js", src)]);
    assert_eq!(g.calls("web.run.run"), ["static web.run.load"]);
}

#[test]
fn script_a_member_is_no_export() {
    let g = graph(&[
        ("web/api.ts", "export const api = { load() { return 1 } }\n"),
        (
            "web/run.ts",
            "import { load } from './api'\nexport function run() { return load() }\n",
        ),
    ]);
    assert!(
        g.calls("web.run.run").iter().all(|c| !c.starts_with("static")),
        "{:?}",
        g.calls("web.run.run")
    );
}

#[test]
fn script_a_component_follows_the_same_rules() {
    let src = "import { Card } from 'ui'\nexport function Page() { return <Card /> }\nexport function Other() {\n  const Card = () => <b />\n  return <Card />\n}\n";
    let g = graph(&[("web/page.tsx", src)]);
    assert_eq!(g.edges(EdgeType::References, "web.page.Page"), [""; 0]);
    assert_eq!(
        g.edges(EdgeType::References, "web.page.Other"),
        ["static web.page.Other.Card"]
    );
}

#[test]
fn script_an_enum_and_a_class_are_found_where_they_are() {
    let src =
        "enum Color { Red }\nclass Order {}\nexport function run() { use(Color); use(Order); return new Order() }\n";
    let g = graph(&[("web/run.ts", src)]);
    assert_eq!(
        g.edges(EdgeType::References, "web.run.run"),
        ["static web.run.Color", "static web.run.Order"]
    );
    assert_eq!(g.calls("web.run.run"), ["static web.run.Order"]);
}

#[test]
fn script_a_variable_that_holds_a_function_of_the_file_is_that_function() {
    let maker = "function make() {\n  const load = () => 1\n  function save() { return 2 }\n  return { load, keep: save }\n}\nfunction pair() {\n  const load = () => 1\n  return [0, load]\n}\nfunction other() { return 3 }\n";
    for (what, run, want) in [
        ("key", "const { load } = make(); return load()", "web.run.make.load"),
        (
            "renamed key",
            "const { keep: start } = make(); return start()",
            "web.run.make.save",
        ),
        (
            "member",
            "var made = make(), load = made.load; return load()",
            "web.run.make.load",
        ),
        ("array", "const [, load] = pair(); return load()", "web.run.pair.load"),
        ("alias", "const start = other; return start()", "web.run.other"),
    ] {
        let src = format!("{maker}export function run() {{ {run} }}\n");
        let g = graph(&[("web/run.ts", &src)]);
        assert!(
            g.calls("web.run.run").contains(&format!("static {want}")),
            "{what}: {:?}",
            g.calls("web.run.run")
        );
    }
}

#[test]
fn script_what_a_function_hands_back_is_followed_only_when_it_is_sure() {
    for (what, body) in [
        ("spread", "return { load, ...a }"),
        ("two results", "if (a) return { load: a }; return { load }"),
        (
            "a block in between",
            "if (a) { const load = a; return { load } } return { load }",
        ),
        ("replaced", "load = a; return { load }"),
    ] {
        let src = format!("function make(a) {{\n  let load = () => 1\n  {body}\n}}\nexport function run() {{ const {{ load }} = make(1); return load() }}\n");
        let g = graph(&[("web/run.ts", &src)]);
        let bad = "static web.run.make.load".to_string();
        assert!(
            !g.calls("web.run.run").contains(&bad),
            "{what}: {:?}",
            g.calls("web.run.run")
        );
    }
}

// ---------------------------------------------------------------------------
// Go, Rust and the other languages with blocks
// ---------------------------------------------------------------------------

#[test]
fn go_a_bare_name_means_the_same_package() {
    let g = graph(&[
        (
            "shop/cart/cart.go",
            "package cart\n\nfunc Total() int { return round(1) }\n\nfunc Other() int { return pick(1) }\n",
        ),
        (
            "shop/cart/money.go",
            "package cart\n\nfunc round(n int) int { return n }\n",
        ),
        ("shop/tax/tax.go", "package tax\n\nfunc pick(n int) int { return n }\n"),
    ]);
    assert_eq!(g.calls("shop.cart.cart.Total"), ["static shop.cart.money.round"]);
    assert_eq!(g.calls("shop.cart.cart.Other"), [""; 0]);
}

#[test]
fn go_a_dot_import_brings_in_the_names_of_one_package() {
    let g = graph(&[
        (
            "shop/cart/cart.go",
            "package cart\n\nimport (\n\t\"fmt\"\n\t. \"example.com/shop/tax\"\n)\n\nfunc Total() int { fmt.Println(); return Pick(1) + Skip(1) }\n",
        ),
        ("shop/tax/tax.go", "package tax\n\nfunc Pick(n int) int { return n }\n"),
        ("shop/rest/rest.go", "package rest\n\nfunc Skip(n int) int { return n }\n"),
    ]);
    // No `go.mod`: the folder is guessed, and two parts of the path that fit it are
    // as sure as a call through the package.
    assert_eq!(g.calls("shop.cart.cart.Total"), ["static shop.tax.tax.Pick"]);
}

/// A module with a package `tax`, and what `body` calls in another package of it.
fn go_calls(imports: &str, body: &str) -> Vec<String> {
    let cart = format!("package cart\n\nimport (\n{imports})\n\nfunc Total() {{\n{body}}}\n");
    let g = graph(&[
        (
            "shop/go.mod",
            "module example.com/shop\n\ngo 1.22\n\nrequire example.com/clock v0.0.0\n\n\
             replace example.com/clock => ./third/clock\n",
        ),
        ("shop/third/clock/go.mod", "module example.com/clock\n"),
        ("shop/cart/cart.go", &cart),
        (
            "shop/tax/tax.go",
            "package tax\n\ntype Table struct{}\n\nfunc (t Table) Lookup() int { return 1 }\n\nfunc Rate() Table { return Table{} }\n\nfunc NewServer() {}\n\nfunc Now() {}\n",
        ),
        ("shop/third/clock/clock.go", "package clock\n\nfunc Tick() {}\n"),
        ("shop/go-money/round.go", "package money\n\nfunc Round() {}\n"),
    ]);
    g.calls("shop.cart.cart.Total")
}

#[test]
fn go_a_call_through_a_package_goes_where_the_import_says() {
    let rate = ["static shop.tax.tax.Rate"];
    assert_eq!(go_calls("\t\"example.com/shop/tax\"\n", "\ttax.Rate()\n"), rate);
    assert_eq!(
        go_calls("\tt \"example.com/shop/tax\" // rates\n", "\tt.Rate()\n"),
        rate
    );
    assert_eq!(go_calls("\t. \"example.com/shop/tax\"\n", "\tRate()\n"), rate);
    assert_eq!(
        go_calls("\t\"example.com/clock\"\n", "\tclock.Tick()\n"),
        ["static shop.third.clock.clock.Tick"]
    );
    assert_eq!(
        go_calls("\t\"example.com/shop/go-money\"\n", "\tmoney.Round()\n"),
        ["static shop.go-money.round.Round"]
    );
    // A test server, a clock of somebody else, and the package under another name.
    let elsewhere = "\t\"net/http/httptest\"\n\t\"example.org/clock\"\n\ttax \"example.org/rates\"\n";
    let body = "\thttptest.NewServer()\n\tclock.Now()\n\ttax.Rate()\n";
    assert_eq!(go_calls(elsewhere, body), [""; 0]);
    // Only run, not named.
    let blank = go_calls("\t_ \"example.com/shop/tax\"\n", "\tRate()\n");
    assert_eq!(blank, [""; 0]);
}

#[test]
fn go_a_variable_hides_the_package_it_is_called_like() {
    let import = "\t\"example.com/shop/tax\"\n";
    let both = ["static shop.tax.tax.Rate", "static shop.tax.tax.Table.Lookup"];
    // The package on the right of its own name, then the variable, of the type that
    // `tax.Rate` returns.
    assert_eq!(go_calls(import, "\ttax := tax.Rate()\n\ttax.Lookup()\n"), both);
    for hidden in [
        "\ttax := pick()\n\ttax.Rate()\n",
        "\tfor _, tax := range all {\n\t\ttax.Rate()\n\t}\n",
        "\tuse(func(tax Rates) {\n\t\ttax.Rate()\n\t})\n",
        "\tvar tax Rates\n\tdefer tax.Rate()\n",
    ] {
        let found = go_calls(import, hidden);
        assert!(!found.iter().any(|c| c.starts_with("static")), "{hidden}: {found:?}");
    }
    let after = "\tif tax := pick(); tax != nil {\n\t}\n\ttax.Rate()\n";
    assert_eq!(go_calls(import, after), ["static shop.tax.tax.Rate"]);
}

#[test]
fn go_a_local_value_is_not_a_function_of_the_package() {
    for (what, body) in [
        ("closure", "\tload := func() {}\n\tload()\n"),
        ("several", "\tn, load := pick()\n\tload()\n\tuse(n)\n"),
        ("variable", "\tvar load func()\n\tload()\n"),
        ("loop", "\tfor _, load := range all {\n\t\tload()\n\t}\n"),
        ("if", "\tif load := pick(); load != nil {\n\t\tload()\n\t}\n"),
        ("inner parameter", "\tuse(func(load func()) { load() })\n"),
        ("later use", "\tload := func() {}\n\tdefer func() { load() }()\n"),
        ("field", "\tload := pick()\n\tuse(Arm{With: load()})\n"),
        ("case", "\tload := pick()\n\tswitch 1 {\n\tcase 1:\n\t\tload()\n\t}\n"),
        ("part of a list", "\tload := pick()\n\tuse(all[1:load()])\n"),
        ("comment", "\tload := pick()\n\t// The one that was picked.\n\tload()\n"),
    ] {
        let src = format!("package run\n\nfunc load() {{}}\n\nfunc run(all []func()) {{\n{body}}}\n");
        let g = graph(&[("app/run.go", &src)]);
        let hit = g.calls("app.run.run");
        assert!(!hit.iter().any(|c| c.ends_with("app.run.load")), "{what}: {hit:?}");
    }
    let src = "package run\n\nfunc load() {}\n\nfunc run(load func()) { load() }\n\nfunc (s *Run) Go(load func()) { load() }\n\nfunc plain() {\n\tif load := pick(); load != nil {\n\t}\n\tload()\n}\n";
    let g = graph(&[("app/run.go", src)]);
    assert_eq!(g.calls("app.run.run"), [""; 0]);
    assert_eq!(g.calls("app.run.Run.Go"), [""; 0]);
    assert_eq!(g.calls("app.run.plain"), ["static app.run.load"]);
}

#[test]
fn rust_a_local_value_is_not_a_function_of_the_file() {
    for (what, body) in [
        ("closure", "let load = |x: u8| x; load(1);"),
        ("mutable", "let mut load = |x: u8| x; load(1);"),
        ("tuple", "let (a, load) = pick(); load(a);"),
        ("if let", "if let Some(load) = pick() { load(1); }"),
        ("match", "match pick() { Some(load) => load(1), None => 0 };"),
        ("for", "for load in all { load(1); }"),
        ("closure parameter", "all.iter().map(|load| load(1));"),
        ("while let", "while let Some(load) = pick() { load(1); }"),
        ("let else", "let Some(load) = pick() else { return }; load(1);"),
        ("use", "use crate::other::load; load(1);"),
        ("use of a library", "use tokio::load; load(1);"),
        ("path", "let load = other::load; load(1);"),
        ("field", "let load = |x: u8| x; use_it(Arm { with: load(1), n: 1 });"),
        ("in a macro", "let load = |x: u8| x; json!({ \"x\": load(1) });"),
        ("range", "let load = |x: u8| x; for i in 0..load(3) { use_it(i); }"),
        ("rest", "let load = |x: u8| pick(x); use_it(Arm { n: 1, ..load(1) });"),
        ("comment", "let load = |x: u8| x;\n    // The one above.\n    load(1);"),
        ("two globs", "use crate::other::*; use crate::more::*; load(1);"),
        (
            "module in a function",
            "mod inner { use crate::other::load; fn go() { load(1); } }",
        ),
    ] {
        let src = format!("fn load(x: u8) -> u8 {{ x }}\n\nfn run(all: Vec<fn(u8)>) {{\n    {body}\n}}\n");
        let g = graph(&[("app/src/run.rs", &src)]);
        let hit = g.calls("app.src.run.run");
        assert!(!hit.iter().any(|c| c.ends_with("run.load")), "{what}: {hit:?}");
    }
}

#[test]
fn rust_a_function_is_called_before_its_name_is_taken_and_after_it_is_free() {
    for (what, body) in [
        ("own value", "let load = load(1); use_it(load);"),
        ("before", "load(1); let load = 2; use_it(load);"),
        ("other block", "{ let load = 1; use_it(load); } load(1);"),
        ("other closure", "all.iter().map(|load| 1); load(1);"),
        ("loop source", "for load in load(1) { use_it(load); }"),
        (
            "nested function",
            "let load = 1; fn inner() { load(1); } use_it(load); inner();",
        ),
        ("path in a type", "let x: load::Kind = 1; load(1);"),
        ("super", "mod inner { use super::load; fn go() { load(1); } }"),
        ("super of all", "mod inner { use super::*; fn go() { load(1); } }"),
        ("in a macro", "let a = 1; assert!(load(1) == a, \"load\");"),
    ] {
        let src = format!("fn load(x: u8) -> u8 {{ x }}\n\nfn run(all: Vec<u8>) {{\n    {body}\n}}\n");
        let g = graph(&[("app/src/run.rs", &src)]);
        let all: Vec<&argus_core::EdgeRec> = g
            .res
            .edges
            .iter()
            .filter(|e| e.edge_type == EdgeType::Calls && g.names.get(&e.to).is_some_and(|n| n.ends_with("run.load")))
            .collect();
        assert!(matches!(all.as_slice(), [e] if e.method == "static"), "{what}: {all:?}");
    }
}

/// In every language of the table: `run` calls its parameter or its closure, and
/// `plain` the function of the file.
#[test]
fn other_languages_a_local_value_is_not_a_function_of_the_file() {
    for (path, src, run, plain) in [
        (
            "app/run.c",
            "int load(int x) { return x; }\nint run(int (*load)(int)) { return load(1); }\nint plain(void) { return load(1); }\n",
            "run",
            "plain",
        ),
        (
            "app/run.cpp",
            "int load(int x) { return x; }\nint run() { auto load = [](int x) { return x; }; return load(1); }\nint plain() { return load(1); }\n",
            "run",
            "plain",
        ),
        (
            "app/Run.kt",
            "fun load(x: Int): Int = x\nfun run(load: (Int) -> Int) { load(1) }\nfun plain() { load(1) }\n",
            "run",
            "plain",
        ),
        (
            "app/Run.swift",
            "func load(_ x: Int) -> Int { return x }\nfunc run(load: (Int) -> Int) { load(1) }\nfunc plain() { load(1) }\n",
            "run",
            "plain",
        ),
        (
            "app/Run.scala",
            "object Run {\n  def load(x: Int): Int = x\n  def run(load: Int => Int): Int = load(1)\n  def plain(): Int = load(1)\n}\n",
            "Run.run",
            "Run.plain",
        ),
        (
            "app/Run.cs",
            "class Run {\n  int load(int x) { return x; }\n  int run(System.Func<int, int> load) { return load(1); }\n  int plain() { return load(1); }\n}\n",
            "Run.run",
            "Run.plain",
        ),
        (
            "app/run.dart",
            "int load(int x) { return x; }\nint run(int Function(int) load) { return load(1); }\nint plain() { return load(1); }\n",
            "run",
            "plain",
        ),
        (
            "app/run.lua",
            "local function load(x) return x end\nlocal function run(load) return load(1) end\nlocal function plain() return load(1) end\n",
            "run",
            "plain",
        ),
        (
            "app/run.luau",
            "local function load(x: number) return x end\nlocal function run(load: (number) -> number) return load(1) end\nlocal function plain() return load(1) end\n",
            "run",
            "plain",
        ),
        (
            "app/run.zig",
            "fn load(x: u8) u8 { return x; }\nfn run(all: []const F) void { for (all) |load| { load(1); } }\nfn plain() u8 { return load(1); }\n",
            "run",
            "plain",
        ),
    ] {
        let g = graph(&[(path, src)]);
        let module = path.rsplit_once('.').unwrap().0.replace('/', ".");
        let ends = |edges: Vec<String>| edges.into_iter().filter(|e| e.ends_with(".load")).collect::<Vec<_>>();
        assert_eq!(ends(g.calls(&format!("{module}.{run}"))), [""; 0], "{path}");
        let hit = ends(g.calls(&format!("{module}.{plain}")));
        assert!(matches!(hit.as_slice(), [e] if e.starts_with("static")), "{path}: {hit:?}");
    }
}

/// Lambdas, queries, patterns and setters name values too, so `load` of the file is not
/// called there. `plain` calls it, and so does what a query goes over.
#[test]
fn csharp_and_kotlin_every_name_that_is_given_a_value_hides_the_function() {
    let csharp = [
        "object run(Fs fs) => fs.Select(load => load(1));",
        "object run(Fs fs) => fs.Select(async load => { return load(1); });",
        "object run(Fs fs) => from load in fs select load(1);",
        "object run(Fs fs) => from f in fs let load = f select load(1);",
        "object run(Fs fs) => from f in fs join load in fs on f equals load select load(1);",
        "object run(Fs fs) => from f in fs join g in fs on f equals g into load select load(1);",
        "object run(Fs fs) => from f in fs group f by f into load select load(1);",
        "object run(object x) { switch (x) { case var (load, _): return load(1); } return 0; }",
        "object run(object x) => x switch { var (load, _) => load(1), _ => 0 };",
        "object run(object x) => x is Box { Size: 1 } load ? load(1) : 0;",
    ];
    let kotlin = [
        "fun run(f: (Int) -> Int): Int = when (val load = f) { else -> load(1) }",
        "class Run { var x = 1\n    set(load) { load(1) }\n}",
    ];
    let of_csharp = |body: &str| {
        format!("class Shop {{\n  int load(int x) {{ return x; }}\n  {body}\n  int plain() {{ return load(1); }}\n}}\n")
    };
    let of_kotlin = |body: &str| format!("fun load(x: Int): Int = x\n{body}\nfun plain() {{ load(1) }}\n");
    let callers = |path: &str, src: &str| {
        let g = graph(&[(path, src)]);
        let last = |id: &String| g.names[id].rsplit('.').next().unwrap_or("").to_string();
        let calls = g.res.edges.iter().filter(|e| e.edge_type == EdgeType::Calls);
        let mut found: Vec<String> = calls
            .filter(|e| g.names.contains_key(&e.to) && last(&e.to) == "load")
            .map(|e| format!("{} {}", e.method, last(&e.from)))
            .collect();
        found.sort();
        found
    };
    for body in csharp {
        assert_eq!(callers("app/Shop.cs", &of_csharp(body)), ["static plain"], "{body}");
    }
    for body in kotlin {
        assert_eq!(callers("app/Shop.kt", &of_kotlin(body)), ["static plain"], "{body}");
    }
    let over = of_csharp("object run() => from f in load(1) let g = load(f) select f;");
    assert_eq!(callers("app/Shop.cs", &over), ["static plain", "static run"]);
    let subject = of_kotlin("fun run(): Int = when (val x = load(1)) { else -> x }");
    assert_eq!(callers("app/Shop.kt", &subject), ["static plain", "static run"]);
}

/// `NAME` is called behind a colon, two points or a comment, which make it no member. Where
/// it is a parameter that is called, else the function.
#[test]
fn other_languages_only_the_sign_of_a_member_makes_a_member() {
    for (path, src, uses) in [
        (
            "app/run.c",
            "int load(int x) { return x; }\nint run(int a, int (*NAME)(int)) { BODY }\n",
            &[
                "return a ? 0 : load(1);",
                "switch (a) { case 1: load(1); }",
                "out: load(1);",
                "// The last one.\n load(1);",
            ][..],
        ),
        (
            "app/run.cpp",
            "int load(int x) { return x; }\nint run(int a, int (*NAME)(int)) { BODY }\n",
            &["return a ? 0 : load(1);", "for (auto x : load(1)) { use(x); }"],
        ),
        (
            "app/Run.cs",
            "class Run {\n  int load(int x) { return x; }\n  int run(int a, System.Func<int, int> NAME) { BODY }\n}\n",
            &[
                "return a > 1 ? 0 : load(1);",
                "return use(n: load(1));",
                "switch (a) { case 1: load(1); break; }",
                "return all[1..load(3)];",
                "int[] all = [..load(3)];",
            ],
        ),
        (
            "app/Run.kt",
            "fun load(x: Int): Int = x\nfun run(a: Int?, NAME: (Int) -> Int) { BODY }\n",
            &[
                "use(a ?: load(1))",
                "for (i in 0..load(3)) use(i)",
                "// The last one.\n load(1)",
            ],
        ),
        (
            "app/Run.swift",
            "func load(_ x: Int) -> Int { return x }\nfunc run(a: Bool, NAME: (Int) -> Int) { BODY }\n",
            &[
                "use(a ? 0 : load(1))",
                "use(n: load(1))",
                "use([\"a\": load(1)])",
                "for i in 0...load(3) { use(i) }",
            ],
        ),
        (
            "app/Run.scala",
            "object Run {\n  def load(x: Int): Int = x\n  def run(a: Int, NAME: Int => Int) = { BODY }\n}\n",
            &["1 :: load(1) :: Nil", "all ::: load(1)"],
        ),
        (
            "app/run.dart",
            "int load(int x) { return x; }\nvoid run(bool a, int Function(int) NAME) { BODY }\n",
            &["use(a ? 0 : load(1));", "use(n: load(1));", "use([...load(1)]);"],
        ),
        (
            "app/run.lua",
            "local function load(x) return x end\nlocal function run(a, NAME) BODY end\n",
            &["return a .. load(1)", "::top:: load(1)", "-- The last one.\n load(1)"],
        ),
        (
            "app/run.luau",
            "local function load(x: number) return x end\nlocal function run(a, NAME) BODY end\n",
            &["return a .. load(1)"],
        ),
        (
            "app/run.zig",
            "fn load(x: usize) usize { return x; }\nfn run(all: []const F) void { for (all) |NAME| { BODY } }\n",
            &["for (0..load(3)) |i| { use(i); }"],
        ),
    ] {
        for used in uses {
            let calls = |name: &str| {
                let g = graph(&[(path, &src.replace("NAME", name).replace("BODY", used))]);
                let ends = |id: &String, end: &str| g.names.get(id).is_some_and(|name| name.ends_with(end));
                let calls = g.res.edges.iter().filter(|e| e.edge_type == EdgeType::Calls);
                let found = calls.filter(|e| ends(&e.from, ".run") && ends(&e.to, ".load"));
                found.map(|e| e.method.clone()).collect::<Vec<_>>()
            };
            assert_eq!(calls("load"), [""; 0], "{path}: {used}");
            assert_eq!(calls("other"), ["static"], "{path}: {used}");
        }
    }
}

/// `b.` and below it `load(2)`: the method of what `b` is, and not a function that a bare
/// name would call.
#[test]
fn a_point_at_the_end_of_a_line_goes_on_with_the_next_one() {
    for (path, run, src) in [
        (
            "app/run.go",
            "app.run.run",
            "package app\n\ntype Builder struct{}\n\nfunc (b Builder) from(x int) Builder { return b }\nfunc (b Builder) load(x int) int { return x }\n\nfunc from(x int) int { return x }\nfunc load(x int) int { return x }\n\nfunc run(b Builder) int {\n\treturn b.\n\t\tfrom(1).\n\t\tload(2)\n}\n",
        ),
        (
            "app/Run.java",
            "app.Run.Run.run",
            "package app;\nclass Builder { Builder from(int x) { return this; } int load(int x) { return x; } }\nclass Run {\n  int load(int x) { return x; }\n  int run(Builder b) {\n    return b.\n      from(1).\n      load(2);\n  }\n}\n",
        ),
        (
            "app/Run.cs",
            "app.Run.Run.run",
            "class Builder { public Builder from(int x) { return this; } public int load(int x) { return x; } }\nclass Run {\n  int load(int x) { return x; }\n  int run(Builder b) {\n    return b.\n      from(1).\n      load(2);\n  }\n}\n",
        ),
        (
            "app/Run.kt",
            "app.Run.run",
            "package app\nclass Builder {\n  fun from(x: Int): Builder = this\n  fun load(x: Int): Int = x\n}\nfun load(x: Int): Int = x\nfun run(b: Builder): Int {\n  return b.\n    from(1).\n    load(2)\n}\n",
        ),
    ] {
        let found = graph(&[(path, src)]).calls(run);
        let ends = |call: &String, end: &str| call.starts_with("static ") && call.ends_with(end);
        assert!(
            matches!(found.as_slice(), [a, b] if ends(a, ".Builder.from") && ends(b, ".Builder.load")),
            "{path}: {found:?}"
        );
    }
    // What `b` is stands nowhere: the function of the package is not certain either.
    let src = "package app\n\nfunc load(x int) int { return x }\n\nfunc run() int {\n\tb := lib.New()\n\treturn b.\n\t\tload(2)\n}\n";
    let found = graph(&[("app/run.go", src)]).calls("app.run.run");
    assert!(!found.iter().any(|call| call.starts_with("static")), "{found:?}");
}

// ---------------------------------------------------------------------------
// TypeScript and JavaScript: names that are handed over
// ---------------------------------------------------------------------------

/// As [`PY_PLACES`].
const TS_PLACES: [(&str, &str, bool); 9] = [
    ("plain", "function run(out) { USE(NAME) }\n", true),
    ("imported", "function run(out) { USE(LIB) }\n", true),
    ("a parameter", "function run(out, NAME) { USE(NAME) }\n", false),
    (
        "a local",
        "function run(out) { const NAME = out.pick(); USE(NAME) }\n",
        false,
    ),
    (
        "a parameter called like the import",
        "function run(out, LIB) { USE(LIB) }\n",
        false,
    ),
    (
        "a local called like the import",
        "function run(out) { const { LIB } = out; USE(LIB) }\n",
        false,
    ),
    (
        "bound in the function around",
        "function run(out, NAME) { function inner() { USE(NAME) } return inner }\n",
        false,
    ),
    // Bound for a part of the function only: elsewhere it is the symbol.
    (
        "an arrow function with that parameter",
        "function run(out) { out.sort(NAME => NAME.age); USE(NAME) }\n",
        true,
    ),
    (
        "a variable of another block",
        "function run(out) { if (out) { const NAME = 1 } USE(NAME) }\n",
        true,
    ),
];

const TS_OTHER: &str = "export class Item {}\nexport function shared(req, res) { return 1 }\nexport default shared\n";
const TS_HEAD: &str = "import express from 'express'\nimport { Item, shared } from './other'\nconst app = express()\nfunction load(req, res) { return 1 }\nclass Order {}\n";

#[test]
fn script_a_name_handed_over_means_what_it_means_when_called() {
    for (using, name, lib) in [
        ("app.use('/api', ", "load", "shared"),
        ("out.query(", "Order", "Item"),
        ("out.map(", "load", "shared"),
    ] {
        for (what, body, is_symbol) in TS_PLACES {
            let is_lib = body.contains("USE(LIB)");
            let body = body.replace("USE(", using).replace("NAME", name).replace("LIB", lib);
            let g = graph(&[("app/other.ts", TS_OTHER), ("app/run.ts", &format!("{TS_HEAD}{body}"))]);
            let expected = match (is_symbol, is_lib) {
                (false, _) => vec![],
                (true, true) => vec![format!("static app.other.{lib}")],
                (true, false) => vec![format!("static app.run.{name}")],
            };
            assert_eq!(
                g.edges(EdgeType::References, "app.run.run"),
                expected,
                "{using}: {what}"
            );
            assert_eq!(
                g.edges(EdgeType::References, "app.run.run.inner"),
                [""; 0],
                "{using}: {what}"
            );
        }
    }
}

#[test]
fn script_a_route_belongs_to_the_handler_that_is_in_reach() {
    for (what, body, is_symbol) in TS_PLACES {
        let is_lib = body.contains("USE(LIB)");
        let body = body
            .replace("USE(", "app.get('/x', ")
            .replace("NAME", "load")
            .replace("LIB", "shared");
        let g = graph(&[("app/other.ts", TS_OTHER), ("app/run.ts", &format!("{TS_HEAD}{body}"))]);
        let expected = match (is_symbol, is_lib) {
            (true, true) => "static app.other.shared",
            (true, false) => "static app.run.load",
            // A variable: what is known is who registers the route.
            (false, _) if body.contains("inner") => "static app.run.run.inner",
            (false, _) => "static app.run.run",
        };
        assert_eq!(g.handlers(), [expected], "{what}");
    }
}

#[test]
fn script_a_handler_is_found_under_the_name_it_is_written_with() {
    for (what, body, expected) in [
        (
            "another name",
            "function run() { const start = load; app.get('/x', start) }",
            "static app.run.load",
        ),
        (
            "a function of another block",
            "function run(a) { if (a) { function load() {} } app.get('/x', load) }",
            "static app.run.load",
        ),
        (
            "a function in the function",
            "function run() { function load() {} app.get('/x', load) }",
            "static app.run.run.load",
        ),
        (
            "a module",
            "import * as other from './other'\nfunction run() { app.get('/x', other.shared) }",
            "static app.other.shared",
        ),
        (
            "a parameter called like the module",
            "import * as other from './other'\nfunction run(other) { app.get('/x', other.shared) }",
            "static app.run.run",
        ),
        (
            "a default export",
            "import handle from './other'\nfunction run() { app.get('/x', handle) }",
            "static app.other.shared",
        ),
        // It can be another function when the route is registered.
        (
            "a function that is replaced",
            "let swap = () => 1\nfunction patch(o) { swap = o }\nfunction run() { app.get('/x', swap) }",
            "inferred app.run.swap",
        ),
        (
            "a method of a class",
            "class Repo { static list() {} }\nfunction run() { app.get('/x', Repo.list) }",
            "static app.run.Repo.list",
        ),
        // A class is not what handles a route, and neither is a library.
        (
            "a class",
            "function run() { app.get('/x', Order) }",
            "static app.run.run",
        ),
        (
            "a library",
            "import { json } from 'body-parser'\nfunction run() { app.get('/x', json) }",
            "static app.run.run",
        ),
        (
            "a function that is written there",
            "function run() { app.get('/x', (load) => load.end()) }",
            "static app.run.run.GET_x",
        ),
    ] {
        let g = graph(&[
            ("app/other.ts", TS_OTHER),
            ("app/run.ts", &format!("{TS_HEAD}{body}\n")),
        ]);
        assert_eq!(g.handlers(), [expected], "{what}");
    }
}

#[test]
fn script_an_attribute_takes_the_function_that_is_in_reach() {
    let head = "import { shared } from './other'\nfunction load() { return 1 }\n";
    for (body, expected) in [
        (
            "function Run() { return <a onClick={load} /> }",
            &["static app.run.load"][..],
        ),
        (
            "function Run() { return <a onClick={shared} /> }",
            &["static app.other.shared"],
        ),
        ("function Run({ load }) { return <a onClick={load} /> }", &[]),
        ("function Run({ shared }) { return <a onClick={shared} /> }", &[]),
        (
            "function Run(p) { p.sort(load => load.age); return <a onClick={load} /> }",
            &["static app.run.load"],
        ),
    ] {
        let g = graph(&[("app/other.ts", TS_OTHER), ("app/run.tsx", &format!("{head}{body}\n"))]);
        assert_eq!(g.edges(EdgeType::References, "app.run.Run"), expected, "{body}");
    }
}

#[test]
fn script_a_table_object_is_the_imported_one_when_nothing_hides_it() {
    let tables = "import { pgTable, serial } from 'drizzle-orm/pg-core'\nexport const users = pgTable('people', { id: serial('id') })\n";
    let head = "import { eq } from 'drizzle-orm'\nimport { users } from './tables'\n";
    for (what, body, reads) in [
        ("plain", "function run(db) { return db.select().from(users) }", true),
        (
            "a parameter",
            "function run(db, users) { return db.select().from(users) }",
            false,
        ),
        (
            "a local",
            "function run(db) { const users = db.pick(); return db.select().from(users) }",
            false,
        ),
        (
            "bound in the function around",
            "function outer(users) { function run(db) { return db.select().from(users) } return run }",
            false,
        ),
        (
            "a function called like it",
            "function run(db) { function users() {} return db.select().from(users) }",
            false,
        ),
        (
            "an arrow function with that parameter",
            "function run(db, a) { a.map(users => users.id); return db.select().from(users) }",
            true,
        ),
    ] {
        let g = graph(&[("app/tables.ts", tables), ("app/run.ts", &format!("{head}{body}\n"))]);
        let found =
            g.edges(EdgeType::ReadsFrom, "app.run.run").len() + g.edges(EdgeType::ReadsFrom, "app.run.outer.run").len();
        assert_eq!(found, usize::from(reads), "{what}");
    }
}

#[test]
fn script_a_call_like_one_of_drizzle_is_certain_when_its_import_leads_to_a_table() {
    let tables = "import { pgTable, serial } from 'drizzle-orm/pg-core'
export const users = pgTable('people', { id: serial('id') })
export const teams = new Map()
export const rows = createTable('rows')
";
    let head = "import { eq } from './operators'\nimport { users, teams } from './tables'\n";
    for (what, body, expected) in [
        (
            "a read",
            "function run(db) { return db.select().from(users).where(eq(users.id, 1)) }",
            &["static READS_FROM people"][..],
        ),
        (
            "writes",
            "function run(db) { db.insert(users).values({}); db.delete(users) }",
            &["static WRITES_TO people"],
        ),
        (
            "a parameter",
            "function run(db, users) { return db.select().from(users) }",
            &[],
        ),
        (
            "an object that is no table",
            "function run(db) { return db.select().from(teams) }",
            &[],
        ),
        (
            "another call",
            "function run(cache) { cache.delete(users); return Array.from(users) }",
            &[],
        ),
        // `users` is a property there, and not what the file imports.
        (
            "a query by a name",
            "function run(db) { return db.query.users.findMany() }",
            &["inferred READS_FROM people"],
        ),
    ] {
        let g = graph(&[("app/tables.ts", tables), ("app/run.ts", &format!("{head}{body}\n"))]);
        let table = |id: &str| {
            g.res
                .nodes
                .iter()
                .find(|n| n.id == id)
                .map_or("?", |n| n.name.as_str())
                .to_string()
        };
        let uses = g
            .res
            .edges
            .iter()
            .filter(|e| matches!(e.edge_type, EdgeType::ReadsFrom | EdgeType::WritesTo));
        let found: Vec<String> = uses
            .map(|e| format!("{} {} {}", e.method, e.edge_type, table(&e.to)))
            .collect();
        assert_eq!(found, expected, "{what}");
    }
}

#[test]
fn script_a_table_belongs_to_the_model_class_that_is_in_reach() {
    let other = "import { Model } from 'sequelize'\nexport class Item extends Model {}\n";
    let head = "import { Item } from './other'\nclass Order {}\n";
    for (what, body, owner) in [
        ("plain", "Order.init({}, { tableName: 'orders' })", "app.run.Order"),
        ("imported", "Item.init({}, { tableName: 'orders' })", "app.other.Item"),
        (
            "a parameter",
            "function run(Order) { Order.init({}, { tableName: 'orders' }) }",
            "app.run.run",
        ),
        (
            "a class of another function",
            "function a() { class Item {} }\nfunction run() { Item.init({}, { tableName: 'orders' }) }",
            "app.other.Item",
        ),
    ] {
        let g = graph(&[("app/other.ts", other), ("app/run.ts", &format!("{head}{body}\n"))]);
        for who in ["app.run", "app.run.run", "app.run.Order", "app.other.Item"] {
            let writes = g.edges(EdgeType::WritesTo, who).len();
            assert_eq!(writes, usize::from(who == owner), "{what}: {who}");
        }
    }
}
