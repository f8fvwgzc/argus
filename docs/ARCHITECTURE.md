# Architecture and crate contracts

This file is the working contract for the code. `docs/PLAN.md` is the product plan;
this file says how the plan is cut into crates and what each crate promises the others.
The shared types live in `crates/argus-core/src/lib.rs` and the storage trait in
`crates/argus-store/src/graph_store.rs`. Read both before changing anything.

## Rules that never bend

1. **LadybugDB only.** No SQLite, no other database, no Python runtime, no external
   analyzer (LSP, SCIP, CodeQL).
2. **All database access is inside `argus-store`.** No other crate depends on or imports
   `lbug`. Other crates use the `GraphStore` trait.
3. **Every edge keeps its provenance**: `method` is `static`, `inferred` or `unresolved`,
   with a confidence, an evidence file and a line range. A guess is never stored as
   `static`. A call with several candidate targets is stored as `unresolved` (edge to a
   placeholder node, confidence 0); it is never resolved by picking one.
4. Results are snippets and line ranges, not whole files.
5. Tool and prompt text that goes to the model stays short and byte-stable.

## Crates and dependency order

```
argus-core      types, ids, vocabulary                         (no deps on other argus crates)
argus-index     scan, hash, git, tree-sitter extraction        -> core
argus-resolve   pure resolver: ResolveInput -> Resolved        -> core
argus-store     GraphStore trait + LadybugDB adapter           -> core
argus-usage     Codex usage parsing and reports                -> core
argus-profile   recorded profiles: read, tie to symbols, text  -> core
argus-filter    local checks and output reduction              -> core
argus-retrieve  index pipeline, traversal, evidence packs      -> core, index, resolve, store
argus-router    reasoning router v0 and v1                     -> core, store, retrieve
argus-session   prompt builder and session runner              -> core, store, retrieve, memory, router, usage, filter
argus-mcp       MCP server, ten tools                          -> core, store, retrieve, memory
argus-bench     benchmark runner, argus ab, AGENTS.md texts       -> core, store, retrieve, router, session, usage
argus-memory    long-term memory: retain, recall, pages, episodes -> core, store, retrieve, index
argus-projects  projects, services, Codex sessions, git steps  -> core, usage
argus-providers AI providers: settings, keys, models, routes     -> core, projects
argus-board     issue board, its runs on every provider, chats with the own agent -> core, store, projects, providers, memory
argus-agent     Reviewer agent and the loop for an API provider  -> core, store, projects, providers, memory
argus-local     open-weight models on this computer              -> core, projects, providers
argus-chat      chats with Codex through its own server          -> core, projects
argus-skills    the skills of this computer, those that fit      -> nothing of Argus
argus-team      workspaces: the link between computers, posts, branches -> core, store, projects
argus-mate      the user's agent in a workspace: when, what, limits -> core, store, projects, providers
argus-proxy     daemon: proxy, rules, usage page, MCP over HTTP  -> core, store, retrieve, index, filter, mcp, memory, usage, router, projects, providers, board, agent, chat, team, mate, profile, local, skills
argus-wrap      `argus wrap` and the Codex hook                  -> core, filter, retrieve, proxy
argus-cli       the `argus` binary                               -> everything
```

## Data flow of one index run

```
scan(root) -> hash -> parse_file -> store.insert_parsed          (per changed file)
store.load_resolve_input, store.each_call -> argus_resolve::resolve_with -> store.replace_edges   (once per run)
compute_metrics -> store.set_metrics                             (when a link is another one than before)
overview, architecture -> store.put_page                         (once per run)
```

Resolution is always repository-wide and always rebuilt from the staged call, import, fact
and schema sites, so an incremental run and a full run give the same graph. The calls are read one
by one and never held together: a large repository has a million of them, and each is needed once.
Files are read and calls resolved on all cores but two, and the graph is the same on any number.
A run that has something to write asks first how much is free on the disk of the graph, and ends with
a sentence when that is less than it can need (`room_for`, by the number and size of the changed
files): LadybugDB ends the whole program when a write finds no room. The opening of a graph whose log
was left behind writes too, and asks too. So does every single write (`LadybugStore::write`): after a
commit whose log found no room the next one waits for ever.
A file is read again when its content, its service (the project folder can get another name) or the
rules of this Argus are others than those it was stored with.

Only what differs is written, because a run follows every edited file and most edits change no link.
A symbol, a call, a node, an edge or a page that is stored as it should be keeps its row, and an
edge says in `commit` and `created_at` which run wrote it as it is. The rows of a table are in the
order of the edits that made them, so a query whose order shows has an order of its own.
`crates/argus-retrieve/tests/incremental.rs` compares every column after a chain of edits with a
graph made from nothing.

## argus-index

```rust
pub struct ScannedFile { pub rel_path: String, pub abs_path: PathBuf, pub service: String, pub lang: &'static str }
pub fn lang_of(path: &str) -> Option<&'static str>;          // by extension
pub fn scan(root: &Path, service_depth: usize) -> Result<Vec<ScannedFile>>;
pub fn hash_file(path: &Path) -> Result<(Vec<u8>, String)>;
pub fn free_cores() -> usize;                                // all but two
pub fn hash_many(files: &[ScannedFile], threads: usize) -> Vec<Result<String>>;                         // rayon
pub fn parse_file(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<Option<ParsedFile>>; // None: unsupported
pub fn parse_python(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<ParsedFile>;
pub fn parse_typescript(rel_path: &str, service: &str, src: &[u8], hash: &str) -> Result<ParsedFile>;   // .ts .tsx .js .jsx .mjs .cjs
pub fn parse_many(files: &[ScannedFile]) -> Vec<(String, Result<ParsedFile>)>;   // rayon, on free_cores(), each with 8 MB of stack; reads, hashes and parses
pub mod git {
    pub fn head_commit(root: &Path) -> Option<String>;                 // None outside a git repository
    pub fn changed_files(root: &Path) -> Result<Vec<String>>;          // modified, added, deleted and untracked paths, relative to root, also of submodules
    pub fn look(root: &Path) -> Result<State>;                         // the same with HEAD of the repository and of each submodule
}
pub mod facts { pub fn sql_tables(sql: &str) -> Vec<(String, bool)>; } // (table, is_write) for SELECT/INSERT/UPDATE/DELETE/JOIN
pub fn withhold<'a>(path: &str, text: &'a str) -> Cow<'a, str>;        // the text of a file without what is not shown
pub mod role { pub fn of(path: &str, src: &[u8]) -> Role; pub fn of_path(path: &str) -> Role; } // what a file is for
```

- **What of a file may be shown** (`withheld.rs`, `withheld/`). What in a configuration file can be a secret
  goes into no graph, no pack and no answer of a tool. `withhold` puts `<value not shown>` in its place: in the
  settings of one installation (`application*`, `appsettings*`, `values-prod.yaml`, `secrets*`,
  `credentials*`, `.env`, the data of a Kubernetes `Secret`) that is every text, the name of a host too; in
  other configuration, also in the `values.yaml` that a chart ships, it is what its key (`db_password`), its
  shape (`ghp_...`, a private key, letters that a dice gave) or its place (`https://dev:...@host`,
  `--password ...`, `${DB_PASSWORD:-...}`) says is a secret; in code and in documents only keys of known
  services and private keys. Names of keys, numbers, yes and no, versions, paths and `${VARIABLES}` stay, and
  so do the names in a `package.json`, a schema and a translation; of an example (`.env.example`) only a secret
  goes, and no placeholder (`change-me`). A line stays a line, so every line number holds, and a second time
  changes nothing. `parse_file` reads files through it; the pack, the answers and the tools take every line
  from disk and every stored body through it too, so the bodies that an older Argus stored show no value
  either. What it stored in names, signatures and comments goes when the graph is made again, which the daemon
  and `argus mcp` do before they answer; the old bytes can stand in the file of the graph until it is deleted.
  A constant at the top of a file of Python, TypeScript or JavaScript stands in lists as its line, so a text in
  it that its name calls a secret is left out there (`withheld/constants.rs`); what a class or a function holds
  is code and is shown as it stands. A pack or an answer of a tool that has such a place says once what it
  means (`ABOUT_NOT_SHOWN`). The Reviewer reads the files of a change as they are.
  It goes by names and shapes, so it can miss one: a password of plain words under a key that does not say so
  (`greeting: open sesame`), or one in an address that is written in code.
- **What a file is for** (`role.rs`): code, test, fixture (`__fixtures__/`, `testdata/`, `*.mock.*`),
  vendored (`vendor/`, `third_party/`), generated (`*.gen.ts`, `*_pb2.py`, or its first comment says so:
  `Code generated by ... DO NOT EDIT`) or minified (JavaScript and CSS whose lines nobody wrote). A folder
  below `features/`, `api/` and the like is called after what the program is about and counts as code. Of a
  minified file only the file is kept, so it counts as read and has no symbols. When the text says more than
  the path, that is a fact on the module (`fact::ROLE`). A role orders what is shown and makes no edge.

- `scan` honours `.gitignore` and also skips `node_modules`, `dist`, `build`, `.venv`,
  `venv`, `__pycache__`, `*.d.ts`, `*.min.js`, and what begins with a dot unless a `.gitignore` or an
  `.ignore` lets it in (`!.tools`). Of the files that neither the reader of Python nor that of
  TypeScript reads it also skips those in the folders where other languages keep packages and build
  output (`vendor`, `target`, `deps` and more: `DEPENDENCY_DIRS`), generated ones such as `*.pb.go`,
  and those over 16 MiB. Languages: `.py` is python; `.ts`,
  `.tsx` are typescript; `.js`, `.jsx`, `.mjs`, `.cjs` are javascript; `.vue`, `.svelte` and `.astro`
  are languages of their own that the reader of TypeScript reads.
- A file that git tracks is scanned whatever a `.gitignore` says (`walk.rs`): the walk is followed by
  one to the tracked files that it did not find, by the same rules but for that. An `.ignore` counts
  for all files.
- A folder below the root that cannot be opened is passed over, and the report of the run names it
  (`scan_telling`). A page (Markdown, HTML, CSS) that is reached through links is scanned once, so a
  `CLAUDE.md` that is the `AGENTS.md` does not count. A link to code is scanned: the same file is
  another module in another folder. A link that leads out of the root is not followed: what lies there is
  no part of the project.
- When the root is a checkout, another checkout inside it (a worktree, a clone) is left out; a
  submodule stays (`checkout.rs`). The service of files at the top is called like the folder of the
  main checkout, so a worktree has the ids of the checkout it belongs to.
- Qualified names. Python: dotted module path (`work_svc.service.TaskService.create_task`).
  TypeScript/JavaScript: the file path without extension, with `/` replaced by `.`,
  then the symbol path (`web_gateway.src.routes.getOrderHandler`, `notifier.src.audit.AuditLog.recordDelivery`).
  A file named `index.*` drops the `index` segment, like `__init__.py`.
- Every file gets a `module` symbol. Symbol ids use `argus_core::symbol_id`.
- `SymbolRec.body` holds the definition's source text, cut at 4,000 bytes on a char
  boundary. Empty for modules.
- `is_test`: Python when the file is `test_*.py` or `*_test.py`, TS/JS when it is `*.test.*` or
  `*.spec.*` or the call is inside `describe`/`it`/`test` (the arrow function passed to
  `it("name", ...)` becomes a function symbol named after the test). In every language also when
  the file is in a folder for tests (`is_of_tests`): `tests/`, `__tests__/`, `__mocks__/`,
  `__fixtures__/`, and `test/` or `e2e/` where no folder above is `src/`, `lib/`, `app/`,
  `pages/` or `routes/`. The other languages have it in the name of a file too
  (`is_test_path`): `cart_test.go`, `CartTest.java`, `test_cart.rb`, `cart_spec.lua`, and in
  Rust `tests.rs`, `cart_tests.rs`, `testutil.rs` and `test_support.rs`, but not
  `test_output.rs`. Below `src/main/` of Java and its relatives nothing is a test.
- Call sites: `receiver` is `""` for a bare call, `"self"` for `self`, `cls` and `this`,
  otherwise the receiver text cut at 80 chars. `new Foo()` is a bare call to `Foo`;
  `new Foo().bar()` has receiver `Foo()`. In Rust `store::open()` has the receiver `store::`, so
  that a module is told from a variable.
- Import sites: see the doc comment on `ImportSite`. `require("./x")` and
  `import x = require("./x")` are namespace imports (`name = "*"`).
  `export { a } from "./b"` is recorded as an import of `a` (the resolver follows it from file to
  file). `lazy(() => import("./Page"))` is an import of what it takes from the module; a module that
  is loaded without a name for it (`import "./setup"`, `lazy: () => import("./Page")` of a route)
  has an empty name and alias. Go: every import is a site, and so are the `module` and `replace` lines
  of a `go.mod` (`go.rs`). Rust (`names/rust_uses.rs`): each name of a `use` that stands in a module,
  with who can take it from there (`pub open`), and the file that a `#[path]` gives a module. What a
  `use` in a function brings in is a `bound` fact of the calls there. So is, in Python, the import
  that a function itself writes, where the file imports the name in more than one way. A file of
  Python that has a `def __getattr__(name)` at its top gives some names only when they are asked for:
  each name in the table that this function reads, and each that it imports itself, is an import of
  the file (`python/lazy.rs`). A name that is a module of the package too stands for the module,
  as in Python, unless the function puts something in its place (`globals()[name] = value`).
- Components of Vue, Svelte and Astro (`markup.rs`, `markup/`, `typescript/component.rs`). There is no
  second parser. The file is put onto a text of TypeScript that has as many bytes and the same line ends:
  its scripts stay as they are, of the markup only what is code comes back at its own place (expressions,
  handlers, the tag of a component as a bare name), and all else is blank, also markup that is not
  understood. That text is only read: what is stored, shown and hashed is the file. The component is one
  symbol of kind `function` from the first line to the last, called like the file (`index.vue` like its
  folder), the default export, with a fact `store` whose key is `component`. What stands at the top of its
  script and what its markup calls is its own, and its functions are symbols under it: those of the
  script, and in the options API of Vue the hooks and those in `methods`, `computed` and `watch`. A
  `<script>` beside `<script setup>`, and `<script module>`, are the top of the file. A name that the markup
  gives (`v-for`, a slot, `{#each}`, `{#snippet}`) hides the one outside. A page of SvelteKit has a
  `reference` to `load` in the `+page.server.ts` and `+page.ts` beside it, and to the actions there that its
  forms name (`?/create`).
- Constants of TypeScript and JavaScript (`typescript/constants.rs`). What a wrapper makes of a
  component or a function (`memo`, `forwardRef`, `styled`, `debounce`, `withAuth`), a hook that is made
  (`create<Cart>()(...)`) and a part of a library under a name of its own (`DialogPrimitive.Root`) is
  a symbol of kind `function`. Any other value that other files can import (a schema, a client, a
  limit) is one of kind `constant`. The settings of a page (`revalidate`) and stories are left out.
- Stores (`typescript/stores.rs`): the functions that zustand, Pinia, Redux Toolkit (`createSlice`,
  `createApi`) and a router of tRPC keep under a constant at the top of a file are symbols under its
  name (`useCart.addItem`, `ordersApi.getOrder`), and what they call is theirs. The imports say which
  library it is; a router is known by the procedures in it. The constant has a fact `store` with the
  library.
- Constants of Python (`python/constants.rs`): a variable in capitals at the top of a file that is
  given one value (`MAX_ORDERS = 50`, `WRITERS = {"csv": to_csv}`) is a symbol of kind `constant`.
  Not `_LIMIT`, another name of something, a type with a short name, the log of a file, and nothing
  in a file of tests. What its value names and calls, and the tables in its text, belong to the
  constant and no longer to the module. The signature is `NAME = value`, cut at 100 characters,
  without a text that can be a secret.
