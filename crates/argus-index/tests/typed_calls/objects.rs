//! Calls on what a constant of a module holds, in the file itself and in the files that
//! import it: an instance, an object with functions, something with a written type.

use super::{calls, facts, links};
use argus_core::{fact, EdgeType};

/// Two classes and an object with the same method, so that its name says nothing.
const ORDERS: (&str, &str) = (
    "src/orders.ts",
    r#"export class Orders {
  listAll(): void {}
  rows(): Orders { return this; }
}
export class Users {
  listAll(): void {}
}
export interface Lists { listAll(): void; countAll(): void; }
export function openOrders(): Orders { return new Orders(); }
export function listAll(): void {}
"#,
);

const NONE: [&str; 0] = [];

/// What `body` calls in a function that imports from `src/api.ts`, in which `api` stands.
fn script(api: &str, import: &str, body: &str) -> Vec<String> {
    with(&[], api, import, body)
}

fn with(more: &[(&str, &str)], api: &str, import: &str, body: &str) -> Vec<String> {
    let api = format!("import {{ Orders, Users, Lists, openOrders, listAll as list }} from './orders';\n{api}\n");
    let page = format!("{import}\nexport async function run(any: any) {{ {body} }}\n");
    let mut files = vec![ORDERS, ("src/api.ts", api.as_str()), ("src/page.ts", page.as_str())];
    files.extend(more);
    calls(&files, "page.run")
}

const CALLED: [&str; 1] = ["static Orders.listAll"];

#[test]
fn an_instance_of_another_file() {
    let import = "import { orders } from './api';";
    let call = "orders.listAll();";
    for api in [
        "export const orders = new Orders();",
        "const orders = new Orders();\nexport { orders };",
        "const made = new Orders();\nexport { made as orders };",
        "export const orders: Orders = globalThis.orders;",
        "export const orders = openOrders();",
        "export const orders = new Orders().rows();",
        "export { orders } from './more';",
        "export * from './more';",
        "import { orders } from './more';\nexport { orders };",
        "import { orders as more } from './more';\nexport { more as orders };",
        "import more from './more';\nexport { more as orders };",
    ] {
        let more = (
            "src/more.ts",
            "import { Orders } from './orders';\nexport const orders = new Orders();\nexport default orders;",
        );
        assert_eq!(with(&[more], api, import, call), CALLED, "{api}");
    }
    // Under another name, and what it gives.
    let api = "export const orders = new Orders();";
    assert_eq!(
        script(api, "import { orders as all } from './api';", "all.listAll();"),
        CALLED
    );
    assert_eq!(
        script(api, import, "const rows = orders.rows();\nrows.listAll();"),
        ["static Orders.listAll", "static Orders.rows"]
    );
}

#[test]
fn an_instance_that_is_the_default() {
    let import = "import orders from './api';";
    for api in [
        "export default new Orders();",
        "const made = new Orders();\nexport default made;",
        "const made = new Orders();\nexport { made as default };",
        "export { default } from './more';",
        "export { orders as default } from './more';",
        "import more from './more';\nexport default more;",
    ] {
        let more = (
            "src/more.ts",
            "import { Orders } from './orders';\nexport const orders = new Orders();\nexport default orders;",
        );
        assert_eq!(with(&[more], api, import, "orders.listAll();"), CALLED, "{api}");
    }
    // `export *` hands on everything but the default.
    let more = (
        "src/more.ts",
        "import { Orders } from './orders';\nexport default new Orders();",
    );
    let found = with(&[more], "export * from './more';", import, "orders.listAll();");
    assert_eq!(found, ["unresolved unresolved:listAll"]);
}

#[test]
fn the_functions_of_an_object_of_another_file() {
    let api = r#"const users = new Users();
function local(): void {}
export const api = {
  listAll() {},
  drop: async (id: string) => {},
  list,
  other: local,
  users,
  deep: { listAll: () => {} },
  open(): Orders { return new Orders(); },
};
"#;
    let import = "import { api } from './api';";
    for (body, found) in [
        ("api.listAll();", ["static api.listAll"]),
        ("await api.drop('1');", ["static api.drop"]),
        ("api.list();", ["static orders.listAll"]),
        ("api.other();", ["static api.local"]),
        ("api.users.listAll();", ["static Users.listAll"]),
        ("api.deep.listAll();", ["static deep.listAll"]),
    ] {
        assert_eq!(script(api, import, body), found, "{body}");
    }
    assert_eq!(
        script(api, import, "api.open().listAll();"),
        ["static Orders.listAll", "static api.open"]
    );
    // One that is not in it, of a name that three others have.
    assert_eq!(
        script(api, import, "api.deep.users.listAll();"),
        ["unresolved unresolved:listAll"]
    );
}

