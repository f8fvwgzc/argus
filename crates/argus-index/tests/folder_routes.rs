//! Routes that come from the folder a file is in (Next.js, SvelteKit) or from a router
//! that another file puts under a path, from the files to the endpoints, and which of
//! them a request goes to. Every name here is invented.

use argus_core::{EdgeType, NodeLabel, ResolveInput, Resolved};

const NEXT: (&str, &str) = (
    "package.json",
    r#"{ "dependencies": { "next": "16.0.0", "react": "19" } }"#,
);

struct Repo {
    input: ResolveInput,
    resolved: Resolved,
}

fn read(files: &[(&str, &str)]) -> Repo {
    let mut input = ResolveInput::default();
    for (path, src) in files {
        let service = path.split_once('/').map_or("shop", |(first, _)| first);
        let parsed = argus_index::parse_file(path, service, src.as_bytes(), "h");
        let parsed = parsed.unwrap().unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols);
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
        input.schema.extend(parsed.schema);
    }
    let resolved = argus_resolve::resolve(&input);
    // The order in which the store gives the records changes nothing.
    let mut turned = input.clone();
    turned.files.reverse();
    turned.symbols.reverse();
    turned.calls.reverse();
    turned.imports.reverse();
    turned.facts.reverse();
    let again = argus_resolve::resolve(&turned);
    assert_eq!((&resolved.nodes, &resolved.edges), (&again.nodes, &again.edges));
    Repo { input, resolved }
}

impl Repo {
    /// A symbol as `file name`, the module as the file alone.
    fn symbol(&self, id: &str) -> String {
        let s = self.input.symbols.iter().find(|s| s.id == id).expect("a symbol");
        match s.kind.as_str() {
            "module" => s.file_path.clone(),
            _ => format!("{} {}", s.file_path, s.name),
        }
    }

    /// The endpoint of an id, with the file that has it.
    fn endpoint(&self, id: &str) -> String {
        let is_it = |n: &&argus_core::NodeRec| n.label == NodeLabel::ApiEndpoint && n.id == id;
        let n = self.resolved.nodes.iter().find(is_it).expect("an endpoint");
        match n.file_path.as_str() {
            "" => format!("unresolved {}", n.name),
            file => format!("{} in {file}", n.name),
        }
    }

    /// `METHOD route < handler`, with `?` in front of what is a guess.
    fn routes(&self) -> Vec<String> {
        let exposed = self
            .resolved
            .edges
            .iter()
            .filter(|e| e.edge_type == EdgeType::ExposesApi);
        let mut found: Vec<String> = exposed
            .map(|e| {
                let name = self.endpoint(&e.to);
                let route = name.split(" in ").next().unwrap();
                let sure = if e.method == "static" { "" } else { "?" };
                format!("{sure}{route} < {}", self.symbol(&e.from))
            })
            .collect();
        found.sort();
        found
    }

    /// `who > endpoint` of every request.
    fn requests(&self) -> Vec<String> {
        let called = self.resolved.edges.iter().filter(|e| e.edge_type == EdgeType::CallsApi);
        let mut found: Vec<String> = called
            .map(|e| format!("{} > {}", self.symbol(&e.from), self.endpoint(&e.to)))
            .collect();
        found.sort();
        found
    }
}

/// The routes of one file in a project of Next.js.
fn in_next(path: &str, src: &str) -> Vec<String> {
    read(&[NEXT, (path, src)]).routes()
}

const GET: &str = "export async function GET() { return Response.json([]); }\n";

// ---------------------------------------------------------------------------
// What a file exports
// ---------------------------------------------------------------------------

#[test]
fn every_exported_method_is_a_route_with_its_function() {
    let src = r#"
import { NextResponse } from "next/server";
export const dynamic = "force-dynamic";
export async function GET(request: Request) { return NextResponse.json(find()); }
export const POST = async (request: Request) => { save(); };
async function HEAD() {}
export function helper() {}
export type PUT = string;
export default function page() {}
function find() {}
function save() {}
"#;
    assert_eq!(
        in_next("app/api/books/route.ts", src),
        [
            "GET /api/books < app/api/books/route.ts GET",
            "POST /api/books < app/api/books/route.ts POST",
        ]
    );
}

#[test]
fn a_wrapped_function_is_a_function_of_the_name_it_is_exported_by() {
    let src = r#"
import { withAuth } from "../../../lib/auth";
export const POST = withAuth(async (request) => { save(request); });
export const PUT = withAuth(change, { role: "staff" });
// Two functions: nobody says which one answers.
export const PATCH = withAuth(current, change);
export const { GET, DELETE } = createHandlers({ list: () => find() });
export const OPTIONS = current;
function save(r) {}
function change(r) {}
function current(r) {}
function find() {}
"#;
    let repo = read(&[NEXT, ("app/api/books/route.ts", src)]);
    let file = "app/api/books/route.ts";
    assert_eq!(
        repo.routes(),
        [
            // Whether the wrapper calls what it is given is not written here.
            format!("?PUT /api/books < {file} change"),
            format!("DELETE /api/books < {file} DELETE"),
            format!("GET /api/books < {file} GET"),
            format!("OPTIONS /api/books < {file} current"),
            format!("PATCH /api/books < {file} PATCH"),
            format!("POST /api/books < {file} POST"),
            format!("PUT /api/books < {file} PUT"),
        ]
    );
    // The code in the wrapper is that of the route.
    let calls = repo.resolved.edges.iter().filter(|e| e.edge_type == EdgeType::Calls);
    let calls: Vec<String> = calls
        .map(|e| format!("{} > {}", repo.symbol(&e.from), repo.symbol(&e.to)))
        .collect();
    assert!(calls.contains(&format!("{file} POST > {file} save")), "{calls:?}");
    // Another name of a function is no second function.
    assert!(repo.input.symbols.iter().all(|s| s.name != "OPTIONS"));
    let post = repo.input.symbols.iter().find(|s| s.name == "POST").unwrap();
    assert_eq!(post.signature, "const POST = withAuth(async (request) =>");
}