- Fact sites (`argus_core::fact`). `literal` is true only when the key is a plain string
  literal with no interpolation.
  - `api_expose`: Flask `@app.route("/x", methods=[...])`, `@bp.get("/x")`; FastAPI
    `@app.get("/x")`, `@router.post("/x")` (with the prefixes that the router has in the same
    file: its own, and those of `include_router`, `register_blueprint`, `mount` and `Mount`);
    `add_api_route`, and `Route("/x", handler)` of Starlette; Express, Fastify, Hono, Koa and Elysia
    `app.get("/x", handler)`, `router.post("/x", mw, handler)` (the fact belongs to the
    handler symbol when it is a named function in the file or an import; a function that is
    written in the call is a symbol of its own, `GET_x`, and what else the call is given belongs
    to it too; anything else leaves the fact with the enclosing symbol; with the prefixes that the
    router has in the same file); NestJS `@Controller("prefix")` with `@Get(":id")` and friends.
    A decorator that is read as a route is no call site.
  - `api_mount`, `api_router` (`python/routers.rs`, `typescript/routers.rs`): a router of another
    file or one that a function makes gets a prefix (detail `replaces`: in place of its own;
    `controllers`: for the controllers of a module of NestJS alone; `except` and routes: for all but
    these), or a function is given a router (detail `given`); on which router something is
    registered (`books` a variable, with all the names that the file exports it under, `create()`
    made by a function, `add_routes(app)` given to one, `Books().router` held by a class) and
    whether that serves anything by itself (`literal`); and what a router is for the routes that
    other files register on it: its prefix there, and what they can mount.
  - The same for Django (`python/django.rs`): `path`, `re_path` and `include` in `urlpatterns` and
    in the lists that it is made of, and `router.register` of the REST framework. A file is mounted
    with that list only (`orders.urls:urlpatterns`), and first of all by `ROOT_URLCONF`. The detail
    says how the view is named: `of_view`, `of_view_set`, or `of_action:GET list`.
  - `api_answers`: what a view of Django says about its requests itself: `@api_view(["GET"])`,
    `@require_POST`, `http_method_names`, and `@action(detail=True)` with the path behind the route.
  - `api_by_folder`: a method that a file answers because of its folder (Next.js, SvelteKit;
    `typescript/folders.rs`). The key is the way of the framework (`argus_core::folders`), not the
    path: that needs the project around it. On the exported function; `target` names one that is
    imported (`list`, `books.list`). `literal = false` for each name that is only given to a wrapper:
    a function of the file, or an imported name, of which the resolver sees whether it is a function.
    A constant that answers (`export const POST = withAuth(...)`) is a symbol of kind `function`; a
    value that can be no function (a text, a number, an object) answers nothing.
  - `web_project`: what a `package.json` or a settings file says about such a project: that it
    depends on the framework, the `basePath`, other endings of route files (`argus_core::project`).
  - `api_call`: `requests.get/post/...`, `httpx.get/...`, `session.get/...` when the
    first argument looks like a URL or path; `fetch(url, { method })`,
    `axios.get/post/...`, `axios({ url, method })`, `http.get`, and what stands for `fetch`
    (`typescript/fetches.rs`). The key is the URL as
    written; for a template or concatenation, write the pieces with `${}` holes
    (`${BASE}/orders/${id}`) and set `literal = false`. Also the key of `useSWR("/orders", fetcher)`,
    with `literal = false`: the fetcher sends the request. When a part of the request stands in
    another file or in a function (`typescript/requests.rs`, `python/requests.rs`), `target` has the
    whole of it with the names that are looked for there: `${API_BASE}/orders`, `api.get(/orders)`,
    `send(/orders,{method:POST})` (`argus_core::request` says how it is written). The key is then what
    the call alone says, and `detail` is empty when nothing in the file says that it is a request.
  - `http_client` and `address`: on the module, a name by which other files can import a client that
    sends requests (`detail` is the address in front, `target` the client that it is made of, as
    `createApi(/api)` with what a function is given for it), and a constant or an object that has
    addresses (`target`). `address` with the key `()` is on a function that only gives an address.
  - `sends`: on a function that sends a request to an address it is given. `target` is that request
    with the numbers of the arguments (`/api${0}`), `detail` its method (`${1.method=GET}`). Such a
    function has no `api_call` for it.
  - `db_read` / `db_write`: table names from SQL in string literals (`SELECT ... FROM t`,
    `JOIN t`, `INSERT INTO t`, `UPDATE t`, `DELETE FROM t`), via `facts::sql_tables`.
    A string counts when it gets to a call that runs SQL (`run.rs`), not when it is only data.
    A call on a client of Prisma (`typescript/prisma.rs`), `db.orderItem.create(...)`, has the
    property as its key and `detail = "by_client"`. `literal` says whether the file shows that `db`
    is one, whatever it is called: made of `PrismaClient` or of a class that extends it, declared
    with such a type, or what `$transaction` or `$extends` gives. Otherwise `target` is the name
    that the file imports it or its class by. When only its name says that it is some database,
    `detail` is `by_client_if_described`, and when nothing but the other file can say it,
    `by_client_if_made`. A query of Drizzle, `db.insert(orders).values(...)`, has the imported
    object as its `target`; in a file that does not import Drizzle `detail` is `by_shape`. A call on
    an object (`owners.save(owner)`, `Plant.objects.filter()`, `session.add(x)`, `select(Leaf.id)`,
    `leaf.state = "old"` on a loaded row, `Repository<Leaf>`) has `detail = "by_object"`, no key,
    and the class of the object as its `target`; `literal` says whether the source writes what the
    object is. The table is the one of that class.
    Where the fact holds only when a file describes the table, `detail` says so
    (`argus_core::described`): a word that a helper turns into a name, and SQL in small letters
    that nobody is seen to run.
  - `model_client`: on the module, a name by which other files can import such a client, its class,
    or a function that gives one (`connect()`). `target` is the imported client that it is made of.
  - `table_model`: SQLAlchemy `__tablename__ = "orders"`, Django `db_table = "orders"`,
    TypeORM `@Entity("orders")`, on the class symbol.
  - `queue_publish` / `queue_consume`: pika `basic_publish(exchange=..., routing_key=...)`
    (queue name = routing key when the exchange is `""`, kind `queue`; otherwise the
    exchange, kind `exchange`), `basic_consume(queue=...)`; kombu/celery
    `@app.task(name=...)` is a consumer and `send_task("name")` a publisher; amqplib
    `channel.sendToQueue("q", ...)`, `channel.publish("ex", "key", ...)`,
    `channel.consume("q", handler)` (the fact belongs to the handler when it is a named
    function); NestJS `@EventPattern("x")`, `@MessagePattern("x")` consume and
    `client.emit("x")`, `client.send("x")` publish (kind `topic`); BullMQ `new Queue("mail")` with
    `add` and `new Worker("mail", send)`. A message through an object of another file
    (`mailQueue.add(...)`) has no key, and the imported name as its `target`.
  - `queue_object`: on the module, a name by which other files can import such a queue, with the
    queue as `detail`.
  - `task`: a Python function that a worker runs (`@shared_task`, `@app.task`, `@dramatiq.actor`),
    with the name it is given.
  - `fixture` and `asks_fixture` (`python/fixtures.rs`): a function that pytest calls for the tests
    that ask for it, by the name they ask for, and on a test or another fixture each name that it
    asks for: by a parameter, `usefixtures` or `getfixturevalue`, but not for a parameter that
    `parametrize`, `given` or `patch` fills. `target` of a `fixture` is the function in it that it
    hands out, and its detail is `autouse` when it runs without being asked for.
  - `inherits` / `implements`: class bases, `extends` and `implements`. In TypeScript also a constant
    with an object that has functions and is written for a type: `const stripe: Provider = { charge() {} }`,
    `{ ... } satisfies Provider`.
  - `reference`: an identifier that names a function or class and is passed as an
    argument or used as a decorator without being called. In TypeScript the detail `type` marks a
    name that stands where a type is written, and `value` one that is only read (`{ ...defaults }`,
    `Role.Admin`): `typescript/uses.rs`, once for each symbol and name. `held` is for a variable that
    holds a function of an object and is handed on (`onClick={clear}` with
    `const { clear } = useCart()`); the key says where that stands. An element (`<Card />`) is a
    reference and a call: showing a component runs it.
  - `default_export`: on the symbol a TS/JS file exports as default
    (`export default function f`, `export default class C`, `export default f;`).
  - `component`: an app of Vue makes a component known in all its templates
    (`app.component("BaseButton", BaseButton)`), by the name that is the key.
  - `bound`: what a name means on one line of a symbol, where it is not simply the one
    function or class of the file called like it (`names.rs`): a parameter or another local
    value, an import, one of several, nothing of the file, or the id of the symbol meant. In
    Python, TypeScript and JavaScript the scopes of the language decide. In the languages of
    `names/blocks.rs` only bare calls are looked at, and a file is read a second time for it
    only when a called name is also written where it is no call. A module of TypeScript or
    JavaScript has one more, with the key `*`: the names that it uses and neither declares nor
    imports (`names/script/globals.rs`).
  - `at_top`: what a name at the top of a Python file is, where no symbol and no import says it
    (`names/python/top.rs`): another name of something (`run = tasks.run`), a variable that hides a
    module or an import, one that only a function of an `__init__.py` imports, one bound in two ways.
    `Db = Annotated[Session, Depends(get_db)]` is another name of `Session`. In TypeScript and
    JavaScript (`names/script/objects.rs`): the name in the file of what other files get under another
    one, with `export { BaseButton as Button }` or `export const Button = BaseButton`. It is told only
    for other files; in the file itself `Button` can be one of a library.
  - A type that is written in Python (`order: Order`, `-> list["Order"]`, a field of a class) is a
    `reference` with the detail `type`, once for each owner and name (`names/python/uses.rs`). A
    function or class that is handed on or read (`serializer_class = OrderOut`, `{"csv": to_csv}`,
    `Status.PAID`, `except Refused`) is one with the detail `value` (`python/values.rs`), when the
    file defines it or imports it. For `OrderOut.model_validate(row)`, `get_settings.cache_clear()` and
    `save(Status.PAID)` the resolver adds a `REFERENCES` edge to what stands in front, unless the
    member itself is found.
  - In C#, Go, Java, Kotlin (`type_uses.rs`) and Rust (`names/rust.rs`) a `reference` with the detail
    `type` is for each type that a function names in its parameters, its result and its bounds, and a
    class in its fields and in what its base is made for (`Repository<Order>`). Left out are type
    parameters and the types of the language, and what stands in a body is not read.
  - `typed` / `field` / `returns`: the type that the source writes for what a member is called
    on. Java, Kotlin, C#, Go, Python, TypeScript/JavaScript and Rust (`receivers/`, `names/`).
    `typed` is on the calling symbol and the line of the call: the first name of the receiver,
    and its type (`OwnerMapper`) or what gives it (`Store::open()`). `field` is on a class,
    `returns` on a function, with the wrappers around the type (`Result`, `Promise`); in Python,
    TypeScript and JavaScript also without a written type, when all its `return`s give the same.
    A `field` on a module is what other files can import of it and is no symbol: a constant of
    Python, TypeScript or JavaScript that is set once (`export const client = new ApiClient()`),
    and what stands in an object literal, also in one that a function hands back
    (`useCart().addItem`, `names/script/objects.rs`). A variable that is called itself has a
    `typed` with the key `addItem()`, which says where its function stands (`save = store.save`). The
    parameter of a test has what its fixture gives (`@order()`). What a hook is asked for
    is in it: `useCart(.addItem)` for `useCart((s) => s.addItem)`, and `useCart(_)` when that is not
    plain. None is
    written for a type that no repository has (numbers, text, lists), for a variable that is
    set to two types, or where no call asks for it. **They are for the resolver alone**:
    no edge, no search, no pack and no text has them (`argus-retrieve/tests/resolver_facts.rs`).
  - `members` (`members.rs`; TypeScript, JavaScript, Python, Go, Java, Kotlin, C#, Rust, PHP): the names
    of the fields of a type and of the members of an enum, which are no symbols, each with its line. One
    fact for a type, with at most 2,000 names. In TypeScript `target` has those that hold data: a call
    of such a name is not taken for a function that is called so. It makes no edge.
  - For SQL, `literal` describes the table name: a table written out in a template
    string or f-string that interpolates only values is still `literal = true`.

## argus-resolve

```rust
pub fn resolve(input: &ResolveInput) -> Resolved;   // pure and deterministic; output sorted
pub fn resolve_with<E>(                             // the same, with the calls handed over one by one
    input: &ResolveInput, threads: usize,
    each_call: impl FnOnce(&mut dyn FnMut(CallSite)) -> Result<(), E>,
) -> Result<Resolved, E>;
```

- **Imports.** Python rules are the ones in the original `Store::rebuild_edges`
  (dotted suffix lookup, relative imports), in `python_modules.rs`. A file is found by its last
  name only from a folder that can be on Python's path, and of several files that fit only one
  whose root folder the importer is in, a `src` beside it, or a project that is installed
  (`pyproject.toml`, `setup.py`); of several such, the one of the same service. It is certain when the
  importer is in that folder or the project is installed, and when a file around the importer has the
  imported name at its top. Else it is a guess, as `import redis` beside a `redis.py` in a package. A
  module of the standard library is a file of the repository only beside the script. External is what
  nothing here is called like, and what a package here does not have (`from shop._core import scan`, made
  when it is built). No function of the repository is taken for a name that stands for a module
  (`importlib.reload(orders)`), and what is imported stands at the top of a file, also for a guess.
  `from shop import checkout` is what the `__init__.py` of `shop` binds to the name,
  and a module `shop.checkout` only when it binds none (`python_names.rs`). A name is followed from file
  to file, through imports and second names, to its definition. That is as sure as the least sure step:
  what only a function there imports, or what is bound in two ways, is a guess. TS/JS
  (`script_modules.rs`): a relative
  specifier is tried as written, then with `.ts .tsx .js .jsx .mjs .cjs`, then as a
  directory with `index.*`. Any other is looked for as the settings of the project say it: `paths` and
  `baseUrl` of the nearest `tsconfig.json` or `jsconfig.json` with what they extend, `imports` (`#x`)
  and the packages of the workspace by their names in `package.json`. Without settings `@/` and `~/`
  are the project or its `src`, as a guess (0.60) when one file fits. What is left is external. A
  resolved import gives an `IMPORTS` edge File -> File, `static`, confidence 0.90. A name that a file
  only hands on is followed through any number of files, `export *` too, and is as sure as the
  weakest step.
- **Calls on a value of a written type** (`typed.rs`, `types.rs`). `mapper.map(x)` with
  `private final OwnerMapper mapper` goes to the `map` of `OwnerMapper`, before any name is
  matched. The type of the first name is followed field by field and call by call
  (`self.store.open()?.load()`), then to the member of the last type or of a base of it.
  - `static` (0.90, in the same file 0.95) only when the type is written and each step is
    found without a guess: the file itself, its package or namespace, an import, a path.
  - `inferred` (0.60) when a type was found only because one class of the repository is called
    so, or through a step that is not known.
  - The method of an interface or a trait gets the link, and a second one, `inferred`, goes to the
    method that runs when exactly one class (in TypeScript also an object written for the interface)
    outside of the tests implements it. Only for a value
    whose type is the interface or an abstract class, and only from the classes below that type:
    a value of a class that can be made runs what that class has, and `super` has no second link.
    A Python `Protocol` and an interface of TypeScript need no class to name them, so when another
    class or object outside the tests has a method of that name, there is no second link.
  - An object that another file makes (`client.load()`, `api.orders.load()`, `ns.client.load()`)
    is followed through the import and the files that hand it on (`typed/objects.rs`). It is
    `static` only for a constant: a `let`, a name that is set twice, and an object in which a
    function is replaced say nothing. What a function hands back is followed in the same way
    (`const { addItem } = useCart()`, `cart.addItem()`), also through a second function that hands it
    on. A function that is written in that object itself is a symbol only in a store. Else a call of it
    has no link.
  - A store of zustand gives the part that it is asked for, and all of it with `getState()` and with
    the `get` of its own functions. Any other hook gives what it gives, whatever it is asked. In an
    action of Pinia `this` is the store. Nothing is certain of a store that a function makes, of one
    whose function has several `return`s, and of what stands in front of a spread (`...slice(set)`).
  - Two types fit -> `unresolved`. A type of a library -> external: such a call is no longer
    given to a function of the repository that has the same name. So is what a function of a
    library gives, but for a few that give what the repository put in (`useContext`, `inject`,
    `LocalProxy`; `HANDS_ON` in `typed.rs`): there the match by name goes on.
  - A known type without the member: in Kotlin, C# and Rust it can be added from outside (an
    extension that no import leads to, a trait for any type), matched by name -> `inferred`. In
    Python, TypeScript and JavaScript an attribute can hold a function: external, or `unresolved`
    when the repository has two or more functions of that name.
  - Rust: the method of the type itself comes before the one of a trait. `PathBuf::from(x)` and
    the other conversions of a type the repository only gives traits to are the library's.
  - The answers for a type and a name are kept for the run (`Typed::has`, `Typed::added`): many
    calls ask the same, and a name such as `fmt` has thousands of members.
  - Which type a name means is the rule of each language: packages and imports (JVM),
    namespaces and `global using` (C#), and for these three the types nested in what a class extends,
    as far as that is in the repository; folders and the module path of `go.mod` (`go.rs`;
    guessed from the imports by `go_modules.rs` only where no `go.mod` covers the file),
    crates and modules (`rust_modules.rs`; `crates.rs`, with the names in `Cargo.toml`), imports
    (Python, TypeScript, with the names in `package.json`).
- **Names and paths of Rust** (`rust_modules.rs`), of functions and of types. `mod store;` leads to its
  file, also through `#[path]`, and a `use` or `pub use` to the module that it names, through any number
  of them, so `open()` below `use crate::store::open` is `static` (0.90, in the same file 0.95). What a
  module has itself or names in a `use` comes before what `use store::*` brings in, which leaves out
  what is not given to that module. `src/main.rs`, `src/lib.rs`, each file in `src/bin` and in `tests`
  begins a crate of its own. A crate that has no `Cargo.toml` here is a library, and what comes from it
  is external. `#[cfg]` is not decided: of two that a name can stand for none is chosen. Where a module
  does not have the name, a macro can have made it, and the match by name goes on. Where a `mod` or a
  crate is not found, the folders of the files tell the module, which is certain only for the very
  place that the path says. An `impl Order` in another file than `Order` is of the type that the
  name means there, so its members are told from those of another `Order` of the crate.
- **Functions that stand elsewhere, of Java, Kotlin and C#** (`typed/imported.rs`). A bare name that no
  type around the code has is the function that an import names (`import static shop.Money.roundUp`,
  `import shop.text.slug as short`), then in Kotlin one of the same package, and then one that is
  brought in with others (`import static shop.Money.*`, `import shop.text.*`, `using static
  Shop.Money`). It is `static`, and `inferred` (0.60) where something that is not read here can have
  one of that name before it or beside it: a base of a type around the code, the receiver of a lambda
  of Kotlin, a class or a package of a library that is brought in with `*` too, Kotlin itself
  (`check`). In Kotlin it is a guess too where a place further away has one, since the call is of that
  one when the arguments do not fit the nearer one. A name that an import takes from a library is
  external, and so is the one of a property that holds a function. Of two functions none is chosen, as
  of those that Kotlin has for each platform (`expect`, `actual`). An extension of Kotlin that is found
  in the same way is `static` on a value of the type that it is written for. `this@Page` is the class
  of that name around the code.
- **Other calls.** `self` receiver -> method of the same class (static 0.95); bare name -> the
  callable of the same file that is in reach there (static 0.95) or imported name (static
  0.90), as a `bound` fact says, and without one the only callable of the file with that
  name. A parameter or another local value is no static call, unless the file says which
  function a variable holds (`read = load`, `_, load = make()`), and `resolve` and `reject` of a
  `new Promise((resolve, reject) => ...)` are of the language; an import takes only what
  stands at the top of its module; receiver that is an imported module -> callable in that module
  (static 0.90); receiver that names an imported or same-file class (`Repo()`, `Repo`) ->
  its method (static 0.90). Otherwise repository-wide by name: one candidate -> `inferred`
  (0.50 bare, 0.40 with a receiver); several -> `unresolved` to the placeholder
  `unresolved_id(name)`; none, or a too-common method name on a receiver -> external
  (counted, not stored). A name that a module of TypeScript or JavaScript neither declares nor
  imports is a global (`new DataView(bytes)`), and so is such a type: nothing of another module is
  meant, unless the project uses a tool that puts names into files (`nuxt`, `unplugin-auto-import`).
  Behind something that a class of the repository holds (`Order.objects.create()`) no function that
  stands alone is meant.
  Some names are known without an import (`known_names.rs`): components that an app of Vue registers, and
  in a project of Nuxt those in `components/` (`media/Card.vue` is `MediaCard`) and the functions in
  `composables/`, `utils/` and `stores/`. Such a link is `inferred`, and there is one only when exactly
  one thing has the name: 0.60 by the rule of Nuxt or of the own package, 0.50 by the name of the file
  alone or where another package or tool (`unplugin-vue-components`, `unplugin-auto-import`) says it.
  In Go a bare name is looked for in the same folder and in packages
  imported with a dot only, and `tax.Rate()` in the one folder the import of `tax` leads to
  (`go.rs`, static 0.90; into another module of the repository without a `replace` `inferred`
  0.40). A package that is none of the repository is external. `go.rs` is the one place that
  says which folder an import is; the calls on a value of a written type ask it too. A TS
  default import resolves to the target file's default export when the indexer marked one,
  otherwise to the callable with the alias name.
- **Facts.**
  - `api_expose` -> ApiEndpoint node (`endpoint_id(method, route)`, name `"GET /orders/{}"`,
    service of the handler) and `EXPOSES_API`; `static` 0.90 if literal, else `inferred` 0.50.
    Several services with the same method and route have an endpoint each (`endpoint_id_in`); what
    only a test registers does not count for that.
  - `api_mount` -> no edge of its own: the routes of the router it names get its prefix
    (`mounts.rs`), from the innermost router outwards. A file with several routers says on which
    one a route or a mount is registered (`api_router`); without that it is a guess. So is a route
    on a router that serves nothing by itself and that nobody is seen to mount.
  - A view of Django (`python_views.rs`) -> an endpoint for each HTTP method that it answers: by
    `api_answers`, by the methods of its class and of its bases, and by what the known classes of
    Django and the REST framework have (`ListCreateAPIView`). The handler is that method, or the
    view when a library has it. Nothing known: `ANY`.
  - `api_documented` -> the same for a route that stands above its handler, under the prefixes of
    the `api_mount` facts that name the handler. Named by none while others of the service are:
    nothing. A router that is not found: the path as written, `inferred`. Paths of Rust are followed
    through the `mod` declarations to the file (`targets.rs`), and are `static` then. In Python, with
    the router as target: the route that it has too when another file mounts that router itself.
  - `api_by_folder` -> the same for a route that the folders make (`folders.rs`), when
    `web_project` facts or an import say that the folder is in a project of the framework;
    otherwise nothing. The rest of a path is `{...}` (`argus_core::REST`) and matches one segment
    or more. Two projects that serve the same method and route have an endpoint each, as two
    services do. Facts with `literal = false` of one export
    count only when they name one function between them.
  - `api_call` -> first fill in what other files and functions say of it (`requests.rs`, with
    `http_client`, `address` and `sends`): names are followed through the imports (`clients.rs`),
    functions as those of a call are (`calls.rs`), and what is not found leaves a hole. When no
    request comes of it, or none that an endpoint fits, what the call alone says counts. Then
    match the normalized path against exposed endpoints segment by segment (`{}` in the
    declaration matches any segment; methods must agree unless either is `ANY`). What stands in
    front of the path (`routes.rs`, `Front`) says whose endpoints count. Nothing: those of the
    program the call is written in (the nearest `package.json` or project around a script), and
    in a program that goes by folders and has none, not those of another such program.
    `${basePath}`: the same, with the base path of the settings in front; any other hole: both
    readings, open when both fit. A host of the internet: no `{...}`, and the others stay open. A
    route with `{...}` counts only when no other fits, and within one program that goes by
    folders the closest route does (a written segment before `{}` before `{...}`).
    One endpoint -> `CALLS_API`, always `inferred` (0.60 when the call
    is literal, else 0.50): a URL path is a name match, not proof. Several ->
    `unresolved` edge to a placeholder ApiEndpoint (`unresolved:GET /x`, kind
    `unresolved`). None -> external, counted under `"CALLS_API/external"`, not stored. A
    route that only a test registers is left out for a caller that is no test; when it stands in
    for a host on the internet, the edge is `unresolved`.
  - `db_read` / `db_write` -> DbTable node and `READS_FROM` / `WRITES_TO`; `static` 0.90
    if literal, else `inferred` 0.50. The table is looked for among those the files describe
    (`tables.rs`, `near.rs`): first those of the same service, then those of a service that
    holds nothing but a database (`shared.rs`), then all others, which are at most `inferred`,
    as is one of several. A schema in front of the name must fit (`auth.users` is not
    `public.users`). What no file describes gets a node for its name, with an empty `kind`.
    A fact `by_object` takes the table of its class, also through a repository class that names
    it; without a class that has a table there is no edge.
    A fact `by_shape` is `static` when its import surely leads to a table.
    A fact `by_client` takes the table of the model that the nearest schema of Prisma has for the
    property (`orderItem` is `model OrderItem`). It is `static` when the file, or the one that the
    import leads to (`clients.rs`, by `model_client`), shows the client and only one schema can be
    meant. A client that is only called like one is `inferred` 0.40, and one
    `by_client_if_made` that the import does not lead to is none.
    With `counts_if_described` the use is `inferred`, and left out (external) when no file
    describes the table. With `sure_if_described` (Python: a call named as one of a database library,
    `cur.execute`, in a file that imports none) it is `static` only when a file describes the table.
  - `table_model` -> the class gets `READS_FROM` and `WRITES_TO` to its table (`static`
    0.90). Any symbol with a stored `CALLS` or `REFERENCES` edge to that class gets
    `READS_FROM` the table as `inferred` 0.50 (read or write is not known).
  - `queue_publish` / `queue_consume` -> Queue node and `PUBLISHES` / `CONSUMES`; `static`
    0.90 if literal, else `inferred` 0.50. Without a key it is the queue that the import leads
    to (`clients.rs`, by `queue_object`), and nothing without one.
  - `asks_fixture` (`python_fixtures.rs`, `typed/fixtures.rs`) -> `CALLS` of the fixture that the name
    means there, `static`: pytest looks in the class of the test, in its file, where an import counts
    too, and then in the `conftest.py` of its folder and of each one above. The nearest is meant. A
    fixture of pytest or of a package that adds some is external. What the fixture gives is the type of
    the parameter, and a function that it hands out is what a call of the parameter runs.
  - `task` (`python_tasks.rs`) -> `send_mail.delay(7)`, `.apply_async()`, `.s()` and the like are
    `CALLS` of the task when the name in front leads to it. `send_task("shop.tasks.send_mail")` calls
    the task with this name or at this path. A task that the sender cannot import is a guess.
  - `inherits` / `implements` / `reference` -> in Java, Kotlin, C# and Rust the base of a class, and in
    TypeScript the type of an object, is looked for by the same rules as a written type. Else looked up like a bare call but against
    classes and interfaces (any symbol for `reference`): same file `static` 0.95,
    imported `static` 0.90, single repository-wide match `inferred` 0.50, several
    `unresolved` (not stored for `reference`), none external. A `reference` with the detail `type` or
    `value` counts only by what its file says, never by the name alone, and one with `type` does not
    make its owner a reader of the table that the class stands for. `orderSchema.parse(x)` gives a
    `REFERENCES` edge to the constant in front, and so does `limits.WRITERS.get(kind)` in Python.
    An action of Redux Toolkit has one to its reducer (`const { addItem } = cartSlice.actions`), and a
    hook one to its endpoint (`useGetOrderQuery` to `getOrder`), when both stand in one file.
- **Databases** (`schema.rs` and its folder). `schema(files, sites)` replays what the migrations,
  schema files and model classes say into `Resolved.schema`: which files belong to one database and
  in which order they run (`order.rs`), what each statement changes (`replay.rs`), which schema file
  describes the database of the migrations next to it (`beside.rs`), which migrations belong to the
  classes of another service (`apart.rs`, by the imports of `env.py`, or as a guess by the names
  alone; never when the columns differ), and which class stands for which table (`models.rs`). Each
  table is a DbTable node, `kind` is the id of its database. A foreign key is `REFERS_TO`: to a table of
  its database, or else of the same service. The key of a class may also lead to a database the services
  share, as a guess. `no_tables` says why a name the code uses is none: a view, renamed, dropped, or made
  only by a file nobody runs.
- **Derived edges.**
  - `TESTED_BY` symbol -> test, for every stored non-unresolved `CALLS` edge from a test
    symbol to a non-test symbol, with the call's provenance.
  - `DEPENDS_ON` service A -> service B (A != B) when A has a non-unresolved `CALLS`,
    `IMPORTS`, `INHERITS`, `IMPLEMENTS` or `REFERENCES` edge into B; when A calls an
    endpoint B exposes; when A consumes a queue B publishes; when A reads a table B
    writes. Provenance is that of the strongest underlying edge, but through a table at most
    `inferred` 0.60: two services can each have a table of that name.
- One edge per (from, to, type): the highest confidence wins. Self edges are dropped.
- `stats` counts stored edges by `"TYPE/method"` plus `calls_external` and `imports_external`.
  `calls_dropped` says by name which of the external calls were left out only because their
  name says too little.
- **What is never matched by a name alone** (`dropped.rs`, `reach.rs`): a name under four
  letters, a name that classes of every kind have (`get`, `run`) and a member of the language's
  standard library, on an object of unknown type (`dropped_name(lang, name)` is the rule, for
  answers too); Python and JavaScript/TypeScript with each other; a test symbol from production
  code; a name the source shows to be something else (a built-in object, a function of an
  imported library); what a store has, since `clear` is only reached through it.

## argus-store

`LadybugStore` implements `GraphStore` (`pub type Store = LadybugStore` is kept).
`LadybugStore::open(path)` creates the schema, records `schema_version` and tries
`LOAD fts`. Schema version 2 follows `docs/PLAN.md` section 4 with these additions:
`File` and `Symbol` keep `service` and `file_path` columns for cheap lookups; staging
tables `CallSite`, `ImportSite`, `FactSite` and `SchemaSite` hold what the indexer extracted;
`UsageRecord` and `HandoffNote` hold the usage log; timestamps are INT64 unix seconds.
Every relationship table except CONTAINS and MENTIONS has the columns
`confidence DOUBLE, method STRING, evidence_file STRING, start_line INT64, end_line INT64, commit STRING, created_at INT64`.
A database that never holds a graph, such as the usage log, keeps version 3
(`Store::open_records`), because none of its tables changed since and 0.1.0 refuses a higher one.
An older schema version is migrated by dropping and recreating the graph tables (they
are rebuilt by the next `argus index`); usage and handoff tables are kept. A kept table
that gained columns after its first release gets them added (`ADDED_COLUMNS`), and rows
written before read the default: v0.0.2 added `UsageRecord.rule_stats` and `monitor`
(JSON strings of counts, written by the proxy), `removed_tokens_sent` and
`added_tokens_sent`. Schema version 4 holds the databases the files describe
(`argus_core::schema::Schema`, `databases.rs`): `SchemaSite` has one row for each statement or
model class, with its operation as JSON, and `FactSite.target` the column a fact is about.
`DbTable` gained `database` (the id of its database, "" for a table only code names; a node
lookup gives it as `kind`), `def` (the table as JSON, "" when no file describes it) and
`comment`. `DbSchema` has one row for each database: its name, its source, the order of its
tables, its enums and what could not be read. `replace_edges` writes them from
`Resolved.schema` and `GraphStore::schema()` reads the same value back. What did not change
keeps its row, also because LadybugDB does not use the place of a deleted row again.
`GraphStore::get_usage(id)` reads one record, which the proxy uses to continue a conversation's
counters after a restart.

`Store::open` refuses a database with a higher version than it knows. 0.1.0 does so too: it writes
into no graph of version 4, and the graphs it makes itself have version 3, so each is made again
as a whole when a later Argus opens it, whatever the record of the rules in it says.
`Store::open_records` is for a database that never holds a graph, the usage log: it keeps version 3,
so the daemon of 0.1.0 starts when an update is taken back.

A process can be stopped at any moment, also while a full-text index is made. LadybugDB 0.22.3
cannot play the making of such an index back from its log: opening the database would end the
process. So `log::mend` takes that one record out of a log that was left behind, before the open and
under the lock LadybugDB itself takes on the file. Every row stays, and the indexes are made anew
after the open, over the tables that the stopped one left (`schema::drop_left_over`). A graph that
an earlier version left in this state is repaired the same way.

The rows of a bulk load of edges are in no log either, only the deletion of those they replace. They
are on the disk when the checkpoint after the commit has gone well. So stored edges are replaced in
bulk only where that checkpoint has room for certain (`room::is_ample`), and by statements elsewhere;
a run whose edges could not be written to the file has not finished, and the next one does it again.

A zero byte in a text is stored as a space: a full-text index could not let go of the row again.

`GraphStore::copy_code` (`copy.rs`) writes the graph to a new file for another checkout of the same
repository, also while it is open and being read. The write lock is held and the log written back
while `/bin/cp` copies the file (a clone on macOS): a process that closes any handle of
the file itself loses its lock. The copy has no usage, notes, facts, pages, commits and runs, and
says that its last run did not finish, so the index run behind it resolves every edge again.
`argus_retrieve::start_from_copy` decides when that is worth it.

## argus-usage

Parses Codex token usage (`codex exec --json` event stream and `rollout-*.jsonl` session
files) into `TokenUsage { input_tokens, cached_input_tokens, reasoning_tokens, output_tokens }`,
builds `UsageRecord`s, and aggregates them into a report: per level and overall, tasks,
attempts, escalations, success rate, tokens by class, cached share of input, and cost
from a configurable price table. No database access; callers persist through `GraphStore`.

It also reads what replaying a session needs: `rollout_items` (tool calls and their
outputs), `rollout_files` (the session files of the last days, archived ones included),
`rollout_requests` and `rollout_cwd`. `compare_arms` compares the proxy's two arms
(`proxy`, `proxy-holdout`) by per-session medians with `bootstrap_median_diff` (95%
interval, 2,000 resamples, xorshift64* with a fixed seed), and only from 30 sessions per
arm (`MIN_ARM_SESSIONS`); `bootstrap_interval` is the same resampling for any statistic,
which `argus ab` uses for its interval clustered by task. `proof.rs` answers "Does Argus save?"
from the stored records, without a database: it compares conversations (with their copies and
sub-agents) that a coin put into two groups, within the same model and the same share held out,
measures what Codex looks up again after a compaction (`working_map`), does the same for the lines
that are tested (`focus_line`, `batch_reads`), says what thinking costs (`thinking`) and adds up what
Argus removed and added (`calculated`). `prices.rs` has what a cached and an output token cost against a
new one, by model, for the thinking and the what-if tables. `proof.rs` also writes the sentences of every answer, so the page, the
app and `argus report` say the same. `compare_arms` is kept for the status of older apps. Sessions
of Codex's background requests (`proxy-background`) are in neither arm, and `background_session` and
`background_thread_source` tell such threads apart in rollouts and turn metadata.

## argus-filter

Runs the configured or auto-detected lint, type and test commands for a repository and
reduces their output to failures: file, line, rule or test name, message, and a short
excerpt. Adds the `git diff` hunks of the files named in failures. Reports raw and
filtered sizes so the saving can be measured. Never drops a failing test.

- Parsers, one per tool (`parse/`): pytest, cargo (rustc, clippy, libtest and nextest,
  suites counted), jest, vitest, tsc, eslint, pyright, mypy, ruff and flake8, and since
  v0.0.2 go (`go.rs`: go test text and `-json`, go build, go vet, panics), golangci-lint
  (`golangci.rs`), Maven (`maven.rs`), Gradle (`gradle.rs`, Kotlin diagnostics included)
  and gcc/clang (`cc.rs`, linker errors included; last when the tool is not known,
  because its diagnostic line is the most generic). When the tool is not known, every
  parser runs and their failures are merged; a parser that owns a file type (C sources,
  JVM sources) drops the generic readers' duplicates of its lines.
- `filter_for_proxy(tool, text, opts) -> ProxyFiltered`: the proxy's entry. Beside the
  failures and the text it says whether a parser recognised the output, whether the
  tool's own closing line is in it (`closed`), whether anything but the tool's epilogue
  follows that line (`trailing`), and how many failures the tool counted or a line said it
  had that no parser read (`unparsed`). With `keep_warnings`, warnings are kept, grouped by
  rule with every location (`format::group_by_rule`), and never capped. `argus check`
  (`filter_output`, `filter_with`) is unchanged by these: its output stays byte-identical.
- `normalize_terminal` (escape codes removed, carriage-return redraws applied, trailing
  blanks trimmed), `strip_ansi`, and `collapse_repeats` (`repeat.rs`: a run of 3 or more
  identical lines of 8 or more characters becomes the line and
  `argus: the line above repeats N more times`). Each is idempotent and returns the input
  itself when nothing changes.

## argus-retrieve

- `index_repo(store, root, opts) -> IndexReport` (the pipeline above; the only place that calls both
  the indexer and the resolver).
  `refresh_if_stale` runs it when the tree is another one than at the last look: other commits, or
  other changed files by size, time of the write and time they were put in place. The files that a
  run goes by and git does not report are looked at so too (`Scan::unreported`): what a link leads
  to, each `.ignore`, and a `go.mod` or `go.work` that a `.gitignore` names. Outside git, and
  where git cannot tell, every file is looked at so. No file is opened for it. Two things are not
  seen before the next run: a change in a file that git was told to take as unchanged
  (`git update-index --assume-unchanged`), and a new `.ignore` or `go.mod` below the top folder
  that git ignores.
- `impact(store, ids, opts) -> Impact`: who is affected by a change, walking dependency
  edges backwards (`EdgeType::from_depends_on_to`), bounded by depth and node cap, with
  the path provenance (lowest confidence and weakest method on the path). Tests have a cap of their
  own, so they take no place of code. Where a cap cuts a step, a guess and what only names the class
  (`REFERENCES`) go first. What 50 or more pieces of code use is listed and not followed, and what
  only a test fills or requests is not affected. One look behind the ends of the walk (`Beyond`) tells
  whether the numbers are all; else they say "at least", and a line says what was not followed. Test
  code that other test code uses is no test to run (`traverse/to_run.rs`): a fixture, a helper, a fake.
  From the test code at the ends of the walk it goes on for up to three steps to who uses it, and from a
  method of a class in the tests also to who makes an object of that class. An impact lists such code on
  its own, for a new signature has to be written there too. Where no test that runs the code is that
  near, the ones that lead there over more steps are given (`far_tests.rs`, the rule `FlowsTo`). A test
  with a message on its way is told apart from those that run the code, in an impact and a pack as in
  an answer: whether it runs the code is not known. Such tests are counted and named on their own, a
  fixture as a fixture, and an impact does not list them among the tests to run. Where the walk met a
  test that runs the code and none through a message, an impact and a pack do not look for linked tests
  further away; an answer names them. A class
  stands for itself and its methods, a file for everything in it (`with_members`), so a class that is
  only used through its methods is not called unused; files that import one of them without a use that
  the graph found are listed on their own.
- `trace(store, id, direction, depth) -> Trace`: call paths with line references.
- `whole_type.rs`: the places of a type that is written in several: the `impl` blocks of Rust in other
  files of its crate, and the parts of a `partial class` of C#. Each is a symbol of its own in the graph.
  A question, an impact, a list of dependencies and a tool take them together, and the type is named once.
  A pack starts at the places that other words of the request fit, or else at the type itself, and names
  the other files.
- A call through a base class or an interface (`may_run.rs`): `provider.refund()` names the method
  of the interface and runs that of the object. No edge says so. When somebody asks, the types
  that extend or implement one another are read, and the call is told as one that "may run" the
  same method below: in `impact` who calls it above, in `trace` a step marked `[may run]`, in
  `ask` a step of the way from one to another. A flow follows only the one method there is; of
  several none is picked, and they are named. A call by `super`, `Base.method(self)` or on a new
  object runs exactly the method that it names, one on `self` that of its own type or of one
  below, one on a variable that is written with a type (`fact::TYPED`: `card: CardProvider`) that of
  this type or of one below, and a constructor is never meant. This is told in Python, TypeScript,
  Java, Kotlin and C#. Go and Rust keep no symbol for a method of an interface
  or a trait that has no body, so nothing is told there. A class of TypeScript or Python can fit an
  interface or a `Protocol` that it does not name (`may_run/fits.rs`). It does when it has all the
  methods that an object must have, when both are in one package (the next folder above with a
  `package.json`, `pyproject.toml` or `setup.py`), and when these are more than one, or one with a name
  of several words. Then who asks about the class is told of the certain calls of the interface outside
  tests; a flow down from such a call does not name the class. A call that makes an object names the
  class: it counts as a call of the constructor that runs, that of the class or of one above it.
  Where another base or a decorator of Python can bring the constructor, none is named.
- `users(store, things) -> Users` (`users.rs`): who uses a thing, in a few words, for
  `search_symbols` and `get_relevant_source`: the files with a link that the source writes, those
  with tests, and apart from them the ones that are linked by name alone or by a call that may run
  it; for a thing that no other file uses, the endpoints it handles. Without any of it the words are
  "the graph knows no user", for a missing link proves nothing. Who reads a property or a
  getter is not in the graph, so of one without a user it says just that. The calls of its name
  whose target is not known are counted beside the users, when they are written in a language that
  can call it (`open_uses` in `traverse.rs`); in the order they count last. A list with several things
  of one name tells them once, behind the list (`Users::in_a_list`).
- `dependencies(store, id) -> Deps`: upstream and downstream edges with provenance, of a class or
  a file with all its members, with the calls of its name that have no known target and those that
  may run it through a base type. The answer names who uses it before what it uses, each list with a
  share of the budget, and a thing that is used once, with how often. Of a table the two lists are who
  reads and who writes it, of a queue who takes from it and who sends to it.
- `evidence_pack(store, task, opts) -> EvidencePack`: seeds (names the task writes as code,
  then BM25; a plain word names nothing, whatever symbol is called so), expansion, ordering
  (hops, then proximity), token budget (tiktoken-rs, default 6,000). Of a name that more than four
  things have, the seeds are those that another word of the task fits, or else, when nothing else is
  named, the two used most beside the best of the search; a sentence says how many there are. What is
  left of an address or an option (`/health`, `--json`) is no such name, and a product in a sentence
  (OpenAI) means no heading of a guide. A table that is named stands for what makes it and for code
  that writes it, a file of code for its best hit or what is used most in it, before any text.
  Where a file, a table or code is named, the search adds only what one more word of the task
  fits. The copy of a file starts nothing and is named in one line. At most 60% of a pack is
  source (`pack/source.rs`): in the order of rank whole functions, and of one that finds no room
  a part, whose markers give the numbers of the lines that are missing. The sections around the
  seeds (`pack/around.rs`) take their lines in turn; what finds no room is named at the end.
  Who uses a method uses the class: a seed that is a class or a file is followed from its members.
  A function that is written more than once under one name (`definitions.rs`) shows up to
  three of its definitions and names the lines of the others.
  A seed with more than 20 direct users shows 5 of them and the number of the others. When
  the task writes two names as code, the way from one to the other comes first (`pack/way.rs`:
  the rule `FlowsTo` of the ontology, at most 7 steps, each with its place); a task that asks for one is
  told when there is none. The first sentences (`pack/short.rs`) say how much is affected and which
  tests there are, "at least" where more is known or may be, and how many of them rest on a guess. Tests
  that are linked through a message only are counted and listed on their own; where one is near, a
  longer way that leads through none is looked for. Of
  code that nobody or only a test is known to use they say who may run it through a base type, or which
  files have its name (`ask/named.rs`: read once for all names, with limits by number and none by time,
  so the same graph gives the same bytes); no sentence concludes anything from a missing link.
- `already_there(store, request, starts, told, most)` (`already.rs`, `already/`): what a project
  has already for a request: the tables closest to it by their names (one that it names with who writes
  and reads it, `table_users.rs`), the shared functions, hooks and components it names, and, when it
  is about a page, the components that the pages of a package use most. A word within a name of the
  code asks for none of them (`get_db_path`). It is a section of a pack when there is something to say,
  and the whole pack (`already_pack`) for a request about something new. `told` are the marks of what
  the conversation has. A component of Vue that needs no import has only likely users, and the line
  says that.
- `roles.rs`: what comes first. What people write stands before what is generated or copied, and that
  before tests and fixtures: in search, in lists, in the map, and where a name has several meanings (when
  one of them is written by people, that is the one a question is about, and the others are named below
  it). A question is about an action of Redux and the reducer of this name together (`ask.rs`).
  A pack starts at no fixture, and a hit in generated or copied code weighs 0.3, unless the request
  says so (`fixture`, `mock`, `generated`, the name of the file) or gives a name that only they have. A
  table or an endpoint is what it is, whatever its file is for.
  A test that fits a request stands for the code it calls (`led_by_tests` in `seeds.rs`): its name often
  has the words of the request where the code has only a few of them. What it calls for certain gets its
  score on top of its own, and the test itself is no start, unless the request is about tests. One that
  speaks of a test (`the test of a refund fails`) starts there.
- `said.rs`: whether a request is about a symbol that the search found, by the stems of its words.
- `architecture(store, service) -> Architecture`: services, their dependencies, APIs,
  queues and tables. `architecture_within` gives them in a budget (`sections.rs`): when not all fits,
  each section has its share, with the names of the most used things first, and the names of the tables
  stand before everything else.
- `near_tables.rs`: pure functions over two states of the stored schema: the tables that are new
  (`added`), the old ones each is compared with (`old_tables`), and those in the order of how much
  of the rare words of name and columns they share (`closest`). An order and no verdict.
- `components.rs`: a name that no symbol has can be the tag of a component: `base-button`, or `MediaCard`
  for `components/media/Card.vue` of Nuxt. The lists of `already_there` say such a name too, when a
  template has it.
- `second_names.rs`: a name that no symbol has can be another name that a file gives something:
  `export { BaseButton as Button }`, `export const Card = BaseCard`, `import Avatar from "./avatar"`,
  `use files::open as open_shelf`, `Config = Provider` at the top of a Python file. The name is followed from
  file to file as the imports say, at most four steps, and each step only to a file that the import can
  mean. So `Button as LibButton` from a library is never taken for the `Button` of the project. A question, a tool
  and a pack are then about the thing itself, and one sentence says so: "`Button` is another name of
  `BaseButton` (src/ui/button.tsx:6)." Not found is a Rust name that no code of its file uses, as in `pub use`.
- `members.rs`: a name that no symbol has can be a field, a member of an enum or a column. It leads to
  the type or the table that has it: in a question (`where is totalCents`), in the tools, and at the start
  of a pack when the request writes it as code is written (`due_on`, or in back-ticks): of more than four
  that have it at those that other words of the request fit. Who uses a single field is not in the graph.
- `ontology.rs`: the vocabulary (`RELATIONS`: what each edge type connects and how to say it)
  and the rules that derive facts (`RULES`). A `Derived` carries its premises and is certain
  only when every one is `static` and the code on both sides of a table surely means the same
  one (`Tables::same_for`, the one place that decides it); `check(fact, store)` looks each of them
  up again. Nothing derived is stored.
- `ask(store, question, opts) -> Answer` (`ask.rs`, `ask/`): a question of a fixed form,
  answered from the graph without a model: certain, maybe and unknown rows in groups of their own, each with its place
  and its chain. A question that fits no form is refused with one
  question of every form, about what is used most in the repository; one with a name that is
  not there gets the names that are close (a slip of the finger first), and a table, a queue, a
  service or an endpoint only the ones of its kind (`close.rs`, `ask/unknown.rs`). Same graph,
  same question, same bytes. `names.rs` says what a name can stand for. Guide:
  [ONTOLOGY.md](ONTOLOGY.md).
- `same::same_code(store, root, files, opts)` (`same.rs`, `same/`): functions of some files that
  repeat one of another file. It reads the functions from disk with `argus_index::wording` (a
  function as a row of words, with the variables told apart from names from outside) and keeps them
  in the memory of the process, by the content hash the graph has for each file. Without
  enough time it answers `None` and reads on, so that the next call is quick. No table was added
  for it. `now` gives a found pair with the lines of today, or nothing when it is gone: the proxy asks
  before it tells one. `nearest` gives the closest old functions for the Reviewer, however far they
  are, and `nearest_tables` the closest old tables, in the order of `near_tables::closest`.

## argus-memory

`recall(store, query, opts, embedder) -> Recall` fuses the keyword, entity, recent and
optional vector arms by rank. The recent arm only re-ranks: a fact that no
query-dependent arm returned is withheld unless `RecallOptions::admit_recent_only` is set
(explicit recall by a person or the agent sets it; injected packs do not), and
`Recall::recency_only` counts those facts in both modes. Without it, a commit is told only
when the query is about it (`unasked.rs`). Those that the query names, by their hash or by
the `#number` in their title, come first; an arm of its own finds them, as the words of the
search have no digits. (`#3` is mostly a point of a list and `#333` a colour: such a number
counts in brackets, or behind a word such as `PR`.) Two others are told at most, none with
more than 20 files, and each changed a file that the query names, or one with code that the
query names, or has two telling words of the query in its title and its files. Where the
query names nothing, a file that the search for code found counts too, and when it has only
one telling word, that one is enough. One whose title says most of what the query says goes
before one that only changed a file that the search found. The text of a commit names its
first eight files. One behind them is known by its link alone, so only when the graph has it.
In the keyword and the entity arm commits have places of their own, so that many of them do
not keep a decision out. A fact linked to more than `MASS_LINKS` (200) nodes is never
returned by the keyword, entity or vector arm (`Recall::mass_skipped` counts them), and the
entity arm orders facts by `shared / sqrt(links)`. `ingest_commits` stores a commit that
changes more than `MASS_FILES` (200) files with no links and the tag `mass-commit`. It looks
up each commit it is given: those of a branch that is merged later can be older than some
that are stored. `ingest_repo_history` reads git only when the newest commit is another one
than at the last call. One that is no fact (empty, or without a change in the folder) is
noted in a record of the kind `history`.

`retain(store, input, now) -> Retained` folds a repeat into the stored fact only when
`dedup::same_fact` holds: after a guard that compares numbers, identifiers (with their
case) and negations, the texts normalize equally or reach a character-3-gram Jaccard of
0.9. The id of a new fact is built from its exact text and its date. The date is later than that of
the facts it closes, also when they are of the same second: by it `learn` knows in every other
checkout which one is newer. Nothing in `argus-memory` calls a model.

`answer(store, pages_dir, asked, now) -> Said` is what `argus memory` prints. The daemon gives it
for a folder it serves (`POST /argus/api/memory`), else the command itself for the graph in the
repository.

An `Episode` says what a run or a review was about and how it ended; later briefs show the
ones that share files, contexts or rare words. A project keeps its newest ones, and
`forget_episodes(store, project_id, of)` removes those of an issue or a review that is
deleted.

## argus-providers

The four AI providers (`desktop/DESIGN.md` section 10): which one can be used now, which
model does what, and the API keys.

| Module | Role |
|---|---|
| `file.rs`, `secrets.rs` | `providers.json` and `secrets.json`. A key is kept with the address it was given for and goes to no other. A file that cannot be read is said on the page and never written over without a copy |
| `cli.rs` | Finds `codex` and `claude` and asks each whether it is signed in. A Codex with `CODEX_API_KEY` or a model provider of its own needs no sign-in |
| `model.rs`, `route.rs`, `talk.rs` | The words of the contract, which model does a piece of work and why, what a talk over an API is asked with and what is heard of it |
| `catalog.rs`, `api.rs` | The models of a provider, the endpoints, and why a provider cannot be reached, in plain words |
| `outbound.rs` | The one client for calls that leave this computer: the proxy's upstream, `argus update`, the providers. It trusts the system's certificates (the macOS keychain) and uses the proxy of `argus_core::outbound`: a variable, else the Mac's setting (`scutil --proxy`), never for a local address. A test checks that no other file makes a client for the internet |

What a CLI said holds for 5 minutes when it can be used and for 10 seconds when it cannot,
so a sign-in is seen soon.

## argus-local

**Who works with them.** In a choice and in a record such a model is `{ provider: "codex", model: "local/…" }`, as since 0.10.2,
so that an older Argus reads it. `Use::by()` says in whose way the work is done: for such a model as for the OpenAI API, so
by Argus's own agent (argus-agent), which asks the daemon's own `/v1/responses`. `Providers::route_past_codex` also puts it in
the place of "Codex's own setting" when Codex's `config.toml` names one. The daemon tells the providers which models there are
and where it listens (`Nearby`). In `room.rs` of argus-agent the limits of a conversation follow from the window.

Requests for the open-weight models of this computer (`docs/PROXY.md`, "Models on this computer"). The daemon gives it
each request whose model begins with `local/`, and nothing of that goes to the provider. No database.

| Module | Role |
|---|---|
| `settings.rs` | `local-models.json`: the models the user set up, and the checks on each. An address is taken only when it is one of this computer |
| `gguf.rs` | The head of a model file: its name, kind, window, how it is stored, and how many bytes of memory a token of the conversation takes |
| `found.rs` | The models in the folders of Docker Model Runner, Hugging Face, Ollama, LM Studio and llama.cpp, and the servers that answer on their usual ports. It looks nowhere else |
| `get.rs` | The files that Argus may fetch after a click: address, length and SHA-256 are in the code. An interrupted one goes on where it stopped, and one that differs is deleted |
| `listed.rs` | The entry of a model in Codex's list, and in the lists of the chats and the Board |
| `ask.rs` | A request of the Responses API as chat completions: items, tools, short instructions, what is cut when it is too long, the request for a summary. Own compaction items as plain words for every other model (`for_others`) |
| `tell.rs` | The answer, piece by piece, as events of the Responses API |
| `words.rs` | What a small model writes where it should call a tool: the call as text, or that it is only a language model; and that it says it cannot write code |
| `server.rs` | The process of llama.blood: started for a model, ended when it rests or Argus ends, one at a time. What a crash left behind is ended after a look at its program |
| `lib.rs`, `api.rs` | One request from its beginning to its end; the calls of Argus.app |

## argus-router

`route(store, task, cfg) -> Route`. v1 uses `argus_retrieve::impact` from the BM25 seeds:
one file -> low, several files in one service -> medium, more than one service -> top.
Safety rule: unresolved edges or low-confidence (inferred) paths around the seeds raise
the level by one. No seeds -> top. `Level::escalate` gives the retry level.

## argus-session

Builds the prompt as `STABLE_PREFIX` (a versioned constant, byte-identical across
sessions) + evidence pack + what is remembered (facts and the latest handoff note) + task, starts one
session per task at your own level, or with `--routed` at the router's (Codex by default, behind a
`SessionRunner` trait; `--dry-run` prints the prompt and command), runs the local checks, tries once
more when they fail (with `--routed` one level higher), writes a `UsageRecord` per attempt and a
`HandoffNote` at the end.