#[test]
fn an_object_that_is_the_default() {
    let api = "export default { listAll() {}, users: new Users(), in: { listAll() {} } };";
    let import = "import api from './api';";
    assert_eq!(script(api, import, "api.listAll();"), ["static api.listAll"]);
    assert_eq!(script(api, import, "api.users.listAll();"), ["static Users.listAll"]);
    assert_eq!(script(api, import, "api.in.listAll();"), ["static in.listAll"]);
    let api = "const api = { listAll() {} };\nexport default api;";
    assert_eq!(script(api, import, "api.listAll();"), ["static api.listAll"]);
}

#[test]
fn all_that_a_module_exports_under_one_name() {
    let api = "export const orders = new Orders();\nexport const users = { listAll() {} };";
    let import = "import * as api from './api';";
    assert_eq!(script(api, import, "api.orders.listAll();"), CALLED);
    assert_eq!(script(api, import, "api.users.listAll();"), ["static users.listAll"]);
    // Handed on under a name, and put in an object.
    let found = with(
        &[("src/index.ts", "export * as api from './api';")],
        api,
        "import { api } from './index';",
        "api.orders.listAll();",
    );
    assert_eq!(found, CALLED);
    let found = with(
        &[(
            "src/index.ts",
            "import * as inner from './api';\nexport const api = { inner };",
        )],
        api,
        "import { api } from './index';",
        "api.inner.orders.listAll();",
    );
    assert_eq!(found, CALLED);
}

#[test]
fn an_object_of_the_same_file() {
    let page = r#"import { Orders, Users } from './orders';
const api = { listAll() {}, users: new Users(), deep: { listAll() {} } };
export function run() { api.listAll(); }
export function deeper() { api.deep.listAll(); }
export function held() { api.users.listAll(); }
export function again() { const same = api; same.listAll(); }
"#;
    let found = |caller: &str| calls(&[ORDERS, ("src/page.ts", page)], caller);
    assert_eq!(found("page.run"), ["static api.listAll"]);
    assert_eq!(found("page.deeper"), ["static deep.listAll"]);
    assert_eq!(found("page.held"), ["static Users.listAll"]);
    assert_eq!(found("page.again"), ["static api.listAll"]);
}

#[test]
fn an_object_of_a_written_type() {
    let import = "import { api } from './api';";
    // What stands in the object is what runs.
    let api = "export const api: Lists = { listAll() {}, countAll: list };";
    assert_eq!(script(api, import, "api.listAll();"), ["static api.listAll"]);
    assert_eq!(script(api, import, "api.countAll();"), ["static orders.listAll"]);
    // What does not is in the type.
    let api = "export const api: Lists = { ...other, listAll() {} };";
    assert_eq!(script(api, import, "api.countAll();"), ["static Lists.countAll"]);
    let api = "export const api: Lists = make({ listAll() {} });";
    assert_eq!(script(api, import, "api.listAll();"), ["static Lists.listAll"]);
}

/// What a file with `text` says that the constant `store` implements, and which types it
/// names besides.
fn implemented(text: &str) -> (Vec<String>, Vec<String>) {
    let provider = (
        "src/provider.ts",
        "export interface Provider<T = string> { charge(): T; refund(): void; }\nexport type Rows = { charge(): void };\nexport type Some = Partial<Provider>;\nexport interface Order { id: string; }\n",
    );
    let text = format!(
        "import {{ Provider, Rows, Some, Order }} from './provider';\nimport type * as all from './provider';\n{text}\n"
    );
    let files = [provider, ("src/store.ts", text.as_str())];
    let of = |kind| links(&files, "store.store", kind);
    (of(EdgeType::Implements), of(EdgeType::References))
}

