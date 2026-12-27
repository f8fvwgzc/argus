//! Projects with which the linking of names once took for ever, or ended the whole program.
//! Every name here is invented.

use argus_core::{EdgeType, ResolveInput, Resolved};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

type Files = Vec<(String, String)>;

fn files(all: &[(&str, &str)]) -> Files {
    all.iter()
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .collect()
}

fn each(n: usize, file: impl Fn(usize) -> (String, String)) -> Files {
    (0..n).map(file).collect()
}

fn read(files: &Files) -> ResolveInput {
    let mut input = ResolveInput::default();
    for (path, text) in files {
        let parsed = argus_index::parse_file(path, "shop", text.as_bytes(), "h");
        let parsed = parsed.unwrap().unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
        input.schema.extend(parsed.schema);
    }
    input
}

/// The links of a project, on a thread of its own: one that never ends cannot be stopped.
fn link(project: &str, files: Files) -> (ResolveInput, Resolved) {
    let (tell, told) = channel();
    std::thread::spawn(move || {
        let input = read(&files);
        let resolved = argus_resolve::resolve(&input);
        let _ = tell.send((input, resolved));
    });
    let linked = told.recv_timeout(Duration::from_secs(40));
    linked.unwrap_or_else(|_| panic!("not linked to the end: {project}"))
}

/// `from > to (how sure)` for each call.
fn calls((input, resolved): &(ResolveInput, Resolved)) -> Vec<String> {
    let name = |id: &str| {
        let s = input.symbols.iter().find(|s| s.id == id).expect("a symbol");
        s.name.clone()
    };
    let calls = resolved.edges.iter().filter(|e| e.edge_type == EdgeType::Calls);
    let mut found: Vec<String> = calls
        .map(|e| format!("{} > {} ({})", name(&e.from), name(&e.to), e.method))
        .collect();
    found.sort();
    found
}

/// How long the linking alone takes.
fn time(files: &Files) -> f64 {
    let input = read(files);
    let start = Instant::now();
    assert!(!argus_resolve::resolve(&input).edges.is_empty());
    start.elapsed().as_secs_f64()
}

/// Whether `of` is below `most` in one of four tries: other work on the machine can get in between.
fn is_below(most: f64, of: impl Fn() -> f64) -> bool {
    (0..4).any(|_| of() < most)
}

const API: &str = "import axios from \"axios\";\nconst api = axios.create({ baseURL: \"/api\" });\n\
                   api.interceptors.request.use((c) => c);\nexport default api;\n";
const BASE: &str = r#"{ "compilerOptions": { "baseUrl": "./src" } }"#;