## argus-mcp

MCP server with ten tools: `search_code_context`, `trace_execution_flow`,
`analyze_change_impact`, `find_dependencies`, `get_relevant_source`, `get_file_outline`,
`search_symbols`, `get_architecture_context`, `recall_memory` and `retain_memory`. Answers about
the code, but for those of `search_symbols`, carry the indexed commit. Before answering, files that
changed since they were indexed are re-indexed; an answer that could not wait for that says so.
The server process owns all writes. `get_relevant_source` and `get_file_outline` compare each
file with the graph all the same, and read a changed one again (`FileNow` in
`argus-retrieve`): no lines are cut at the places of an older text. They open no file whose name says
that it holds passwords or keys (`looks_secret` of argus-projects), and nothing here follows a link that
leads out of the repository (`argus_core::inside`): they read for programs that cannot open the rest of
the disk.

The first line of the instructions names the one call to begin with, for Codex as its model writes
it in a script (`tools.mcp__local_graph__search_code_context`): of a server whose tools it finds by
a search, Codex shows no more than that line and 250 characters of it. No answer is larger than
9,000 tokens or 37,500 bytes, since Codex takes the middle out of what is longer than about 40,000
bytes. One that was cut names the budget that shows all of it, or says that there is no larger one.

A name that several things have (`namesakes.rs`) is not answered as if it were one. Up to three get
an answer each; of more, each gets a line with who uses it. A table, a queue or a service of the name
comes first (`resources.rs` of `argus-retrieve`), then the code, the most used first. Those in tests,
and headings and keys of documents, are only counted when code or a table has the name. A class and
its constructor, a constant and its type, a file and the component in it that is called like it are
one thing. So are the tables of one name in several schemas: the answer names their places, and each
user once. `search_symbols` lists the tables, the queues and the services too, by their name or by a
word of it.