#[test]
fn an_object_with_functions_implements_the_type_it_is_written_for() {
    let (is_one, none) = (vec!["static provider.Provider".to_string()], Vec::<String>::new());
    let order = vec!["static provider.Order".to_string()];
    for text in [
        "export const store: Provider = { charge() { return ''; }, refund() {} };",
        "export const store: Provider = { charge: () => '', refund: async function () {} };",
        "export const store: all.Provider = { charge() { return ''; }, refund() {} };",
        "export const store = { charge() { return ''; }, refund() {} } satisfies Provider;",
        "export const store = { charge() { return ''; } } as Provider;",
        "export const store = ({ get charge() { return () => ''; } } as Provider);",
    ] {
        assert_eq!(implemented(text), (is_one.clone(), none.clone()), "{text}");
    }
    let text = "export const store: Provider<Order> = { charge() { return null; }, refund() {} };";
    assert_eq!(implemented(text), (is_one.clone(), order.clone()));
    // A type with members of its own is like an interface, and another name of a type is not.
    let text = "export const store: Rows = { charge() {} };";
    let rows = vec!["static provider.Rows".to_string()];
    assert_eq!(implemented(text), (rows, none.clone()));
    let some = vec!["static provider.Some".to_string()];
    let text = "export const store: Some = { charge() {} };";
    assert_eq!(implemented(text), (none.clone(), some));
    // It has no function, it is not of that type itself, or nobody says where that is.
    let named = is_one;
    for (text, names) in [
        ("export const store: Order = { id: '1' };", &order),
        (
            "export const store: Provider[] = [{ charge() { return ''; }, refund() {} }];",
            &named,
        ),
        (
            "export const store: Partial<Provider> = { charge() { return ''; } };",
            &named,
        ),
        (
            "export const store: Record<string, Provider> = { one: { charge() { return ''; }, refund() {} } };",
            &named,
        ),
        (
            "export const store: Provider | Order = { charge() { return ''; }, refund() {} };",
            &{
                let mut both = order.clone();
                both.extend(named.clone());
                both
            },
        ),
        ("export const store: Elsewhere = { charge() {} };", &none),
        ("export const store = { charge() {} } as const;", &none),
    ] {
        assert_eq!(implemented(text), (none.clone(), names.clone()), "{text}");
    }
    let said = facts(
        "src/store.ts",
        "import { Provider } from './p';\nexport const store: Provider = { charge() {} };\n",
        fact::IMPLEMENTS,
    );
    assert_eq!(said, ["2 Provider "]);
}

#[test]
fn a_call_of_an_interface_may_run_the_one_object_written_for_it() {
    let page = "import type { Lists } from './orders';\nexport function run(lists: Lists) { lists.countAll(); }\n";
    let object = |name: &str| {
        format!("import type {{ Lists }} from './orders';\nexport const {name}: Lists = {{ listAll() {{}}, countAll() {{}} }};\n")
    };
    let (one, two) = (object("one"), object("two"));
    let with = |more: &[(&str, &str)]| {
        let mut files = vec![ORDERS, ("src/page.ts", page)];
        files.extend(more);
        calls(&files, "page.run")
    };
    let named = "static Lists.countAll";
    assert_eq!(with(&[]), [named]);
    assert_eq!(with(&[("src/one.ts", &one)]), ["inferred one.countAll", named]);
    // Which of two runs is not known.
    assert_eq!(with(&[("src/one.ts", &one), ("src/two.ts", &two)]), [named]);
    let class =
        "import type { Lists } from './orders';\nexport class Two implements Lists { listAll() {} countAll() {} }\n";
    assert_eq!(with(&[("src/one.ts", &one), ("src/two.ts", class)]), [named]);
    // An object need not say that it fits.
    let silent = "export const two = { listAll() {}, countAll() {} };\n";
    assert_eq!(with(&[("src/one.ts", &one), ("src/two.ts", silent)]), [named]);
    // One of a test does not run in the program.
    assert_eq!(
        with(&[("src/one.ts", &one), ("src/two.test.ts", &two)]),
        ["inferred one.countAll", named]
    );
}

#[test]
fn what_can_be_something_else_is_not_certain() {
    let import = "import { orders } from './api';";
    let unknown = ["unresolved unresolved:listAll"];
    for api in [
        "export let orders = new Orders();",
        "let orders = new Orders();\nexport { orders };",
        "export var orders = new Orders();",
        "export const orders = make();",
        "export const orders = flag ? new Orders() : new Users();",
        "export const orders = { listAll() {}, ...other };",
        "export const orders = { listAll() {} };\norders.listAll = other;",
        "export const orders = { [name]() {} };",
        // Two files hand on the same name.
        "export * from './one';\nexport * from './two';",
    ] {
        let one = (
            "src/one.ts",
            "import { Orders } from './orders';\nexport const orders = new Orders();",
        );
        let two = (
            "src/two.ts",
            "import { Users } from './orders';\nexport const orders = new Users();",
        );
        assert_eq!(with(&[one, two], api, import, "orders.listAll();"), unknown, "{api}");
    }
    let api = "export const orders = new Orders();";
    // A parameter and a variable of that name.
    assert_eq!(script(api, import, "any.map((orders) => orders.listAll());"), unknown);
    assert_eq!(
        script(api, import, "{ const orders = any; orders.listAll(); }"),
        unknown
    );
    // Nobody exports it.
    assert_eq!(
        script("const orders = new Orders();", import, "orders.listAll();"),
        unknown
    );
}