#[test]
fn a_file_that_takes_a_name_from_itself_is_linked() {
    let orders = "import { total } from \"./total\";\nexport function order() { return total(); }\n";
    let total = "export function total() { return 1; }\n";
    let shop = |more: &[(&str, &str)]| {
        let mut all = files(more);
        all.extend(files(&[("src/orders.ts", orders), ("src/total.ts", total)]));
        all
    };
    let firebase = "import { initializeApp } from \"firebase/app\";\nexport const app = initializeApp({});\n\
                    export const db = app.store();\n";
    for (project, files) in [
        (
            "a client in a file that has the name of its library",
            shop(&[("tsconfig.json", BASE), ("src/axios.ts", API)]),
        ),
        (
            "the same in JavaScript",
            shop(&[("jsconfig.json", BASE), ("src/axios.js", API)]),
        ),
        (
            "a library with a folder",
            shop(&[("tsconfig.json", BASE), ("src/firebase/app.js", firebase)]),
        ),
        (
            "a package that imports itself by its name",
            shop(&[
                ("package.json", r#"{ "private": true, "workspaces": ["packages/*"] }"#),
                (
                    "packages/api/package.json",
                    r#"{ "name": "@shop/api", "main": "index.ts" }"#,
                ),
                (
                    "packages/api/index.ts",
                    "import { api } from \"@shop/api\";\nexport const api = api.create();\napi.get(\"/a\");\n",
                ),
            ]),
        ),
        (
            "two values that are made of each other",
            shop(&[
                (
                    "src/a.ts",
                    "import { b } from \"./b\";\nexport const a = b.with();\na.run();\n",
                ),
                (
                    "src/b.ts",
                    "import { a } from \"./a\";\nexport const b = a.with();\nb.run();\n",
                ),
            ]),
        ),
    ] {
        assert_eq!(calls(&link(project, files)), ["order > total (static)"], "{project}");
    }
}

#[test]
fn two_files_of_python_that_take_a_value_from_each_other_are_linked() {
    let project = files(&[
        (
            "shop/__init__.py",
            "from shop.web import api\n\napp = api.make()\n\n\ndef start():\n    return app.run()\n",
        ),
        (
            "shop/web.py",
            "from shop import app\n\napi = app.make()\n\n\ndef total():\n    return 1\n\n\ndef order():\n    return total() + api.run()\n",
        ),
    ]);
    let found = calls(&link("a package and its module", project));
    assert!(found.contains(&"order > total (static)".to_string()), "{found:?}");
}

#[test]
fn classes_with_many_ways_to_a_base_are_linked() {
    // Each of a layer has all of the layer above as its bases.
    let layers = |wide: usize, deep: usize| {
        let bases = |layer: usize| {
            let above = (0..wide).map(|i| format!("C{}_{i}", layer - 1));
            if layer == 0 {
                String::new()
            } else {
                above.collect::<Vec<_>>().join(", ")
            }
        };
        let class = |layer: usize, i: usize| format!("class C{layer}_{i}({}):\n    pass\n\n\n", bases(layer));
        let classes: String = (0..deep)
            .flat_map(|layer| (0..wide).map(move |i| (layer, i)))
            .map(|(layer, i)| class(layer, i))
            .collect();
        format!("class Root:\n    def known(self):\n        pass\n\n\n{classes}")
            .replace("class C0_0()", "class C0_0(Root)")
    };
    let use_it =
        "from app.models import C3_0, C9_0\n\n\ndef run(c: C3_0):\n    c.known()\n    c.unknown()\n    C9_0().missing()\n";
    let project = vec![
        ("app/models.py".to_string(), layers(8, 10)),
        ("app/run.py".to_string(), use_it.to_string()),
    ];
    let found = calls(&link("ten layers of classes", project));
    assert!(found.contains(&"run > known (static)".to_string()), "{found:?}");

    // Nobody can write this, but it can stand in a file that is not finished.
    let names: Vec<String> = (0..12).map(|i| format!("A{i}")).collect();
    let circle: String = names
        .iter()
        .map(|name| {
            let others: Vec<&str> = names
                .iter()
                .filter(|other| *other != name)
                .map(String::as_str)
                .collect();
            format!(
                "class {name}({}):\n    def own_{name}(self):\n        self.missing()\n\n\n",
                others.join(", ")
            )
        })
        .collect();
    let project = vec![
        ("app/models.py".to_string(), circle),
        (
            "app/run.py".to_string(),
            "from app.models import A3\n\n\ndef run(a: A3):\n    a.missing()\n    a.own_A7()\n".to_string(),
        ),
    ];
    let found = calls(&link("classes that are all bases of each other", project));
    assert!(found.contains(&"run > own_A7 (static)".to_string()), "{found:?}");
}

#[test]
fn settings_that_all_extend_each_other_are_followed() {
    let n = 12;
    let mut project = each(n, |i| {
        let others: Vec<String> = (0..n)
            .filter(|j| *j != i)
            .map(|j| format!("\"./tsconfig.{j}.json\""))
            .collect();
        (
            format!("tsconfig.{i}.json"),
            format!("{{ \"extends\": [{}] }}", others.join(", ")),
        )
    });
    project.extend(files(&[
        (
            "tsconfig.json",
            r#"{ "extends": "./tsconfig.0.json", "compilerOptions": { "paths": { "@/*": ["./src/*"] } } }"#,
        ),
        ("src/total.ts", "export function total() { return 1; }\n"),
        (
            "src/order.ts",
            "import { total } from \"@/total\";\nexport function order() { return total(); }\n",
        ),
    ]));
    assert_eq!(
        calls(&link("settings in a circle", project)),
        ["order > total (static)"]
    );
}

#[test]
fn many_types_of_one_name_are_linked_in_time() {
    // A collection of exercises: each file has its own `ListNode`.
    let exercises = |name: fn(usize) -> String| {
        each(200, |i| {
            let node = name(i);
            let text = format!(
                "public class {node} {{\n    public int val;\n    public {node} next;\n}}\n\n\
                 public class Solution{i} {{\n    public {node} Turn({node} head) {{\n        \
                 {node} last = null;\n        return last;\n    }}\n}}\n"
            );
            (format!("Exercise{i}/Solution.cs"), text)
        })
    };
    let (one, own) = (exercises(|_| "ListNode".into()), exercises(|i| format!("ListNode{i}")));
    assert!(is_below(25.0, || time(&one) / time(&own)));
}

#[test]
fn a_file_that_hands_on_a_thousand_others_is_looked_through_once_for_each_name() {
    // `uses` files take each model from the index.
    let project = |uses: usize| {
        let n = 400;
        let model = |i: usize| (format!("src/m{i}.ts"), format!("export function f{i}() {{}}\n"));
        let mut all = each(n, model);
        all.extend(each(20 * uses, |k| {
            let names: Vec<String> = (0..20).map(|i| format!("f{}", 20 * (k % 20) + i)).collect();
            let calls: String = names.iter().map(|f| format!("  {f}();\n")).collect();
            let import = format!("import {{ {} }} from \"./index\";\n", names.join(", "));
            (
                format!("src/u{k}.ts"),
                format!("{import}export function u{k}() {{\n{calls}}}\n"),
            )
        }));
        let lines: String = (0..n).map(|i| format!("export * from \"./m{i}\";\n")).collect();
        all.push(("src/index.ts".into(), lines));
        all
    };
    let (few, many) = (project(1), project(12));
    assert!(is_below(6.0, || time(&many) / time(&few)));
}

#[test]
fn the_names_of_a_workspace_are_placed_once() {
    let project = |n: usize| {
        let path = |i: usize| format!("\"@shop/l{i}\": [\"libs/l{i}/src/index.ts\"]");
        let paths: Vec<String> = (0..n).map(path).collect();
        let base = format!(
            "{{ \"compilerOptions\": {{ \"baseUrl\": \".\", \"paths\": {{ {} }} }} }}",
            paths.join(", ")
        );
        let mut all = files(&[("tsconfig.base.json", &base)]);
        for i in 0..n {
            let own = "{ \"extends\": \"../../tsconfig.base.json\" }";
            all.push((format!("libs/l{i}/tsconfig.json"), own.into()));
            for kind in ["lib", "spec"] {
                let own = "{ \"extends\": \"./tsconfig.json\" }";
                all.push((format!("libs/l{i}/tsconfig.{kind}.json"), own.into()));
            }
            let f = (i + 1) % n;
            let text = format!("import {{ f{f} }} from \"@shop/l{f}\";\nexport function f{i}() {{ return f{f}(); }}\n");
            all.push((format!("libs/l{i}/src/index.ts"), text));
        }
        all
    };
    let (short, long) = (project(60), project(240));
    assert!(is_below(8.0, || time(&long) / time(&short)));
}
