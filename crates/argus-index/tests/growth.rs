//! A file that is four times as long takes about four times as long to read.
//! Generated files (a client, a parser table, a bundle) have thousands of
//! functions, comments or chained calls, where four times can become sixteen.

use argus_core::SymbolRec;
use argus_index::wording::wording;
use std::time::{Duration, Instant};

type Make = fn(usize) -> String;

fn each(n: usize, line: impl Fn(usize) -> String) -> String {
    (0..n).map(line).collect()
}

/// What grows, the extension, how many of it the short file has, and the file.
type Shape = (&'static str, &'static str, usize, Make);

const SHAPES: &[Shape] = &[
    ("a chain of calls", "rs", 2000, |n| {
        format!("fn f() {{ a{}; }}\n", ".b(1)".repeat(n))
    }),
    ("a chain of calls", "rb", 2000, |n| {
        format!("def f\n a{}\nend\n", ".b(1)".repeat(n))
    }),
    ("blank lines", "groovy", 2000, |n| {
        format!("def a = 1\n{}def b = 2\n", "\n".repeat(n))
    }),
    ("statements without a semicolon", "groovy", 2000, |n| {
        each(n, |i| format!("def a{i} = b(1)\n"))
    }),
    ("attributes on the line of their function", "rs", 2000, |n| {
        each(n, |i| format!("#[a] fn f{i}() {{}}\n"))
    }),
    ("ends of comments that start nowhere", "rs", 2000, |n| {
        each(n, |i| format!("x */\nfn f{i}() {{}}\n"))
    }),
    ("comments that give a reason", "rs", 8000, |n| {
        each(n, |i| format!("// NOTE: why\nfn f{i}() {{}}\n"))
    }),
    ("functions in a function", "py", 2000, |n| {
        let inner = each(n, |i| format!("    v{i} = 1\n    def g{i}():\n        return v{i}\n"));
        format!("def f():\n{inner}")
    }),
    ("names in one assignment", "py", 1000, |n| {
        format!(
            "{} = g({})\n",
            each(n, |i| format!("a{i},")),
            each(n, |i| format!("b{i},"))
        )
    }),
    ("calls of what a long function hands back", "py", 250, |n| {
        let body = each(n, |i| format!("    x{i} = 1\n"));
        let calls = each(n, |i| format!("    y{i} = make()\n    y{i}()\n"));
        format!("def make():\n    def h(): pass\n{body}    return h\n\ndef f():\n{calls}")
    }),
    ("global names", "py", 4000, |n| {
        format!("def f():\n{}", each(n, |i| format!("    global a{i}\n    a{i} = 1\n")))
    }),
    ("functions in a function", "ts", 2000, |n| {
        let inner = each(n, |i| format!("const v{i} = g();\nfunction g{i}() {{ return v{i} }}\n"));
        format!("function f() {{\n{inner}}}\n")
    }),
    ("names in one pattern", "ts", 500, |n| {
        let names = each(n, |i| format!("a{i},"));
        let values = each(n, |i| format!("b{i},"));
        format!("const {{ {names} }} = g({values})\n")
    }),
    ("constants in one pattern", "ts", 500, |n| {
        let names = each(n, |i| format!("a{i},"));
        let values = each(n, |i| format!("'b{i}',"));
        format!("export const {{ {names} }} = g({values})\n")
    }),
    ("calls of what a long function hands back", "ts", 250, |n| {
        let body = each(n, |i| format!("const x{i} = 1;\n"));
        let calls = each(n, |i| format!("const y{i} = make(); y{i}();\n"));
        format!("function make() {{\nfunction h() {{}}\n{body}return h }}\nfunction f() {{\n{calls}}}\n")
    }),
    ("parts of what a function hands back", "ts", 500, |n| {
        let body = each(n, |i| format!("function h{i}() {{}}\n"));
        let keys = each(n, |i| format!("h{i},"));
        let calls = each(n, |i| format!("h{i}();\n"));
        format!("function make() {{\n{body}if (a) {{ return {{ {keys} }} }} }}\nfunction f() {{\nconst {{ {keys} }} = make();\n{calls}}}\n")
    }),
    ("names handed over", "py", 2000, |n| {
        let functions = each(n, |i| format!("def h{i}(): pass\n"));
        let uses = each(n, |i| format!("    v{i} = g()\n    app.add(v{i}, h{i})\n"));
        format!("{functions}def f():\n{uses}")
    }),
    ("routes and their handlers", "ts", 2000, |n| {
        let functions = each(n, |i| format!("function h{i}() {{}}\n"));
        let uses = each(n, |i| format!("app.get('/{i}', h{i});\n"));
        format!("{functions}function f() {{\n{uses}}}\n")
    }),
    ("lines of comments above a function", "ts", 1000, |n| {
        each(n, |i| format!("// const a{i} = 1;\n")) + "function f() {}\n"
    }),
    ("lists that are put behind each other", "py", 400, |n| {
        let apps = each(n, |i| format!("INSTALLED_APPS += ['shop.app{i}']\n"));
        format!("from django.conf import settings\nINSTALLED_APPS = []\n{apps}")
    }),
    ("routes with the paths of one object", "ts", 500, |n| {
        let paths = each(n, |i| format!("a{i}: '/a{i}',\n"));
        let routes = each(n, |i| format!("app.get(P.a{i}, h);\n"));
        format!("const P = {{\n{paths}}};\nconst app = express();\n{routes}")
    }),
    ("statements without a semicolon", "cypher", 2500, |n| {
        each(n, |i| format!("CREATE (:Person {{id: {i}, name: 'n{i}'}})\n"))
    }),
    ("comments in one line", "sql", 10000, |n| {
        format!("{} CREATE TABLE a (b int);\n", "/**/".repeat(n))
    }),
    ("lists in lists in one line", "yaml", 10000, |n| {
        format!("a:\n  {}b\n", "- ".repeat(n))
    }),
    ("brackets that nobody closes", "py", 5000, |n| {
        format!("q = 'select a from b {}'\n", "[a ".repeat(n))
    }),
    ("elements with a name in one line", "html", 2500, |n| {
        each(n, |i| format!("<p id=r{i}>")) + "\n"
    }),
    ("routes in one chain", "ts", 250, |n| {
        let routes = each(n, |i| format!("  .get('/{i}', (c) => c.text('x'))\n"));
        format!("const app = new Hono()\n{routes};\n")
    }),
    ("handlers that are written in their routes", "ts", 400, |n| {
        each(n, |i| {
            format!("app.get('/{i}', async (req, res) => res.json(await load({i})));\n")
        })
    }),
    ("clients that are made of each other", "ts", 400, |n| {
        let clients = each(n, |i| {
            format!(
                "const c{} = c{i}.$extends({{}});\nawait c{i}.order.create({{}});\n",
                i + 1
            )
        });
        format!("const c0 = new PrismaClient();\n{clients}")
    }),
    ("types that are made of each other", "ts", 400, |n| {
        each(n, |i| {
            let (next, more) = (i + 1, i + 2);
            format!("type T{i} = T{next} & T{more};\nfunction f{i}(tx: T{i}) {{ tx.order.create({{}}); }}\n")
        })
    }),
    ("types that lead back to each other", "ts", 50, |n| {
        each(n, |i| {
            let (next, more) = ((i + 1) % n, (i + 7) % n);
            format!("type T{i} = T{next} | T{more} | T{next}[];\nfunction f{i}(x: T{i}) {{ x.run(); }}\n")
        })
    }),
    ("types that lead back to each other", "py", 50, |n| {
        each(n, |i| {
            let (next, more) = ((i + 1) % n, (i + 7) % n);
            format!("T{i} = T{next} | T{more} | list[T{next}]\ndef f{i}(x: T{i}):\n    x.run()\n")
        })
    }),
    ("requests to a server", "ts", 400, |n| {
        let requests = each(n, |i| format!("const r{i} = request(app).get('/{i}');\n"));
        format!("const app = express();\n{requests}")
    }),
    ("addresses in one object", "ts", 500, |n| {
        let addresses = each(n, |i| format!("a{i}: '/{i}',\n"));
        let uses = each(n, |i| format!("const f{i} = () => fetch(URLS.a{i});\n"));
        format!("const URLS = {{\n{addresses}}};\n{uses}")
    }),
    ("an address that gets longer and longer", "ts", 300, |n| {
        let steps = each(n, |i| format!("url += '/{i}'; send(url);\n"));
        format!("function f() {{\nlet url = '/a';\n{steps}return fetch(url); }}\n")
    }),
    ("clients that one long function makes", "ts", 300, |n| {
        let functions = each(n, |i| format!("f{i}: (path) => fetch(base + '/{i}' + path),\n"));
        let clients = each(n, |i| format!("const c{i} = make('/{i}');\nc{i}.get('/a');\n"));
        format!("const make = (base) => ({{\n{functions}get: (path) => fetch(base + path) }});\n{clients}")
    }),
    ("requests of one function", "ts", 300, |n| {
        let requests = each(n, |i| format!("run(() => fetch(path + '/{i}'));\n"));
        let calls = each(n, |i| format!("f('/{i}');\n"));
        format!("function f(path) {{\n{requests}}}\n{calls}")
    }),
    ("requests to what one argument has", "ts", 500, |n| {
        let names = each(n, |i| format!("a{i}: {{ b{i} = '/a' }},"));
        let requests = each(n, |i| format!("fetch(b{i});\n"));
        format!("function f({{ {names} }}) {{\n{requests}}}\n")
    }),
    ("functions that hand an address on", "ts", 400, |n| {
        let functions = each(n, |i| {
            format!("const f{} = (path) => f{i}(path);\nf{i}('/{i}');\n", i + 1)
        });
        format!("const f0 = (path) => fetch(path);\n{functions}")
    }),
    ("addresses that are made of each other", "py", 400, |n| {
        let addresses = each(n, |i| format!("A{} = f'{{A{i}}}/{i}'\n", i + 1));
        let requests = each(n, |i| format!("def f{i}():\n    requests.get(A{i})\n"));
        format!("A0 = '/a'\n{addresses}{requests}")
    }),
    ("functions that are given a server", "ts", 400, |n| {
        each(n, |i| {
            format!("function add{i}(app) {{ app.use('/{i}', b{i}); }}\nadd{i}(app);\n")
        })
    }),
    ("routers in each other", "ts", 400, |n| {
        let routers = each(n, |i| format!("const r{i} = Router();\n"));
        let uses = each(n, |i| format!("r{i}.use('/{i}', r{});\n", i + 1));
        format!("{routers}{uses}")
    }),
    ("variables made of each other", "py", 1000, |n| {
        format!(
            "def f(x0: X):\n{}",
            each(n, |i| format!("    x{} = x{i}.go()\n    x{i}.run()\n", i + 1))
        )
    }),
    ("a variable that is set often", "py", 2000, |n| {
        format!("def f():\n{}", each(n, |_| "    x = X()\n    x.run()\n".to_string()))
    }),
    ("fields and methods of a class", "ts", 1000, |n| {
        let set = each(n, |i| format!("this.a{i} = new A{i}();\n"));
        let methods = each(n, |i| {
            format!("m{i}(): B {{ const x = this.a{i}; x.run(); this.m{i}().go(); }}\n")
        });
        format!("class A {{\nconstructor() {{ {set} }}\n{methods}}}\n")
    }),
    ("variables made of each other", "rs", 1000, |n| {
        let lets = each(n, |i| format!("let x{} = x{i}.go()?;\nx{i}.run();\n", i + 1));
        format!("fn f(x0: X) {{\n{lets}}}\n")
    }),
    ("fields and methods of a type", "rs", 1000, |n| {
        let fields = each(n, |i| format!("a{i}: A{i},\n"));
        let methods = each(n, |i| {
            format!("fn m{i}(&self) -> B {{ let x = &self.a{i}; x.run(); self.m{i}().go(); }}\n")
        });
        format!("struct S {{\n{fields}}}\nimpl S {{\n{methods}}}\n")
    }),
    ("variants and what they hold", "rs", 1000, |n| {
        let variants = each(n, |i| format!("V{i}(A{i}),\n"));
        let arms = each(n, |i| format!("Self::V{i}(x) => x.run(),\n"));
        format!("enum S {{\n{variants}}}\nimpl S {{ fn f(self) {{ match self {{\n{arms}}} }} }}\n")
    }),
    ("imports", "rs", 2000, |n| {
        each(n, |i| {
            format!("use a{i}::{{self, B{i}}};\nfn f{i}(b: B{i}) {{ b.run(); }}\n")
        })
    }),
    ("imports and calls of clients", "ts", 4000, |n| {
        each(n, |i| {
            format!("import {{ a{i} }} from 'm{i}'\nclient.emit('x{i}', 1)\n")
        })
    }),
    ("elements of a component", "vue", 500, |n| {
        let row = |i| format!("<Row v-for=\"a{i} in b\" :key=\"a{i}\" @go=\"f{i}(a{i})\">{{{{ g(a{i}) }}}}</Row>\n");
        let functions = each(n, |i| format!("function f{i}() {{}}\n"));
        format!(
            "<template>\n{}</template>\n<script setup>\n{functions}</script>\n",
            each(n, row)
        )
    }),
    ("elements in each other", "vue", 500, |n| {
        let (start, end) = (each(n, |i| format!("<li v-for=\"a{i} in b\">\n")), "</li>".repeat(n));
        format!("<template>{start}{end}</template>\n")
    }),
    ("markup that never ends", "vue", 4000, |n| {
        format!("<template>\n{}</template>\n", "<p :a=\"b>{{ c <!-- <d \n".repeat(n))
    }),
    ("markup that is no code", "vue", 1000, |n| {
        format!("<template>\n{}</template>\n", "<p :a=\"b c\">{{ d( }}</b>\n".repeat(n))
    }),
    ("functions of the options", "vue", 500, |n| {
        let methods = each(n, |i| {
            format!("f{i}() {{ this.f{}(); g(this.f{i}); this.f{i}.a; }},\n", i + 1)
        });
        format!("<script>\nexport default {{ methods: {{\n{methods}}} }}\n</script>\n")
    }),
    ("blocks of a component", "svelte", 500, |n| {
        let block = |i| {
            format!(
                "{{#each $b as a{i} (a{i}.c)}}<Row {{a{i}}} on:go={{f{i}}}>{{g(a{i})}}</Row>{{:else}}{{d}}{{/each}}\n"
            )
        };
        let functions = each(n, |i| format!("function f{i}() {{ $b = []; }}\n"));
        format!("<script>\nlet b;\n{functions}</script>\n{}", each(n, block))
    }),
    ("blocks in each other", "svelte", 500, |n| {
        let start = each(n, |i| format!("{{#if a{i}}}<p>{{#each b as a{i}}}\n"));
        format!("{start}{}\n", "{/each}</p>{:else}{c}{/if}".repeat(n))
    }),
    ("blocks that never end", "svelte", 2000, |n| {
        "{#each a as b}<p c={d} e={f <!-- {#if g\n".repeat(n)
    }),
    ("blocks that are no code", "svelte", 1000, |n| {
        "{#each a b as c}<p d={e f}>{g(}</b>{/if}\n".repeat(n)
    }),
    ("markup in code", "astro", 500, |n| {
        let row =
            |i| format!("{{a.map((b{i}) => <Row {{b{i}}} c={{f{i}(b{i})}}>{{b{i} && <i>{{b{i}}}</i>}}</Row>)}}\n");
        let functions = each(n, |i| format!("function f{i}() {{}}\n"));
        format!("---\n{functions}---\n{}", each(n, row))
    }),
    ("much markup in one piece of code", "astro", 1000, |n| {
        format!(
            "{{a.map((b) => (<ul>\n{}</ul>))}}\n",
            "<li {b}>{b ? <A/> : <B>{b}</B>}</li>\n".repeat(n)
        )
    }),
    ("markup that never ends", "astro", 4000, |n| {
        "{a.map((b) => <p c={d}><!-- {e\n".repeat(n)
    }),
    ("markup that is no code", "astro", 1000, |n| {
        "{a b}<p c={d e}>{f(}</p>{<g>}\n".repeat(n)
    }),
    ("lines that could end the frontmatter", "astro", 4000, |n| {
        format!("---\nconst a = `\n{}", "---\n\n".repeat(n))
    }),
];