Where a change reaches nothing that the graph knows, `mentions.rs` looks through the files for lines
with the name (a template, a configuration) and `analyze_change_impact` names the first of them. Texts
are read up to 2 MB. That no other line has the name is said only when every file was read, or every
file with code.

## argus-projects

The Projects API of the desktop app (`desktop/DESIGN.md` section 4): Codex's sessions grouped
by repository, their worktrees, branches, commits and traces, read from the Codex home and
from git. The crate has no database. A project is found, not stored: every folder with the
same git common dir is one project of kind `git`, a folder outside git is a project of kind
`folder` by its path, and its id is a hash of that key.

`after.rs` looks at the work in a worktree for the board (`GET board/issues/<id>/after`, see
argus-board): how much changed, whether it merges with the default branch, and the pull
request of its branch. It only looks: git as everywhere in this crate (no shell, fixed
arguments, no hooks, no optional locks, 5 s per call), `gh` with a time limit of the caller.

### Git that nobody clicked

A step of the user (`actions.rs`) starts what a terminal starts: hooks, filters and signing run.
The branches of a workspace (see argus-team) need git when nobody clicked, on commits and files
that can come from an agent or from another computer. These modules do that work. Each one says
what happened or why not, and decides nothing: who does what is the matter of the caller.

| Module | Role |
|---|---|
| `quiet.rs`, `quiet/` | How git is started then: no hook, no signature, no question, nothing that goes on in the background, and no program that the settings of the repository name. What cannot be switched off is refused with a reason. `hold` keeps two threads of the daemon from changing one repository at the same time. `plain.rs` remembers, only for looks that come every few seconds, which repositories name no program, until the file with their settings changes |
| `place.rs` | Where the repository of a worktree keeps what belongs to it, found from the side of the repository. The file `.git` in the folder has to say what git wrote into it, else nobody here works in that folder, and git is told both places with every call: an agent can write another `.git` that leads to a repository with programs in its settings |
| `standing.rs` | The branch, the last commit and the changed files of a worktree, for what is told to other computers |
| `lane.rs`, `lane/` | A branch that several computers work on: its hidden refs, two commits put together without a folder (`joined.rs`), the copies (`copies.rs`) and their packages (`modules.rs`), a conflict settled in a copy (`settle.rs`), the changes of an agent undone (`undo.rs`), a step of git that stopped in the middle taken back (`halfway.rs`), the measure of a commit from outside before a ref gets it (`check.rs`), and whose commits a history holds (`known.rs`) |
| `commit.rs` | The commit of everything that is changed in a copy, and the files that are left out of it with the reason |
| `live.rs` | What is changed in a worktree now, for somebody on another computer: secret values masked, secret files by their name only |
| `publish.rs` | The push of one commit to one branch, as long as what is there is in its history, and the pull request with the user's `gh` |
| `bundle.rs`, `bundle/lane.rs` | Commits as one file on their way between two computers, checked before a ref gets them |