#[test]
fn the_function_among_the_names_that_a_wrapper_gets_is_a_guess() {
    let login = r#"
import { withIronSessionApiRoute } from "iron-session/next";
import { sessionOptions } from "../../lib/session";
async function loginRoute(req, res) {}
export default withIronSessionApiRoute(loginRoute, sessionOptions);
"#;
    let wrapped = r#"
import { withRole, isStaff } from "../../../lib/auth";
import { sessionOptions } from "../../../lib/session";
import * as books from "../../../lib/books";
import { addBook } from "../../../lib/books";
import { unknown } from "somewhere";
const ADMIN = "admin";
const logged = withLog(withRole(listBooks, ADMIN));
function listBooks() {}
export const GET = withCache(logged, sessionOptions, cacheFor(60));
export const POST = withRole(addBook, ADMIN, unknown);
export const PUT = withRole(books.changeBook, sessionOptions);
export const DELETE = withRole(isStaff, listBooks);
export const PATCH = withRole(ADMIN, sessionOptions);
"#;
    let books = "export function addBook() {}\nexport function changeBook() {}\n";
    let repo = read(&[
        NEXT,
        (
            "lib/session.ts",
            "export const sessionOptions = { cookieName: \"shop\" };\n",
        ),
        (
            "lib/auth.ts",
            "export function withRole(f) { return f; }\nexport function isStaff() {}\n",
        ),
        ("lib/books.ts", books),
        ("pages/api/login.ts", login),
        ("app/api/books/route.ts", wrapped),
    ]);
    let guesses: Vec<String> = repo.routes().into_iter().filter(|r| r.starts_with('?')).collect();
    assert_eq!(
        guesses,
        [
            "?ANY /api/login < pages/api/login.ts loginRoute",
            "?GET /api/books < app/api/books/route.ts listBooks",
            "?POST /api/books < lib/books.ts addBook",
            "?PUT /api/books < lib/books.ts changeBook",
        ]
    );
    let exported = "ANY /api/login < pages/api/login.ts default".to_string();
    assert!(repo.routes().contains(&exported));
}

#[test]
fn a_function_that_a_module_an_object_or_a_class_holds_is_the_handler() {
    let here = r#"
const books = { async list() {}, limit: 5 };
class Loans { static async add() {} }
const made = new Loans();
export const GET = books.list;
export const POST = Loans.add;
export const PUT = made.change;
"#;
    let repo = read(&[
        NEXT,
        (
            "lib/cars.ts",
            "export async function list() {}\nexport const cars = { add: async () => {} };\n",
        ),
        (
            "app/api/a/route.ts",
            "import * as handlers from \"../../../lib/cars\";\nexport const GET = handlers.list;\n\
             export const POST = handlers.missing;\n",
        ),
        (
            "app/api/b/route.ts",
            "import { cars } from \"../../../lib/cars\";\nexport const POST = cars.add;\n",
        ),
        (
            "app/api/c/route.ts",
            "import * as handlers from \"@/lib/cars\";\nexport const GET = handlers.list;\n",
        ),
        ("app/api/d/route.ts", here),
        // What a library holds is not in the repository.
        (
            "app/api/e/route.ts",
            "import * as library from \"library\";\nexport const GET = library.list;\n",
        ),
    ]);
    assert_eq!(
        repo.routes(),
        [
            "?GET /api/c < lib/cars.ts list",
            "GET /api/a < lib/cars.ts list",
            "GET /api/d < app/api/d/route.ts list",
            "GET /api/e < app/api/e/route.ts GET",
            "POST /api/a < app/api/a/route.ts POST",
            "POST /api/b < lib/cars.ts add",
            "POST /api/d < app/api/d/route.ts add",
            "PUT /api/d < app/api/d/route.ts PUT",
        ]
    );
}

#[test]
fn what_is_no_function_answers_nothing() {
    for value in [
        "\"text\"",
        "`text ${1}`",
        "5",
        "-5",
        "null",
        "undefined",
        "true",
        "[list]",
        "{ a: list }",
        "/get/",
        "\"a\" + \"b\"",
        "new Handler()",
        "class {}",
        "limit",
        "Books",
        "isLive ? \"a\" : 5",
    ] {
        let declared = "const limit = 5;\nclass Books {}\nfunction list() {}\n";
        let repo = read(&[
            NEXT,
            (
                "app/api/books/route.ts",
                &format!("{declared}export const GET = {value};\n"),
            ),
            ("pages/api/cars.ts", &format!("{declared}export default {value};\n")),
        ]);
        assert!(repo.routes().is_empty(), "{value}: {:?}", repo.routes());
        let is_function = |s: &&argus_core::SymbolRec| s.name == "GET" && s.kind == "function";
        assert_eq!(repo.input.symbols.iter().filter(is_function).count(), 0, "{value}");
    }
    // What is worked out when the program runs can be a function.
    for value in [
        "isLive ? list : undefined",
        "given ?? list",
        "handlers[0]",
        "make()",
        "app.fetch",
    ] {
        let src = format!("function list() {{}}\nexport const GET = {value};\n");
        let route = "GET /api/books < app/api/books/route.ts GET";
        assert_eq!(in_next("app/api/books/route.ts", &src), [route], "{value}");
    }
}