/// What grows for the comparison of all functions of a file with others.
const COMPARED: &[Shape] = &[
    ("functions in one line", "ts", 200, |n| {
        each(n, |i| format!("function f{i}(a){{return a+{i}}}")) + "\n"
    }),
    ("functions of a bundle", "js", 200, |n| {
        each(n, |i| {
            format!(
                "var a{i}=function(b){{return b+{i}}};{}",
                if i % 8 == 7 { "\n" } else { "" }
            )
        })
    }),
    ("exported names", "ts", 500, |n| {
        each(n, |i| {
            format!("function f{i}() {{ return {i}; }}\nexport {{ f{i} }};\n")
        })
    }),
];

fn read(ext: &str, src: &str) -> Duration {
    let start = Instant::now();
    let parsed = argus_index::parse_file(&format!("a.{ext}"), "app", src.as_bytes(), "h");
    assert!(parsed.unwrap().is_some());
    start.elapsed()
}

fn compare(ext: &str, src: &str) -> Duration {
    let path = format!("a.{ext}");
    let file = argus_index::parse_file(&path, "app", src.as_bytes(), "h")
        .unwrap()
        .unwrap();
    let functions: Vec<&SymbolRec> = file.symbols.iter().collect();
    let start = Instant::now();
    assert!(wording(&path, src.as_bytes(), &functions).iter().flatten().count() > 100);
    start.elapsed()
}

#[test]
fn reading_time_grows_like_the_file() {
    grows_like_the_file(SHAPES, read);
}

#[test]
fn the_time_to_compare_functions_grows_like_the_file() {
    grows_like_the_file(COMPARED, compare);
}

fn grows_like_the_file(shapes: &[Shape], time: fn(&str, &str) -> Duration) {
    let mut slow = Vec::new();
    for (what, ext, n, make) in shapes {
        let (short, long) = (make(*n), make(4 * n));
        // Other work on the machine can get in between, so a slow one is tried again.
        let times = || time(ext, &long).as_secs_f64() / time(ext, &short).as_secs_f64();
        let growth = (0..4).map(|_| times()).find(|growth| *growth < 7.0);
        if growth.is_none() {
            slow.push(format!("{ext}: {what}"));
        }
    }
    assert!(
        slow.is_empty(),
        "four times as long takes seven times or more: {slow:#?}"
    );
}