The refs of a branch are `refs/argus/ws/<workspace>/<branch>/line`, the branch as this computer
knows it, and `refs/argus/ws/<workspace>/<branch>/open/<member>/<commit>`, one for each commit that
the line does not have yet. No branch of the user is ever moved. A copy is a worktree below the
data folder with a local branch of its own, and it changes in one way: forward to a commit that has
everything it has. Git itself refuses that where a file would be lost.

### Projects the user opens, makes or names

A project is a folder that the user opened. Each row of `GET projects` ends with `"opened"` and
`"holds"`: the folders Codex worked in are rows too, but only those with `"opened": true` are the
user's projects. `holds` has the ids of an open one, its own first and then the projects that lie in
its folder: the repositories found there (at most 30, in the folder itself or one further down) and
those that are known for another reason. A folder that is much more than a project, such as the home
folder, Documents or Downloads, holds none. The sessions, the last activity and the state of an open
project are those of all it holds, and `projects/<id>` has the sessions of all of them, each with
its `"project_id"`. `GET projects/look?root=/abs` says what a folder would be as a project:
`{"root","name","git","around","wide","inside":[{"name","on"}],"services","opened":id|null}`.

The one thing that is stored is what the user said about a project. The daemon keeps it as a
record of kind `project` in its own database (id: the project's id, no owner) and hands the
records in with each call (`Shelf` in `stored.rs`):
`{"id","name","root","services":[{"name","path"}]|null,"made":true|false}`. A record with
`made` is a project the user made: its folder is one of the folders the list is built from, so
it is listed when Codex never worked there and when there is no Codex home. A record without
`made` only holds a name or services for a project the list has anyway. `"listed":true` says that
the user opened it, and `"listed":false` that the user removed it. A record without the key, as all
from before 0.10.5, is an open project when it was made, named or given services, unless it lies in
the folder of another open one. An engine that does not know the kind never reads it: every read of
a record names its kind.

| Call | What it does |
|---|---|
| `POST projects` with `{"root":"/abs/folder","name":"…"}` | Opens a folder that exists as a project. `name` may be left out. Answers `{"project":{…}}`, the project as the list has it |
| `PATCH projects/<id>` with `{"name"?,"services"?,"root"?}` | Sets the name (`""` or `null`: the found one again), the services (`null`: found again) and the folder; the issues stay with the project. `POST` to the same path does the same. Answers `{"project":{…}}` |
| `DELETE projects/<id>` | The project is no open one any more, and neither are those it holds that nobody opened by themselves. Name, services and issues are kept and are there again when the folder is opened, or when an issue or a context is noted for it. Answers `{"removed":true,"listed":false}`. Refused while a model works on one of its issues |

A folder inside a git repository gives the project of that repository, with the id the list
gives it, so its issues, chats and reviews stay; a made project that has the folder already is
answered again. A plain folder gives a `folder` project by its path. The stored id wins over
the one the folder gives later (a plain folder that becomes a repository), and a made project
whose folder is gone stays listed as `missing` under its id. A plain folder that was only found (a
session of Codex worked in it, it has a graph or a name) is stored as a made project when the
first issue or context is noted for it, so its id stays as well. What an Argus before 0.10.1 left
under the id of such a folder goes to the project that is listed for it now, at the start of the
daemon and after `POST projects`. That holds only for a folder that is there and that git opens at
that moment, and never for a project that was made: one that is hidden by a repository around its
folder keeps its issues and comes back when that repository is gone. Making a project does not index the
folder and writes nothing into it, and neither does removing one. After
each call the project list is built again. Only somebody on this machine may ask, and on a Mac
not a program in a sandbox (as for the Board). Every refusal is a 400 with `{"error":"…"}`: a
`root` that is missing, not absolute, not there or not a folder; a `name` of more than 80
characters; a `root` that another project has; an unknown project.

### Services of a project

Every project of `GET projects` has `"services":[{"name","path"}]` and `"made"` after the keys
it had. A service is a folder of the project, `path` relative to its root with `/` between
its parts. `services.rs` takes the first of these that gives two or more, and none otherwise:

1. the list the user stored (it is taken as it is: an empty one makes a plain project);
2. the workspace files at the root, all four together: `workspaces` of `package.json` (a list,
   or an object with `packages`), `packages` of `pnpm-workspace.yaml`, the `use` folders of
   `go.work`, `[workspace] members` of `Cargo.toml` without its `exclude`. A path names its
   folder. A pattern with `*` in one part (`apps/*`, `svc-*`, `apps/*/client`; `**` counts as
   `*`) names every folder there that holds a manifest, hidden ones and `node_modules` left out.
   A pattern with `*` in two parts, or with `?`, `[` or `{`, names nothing; one that begins
   with `!` leaves out what it names;
3. the folders one and two levels down that hold `package.json`, `go.mod`, `Cargo.toml`,
   `pyproject.toml`, `requirements.txt`, `pom.xml`, `build.gradle` or `build.gradle.kts`.
   Hidden folders, `node_modules`, `target`, `dist`, `build` and `vendor` are not looked into,
   and neither is a folder that holds a manifest itself.

A folder that has a repository of its own, or lies in one, is no service: it is in `holds`, and has
its own services. In a repository only another clone is such a folder, as a submodule or a worktree
is a part of it.

A service is named by the last part of its path, or by the whole path when two share that
part. At most 60 are listed, in the order of their paths. Only the four workspace files are
read (each up to 1 MiB); of everything else only names are looked at. A link is taken only
when what it names is inside the root. For one project at most 2,000 folders are looked at and
at most 20,000 directory entries are read, so a huge folder costs a bounded time and what lies
beyond is not found. The services are found when the project list is built (at most every
5 seconds) and kept with it.

A stored service: `path` must be a folder inside the project (no `..`, not absolute) that
exists when the project's folder does, no folder twice, at most 60; `name` is 1 to 60
characters on one line, no two alike whatever the capital letters, and found as above when
left out.

Sessions say their service: a row of `projects/<id>` (`sessions`), of `sessions` and of `live`
ends with `"service"`, the `path` of the service the session's folder is in (the deepest one
when services lie in each other), measured from the root of its checkout. It is `""` at the
root, beside the services and in a project without any. An issue's `service` holds the same
path.