#[test]
fn a_function_with_another_name_is_found_where_it_is_defined() {
    let lists = "export async function listBooks() {}\nexport async function addBook() {}\n";
    let local = "const handler = NextAuth(options);\nexport { handler as GET, handler as POST };\n";
    let repo = read(&[
        NEXT,
        ("src/server/books.ts", lists),
        ("src/server/index.ts", "export { listBooks } from \"./books\";\n"),
        ("src/app/api/a/route.ts", local),
        (
            "src/app/api/b/route.ts",
            "export { listBooks as GET, addBook as POST } from \"../../../server/books\";\n",
        ),
        (
            "src/app/api/c/route.ts",
            "import { listBooks } from \"../../../server\";\nexport { listBooks as GET };\n",
        ),
        (
            "src/app/api/d/route.ts",
            "import { listBooks } from \"../../../server/books\";\nexport const GET = listBooks;\n",
        ),
        (
            "src/app/api/e/route.ts",
            "export { GET, POST } from \"@/lib/missing\";\n",
        ),
        (
            "src/app/api/f/route.ts",
            "export { listBooks as GET } from \"@/server/books\";\n",
        ),
        (
            "src/app/api/g/route.ts",
            "export type { GET } from \"./types\";\nexport { type POST } from \"./types\";\n",
        ),
        ("src/app/api/h/route.ts", "export { GET } from \"./missing\";\n"),
    ]);
    assert_eq!(
        repo.routes(),
        [
            // `@/` is `src` in nearly every project, and nothing that is read says so.
            "?GET /api/f < src/server/books.ts listBooks",
            "GET /api/a < src/app/api/a/route.ts handler",
            "GET /api/b < src/server/books.ts listBooks",
            "GET /api/c < src/server/books.ts listBooks",
            "GET /api/d < src/server/books.ts listBooks",
            "GET /api/e < src/app/api/e/route.ts GET",
            "GET /api/h < src/app/api/h/route.ts",
            "POST /api/a < src/app/api/a/route.ts handler",
            "POST /api/b < src/server/books.ts addBook",
            "POST /api/e < src/app/api/e/route.ts POST",
        ]
    );
}

#[test]
fn a_file_below_pages_api_answers_every_method() {
    let switch =
        "export default async function handler(req, res) {\n  switch (req.method) { case \"GET\": return; }\n}\n";
    let named = "const list = async (req, res) => {};\nexport default list;\n";
    let wrapped =
        "import { withAuth } from \"../../lib\";\nasync function rent(req, res) {}\nexport default withAuth(rent);\n";
    let repo = read(&[
        NEXT,
        ("pages/api/books/index.ts", switch),
        ("pages/api/books/[id].ts", named),
        ("pages/api/rentals.js", "module.exports = async (req, res) => {};\n"),
        ("pages/api/cars.ts", wrapped),
        (
            "pages/api/helper.ts",
            "export function GET() {}\nexport const limit = 5;\n",
        ),
        ("pages/api/settings.ts", "export default { limit: 5 };\n"),
        // Pages are no routes of an API.
        ("pages/about.tsx", "export default function About() { return null; }\n"),
    ]);
    assert_eq!(
        repo.routes(),
        [
            "?ANY /api/cars < pages/api/cars.ts rent",
            "ANY /api/books < pages/api/books/index.ts handler",
            "ANY /api/books/{} < pages/api/books/[id].ts list",
            "ANY /api/cars < pages/api/cars.ts default",
            "ANY /api/rentals < pages/api/rentals.js default",
        ]
    );
}

#[test]
fn a_folder_of_the_path_can_be_called_tests() {
    let page = "export default function list() {}\n";
    let repo = read(&[
        NEXT,
        ("app/api/tests/route.ts", GET),
        ("app/api/tests/[id]/route.ts", GET),
        ("app/api/test/route.ts", GET),
        ("pages/api/tests/index.ts", page),
    ]);
    assert_eq!(
        repo.routes(),
        [
            "ANY /api/tests < pages/api/tests/index.ts list",
            "GET /api/test < app/api/test/route.ts GET",
            "GET /api/tests < app/api/tests/route.ts GET",
            "GET /api/tests/{} < app/api/tests/[id]/route.ts GET",
        ]
    );
    assert!(repo.input.symbols.iter().all(|s| !s.is_test), "no code of a test");
}

#[test]
fn tests_stories_and_copies_are_no_routes() {
    for path in [
        "tests/app/api/books/route.ts",
        "tests/fixtures/shop/app/api/books/route.ts",
        "test/app/api/books/route.ts",
        "e2e/shop/app/api/books/route.ts",
        "__fixtures__/shop/app/api/books/route.ts",
        "app/api/tests/route.test.ts",
        "app/api/books/route.test.ts",
        "app/api/books/route.stories.ts",
        "app/api/books/page.tsx",
        "app/api/__tests__/route.ts",
        "node_modules/books/app/api/route.ts",
        ".next/server/app/api/route.js",
        "dist/app/api/route.js",
        "app/api/books/_lib/route.ts",
        "lib/api/books/route.ts",
    ] {
        assert!(in_next(path, GET).is_empty(), "{path}");
    }
    let page = "export default function handler() {}\n";
    for path in [
        "pages/api/books.spec.ts",
        "pages/api/books.stories.tsx",
        "pages/api/__tests__/books.ts",
        "tests/pages/api/books.ts",
        "src/api/books.ts",
    ] {
        assert!(in_next(path, page).is_empty(), "{path}");
    }
}