#[test]
fn an_object_of_a_library_has_no_function_of_the_repository() {
    let import = "import { client, made } from './api';";
    let api = "import sdk, { Client } from '@acme-sdk/client';\nexport const client = new Client();\nexport const made = sdk.create();";
    // Only one class has `rows`: by the name alone it would be a guess.
    assert_eq!(script(api, import, "any.rows();"), ["inferred Orders.rows"]);
    assert_eq!(script(api, import, "client.rows();"), NONE);
    // What a function of a library gives can be of the repository.
    assert_eq!(script(api, import, "made.rows();"), ["inferred Orders.rows"]);
}

#[test]
fn what_a_common_js_module_exports() {
    let orders = (
        "src/orders.js",
        "class Orders { listAll() {} }\nclass Users { listAll() {} }\nmodule.exports = { Orders, Users };",
    );
    let found = |api: &str, import: &str, body: &str| {
        let api = format!("const {{ Orders, Users }} = require('./orders');\n{api}\n");
        let page = format!("{import}\nfunction run() {{ {body} }}\n");
        calls(&[orders, ("src/api.js", &api), ("src/page.js", &page)], "page.run")
    };
    let whole = "const api = require('./api');";
    for (api, import, body) in [
        ("module.exports = new Orders();", whole, "api.listAll();"),
        (
            "const orders = new Orders();\nmodule.exports = orders;",
            whole,
            "api.listAll();",
        ),
        (
            "const orders = new Orders();\nmodule.exports = { orders };",
            whole,
            "api.orders.listAll();",
        ),
        ("exports.orders = new Orders();", whole, "api.orders.listAll();"),
        (
            "module.exports = { orders: new Orders() };",
            "const { orders } = require('./api');",
            "orders.listAll();",
        ),
        (
            "module.exports.orders = new Orders();",
            "const { orders: all } = require('./api');",
            "all.listAll();",
        ),
    ] {
        assert_eq!(found(api, import, body), CALLED, "{api}");
    }
    assert_eq!(
        found("module.exports = { listAll() {} };", whole, "api.listAll();"),
        ["static api.listAll"]
    );
    // A branch can export something else.
    let api = "module.exports = new Orders();\nif (flag) { module.exports = new Users(); }";
    assert_eq!(found(api, whole, "api.listAll();"), ["unresolved unresolved:listAll"]);
}

const STORES: (&str, &str) = (
    "app/stores.py",
    r#"class Orders:
    def list_all(self): ...
    def rows(self) -> "Orders": ...


class Users:
    def list_all(self): ...


def open_orders() -> Orders: ...
"#,
);

/// What `body` calls in a function of Python, with `services` in `app/services.py`.
fn python(services: &str, import: &str, body: &str) -> Vec<String> {
    let services = format!("from app.stores import Orders, Users, open_orders\n{services}\n");
    let page = format!("{import}\n\ndef run(any):\n    {body}\n");
    let files = [
        STORES,
        ("app/__init__.py", ""),
        ("app/services.py", services.as_str()),
        ("app/more/__init__.py", "from app.services import orders\n"),
        ("app/page.py", page.as_str()),
    ];
    calls(&files, "page.run")
}

#[test]
fn an_instance_of_another_module_of_python() {
    let called = ["static Orders.list_all"];
    let import = "from app.services import orders";
    for services in [
        "orders = Orders()",
        "orders: Orders = make()",
        "orders = open_orders()",
        "orders = Orders().rows()",
    ] {
        assert_eq!(python(services, import, "orders.list_all()"), called, "{services}");
    }
    let services = "orders = Orders()";
    for (import, body) in [
        ("from app.services import orders as all", "all.list_all()"),
        ("from app import services", "services.orders.list_all()"),
        ("from .services import orders", "orders.list_all()"),
        ("from app.more import orders", "orders.list_all()"),
    ] {
        assert_eq!(python(services, import, body), called, "{import}");
    }
    let unknown = ["unresolved unresolved:list_all"];
    for services in [
        "orders = Orders()\norders = Users()",
        "orders = None\ndef start():\n    global orders\n    orders = Orders()",
        "orders = Orders()\ndef start():\n    global orders\n    orders = Users()",
        "for orders in [Orders()]:\n    pass",
        "orders = make()",
    ] {
        assert_eq!(python(services, import, "orders.list_all()"), unknown, "{services}");
    }
    assert_eq!(python("orders = Orders()", import, "any.list_all()"), unknown);
    // One of a library.
    let services = "import redis\norders = redis.Redis()";
    assert_eq!(python(services, import, "orders.rows()"), NONE);
    // It stands for the object that a function of the repository makes.
    let services = "from werkzeug.local import LocalProxy\norders = LocalProxy(open_orders)";
    assert_eq!(python(services, import, "orders.rows()"), ["inferred Orders.rows"]);
}