## argus-board

The issues of a project, their contexts, and the runs of a model on them
(`desktop/DESIGN.md` sections 8, 10 and 11). What it needs of the daemon comes through its
`Host` trait; its records are `AppRecord`s of `argus-store`.

| Module | Role |
|---|---|
| `lib.rs`, `model.rs`, `rows.rs` | The endpoints, the checks of what they are given, the records |
| `tasks.rs` | The tasks of a plan: read from its last section, written for the model that works on them |
| `route.rs`, `start.rs`, `prompt.rs` | Which model does a run, what it is told (brief, issue, what was said since with another provider) and where it works |
| `chats.rs`, `chats/turn.rs`, `chats/light.rs` | Chats with Argus's own agent (`desktop/DESIGN.md` section 14): their records, endpoints and turns; which messages name nothing, and so go without code of the project |
| `cli.rs`, `codex.rs`, `claude.rs`, `events.rs` | How each CLI is called, and its output lines read as one kind of event |
| `run.rs`, `follow.rs`, `ask.rs` | The runs that are going on and their stop (a CLI's process with its family: `family.rs` of `argus-core`), following a CLI's run, asking an API through `Host::ask` |
| `steps.rs`, `talk.rs`, `job.rs` | The run as rows of the issue's conversation, and what is kept at its end: the answer, the plan, the thread, the episode; for a run of the queue, the mark of its task and the start of the next one |
| `refine.rs` | One task rewritten by a model after the developer's ideas: a proposal beside the issue |
| `after.rs` | What the work of an issue has come to: changes, conflicts, pull request, review, recording |
| `team.rs` | What the board and a workspace tell each other: a block of text for a turn the user started, and that a run started, did a task or ended |
| `visit.rs`, `visit/closed.rs` | One turn of an agent for a workspace (`Board::visit`), outside every issue: started with a fence, followed, stopped at its limit of time, and what it said and did as rows. `closed.rs` lists what the fence closes: the home folder but for the folders of the turn and those of tools, and files with keys |

A conversation has one row per message, reasoning, tool call and run, written when it is
done; `after=<seq>` gives the rows behind it and the earlier ones that changed since.

### Columns of a board

An issue's `status` is one of six kinds (`backlog`, `todo`, `in_progress`, `hold`, `done`,
`canceled`). The provider rules, the two moves Argus makes by itself and a 0.5.5 engine go by
it. A project can have columns of its own, each of one kind: the record `board_columns` (id and
owner: the project's id) holds `{"columns":[{"id","name","kind","color"}]}` in their order. A
project without the record has the default six: id = kind, the names Backlog, Todo, In progress,
On hold, Done, Canceled, the colors grey, blue, navy, amber, green, grey.

An issue belongs to one project for good. Its last key, `repository`, is the id of the project whose
repository the work is in, `""` when that is its own project: the branch, the worktree, a review, a
pull request and what Argus remembers of the runs go by that one (`Issue::works_in`), and so do the
AI rules for a repository. Until 0.10.4 an issue went to the project of the repository when its work
began; those issues are still there, and the board of an open folder is the sum of what the projects
in `holds` have. `GET board` of all projects leaves out what belongs to removed ones. Positions are
counted over all projects, so that the cards of several can stand in one column.

| Call | What it does |
|---|---|
| `GET board?project=<id>` | The answer has `"columns"` after `"codex"`: that project's. Without `project`: the default six |
| `PUT board/columns?project=<id>` with `{"columns":[…]}` | Replaces the list and answers `{"columns":[…]}` as stored. `POST` does the same |
| `POST board/issues`, `POST board/issues/<id>` | Take `column` (a column's id), `service` and `tasks` beside the old fields |

A column in a `PUT`: `name` (1 to 40 characters, one line, no two alike whatever the capital
letters), `kind` (one of the six), `color` (grey, navy, blue, teal, green, amber, red or
violet; grey when left out) and `id`. An id the board has is kept, an empty one is a new column
and gets an id from the engine, any other is refused: the id of a column that was removed never
comes back. A board has 1 to 12 columns. Every refusal is a 400 with `{"error": "…"}`, and
nothing is stored then.

An issue keeps its column in `column` (empty: none of its own). It is shown in the column with
that id, else in the first column of its status, else in the first column; `GET board` gives
the issues of a project in that order, by `position` inside a column. Rules:

- `column` in a request sets the status to that column's kind, whatever `status` says beside
  it. An app can send both: an older engine moves the issue by `status`.
- `status` without `column` is what an app from before the columns sends. The issue then has
  no column of its own, also when the status did not change.
- A move without `position` puts the issue behind the last one of the kind.
- When a column is removed, its issues keep their status and lose `column`. When a column
  changes its kind, the status of its issues follows.
- An issue without a column of its own (every issue 0.5.5 wrote, and every one Argus moved by
  itself) does not move when the list changes: when the new list would show it in another
  column and the column it stood in is still there, that column becomes its own, and its status
  becomes that column's kind. An issue that stood in the first column only because no column
  had its status is left there by its status.
- Work that starts sets `in_progress`, a saved plan turns `backlog` into `todo`. Either one
  clears `column` only when that column is of another kind.

`service` is a folder of the project the issue is about, relative to the project's root
(`apps/api`), empty for none. The engine checks its form only: no `..`, no absolute path.

### Tasks of a plan

A plan run is asked to end its plan with a section `## Tasks`: per task a line `N. <title>`,
where it changes files a next line `Files: a/b.rs, c/d.rs`, and then two to five short lines,
set in like the line of files, that say what to do in the task and how to check that it is
done. When the plan is saved, `tasks.rs` reads the last such section into `issue.tasks`, a
list of `{"title","files":[…],"done":false}`, each with a `"detail"` when the plan gave it
lines; a plan without the section has none, and the plan text stays whole.

How the lines under a task are read: a `Files:` line is its files, wherever it stands, and
every other line is a line of its `detail`, without the spaces around it, until the next task
(a numbered line set in by at most three spaces) or the next heading. A line that is set in
deeper than the line of its task, by two spaces or more or by a tab, is never a task and
never a heading, whatever it begins with: the lines under a task may be a numbered list, or a
command with a `#` line above it. A plan of 0.6.0 gives the tasks it gave unless a numbered
line stood two or more spaces deeper than the task above it: 0.6.0 read that line as a task,
and it is a line of detail now. An empty line between set-in lines stays as one empty line. A line that is not set in
and follows an empty line ends the detail of that task, and nothing behind it counts: there
the closing words begin that some models add. A detail has at most 4,000 characters; what a
model wrote beyond that (in a plan, or in a rewritten task) is cut, between two characters.

`POST board/issues/<id>` takes `tasks` as the whole list (change, sort, tick): at most 100
tasks, a title of 1 to 200 characters, at most 50 files each, and per task

- `"detail"`: a text of at most 4,000 characters, counted without the space around it; kept
  only when it is not empty. A longer one is refused with a sentence (`task N: `detail` has
  … characters, at most 4000 are allowed`), as a title is: what the developer typed is never
  cut without a word;
- `"skip"`: `true` for a task the developer leaves out of the work; kept only when `true`.

A task written without them is `{"title","files","done"}` as in 0.6.0, key for key.

A `plan` that is changed by hand (sent without `tasks`, and another text than the stored one)
is read again. The list is the developer's as much as the plan's: a title, files or a detail
that are changed in the list (by hand, or by an accepted proposal) are sent as `tasks` alone,
and the text of the plan keeps its old wording. So the text decides only where it was changed:

- The `## Tasks` section reads as it did before (another part of the plan was changed, and
  the section has tasks): the list stays as it is, whole. An issue that has no list gets
  the tasks of the section: an older engine drops the tasks of an issue it writes.
- Else the tasks are those of the section. A task whose title stands as before keeps its
  mark and stays left out when it was (each earlier task gives that once, in the order of the
  list). Its files and its detail are the ones the list has, each unless the plan says another
  thing of it than the plan said before: then the plan is the newer hand and wins.
- A task that the plan words exactly as before (title, files, lines), at whose place the
  list has a task under a title the plan never had, was given that title in the list: it
  stays whole. This holds only while the list is as long as the one the plan named; in a
  list that was sorted, a task under a title of the plan is never taken for another one.
- Every other task is a new one, as the plan words it, with no mark. A plan without the
  section has no tasks.

A work run is given the tasks as they are, once and again after a change, in a `<tasks>` block
with their details, and with a sentence that asks the model to keep its own list of steps equal
to them. A task that is done is written with `(done)`, one that is left out with
`(left out)`, and then one more sentence says not to do it. `codex exec --json` prints the
model's list as an item `todo_list` (`item.started`, `item.updated`, `item.completed`) with
`items: [{"text","completed"}]`. During a work run of Codex, a list with as many items as the
issue has tasks marks the tasks by position: `completed` sets `done`, and nothing takes a mark
away. A list of another length, a run that talks or plans, and a run of another provider change
no task; then only the developer's tick does. A run that does one task of a queue (below)
never marks this way: its list is of the steps inside its task, and the end of the run marks
that one task. A work run without the queue marks what it did also when the issue has a
queue, and the queue, which does not run beside it, follows: it stands at the next waiting
task, or is `done`.

What a thread was last given of the tasks is kept as a hash (`told.work_tasks`), of the list
in the form it was given: the whole list with details for a run on all tasks (for a list
without details and left-out tasks the hash 0.6.0 kept), the short list for a run of the
queue. The two are never equal. So a run on all tasks that follows a turn of the queue is
given the whole list with the details and the sentence above, once, and the next turn of the
queue is told again that the tasks come one at a time. A detail that changes between two
turns does not bring the short list again: it comes with its task.

What is empty of `column`, `service` and `tasks` is not written, and `queue` is written only
when the issue has one, so the record of an issue that uses none of them is the one 0.5.5
wrote, and one without details, left-out tasks and a queue is the one 0.6.0 wrote. An older
engine reads a record that has them and drops them when it writes that issue again.

### The queue of an issue

Approving a plan is `POST board/issues/<id>/run` with `{"mode":"work","queue":true}` (and a
`"message"`, if the developer has words for the first task). From then on the issue has

    "queue": { "state": "on" | "stopped" | "failed" | "done", "at": <place from 0> | null, "why": "" }

`at` is the place of the task that runs, or of the one that comes next when the queue does
not run; it is `null` when no task waits. A task waits when it is neither done nor left out.
The request is refused with a 400 when no task waits, and with another mode than `work`.
Without `queue` (or with `false`) a run is what it always was. It leaves a queue that does
not run as it is, unless it marks tasks: then the queue follows the list (above, and below).

Each task is one run in the issue's own thread and worktree. Its prompt is a work prompt as
ever (the rules, and what the thread has not been told yet: the issue, the plan, the list),
with two differences: the `<tasks>` block is the short list without details, followed by a
sentence that says the tasks come one at a time; and at its end stands

    Do only this task of the plan now:

    <task>
    N. <title>
       Files: <files>
       <detail>
    </task>

    Stop when this task is done, and say in one or two lines what was done. Do not start the
    next task: it is given to you when this one is done.

In a thread that has the rest, a turn is the rules and this part alone. The row of the
developer in the conversation is `Task <N>: <title>`, with the message behind it when one came
with the request.

When such a run ends well (not stopped, no error), `job.rs` marks its task as done (the one
at its place when the title there is still the same, else the first open task with that
title), notes for the thread that it knows the list with this mark, so the list is not sent
again for it, and starts the next waiting task by itself. The slot of the run is handed over
without a gap: the issue shows `running` from the first task to the last, and the limit of
four runs cannot refuse a next task. The continuation holds the shared state of the board
and not a `Board`, so the end of a run never ends the others. What ends a queue:

| What happened | `state` | `why` |
|---|---|---|
| No task waits any more | `done` (`at` is `null`) | empty |
| The developer stopped the run | `stopped` | empty |
| The daemon ended while a task ran | `stopped` | a sentence that says so |
| The run failed, or the next one could not start | `failed` | the error, at most 1,000 characters |
| The next run was refused (the daemon ends, or the limit of runs) | `stopped` | the refusal |

`failed` and its reason are said of the task at `at`, the one that failed.

The same request goes on with a queue that does not run: it starts the first waiting task.
The stored record also keeps which engine set the queue `on` (`engine`, an id made new at
each start of the daemon; the API does not show it). A queue that is `on` for another engine
has no run any more: it is shown as `stopped` with the reason `Argus was restarted while this
task ran. Continue to go on with it.`, and nothing is written for that. A queue that is `on`
for this engine while the issue has no run (the end of its run could not be stored) is shown
as `stopped` too. A run without `queue` that starts on such an issue writes `stopped` into the
record.

A change of the tasks or of the plan by hand keeps the queue in step, and so does a work run
without the queue that marks tasks. While the queue does not run, `at` becomes the first
waiting task; with none it is `done`, and a `done` queue that gets a waiting task again is
`stopped`. A `failed` queue whose next task is another one than the task that failed (that
one was ticked or left out, or a task before it is chosen again) becomes `stopped` with an
empty `why`: the next task did not fail. While a task runs, `at` follows that task by its
title when the list is sorted, and the run finds its task by that title at its end. So a
change that leaves no task with the title of the task at work (it is worded anew or taken
away, in `tasks` or in the text of the plan) is refused with a 400: `task N is being worked
on: change its title when it has ended, or stop the run first`. Nothing of such a request is
kept. `tasks` is taken as the whole list, so a client that changes it while the queue is on
must send the list as the engine has it now, with the marks the queue has set. A plan that a
plan run saves has new tasks and no queue: it waits for its own approval.

### A task rewritten by a model

`POST board/issues/<id>/refine` with `{"task": <place from 0>, "note": "<ideas>"}` asks the
model that the route for a plan names to rewrite that one task. The answer, and `"refine"`
in the answer of `GET board/issues/<id>/items` while there is one, is

    { "task": 2, "state": "running" | "done" | "failed", "title": "", "files": [], "detail": "",
      "error": null, "by": "codex" }

`by` is the id of the provider (`codex`, `claude`, `openai`, `anthropic`). The proposal is
kept in the running engine only (in the table of runs) and is gone when the daemon ends. It
changes nothing of the issue and writes no row of its conversation. An API provider is asked
through `Host::ask`; a CLI in a read-only run with a new thread of its own, which is neither
the issue's thread nor kept for it. `DELETE board/issues/<id>/refine` drops the proposal, and
stops the model when it still works. A model that was dropped is asked to end once and stays
in the table of runs until it has, so a daemon that closes meanwhile hurries it like every
other run. Accepting is the app's `POST board/issues/<id>` with the
changed `tasks`, and then the `DELETE`. A new `POST` takes the place of a proposal that is
done or failed; while one is being written for an issue, a second one is refused.

The prompt names the task in its first line (`Task N of issue #M: <title>`), then gives the
rules, the description of the issue, the short list of all tasks, the one task as it is, and
the ideas in an `<ideas>` block (without ideas: a sentence that asks only for a clearer task).
The list says which tasks are done or left out; the one task stands in its `<task>` block
without such a mark, which a model would take for a part of the title it is asked for.
The model answers in a fixed form:

    Title: <the task in one line>
    Files: <paths with commas between them, or none>
    <two to five short lines>

It is read with some tolerance (marks of emphasis and list signs around the labels, a
missing `Files:` line, a code fence around it); the last message of a CLI counts. Without a
`Title:` line there is no proposal: the state is `failed` with a sentence that says the model
did not answer in the form asked for. A run that fails gives its error as a run of the issue
would.

While a model writes one, it counts as one of the four runs the daemon allows at once, and
it ends with the daemon like a run. `is_board_prompt` knows the prompt, so the proxy puts no
template around it, does not compare it as a typed message, and the router does not change
its level. The proxy may still put its pack behind it, as behind any first message of a
thread that brings no brief. The title, the text, the tasks and the ideas are never logged.

### The folder of an issue

`issue.service` is a folder of the project, relative to its root (the `path` of one of the
project's services). A run that plans or works tells the model in one line which folder that
is: `` This issue is about the folder `apps/api` of the project. `` The line is said once per
thread, behind the rules of the run, and once more when the folder is another one or is taken
away (then: `This issue is no longer about one folder of the project.`). `Told.service` keeps
what a thread was told. A talk never carries the line, because its next message can be the
developer's words alone. A plan or the work always comes with its rules, so `is_board_prompt`
knows every prompt that has the line, and nothing that was sent before is sent again or
changed. A question to an API carries the whole conversation each time: there the line stands
behind the talk, just before the rules, where the text changes from question to question
anyway. The run still starts in the project's folder or the issue's worktree, not in the
service's folder.

### Where an issue works

`GET board/issues/<id>/place` says what the folder of the issue's project is right now, and what
the work would make there. It changes nothing and keeps nothing:

```
{"state":"ready"|"empty"|"folder"|"gone"|"shut", "root":"/abs"|null, "on":"main", "why":"",
 "inside":[{"name":"api","root":"/abs/api","on":"main"}], "takes":"api", "set_up":true,
 "branch":"argus/3-sort-the-list", "from":"main", "alone":false}
```

`ready` is a repository with a commit, `empty` one without, `folder` a folder outside git,
`gone` a folder that is not there, and `shut` one that cannot be worked in (`why` says the
reason). `inside` has the repositories that lie directly in a plain folder (at most 12), and
`takes` the one that the work would take by itself: the only one, or the one in which the issue's
service lies. `set_up` says whether Argus may make the folder a repository. It may not when
there are repositories in it, for the home folder and what is around it, for the folders of a
home such as Documents and Downloads, and for a folder of the system or a whole disk. In the home
folder, what is around it and those folders of it, `inside` stays empty as well. `branch`
and `from` are the names a run would use now. They are empty while there is no repository to use.
`alone` says that a folder outside of the project would be taken for this issue only, as it has a
repository of its own in the folder. When the work has begun and that repository is not where it
was, the state is `gone`, and `inside` has the ones in the folder of the project: one of them may
be it, under another name.

`POST board/issues/<id>/place`, only from this machine, does what a person clicked, and answers
`{"issue":Issue,"text":"…","left_out":0}`, where `text` is the sentence to show, and `left_out`
the number of files that a first commit does not have and a person may miss there:

- `{"do":"init"}` runs `git init` where there is no repository, and makes the first commit of the
  files. Files that look like keys or passwords and folders that tools make again (`node_modules`,
  `.venv`, `target` beside a `Cargo.toml` and the like) are left out and named in `text`. No hook
  runs, and a folder with more than 20,000 files is refused. The project keeps its id.
- `{"do":"use","root":"/abs"}` takes the repository or folder `root`. When it lies in the folder of
  the project, the issue notes it as its `repository` and stays where it is. Else the issues of the
  project, its contexts, statuses, notes and AI rules go to the project over that folder. Only this
  issue goes when the project's own folder is a repository that works, when it holds several
  repositories, or when the issue has one of them: a context that other issues use too is copied
  then, once. Numbers stay as they are
  when the other project has no issues, and go on after its last one otherwise. It is refused for an
  issue that has a worktree, unless the folder of its repository is gone: then the worktrees are
  connected with the repository at the new place, and it must be the one they were made from. It is refused as well while a model works on one of
  the issues. A project that is listed for `root` already keeps its id and its name.

Before a run with mode `work` the same is done without a click when `takes` names a repository.

### Facts after a run

`GET board/issues/<id>/after` says what the work of an issue has come to. It only reads, and
its answer never holds the title, the text or the plan of the issue. The keys, always all six
and in this order:

```
{"changes":{"files":3,"added":41,"removed":7}|null,
 "base":"main",
 "conflicts":{"checked_at":1798400000,"files":["src/a.rs"]}|null,
 "pull_request":{"number":12,"url":"https://github.com/o/r/pull/12","state":"open","mergeable":"no","checked_at":1798400000}|null,
 "review":{"id":"…","state":"idle","findings":4,"made_at":1798400000}|null,
 "profile":{"id":"…","name":"…","recorded_at":1798400000}|null}
```

All times are Unix seconds. An issue nobody knows is answered like the other issue calls:
HTTP 400 with `{"error":"no such issue: <id>"}`. Everything else that cannot be found is
`null`, never an error.

| Key | Where it comes from | `null` |
|---|---|---|
| `changes` | The issue's worktree against the commit where its work left the default branch (`git merge-base`), committed work, work that is not committed and new files together, counted as "Review its work" counts them (`review::changed` of `argus-projects`). Without a default branch, or without a common commit, only what is not committed is counted | The issue has no worktree, the folder is gone, or git cannot read it |
| `base` | The project's default branch. It is compared with the ref the project list found for it (`origin/main`); when that is not there, with `origin/<base>`, then `<base>`. Nothing is fetched | Never: `""` when no default branch is known |
| `conflicts` | `git merge-tree --write-tree --name-only -z --no-messages <base ref> <HEAD of the worktree>`: the files that do not merge, at most 1,000; none when it merges cleanly. When nothing of its own is committed, or the default branch has not moved, git is not asked and the list is empty. Work that is not committed is in no merge | No worktree, no base ref, no common commit, git older than 2.38, git failed or took longer than 5 s, or the repository's own settings name a merge program (`merge.<name>.driver`), which a look never starts |
| `pull_request` | `gh pr list --head <branch> --state all --json number,url,state,mergeable --limit 1`, run in the project's folder with the `gh` on the daemon's PATH. `state` is `open`, `merged` or `closed`; `mergeable` is `yes`, `no` or `unknown` | Never asked yet, no pull request, no `gh`, nobody signed in, no remote, an answer that cannot be read, or `gh` took longer than 20 s |
| `review` | The newest stored review of the Reviewer (`Reviewer::newest` of `argus-agent`) whose target is the known pull request, the issue's worktree, or two branches with the issue's branch as head. `state` is the Reviewer's (`running`, `idle`, `failed`, `stopped`); `findings` counts those that were not dismissed; `made_at` is when the review was made | None |
| `profile` | The newest flame-graph recording of the project's repository, from the daemon's kept profiles. `name` is its title, else the name of its file | None |

`merge-tree` writes the merged files into the object store and nothing else: no file of the
worktree, no index and no ref changes (the tests compare all three before and after).

Two rules keep the call cheap, because the app asks with each of its polls:

- What git said about a worktree is given again for 5 seconds, and for 30 seconds while a run
  changes the files there, because each look writes the changed files into the object store of
  the repository (`checked_at` says when git was asked). A call with `remote=1` asks git anew.
- GitHub is asked only by a call with `remote=1` from this machine, and then at most once in
  60 seconds per issue. Every other call gets the last answer of this daemon's run, with its
  `checked_at`. A lookup that fails counts as an answer: `null`, and the next lookup waits
  for the 60 seconds as well. Where no `gh` is installed nothing is asked and nothing waits.

The daemon answers for the review and the recording through `Host::review` and
`Host::recording`, and names the `gh` through `Host::gh`; the board itself keeps nothing of
this call in the database.

**Commands in walls** (`walls.rs`): every command of Argus's own agent, and of an agent of another member that works here,
runs under `sandbox-exec` with a profile made for it. Everything is denied that the profile does not name: it writes in the
copies of the turn, in a `TMPDIR` of its own and in the folder for caches, reads these, the tools and what is open to all,
and asks no service of the system that tests do not need. None can move or remove those folders themselves: a link in the
place of one would lead the next command, or Argus, which works without walls, to the files of the user. What is closed by
its name in the copy (keys, and what guides other agents) is closed in the other folders too. The agent of another member
reads nothing of what git keeps, as that has every file of every commit. Network: only the addresses of this computer, and
there not the ports on which something listened before the command began, neither to ask nor to listen. Each command asks for a service name of its own that does not exist. By it its processes
are found again, also those that left its group, and ended with it. What was found out about `sandbox-exec` stands in the
module, as Apple describes little of it.

`own.rs` starts a turn of Argus's own agent for an issue, and `visit_own` one for a workspace, with the same limits on how
many go on at once as for the two programs.

## argus-agent

The Reviewer (`desktop/DESIGN.md` section 9). `claims.rs` looks up the files, lines and names
that a finding, a summary or a chat answer mentions, in the version under review and its diff,
without the graph and without a model. The result is stored with the review and shown to the
person. The model never hears of it, and no finding is dropped for it. Names past the first 40 of a
text are counted as `not_looked_at`.

`Reviewer::newest` gives the board the newest stored review that is about some work (a pull
request by its number, a worktree by its folder, two branches by their head), with its state,
the count of its findings that were not dismissed, and when it was made. A review that runs in
this daemon is read from its session, which knows more than was written of it yet.

`repeats.rs` asks the host for what a folder had already that comes closest to the functions and tables
a change adds (`Host::nearby`), and puts those that stand in the version under review into the
first message, as candidates to judge. Without a graph, or when it fails, the review starts without.

**The agent that works on code** is in `work/`. It knows neither the board nor a workspace: whoever starts a turn gives
it a `Bench` with its tools.

| Module | Role |
|---|---|
| `mod.rs` | `work`: one turn. `Bench`: the tools, carrying out a call, whether a call changes something, and how a step is shown |
| `turn.rs` | The loop: ask the provider, carry out the calls (those that only read side by side, the others one after the other), and the limits of a turn |
| `kept.rs` | The conversation in the daemon's database, item by item as the provider gets it. One that is large and has gone cold is over; the caller then begins a new one |
| `again.rs` | The same lines of a file or the same search, asked for again while nothing changed: one line in the place of the text |
| `prompt.rs` | The rules in front of every request. Nothing in them depends on the project, the settings or the time |

Every request is the one before it with more at its end, so that the provider finds the beginning in its cache. Two
things may break that: leaving out old outputs, all in one go, from 120,000 tokens on, and a new conversation. Nothing
else may change what was sent.

The `Bench` of the daemon is `argus-proxy/src/server/own.rs`. Its tools for files are `argus-projects/src/hands.rs`, the
same that an agent of another member gets; its commands run in `argus-board/src/walls.rs`.

## argus-chat

Chats with Codex (`desktop/DESIGN.md` section 14): one `codex app-server` for the daemon, and what is known of
each chat, in memory. What it needs of the daemon comes through its `Host` trait.

| Module | Role |
|---|---|
| `lib.rs` | `Host`, `Chats` with its endpoints, and which chat hears what Codex says by itself |
| `server.rs` | The process: lines of JSON to and from it, a time limit for every request, whether it is there at all when an answer is missing, its end |
| `codex.rs` | Which process there is: when one is started, again or not, and what it says of itself (sign-in, models, settings, the hook) |
| `api.rs` | The endpoints. What changes a chat goes one after the other; no lock is held while Codex is asked |
| `thread.rs`, `items.rs` | The state of a chat, and Codex's items as rows |
| `questions.rs`, `command.rs` | What Codex asks, with the answer it gets for each choice; a command as the user may trust it |
| `access.rs` | What Codex may do: a level of Argus in the words of Codex, with the user's settings and a company's rules; the level that Codex's answer stands for; and what settings in a folder would do that nobody has decided about |
| `stored.rs` | What is read of a chat that is not open here, and whether another Codex has it open |

An event of a process that was replaced does not count any more. A turn that was started, a message into a turn and its
end can cross on the way: the row of a message is found by the id it was sent with, and a turn that Codex says is over is over.
An agent has a thread of its own, which Codex names only in an item of the thread it works for, at times after its first turn has
begun. So every thread with a turn is kept, and that item says whose it is.

## argus-team

The workspaces that Argus computers on one network share. What it means for a user, its limits, its
calls and its messages are in `docs/TEAM.md`; here is how the code is cut. The crate starts no model
and does not depend on the board, the chat or the providers. What it needs of the daemon comes
through its `Host` trait.

The lower layer is the link. It knows computers by the fingerprint of their certificate and frames
as JSON values, and nothing of what a workspace holds.

| Module | Role |
|---|---|
| `identity.rs`, `config.rs`, `net.rs` | The key and certificate of this computer, `team.json`, and which of its addresses are private |
| `wire.rs` | A frame: four bytes for its length, then JSON, at most 256 KiB |
| `pair.rs` | The invite: its link and code, its places and its end, wrong codes, requests that wait |
| `link.rs` | The QUIC endpoint on a thread of its own: who may connect, frames in order, byte streams |

The upper layer is the workspace.

| Module | Role |
|---|---|
| `team.rs` | The workspaces of this computer, the one thread that reads the events of the link, and what each message does. Who sent a message is the certificate of its connection; its workspace and its role are checked for each one, here |
| `proto.rs` | The messages. Those that 0.8.0 does not know go only to a computer that said it knows them |
| `records.rs` | What is kept in the database of the daemon |
| `act.rs`, `api.rs` | What the user does, each by a click, and the local API |
| `posts.rs`, `text.rs`, `fence.rs` | The chat, texts from elsewhere made safe to store and to show, and the marks around what a model reads of them |
| `handles.rs` | Whom a text names: `@saraa`, `@saraa-agent`, `@agents`, `#fix-login`. Every computer reads it from the text alone, and so in the same way. Also a text for GitHub without them, where they are the names of other people |
| `repos.rs`, `repo.rs` | The list of repositories, which has no owner, and which project of this computer stands for each |
| `lanes.rs`, `lanes/` | The branches: what every member knows of them (small registers with a counter, the higher one holds), the threads that work on them (`mover.rs`), git and the link for the rule (`world.rs`), the copies (`copies.rs`), conflicts (`settle.rs`), pull requests (`pulls.rs`), the calls (`calls.rs`, `json.rs`) |
| `rule.rs` | How the commits of a branch come together, for one branch in one repository. It has no git, no clock and no network of its own: these are behind a trait, so the same code runs in the program and in a test where computers go away and programs are killed between any two steps |
| `streams.rs`, `transfer.rs` | Commits on their way over a byte stream: those of a branch of the workspace, and those of a branch that somebody shares by hand |
| `changes.rs`, `look.rs`, `overlap.rs` | What is changed now on another computer, asked only while somebody looks; the thread that asks git and the daemon, so that no answer waits for a program; and the files that are changed on two computers at one time |
| `agents.rs`, `block.rs` | What the agent of this computer sees of a workspace and what it puts into it, as plain data, and the text of facts and posts for its turn |

In the code a branch of a workspace is a *lane*, and what the members have of it is the *line*. For
each branch and repository one computer, the *keeper*, takes the commits of all into its line, and
the others follow it. When the keeper is away for 60 seconds while something waits, another one
takes over, but never one that is alone, and the time in which it was alone does not count. (One
that is alone does when the keeper takes no part any more, disconnected the repository, or has an
earlier Argus.) Two keepers at the same time do no harm: a commit that a line loses is offered again.

## argus-mate

The agent of this computer in its workspaces: which posts start it, in which order, what it is
told, what it may change, what is posted of its answer, and its limits. The crate knows neither the
link nor the board. The daemon implements its `Host`, and hands posts, copies and runs over.

| Module | Role |
|---|---|
| `host.rs` | What the daemon gives, and the plain data |
| `queue.rs` | Which posts ask the agent, which one is next and why one waits. A pure function of what is known |
| `mate.rs` | The worker: once a second it reads new posts, decides, and starts what may take long on threads of their own |
| `turn.rs` | One turn, from its folders to its post |
| `prompt.rs`, `prompt/texts.rs` | Every word of Argus that a turn is told |
| `ending.rs` | The last lines of an answer (`Work on:`, `Pull request:`, `NOTHING TO ADD`): the only thing by which an agent asks Argus for something |
| `answer.rs` | What of an answer may be posted: no key, no password in an address, no folder of this computer, at most 3,900 characters |
| `words.rs`, `time.rs` | The sentences for the user, why a post waits and why a turn has no answer, and the times in them |
| `records.rs`, `api.rs` | What is kept in the database, and the calls of the app |

### One question, from a post to its answer

Saraa writes `@bat-agent where do we check the login?`.

1. **The post travels.** Saraa's Argus stores the post and sends it to every member that is
   connected (`argus-team`, message `post`). Bat's Argus checks the sender, the workspace and the
   role, cleans the text and stores it. The worker of Bat's agent looks for new posts once a second.
2. **Whom it names.** `handles.rs` reads the text with the names of Bat's member list. Only now is
   it known that the post asks Bat's agent. No field of the message says so.
3. **Whether it may start.** `queue.rs` looks at Bat's choice for this workspace, the age of the
   post, the limits of the hour and the day, the place on this computer, the switch "Pause all
   agents", and agents that the post named first. When something is in the way the post waits with
   a reason, and both people can read it.
   In the same step it is decided whether the turn goes on in the conversation of the one before: in the talk without a
   branch for 30 minutes and 5 turns; in a branch for an hour, and after that only while the last turn read less than
   400,000 tokens. By then the provider has dropped a long conversation from its cache, and would read it all anew.
4. **It is written down.** The turn is stored before it runs. After a restart in the middle it is
   found as cut, counts, and is not repeated; a program of it that still runs is ended.
5. **What it is told.** The words of Argus; what the graph knows about the question, but nothing of a
   repository that the run has a copy of; then, between two marks with a random word, the facts of
   the workspace and the new posts (`block.rs`). Nothing a teammate can choose stands outside of the
   marks.
6. **The run.** The daemon hands it to the board (`Board::visit`), which starts Codex or Claude Code
   behind the fence of `visit/closed.rs`: here in an empty folder, with the repositories to read and
   none to change. It takes one of the board's four places, but never the last free one, which is left to
   the user. The others see that the agent works.
7. **The answer.** `ending.rs` reads its last lines, `answer.rs` looks it through. Bat's choice is
   looked at again: when Bat switched the agent off meanwhile, nothing is posted. Else the answer is
   a post of Bat's agent, with the ids of the posts it answers.
8. **When it asks for work.** Did the answer end with `Work on: #fix-login in shop`, and may the
   agent change code, then Argus makes the branch when it is new and starts a second turn, in the
   agent's own copy. After a turn that ended well Argus commits what is new (`commit.rs`) and offers
   the commit to the branch (`rule.rs`). After any other end nothing is sent.

Each answer is a post, so an agent can ask another one in it, by its name at the beginning of a
line. A post carries no count of such answers: each computer works it out from what a post answers.
At ten without a person in between no agent starts any more.

## argus-proxy

The daemon (`server.rs`) and the decisions it makes on each Responses request.

| Module | Role |
|---|---|
| `server.rs` | HTTP: the proxy, the page and its API, MCP over HTTP. Settings and `daemon.json`, conversations and their usage records (restored after a restart), the holdout bucket, the retry after a refused request, cold restarts, the periodic recovery check and demotion, the fixed-prefix tool registry, request traces in memory |
| `responses.rs` | One request body: the history of tool calls (shell, code-mode script, patch, other tool; whether each may change files), the frames around an output (`Exit code:`, `Wall time ... Output:`, a JSON object, exec results as JSON lines), and `transform`, which rewrites tool outputs and adds packs in conversation order |
| `models.rs` | Codex's list of models on its way back: `with_limit` writes the compaction limit into the bytes of the list where a model takes it, `status` says how it stands and in which words |
| `session.rs` | What one conversation remembers: each item's decision, replayed first; the rule chain for a new item; follow-up judging (`judge`); the cache-break comparison (`compare_prefix`); the ledger of hash prefixes and rule ids, and the text of each pack still inserted, kept with the record; `begin_request` and `revert_new` for the retry; `shadow_decide` for replays |
| `notes.rs` | The three notes Argus can add besides packs, with their settings (`working_map`, `focus_line`, `batch_reads`): the map of the work, right behind the summary of a compaction, and two lines behind the first message, which come again behind each summary. Each is decided once, at its anchor, and replayed from the ledger. Also the windows: what Codex reads and searches again in the 20 requests after a compaction, and how much it thinks, with and without a map |
| `notes/behind.rs` | The notes behind a tool output (`table_notes`, `duplicate_notes`): the old tables closest to one an edit just added, the names of all tables at the first look at a database, and functions written twice. What is new is told by comparing the schema after the last index run with the one before it; nothing is read while the run id of the graph stays the same. Also what became of it (`Told`), looked at again with every new state of the graph. |
| `notes/made.rs` | What the patches of a conversation made or changed, for the map: the names the graph has at the lines they added, and the tables of a file, whether SQL, a model class or a migration makes them |
| `notes/beside.rs` | The slow part of the notes behind a tool output, worked out beside the requests: a request takes only what is ready |
| `profiles.rs` | Recorded profiles a person imported: reading the file, what is taken out of it before it is stored (folders, arguments, the computer), the two records of a profile and their limits, the boxes of the flame graph, and what Codex is told about where the time goes, or why nothing (`Why`). The heads are in memory, so a request never waits for the usage store. `session.rs` decides whether a message hears of it (`profile_notes`) and puts it into the message's pack |
| `server/listen.rs` | The socket the daemon listens on. The HTTP library takes no more connections after the first one that fails; then a new server goes on with the same socket, and the connections that are open stay with the old one |
| `server/team.rs`, `server/mate.rs` | The team and the agent of its workspaces inside the daemon. Neither knows the other or the board, so the daemon translates between them. The team is made at the first need (the link is on, or the app asks for the workspaces), and the agent's worker starts with it. Before that there is no key, no thread and no socket of theirs |
| `server/graph_calls.rs` | The address of the graph tools of a turn that has several repositories: which one a call is about |
| `caller.rs` | Which program sent a request. What has a model work, answers its question, changes a repository or spends money is refused to a program that runs in macOS's sandbox, to Codex itself, whose network proxy passes on what a command asks for, and to every program that the daemon started, at any depth: a command of Codex reaches the daemon when the user gave it the network, an agent can run with no sandbox at all, and neither must say yes to itself |
| `brief.rs` | What a run on an issue is told first: evidence pack, remembered facts and earlier runs, in the frame of a pack, which nothing inside it can end; a message that holds that frame gets no pack, and the next one at most a follow-up |
| `rules.rs` | The fourteen rule ids, their kinds (lossy, lossless, measure-only), modes and defaults, per-rule and per-cohort counters, and the fixed thresholds (`FOLLOW_UP_CALLS` 3, `SKELETON_FOLLOW_UP_CALLS` 5, `MIN_JUDGED` 200, `DEMOTE_ABOVE` 0.15, `HEALTHY_BELOW` 0.05) |
| `command.rs` | What a shell command was for (`purpose`): normalisation (leading statements that print nothing, wrappers, `ARGUS_RAW=1` wherever it stands, `rtk`), whether it is one producer and whether its exit status is masked, subcommand allowlists, read forms, read-only commands, patch paths; `script_plan` for code-mode scripts with one or several commands |
| `shorten.rs` | The pure shorteners: skeleton, search cap, `check_run` (the pass rules), long-line clip, `inert`, `terminal_only`, `minify_json`, RTK marker detection, `worth_it` (at least 400 tokens, at most 70% after) |
| `fold.rs` | Path lists folded by folder and unfolded again; a fold is sent only when unfolding gives back the input |
| `noise.rs` | The table of progress lines per command, with the lines that are always kept |
| `long.rs` | The rule for a long output that no other rule reads: what a program says while it runs is cut to its beginning, its end and, of what is between them, the failures with what follows them, errors, totals and the lines unlike all others; source, documents, patches and JSON stay whole |
| `entries.rs` | What a program prints as entries: a line with the ones that belong below it, where and when it was written, and whether it says that something went wrong |
| `keep.rs` | The file that has the whole of an output that was cut, in a folder only its user can open; it goes after two days |
| `wrapped.rs` | Outputs that `argus wrap` shortened before Codex read them: their closing line (`line`, `marks`), how much of an output Codex passes on (`Cut`), and the counts of a conversation (`Counts`). No lossy rule touches such an output |
| `lockfile.rs` | Package lists of Cargo, npm, pnpm and yarn lock files |
| `above.rs` | The rule `repeat_lines`: what commands printed so far in a request, as far as it is shown there (`Above`), the longest runs of lines of a new output that stand in it, and the line that names their place. Pure: what it makes of a text follows from the text and what stands before it |
| `delta.rs` | Argus's own Myers line diff; `rerun_delta` and `read_delta`, measured only |
| `discover.rs` | Replays past Codex sessions through `shadow_decide`, in memory: totals per rule and command family, code-mode scripts, requests per session, commands corrected after a usage error |

### How one tool output is decided

For each tool output of a request, in conversation order:

1. **Replay.** An item decided before in this conversation gets the same bytes again,
   whatever the settings say now (a pointer only while its target is still in the
   request; otherwise it is decided again). This happens before any setting is read.
2. **Ledger.** After a daemon restart, an item the stored ledger names is decided again
   with exactly the rules it got then, and is not counted, watched or reverted again.
3. **Master switch and raw.** With "Apply the rules" off, or for `ARGUS_RAW=1`, the item is
   sent as it is. So is what a raw command prints later: `history` keeps the session and cell
   numbers of those that ran on (`RunOn`).
4. **Re-run recovery.** When an earlier call in the request ran the same normalised
   command, its output was shortened by a lossy rule, and no call that may change files
   lies between them, the item is sent whole.
5. **The rule chain for its purpose** (see `docs/PROXY.md`): the `inert` pre-pass for
   everything but reads, diffs and JSON, then `check`, or `line_clip` and `search_cap`, or
   `path_fold`, `json_minify`, `lockfile`, `skeleton`, or for any other command `check` by
   content (not for one that only shows files, whatever they hold), `noise` after an exit code
   of 0, and `long_output` when nothing made it shorter. Each `on` rule's result is the next
   one's input; a `shadow` rule is counted and changes nothing. The final text is sent only when
   it is worth it, else `inert` alone when that is worth it, else the original. An output
   with no known command goes through the content-only chain instead (escape codes,
   `check` by content, numbered `search_cap`, `json_minify` for tools that are not shells
   or file readers, `long_output` for what commands printed).
6. **Repeat pointer.** An output still sent whole (a re-run recovery too), of 2,000 bytes
   or more, identical to a copy sent whole earlier in the request, becomes a pointer to
   that copy.
7. **Lines that stand further up.** An output of commands still sent whole, that is no re-run
   recovery, is marked as one for `repeat_lines`. Which lines are left out is worked out again
   wherever it stands, also when it is replayed (`without_repeats`), from the items before it:
   that is the same in every later request, and different only where the client changed its
   history.
8. **Measured deltas.** For an output still sent whole, what `rerun_delta` or
   `read_delta` would save is counted.
9. **Commit.** The decision is cached for the conversation, recorded in the ledger,
   counted once per rule, and a lossy or measure-only rule's item is watched for its
   follow-up calls.

Typed messages are handled in the same pass, in conversation order: each gets its pack or
none, decided once (also when no graph is ready) and replayed after. After the pass,
`judge` looks at the pending items whose window of later calls is complete, and
`compare_prefix` compares the request's item hashes with the previous request's.

## argus-skills

The registry of skills (`SKILL.md` folders). It reads files and has no database and no part of Argus under it, so the
engine, the board and the command line use the same one.

| Module | Role |
|---|---|
| `read.rs` | The folders in which Codex finds skills, the enabled plugins of `config.toml`, and Claude Code's folder when it is wanted; the front matter of each `SKILL.md`; what Codex's own settings switch off |
| `choice.rs` | What the person chose: `skills.json` in the data folder |
| `fit.rs` | Which skills fit a text, and the block that names them |
| `lib.rs` | `Registry`: reads the folders again after 30 seconds, answers the page's API, and decides once per message |

`argus-proxy` puts the block behind a typed message (`Session::enhanced_request`, `responses::name_skills` for a local
model), `argus-board` behind the prompt of a run (`Host::skills`). A turn for a workspace gets none: the skills are the
person's own, and the others' messages do not choose among them.

## argus-wrap

`argus wrap COMMAND` runs a command and prints its output shorter. `argus hook codex` is Codex's
`PreToolUse` hook, which puts `argus wrap` in front of the commands Codex runs. Neither needs the
daemon.

| Module | Role |
|---|---|
| `hook.rs` | One question of Codex's: where the command is from (its call in the session file), whether the session lets Argus start (sandbox, approval policy), which rules hold in this folder, and the answer |
| `rules.rs` | Codex's command rules, the user's, the project's and the company's, as far as they say which commands to leave alone, with those each session has had |
| `startup.rs` | The names that the shell does not run as programs, but as functions, aliases or what is built in: such a name is not wrapped. The shell is asked once a turn, and says where it finds programs as well; a file that the command line itself loads is read, never run |
| `noted.rs` | What the hook notes for the next command of a session: its rules, and what its shell said |
| `rewrite.rs` | A command line with `argus wrap` in front of the commands it can go in front of, and everything else byte for byte |
| `family.rs` | Which commands have an output that can be shortened (`Family`). The hook and the filters both ask it, so they never disagree |
| `run.rs` | Runs the command: its exit code, its signals, how much of the output is held in memory, a word now and then while it takes long |
| `filters/` | What each kind of output becomes, and whether that is worth it (at least 200 tokens before, at most 70% after). What a filter does not understand it shows, or it leaves the whole output as it is |

What the crate promises:

- **Silence is the safe answer.** What the hook cannot read, find or be certain of leaves the
  command as it is: exit code 0 and nothing printed. Exit code 2 would make Codex refuse the
  command, so the hook's line in `hooks.json` turns every failure into 0.
- **A rule is never bypassed.** Codex matches its rules against the command it is about to run, and
  a wrapped command would no longer match. So a command that a rule may match stays as it is,
  whatever the rule decides, and where a rule cannot be read, more is left alone, never less. Codex
  keeps the rules a session began with, so a rule counts for the whole session once it was found.
- **The command is the same.** Folder, environment, input, exit code and signals are its own. Only
  what is printed of it changes, and what is left out is in the file the closing line names.
- **The same output gives the same bytes**, the closing line and the file's name too, so the prompt
  cache holds.

`examples/replay.rs` prints what the filters make of recorded outputs, for comparing two versions.

## argus-bench

The benchmark runner, and `argus ab` (`ab.rs`, `ab/`): arms and variants (`arm_settings`,
`variant_agents`), the preflight (`ab/preflight.rs`), `results.jsonl` and resume
(`ab/results.rs`), the daemon's traces (`ab/trace.rs`), and the report with its verdict,
billed-equivalent tokens, clustered bootstrap interval, geometric mean and noise
(`ab/report.rs`). `agents.rs` holds the AGENTS.md block, the batch line, the
terse-replies section and skill, and the editors that put them between Argus's markers;
`argus init` and the A/B variants write the same bytes from it.

## Fixtures

- `tests/fixtures/services/`: the original Python fixture. Do not change it; existing
  tests assert its exact shape.
- `tests/fixtures/polyglot/`: Python and TypeScript services that exercise every edge
  type and every provenance. The names below are fixed so the two halves connect:
  - `orders_api/` (Python, FastAPI style): `routes.py` exposes `POST /orders`
    (`create_order`) and `GET /orders/{order_id}` (`get_order`); `repo.py` runs
    `INSERT INTO orders` and `SELECT ... FROM orders`; `events.py` publishes to the queue
    `order.created` with pika; `models.py` has a SQLAlchemy model `Customer` with
    `__tablename__ = "customers"`; `tests/test_routes.py` tests `create_order`.
  - `web_gateway/` (TypeScript, Express style): `src/routes.ts` exposes
    `GET /api/orders/:id` (`getOrderHandler`) and `POST /api/orders` (`createOrderHandler`);
    `src/ordersClient.ts` calls `axios.post("http://orders-api/orders", body)` (literal)
    and ``axios.get(`${ORDERS_URL}/orders/${id}`)`` (template); `src/views.ts` exports
    `render`.
  - `notifier/` (TypeScript, amqplib style): `src/consumer.ts` consumes `order.created`
    in `handleOrderCreated`, which calls `sendEmail` imported from `./mailer`, reads
    `SELECT email FROM customers`, calls `audit.recordDelivery(...)` on an untyped
    parameter (inferred: `recordDelivery` is defined once, in `src/audit.ts`) and
    `tpl.render(...)` on an untyped parameter (unresolved: `render` exists in
    `web_gateway/src/views.ts` and `notifier/src/templates.ts`); `src/mailer.ts` has
    `class SmtpMailer extends BaseMailer implements Mailer`; `src/consumer.test.ts`
    tests `handleOrderCreated`.