// ---------------------------------------------------------------------------
// Whether there is a project
// ---------------------------------------------------------------------------

#[test]
fn a_folder_app_is_next_only_when_the_project_says_so() {
    let route = "web/app/api/books/route.ts";
    let importing =
        "import { NextResponse } from \"next/server\";\nexport function GET() { return NextResponse.json([]); }\n";
    let sure = vec![format!("GET /api/books < {route} GET")];
    let guess = vec![format!("?GET /api/books < {route} GET")];
    let nothing: Vec<String> = Vec::new();
    let other = r#"{ "dependencies": { "express": "5" } }"#;
    for (beside, src, expected) in [
        (vec![], GET, &nothing),
        (vec![("web/package.json", other)], GET, &nothing),
        (vec![("package.json", other)], GET, &nothing),
        (
            vec![("web/package.json", r#"{ "name": "next", "keywords": ["next"] }"#)],
            GET,
            &nothing,
        ),
        (
            vec![("web/package.json", r#"{ "peerDependencies": { "next": "16" } }"#)],
            GET,
            &nothing,
        ),
        (vec![("web/package.json", NEXT.1)], GET, &sure),
        (
            vec![("web/package.json", r#"{ "devDependencies": { "next": "16" } }"#)],
            GET,
            &sure,
        ),
        (vec![("web/next.config.mjs", "export default {};\n")], GET, &sure),
        (
            vec![
                ("web/package.json", other),
                ("web/next.config.mjs", "export default {};\n"),
            ],
            GET,
            &sure,
        ),
        // Nothing else of the project was indexed.
        (vec![], importing, &sure),
        // The project is further out, or does not name what it uses.
        (vec![("package.json", NEXT.1)], GET, &guess),
        (vec![("web/package.json", other)], importing, &guess),
        // The folder further out is the project, and `web/app` is none of its folders.
        (vec![("package.json", NEXT.1), ("app/page.tsx", "")], GET, &nothing),
        (
            vec![("package.json", NEXT.1), ("next.config.js", "module.exports = {};\n")],
            GET,
            &nothing,
        ),
    ] {
        let mut files = beside.clone();
        files.push((route, src));
        assert_eq!(&read(&files).routes(), expected, "{beside:?}");
    }
}

#[test]
fn the_folder_of_the_project_is_found_among_several_called_app() {
    let repo = read(&[
        ("app/package.json", NEXT.1),
        ("app/app/api/app/route.ts", GET),
        ("shop/package.json", NEXT.1),
        ("shop/src/app/api/books/route.ts", GET),
        // With a folder `app` in the project, Next.js does not look into `src/app`.
        ("garage/package.json", NEXT.1),
        ("garage/app/api/cars/route.ts", GET),
        ("garage/src/app/api/parts/route.ts", GET),
    ]);
    assert_eq!(
        repo.routes(),
        [
            "GET /api/app < app/app/api/app/route.ts GET",
            "GET /api/books < shop/src/app/api/books/route.ts GET",
            "GET /api/cars < garage/app/api/cars/route.ts GET",
        ]
    );
}

#[test]
fn the_base_path_stands_in_front_of_every_route() {
    let file = "app/api/books/route.ts";
    let with = |settings: &str| read(&[NEXT, (file, GET), ("next.config.ts", settings)]).routes();
    let sure = |route: &str| vec![format!("GET {route} < {file} GET")];
    let guess = |route: &str| vec![format!("?GET {route} < {file} GET")];
    for settings in [
        "export default { basePath: \"/library\" };",
        "const config: NextConfig = { basePath: '/library', images: { ...images } };\nexport default config;",
        "const config = { basePath: \"/library\" };\nexport default withMDX({ remark: [] })(withLog(config, options));",
        "const basePath = \"/library\";\nmodule.exports = { basePath };",
        "export default { ...shared, basePath: \"/library\" };",
        "module.exports = async (phase) => { const config = { basePath: \"/library\" }; return config; };",
        "export default function config() { return { basePath: \"/library\" }; }",
    ] {
        assert_eq!(with(settings), sure("/library/api/books"), "{settings}");
    }
    for settings in [
        "export default { reactStrictMode: true };",
        "export default { basePath: \"\" };",
        "const base = { output: \"standalone\" };\nexport default withMDX({ ...base, images: {} }, { silent: true });",
    ] {
        assert_eq!(with(settings), sure("/api/books"), "{settings}");
    }
    // What is put in front, if anything, is known when the program runs.
    for settings in [
        "export default { basePath: process.env.BASE_PATH };",
        "export default { basePath: isLive ? \"/library\" : \"\" };",
        "export default { ...shared };",
        "import config from \"./shared\";\nexport default config;",
        "const config = {};\nif (live) config.basePath = \"/library\";\nexport default config;",
        "export default { basePath: \"/library\", ...shared };",
        "const config = { basePath: \"/library\" };\nconfig.basePath = process.env.BASE;\nexport default config;",
        "import { withBase } from \"./tools\";\nexport default withBase({ reactStrictMode: true });",
        "const withBase = (config) => ({ ...config, basePath: \"/library\" });\nexport default withMDX(withBase({}));",
        "export default (phase) => { if (phase) { return {}; } return { basePath: \"/library\" }; };",
    ] {
        assert_eq!(with(settings), guess("/api/books"), "{settings}");
    }
}

#[test]
fn other_endings_of_pages_say_which_files_are_routes() {
    let page = "export default function handler() {}\n";
    let repo = read(&[
        NEXT,
        (
            "next.config.js",
            "module.exports = { pageExtensions: [\"api.ts\", \"page.tsx\", \"mjs\"] };",
        ),
        ("pages/api/books.api.ts", page),
        ("pages/api/shelves.ts", page),
        ("app/api/cars/route.mjs", GET),
        ("app/api/parts/route.ts", GET),
    ]);
    assert_eq!(
        repo.routes(),
        [
            "ANY /api/books < pages/api/books.api.ts handler",
            "GET /api/cars < app/api/cars/route.mjs GET",
        ]
    );
    // Next.js itself takes no other ending than ts, tsx, js and jsx.
    assert!(in_next("app/api/cars/route.mjs", GET).is_empty());
}

#[test]
fn sveltekit_has_its_routes_below_src() {
    let kit = r#"{ "devDependencies": { "@sveltejs/kit": "2", "svelte": "5" } }"#;
    let server = "export const GET = async () => {};\nexport const fallback = () => {};\n";
    let repo = read(&[
        ("garage/package.json", kit),
        (
            "garage/svelte.config.js",
            "export default { kit: { paths: { base: \"/garage\" } } };\n",
        ),
        ("garage/src/routes/(staff)/cars/[id]/+server.ts", server),
        ("garage/src/routes/files/[...path]/+server.js", GET),
        ("garage/src/routes/cars/+page.server.ts", GET),
        // No project of SvelteKit.
        ("toys/package.json", r#"{ "devDependencies": { "svelte": "5" } }"#),
        ("toys/svelte.config.js", "export default { preprocess: [] };\n"),
        ("toys/src/routes/toys/+server.ts", GET),
    ]);
    let cars = "garage/src/routes/(staff)/cars/[id]/+server.ts";
    let files = "garage/src/routes/files/[...path]/+server.js";
    assert_eq!(
        repo.routes(),
        [
            format!("ANY /garage/cars/{{}} < {cars} fallback"),
            format!("GET /garage/cars/{{}} < {cars} GET"),
            format!("GET /garage/files < {files} GET"),
            format!("GET /garage/files/{{...}} < {files} GET"),
        ]
    );
}

// ---------------------------------------------------------------------------
// Who asks for them
// ---------------------------------------------------------------------------

#[test]
fn requests_meet_the_routes_of_the_folders() {
    let client = r#"
import axios from "axios";
export const list = () => fetch("/api/books");
export const add = (book) => fetch("/api/books", { method: "POST", body: book });
export const show = (id) => fetch(`/api/books/${id}`);
export const newest = () => axios.get("/api/books/newest");
export const download = () => axios.get("/api/files/2026/plan.pdf");
export const remove = () => fetch("/api/books", { method: "DELETE" });
export const nowhere = () => fetch("/api/shelves");
"#;
    let both = "export function GET() {}\nexport function POST() {}\n";
    let repo = read(&[
        NEXT,
        ("app/api/books/route.ts", both),
        ("app/api/books/[id]/route.ts", GET),
        ("app/api/books/newest/route.ts", GET),
        ("app/api/files/[...path]/route.ts", GET),
        ("app/api/[...rest]/route.ts", GET),
        ("lib/client.ts", client),
    ]);
    assert_eq!(
        repo.requests(),
        [
            "lib/client.ts add > POST /api/books in app/api/books/route.ts",
            "lib/client.ts download > GET /api/files/{...} in app/api/files/[...path]/route.ts",
            "lib/client.ts list > GET /api/books in app/api/books/route.ts",
            "lib/client.ts newest > GET /api/books/newest in app/api/books/newest/route.ts",
            "lib/client.ts nowhere > GET /api/{...} in app/api/[...rest]/route.ts",
            "lib/client.ts show > GET /api/books/{} in app/api/books/[id]/route.ts",
        ]
    );
}

#[test]
fn a_router_behind_a_route_for_everything_has_its_own_routes() {
    let hono = r#"
import { Hono } from "hono";
import { handle } from "hono/vercel";
const app = new Hono();
app.get("/api/books", (c) => c.json([]));
app.get("/api/books/:id/pages", (c) => c.json([]));
export const GET = handle(app);
"#;
    let client = r#"
export const list = () => fetch("/api/books");
export const pages = (id) => fetch(`/api/books/${id}/pages`);
export const covers = (id) => fetch(`/api/books/${id}/covers`);
"#;
    let file = "app/api/[[...route]]/route.ts";
    let repo = read(&[NEXT, (file, hono), ("lib/client.ts", client)]);
    assert_eq!(
        repo.requests(),
        [
            format!("lib/client.ts covers > GET /api/{{...}} in {file}"),
            format!("lib/client.ts list > GET /api/books in {file}"),
            format!("lib/client.ts pages > GET /api/books/{{}}/pages in {file}"),
        ]
    );
}

#[test]
fn a_request_goes_to_the_route_of_its_own_project() {
    let list = "export const list = () => fetch(\"/api/books\");\n";
    let away = "export const list = () => fetch(\"https://library.example/api/books\");\n";
    let repo = read(&[
        ("apps/web/package.json", NEXT.1),
        ("apps/web/app/api/books/route.ts", GET),
        ("apps/web/lib/books.ts", list),
        ("apps/staff/package.json", NEXT.1),
        ("apps/staff/app/api/books/route.ts", GET),
        ("apps/staff/app/api/staff/route.ts", GET),
        ("apps/staff/lib/books.ts", list),
        ("apps/staff/lib/away.ts", away),
        // Used by both: nobody knows which page it is on.
        ("packages/ui/package.json", r#"{ "name": "ui" }"#),
        ("packages/ui/books.ts", list),
        (
            "packages/ui/staff.ts",
            "export const staff = () => fetch(\"/api/staff\");\n",
        ),
    ]);
    assert_eq!(
        repo.requests(),
        [
            "apps/staff/lib/away.ts list > unresolved GET /api/books",
            "apps/staff/lib/books.ts list > GET /api/books in apps/staff/app/api/books/route.ts",
            "apps/web/lib/books.ts list > GET /api/books in apps/web/app/api/books/route.ts",
            "packages/ui/books.ts list > unresolved GET /api/books",
            "packages/ui/staff.ts staff > GET /api/staff in apps/staff/app/api/staff/route.ts",
        ]
    );
    let endpoints = repo
        .resolved
        .nodes
        .iter()
        .filter(|n| n.name == "GET /api/books" && !n.file_path.is_empty());
    assert_eq!(endpoints.count(), 2, "an endpoint for each program");
}

#[test]
fn the_page_asks_its_own_project_and_not_another_service() {
    let python =
        "from fastapi import FastAPI\napp = FastAPI()\n\n@app.get(\"/api/books\")\ndef books():\n    return []\n";
    let repo = read(&[
        ("web/package.json", NEXT.1),
        ("web/app/api/books/route.ts", GET),
        ("web/lib/books.ts", "export const list = () => fetch(\"/api/books\");\n"),
        ("service/main.py", python),
    ]);
    assert_eq!(
        repo.routes(),
        [
            "GET /api/books < service/main.py books",
            "GET /api/books < web/app/api/books/route.ts GET",
        ]
    );
    assert_eq!(
        repo.requests(),
        ["web/lib/books.ts list > GET /api/books in web/app/api/books/route.ts"]
    );
}

const FASTAPI: &str = "from fastapi import FastAPI\napp = FastAPI()\n\n";
const EXPRESS: &str = r#"{ "dependencies": { "express": "5" } }"#;
const KIT: &str = r#"{ "devDependencies": { "@sveltejs/kit": "2", "svelte": "5" } }"#;

/// A file with one function that asks for an address, as it is written in the code.
fn asks(address: &str) -> String {
    format!("export const load = (id) => fetch({address});\n")
}

#[test]
fn a_host_of_the_internet_is_seldom_this_program() {
    let asked = |address: &str| {
        let repo = read(&[
            NEXT,
            ("app/api/[...path]/route.ts", GET),
            ("app/health/route.ts", GET),
            ("app/cars/[id]/route.ts", GET),
            ("lib/client.ts", &asks(address)),
        ]);
        repo.requests()
    };
    let rest = "lib/client.ts load > GET /api/{...} in app/api/[...path]/route.ts";
    for address in [
        "\"/api/v1/cities\"",
        "\"http://localhost:3000/api/v1/cities\"",
        "\"http://web:3000/api/v1/cities\"",
        "`${process.env.SITE}/api/v1/cities`",
    ] {
        assert_eq!(asked(address), [rest], "{address}");
    }
    // A route for everything says nothing about another host.
    assert!(asked("\"https://maps.example.com/api/v1/cities\"").is_empty());
    assert!(asked("`https://${region}.example.com/api/v1/cities`").is_empty());
    // The same path can be meant, and nothing says so.
    for (address, route) in [
        ("\"https://status.example.com/health\"", "/health"),
        ("\"https://garage.example.com/cars/7\"", "/cars/7"),
        ("`https://garage.example.com/cars/${id}`", "/cars/{}"),
    ] {
        assert_eq!(
            asked(address),
            [format!("lib/client.ts load > unresolved GET {route}")],
            "{address}"
        );
    }
}

#[test]
fn a_route_that_names_the_path_beats_one_for_everything_of_another_program() {
    let server = "const app = express();\nfunction showBook(req, res) {}\napp.get(\"/api/books/:id\", showBook);\n";
    let python = format!("{FASTAPI}@app.get(\"/api/shops/{{shop}}/cars/{{id}}\")\ndef car(shop, id):\n    return []\n");
    let client =
        "import requests\n\ndef load():\n    return requests.get(\"http://localhost:8000/api/shops/main/cars/7\")\n";
    let repo = read(&[
        ("web/package.json", NEXT.1),
        ("web/app/api/[...path]/route.ts", GET),
        // The page asks its own program, and that has only the one route.
        ("web/lib/client.ts", &asks("\"/api/books/7\"")),
        (
            "web/lib/server.ts",
            &asks("`${process.env.API_URL}/api/shops/main/cars/${id}`"),
        ),
        ("api/package.json", EXPRESS),
        ("api/server.js", server),
        ("service/main.py", &python),
        ("cli/client.ts", &asks("\"http://localhost:4000/api/books/7\"")),
        ("cli/client.py", client),
        ("cli/other.ts", &asks("\"http://localhost:4000/api/shelves/7\"")),
        // Only the value says whether it is the route of the books.
        ("cli/open.ts", &asks("`http://localhost:4000/api/${id}/7`")),
    ]);
    assert_eq!(
        repo.requests(),
        [
            "cli/client.py load > GET /api/shops/{}/cars/{} in service/main.py",
            "cli/client.ts load > GET /api/books/{} in api/server.js",
            "cli/open.ts load > unresolved GET /api/{}/7",
            "cli/other.ts load > GET /api/{...} in web/app/api/[...path]/route.ts",
            "web/lib/client.ts load > GET /api/{...} in web/app/api/[...path]/route.ts",
            "web/lib/server.ts load > GET /api/shops/{}/cars/{} in service/main.py",
        ]
    );
}

#[test]
fn the_base_path_of_the_own_program_can_be_in_a_variable() {
    let staff = "module.exports = { basePath: \"/staff\" };\n";
    let repo = read(&[
        ("web/package.json", NEXT.1),
        ("web/app/api/cars/route.ts", GET),
        // The base path of the other program names it.
        ("web/lib/staff.ts", &asks("\"/staff/api/cars\"")),
        ("staff/package.json", NEXT.1),
        ("staff/next.config.js", staff),
        ("staff/app/api/cars/route.ts", GET),
        ("staff/app/api/keys/route.ts", GET),
        (
            "staff/lib/base.ts",
            &asks("`${process.env.NEXT_PUBLIC_BASE_PATH}/api/cars`"),
        ),
        (
            "staff/lib/imported.ts",
            &format!(
                "import {{ basePath }} from \"./paths\";\n{}",
                asks("`${basePath}/api/cars`")
            ),
        ),
        ("staff/lib/whole.ts", &asks("\"/staff/api/cars\"")),
        // Without the base path the program does not answer.
        ("staff/lib/forgotten.ts", &asks("\"/api/cars\"")),
        // The address of the one or of the other.
        ("staff/lib/open.ts", &asks("`${process.env.API}/api/cars`")),
        ("staff/lib/only.ts", &asks("`${process.env.API}/api/keys`")),
    ]);
    let cars = "GET /staff/api/cars in staff/app/api/cars/route.ts";
    assert_eq!(
        repo.requests(),
        [
            format!("staff/lib/base.ts load > {cars}"),
            "staff/lib/forgotten.ts load > unresolved GET /api/cars".to_string(),
            format!("staff/lib/imported.ts load > {cars}"),
            "staff/lib/only.ts load > GET /staff/api/keys in staff/app/api/keys/route.ts".to_string(),
            "staff/lib/open.ts load > unresolved GET /api/cars".to_string(),
            format!("staff/lib/whole.ts load > {cars}"),
            format!("web/lib/staff.ts load > {cars}"),
        ]
    );
}

#[test]
fn sveltekit_calls_its_base_path_base() {
    let client = format!(
        "import {{ base }} from \"$app/paths\";\n{}",
        asks("`${base}/api/books`")
    );
    let server = format!("{GET}export const fallback = async () => new Response();\n");
    let repo = read(&[
        ("shop/package.json", KIT),
        (
            "shop/svelte.config.js",
            "export default { kit: { paths: { base: \"/shop\" } } };\n",
        ),
        ("shop/src/routes/api/books/+server.ts", &server),
        ("shop/src/lib/client.ts", &client),
        (
            "shop/src/lib/remove.ts",
            "export const load = () => fetch(\"/shop/api/books\", { method: \"DELETE\" });\n",
        ),
        (
            "shop/src/lib/any.ts",
            "export const load = (method) => fetch(\"/shop/api/books\", { method });\n",
        ),
    ]);
    let file = "shop/src/routes/api/books/+server.ts";
    assert_eq!(
        repo.requests(),
        [
            // The method is not written, and both can be asked.
            "shop/src/lib/any.ts load > unresolved ANY /shop/api/books".to_string(),
            // `GET` has a function of its own, and `fallback` is not asked.
            format!("shop/src/lib/client.ts load > GET /shop/api/books in {file}"),
            format!("shop/src/lib/remove.ts load > ANY /shop/api/books in {file}"),
        ]
    );
}

#[test]
fn a_page_does_not_ask_another_program_that_goes_by_folders() {
    let server = "const app = express();\nfunction list(req, res) {}\napp.get(\"/api/loans\", list);\n";
    let repo = read(&[
        ("apps/web/package.json", NEXT.1),
        ("apps/web/app/api/books/route.ts", GET),
        ("apps/staff/package.json", NEXT.1),
        (
            "apps/staff/app/page.tsx",
            "export default function Page() { return null; }\n",
        ),
        ("apps/staff/lib/books.ts", &asks("\"/api/books\"")),
        // A service has no pages: requests are sent on to it.
        ("apps/staff/lib/loans.ts", &asks("\"/api/loans\"")),
        ("api/package.json", EXPRESS),
        ("api/server.js", server),
    ]);
    assert_eq!(
        repo.requests(),
        [
            "apps/staff/lib/books.ts load > unresolved GET /api/books",
            "apps/staff/lib/loans.ts load > GET /api/loans in api/server.js",
        ]
    );
}

#[test]
fn a_service_below_the_folder_of_a_project_is_a_program_of_its_own() {
    let python = format!(
        "{FASTAPI}@app.get(\"/api/health\")\ndef health():\n    return []\n\n\n\
         @app.get(\"/api/books/{{id}}\")\ndef book(id):\n    return []\n"
    );
    let server = "const app = express();\nfunction list(req, res) {}\napp.get(\"/api/health\", list);\n";
    let repo = read(&[
        NEXT,
        ("app/api/health/route.ts", GET),
        ("app/api/[...path]/route.ts", GET),
        ("backend/main.py", &python),
        ("worker/package.json", EXPRESS),
        ("worker/server.js", server),
        ("components/health.ts", &asks("\"/api/health\"")),
        ("components/book.ts", &asks("`/api/books/${id}`")),
        ("worker/check.js", &asks("\"/api/health\"")),
    ]);
    assert_eq!(
        repo.requests(),
        [
            // Next.js takes the request first.
            "components/book.ts load > GET /api/{...} in app/api/[...path]/route.ts",
            "components/health.ts load > GET /api/health in app/api/health/route.ts",
            "worker/check.js load > unresolved GET /api/health",
        ]
    );
}

#[test]
fn a_hook_that_is_given_the_address_as_its_key_asks_for_it() {
    let client = r#"
import useSWR, { mutate, preload } from "swr";
import useSWRMutation from "swr/mutation";
import { useCache } from "./cache";
const fetcher = (url) => fetch(url).then((r) => r.json());
export function Books() { return useSWR("/api/books", fetcher).data; }
export function Book({ id }) { return useSWR(`/api/books/${id}`, fetcher).data; }
export function change() { return useSWRMutation("/api/cars", send); }
export function early() { preload("/api/books", fetcher); }
export function chosen({ id }) { return useSWR(id ? `/api/books/${id}` : null, fetcher); }
export function ready({ isOpen }) { return useSWR(isOpen && "/api/books", fetcher); }
export function again() { mutate("/api/books"); }
export function other() { useCache("/api/books", fetcher); useSWR("books", fetcher); }
"#;
    let file = "lib/client.tsx";
    let repo = read(&[
        NEXT,
        ("app/api/books/route.ts", GET),
        ("app/api/books/[id]/route.ts", GET),
        ("app/api/cars/route.ts", "export function POST() {}\n"),
        (file, client),
    ]);
    assert_eq!(
        repo.requests(),
        [
            format!("{file} Book > GET /api/books/{{}} in app/api/books/[id]/route.ts"),
            format!("{file} Books > GET /api/books in app/api/books/route.ts"),
            format!("{file} change > POST /api/cars in app/api/cars/route.ts"),
            format!("{file} chosen > GET /api/books/{{}} in app/api/books/[id]/route.ts"),
            format!("{file} early > GET /api/books in app/api/books/route.ts"),
            format!("{file} ready > GET /api/books in app/api/books/route.ts"),
        ]
    );
    let asked = repo.resolved.edges.iter().filter(|e| e.edge_type == EdgeType::CallsApi);
    for e in asked {
        assert_eq!((e.method.as_str(), e.confidence), ("inferred", 0.50));
    }
}

// ---------------------------------------------------------------------------
// Routers that code in another place puts under a path
// ---------------------------------------------------------------------------

/// What a method adds to the group that it is given stands right behind the path of that.
#[test]
fn a_group_of_aspnet_that_is_handed_over_gives_its_path_to_the_routes() {
    let routes = r#"
public static class OrderRoutes
{
    public static RouteGroupBuilder MapOrders(this RouteGroupBuilder group)
    {
        group.MapGet("/", List);
        group.MapGet("/{id}", One);
        group.MapGroup("/{id}/items").MapItems();
        return group;
    }
    static string List() => "";
    static string One(int id) => "";
}
public static class ItemRoutes
{
    public static void MapItems(this RouteGroupBuilder group) => group.MapDelete("/{item}", Remove);
    static string Remove(int item) => "";
}
"#;
    let program = r#"
var app = WebApplication.CreateBuilder(args).Build();
app.MapGroup("/orders").MapOrders();
app.Run();
"#;
    let client = r#"
public class Client
{
    private readonly HttpClient http = new();
    public Task<string> All() => http.GetStringAsync("http://localhost:5000/orders");
    public Task<string> First() => http.GetStringAsync("http://localhost:5000/orders/1");
}
"#;
    let repo = read(&[
        ("Api/OrderRoutes.cs", routes),
        ("Api/Program.cs", program),
        ("Api/Client.cs", client),
    ]);
    assert_eq!(
        repo.routes(),
        [
            "?DELETE /orders/{}/items/{} < Api/OrderRoutes.cs Remove",
            "?GET /orders < Api/OrderRoutes.cs List",
            "?GET /orders/{} < Api/OrderRoutes.cs One",
        ]
    );
    assert_eq!(
        repo.requests(),
        [
            "Api/Client.cs All > GET /orders in Api/OrderRoutes.cs",
            "Api/Client.cs First > GET /orders/{} in Api/OrderRoutes.cs",
        ]
    );
}

#[test]
fn a_route_of_ktor_that_is_handed_over_gives_its_path_to_the_routes() {
    let app = r#"
package shop
import io.ktor.server.application.*
import io.ktor.server.routing.*

fun Application.module() {
    routing {
        route("/orders") { itemRoutes() }
    }
}
"#;
    let items = r#"
package shop
import io.ktor.server.routing.*

fun Route.itemRoutes() {
    get("{order}") { }
    route("/items") { delete("/{item}") { } }
}
"#;
    let repo = read(&[("kt/App.kt", app), ("kt/Items.kt", items)]);
    assert_eq!(
        repo.routes(),
        [
            "?DELETE /orders/items/{} < kt/Items.kt itemRoutes",
            "?GET /orders/{} < kt/Items.kt itemRoutes",
        ]
    );
}

#[test]
fn a_resource_that_another_one_hands_back_stands_behind_its_path() {
    let orders = r#"
import jakarta.ws.rs.*;

@Path("orders")
public class OrderResource {
    @Path("{id}/lines")
    public LineResource lines() { return new LineResource(); }
}
"#;
    let lines = r#"
import jakarta.ws.rs.*;

public class LineResource {
    @GET @Path("{line}")
    public String one() { return ""; }
}
"#;
    let repo = read(&[("j/OrderResource.java", orders), ("j/LineResource.java", lines)]);
    assert_eq!(repo.routes(), ["?GET /orders/{}/lines/{} < j/LineResource.java one"]);
}
