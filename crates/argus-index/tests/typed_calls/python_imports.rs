//! Which file an import of Python means: in a repository with several projects, in a folder
//! of scripts, and through a package that loads its names when they are asked for.

use super::{calls, links};
use argus_core::EdgeType;

/// What `run` in `importer` calls, which is `Client()` and `ask`.
fn asked(importer: &str, import: &str, others: &[(&str, &str)]) -> String {
    let text = format!("{import}\n\n\ndef run():\n    client = Client()\n    client.ask()\n");
    let files: Vec<_> = others.iter().copied().chain([(importer, text.as_str())]).collect();
    let module = importer.trim_end_matches(".py").rsplit('/').next().unwrap();
    calls(&files, &format!("{module}.run")).join(", ")
}

const CLIENT: &str = "class Client:\n    def ask(self): ...\n";
const SURE: &str = "static Client.ask, static client.Client";

#[test]
fn a_package_of_another_project_is_the_one_that_is_installed() {
    let packages = [
        ("clients/python/pyproject.toml", ""),
        (
            "clients/python/shop_client/__init__.py",
            "from .shop_client import Client\n",
        ),
        // The module has the name of its package.
        ("clients/python/shop_client/shop_client.py", CLIENT),
    ];
    let wanted = "static Client.ask, static shop_client.Client";
    let import = "from shop_client import Client";
    for importer in [
        "services/api/app.py",
        "clients/python/tests/test_client.py",
        "tests/test_all.py",
    ] {
        assert_eq!(asked(importer, import, &packages), wanted, "{importer}");
    }
    // A script that lies around elsewhere is not on the path of anybody else.
    let with_script = [&packages[..], &[("tools/shop_client.py", CLIENT)]].concat();
    assert_eq!(asked("services/api/app.py", import, &with_script), wanted);
    assert_eq!(asked("tools/try.py", import, &with_script), wanted);
    // Two projects that have it: that of the importer, and else nobody knows.
    let copied: Vec<(String, &str)> = packages
        .iter()
        .map(|(path, text)| (path.replace("clients/", "plugin/"), *text))
        .collect();
    let copied = copied.iter().map(|(path, text)| (path.as_str(), *text));
    let twice: Vec<_> = packages.iter().copied().chain(copied).collect();
    assert_eq!(asked("plugin/hooks/start.py", import, &twice), wanted);
    let open = asked("services/api/app.py", import, &twice);
    assert!(!open.contains("static"), "{open}");
}

#[test]
fn a_file_beside_the_importer_is_meant() {
    let import = "from shop.client import Client";
    let app = |path: &'static str| [("mcp/pyproject.toml", ""), ("mcp/src/__init__.py", ""), (path, CLIENT)];
    // `src` is on the path, with an `__init__.py` too.
    let files = app("mcp/src/shop/client.py");
    assert_eq!(asked("mcp/src/server.py", import, &files), SURE);
    assert_eq!(asked("mcp/tests/test_server.py", import, &files), SURE);

    // A folder that is a package is on the path of a script in it.
    let files = [("app/__init__.py", ""), ("app/shop/client.py", CLIENT)];
    assert_eq!(asked("app/main.py", import, &files), SURE);
    // What is installed can have a module of this name too, and the file has no `Client`.
    let other = "class Other:\n    def ask(self): ...\n";
    let files = [("app/__init__.py", ""), ("app/shop/client.py", other)];
    assert_eq!(asked("app/main.py", import, &files), "");
    let files = [("tests/__init__.py", ""), ("tests/client.py", CLIENT)];
    assert_eq!(asked("tests/test_a.py", "from client import Client", &files), SURE);
    // It has no such name: something else is called `client`, or nobody knows.
    let files = [
        ("tests/__init__.py", ""),
        ("tests/client.py", "def other(): ...\n"),
        ("shop/client.py", CLIENT),
    ];
    let open = asked("tests/test_a.py", "from client import Client", &files);
    assert!(!open.contains("static"), "{open}");

    let files = [
        ("a/tests/__init__.py", ""),
        ("a/tests/conftest.py", CLIENT),
        ("b/tests/conftest.py", CLIENT),
    ];
    let of_tests = "static Client.ask, static conftest.Client";
    let import = "from conftest import Client";
    assert_eq!(asked("a/tests/test_a.py", import, &files), of_tests);
    assert_eq!(asked("b/tests/test_b.py", import, &files), of_tests);
}

#[test]
fn a_package_that_loads_its_names_when_they_are_asked_for_hands_them_on() {
    let import = "from shop import Client";
    let with = |init: &str| {
        asked(
            "app.py",
            import,
            &[("shop/__init__.py", init), ("shop/client.py", CLIENT)],
        )
    };
    let table = "_LAZY = {\n    \"Client\": (\"shop.client\", \"Client\"),\n}\n\n\ndef __getattr__(name):\n    \
                 module, attr = _LAZY[name]\n    return getattr(import_module(module), attr)\n";
    assert_eq!(with(table), SURE);
    let relative = "_LAZY = {\"Client\": \"client\"}\n\n\ndef __getattr__(name):\n    \
                    return getattr(import_module(f\".{_LAZY[name]}\", __name__), name)\n";
    assert_eq!(with(relative), SURE);
    let by_import = "def __getattr__(name):\n    if name == \"Client\":\n        from .client import Client\n        \
                     return Client\n    raise AttributeError(name)\n";
    assert_eq!(with(by_import), SURE);
    // With the same name for the readers of types.
    let both =
        format!("from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    from .client import Client\n\n{table}");
    assert_eq!(with(&both), SURE);
    // The function has the name of its module, and loading it gives the name to the module.
    let same = |keep: &str| {
        let init = format!(
            "def __getattr__(name):\n    _map = {{\"scan\": (\"shop.scan\", \"scan\")}}\n    \
             module, attr = _map[name]\n    value = getattr(import_module(module), attr)\n{keep}    return value\n"
        );
        let files = [
            ("shop/__init__.py", init.as_str()),
            ("shop/scan.py", "def scan(): ...\n\n\ndef scan_file(): ...\n"),
            (
                "one.py",
                "from shop import scan\n\n\ndef run():\n    scan.scan_file()\n",
            ),
            ("two.py", "from shop import scan\n\n\ndef run():\n    scan()\n"),
        ];
        [calls(&files, "one.run"), calls(&files, "two.run")].map(|found| found.join(", "))
    };
    assert_eq!(same("")[0], "static scan.scan_file");
    assert_eq!(same("    globals()[name] = value\n")[1], "static scan.scan");
    // A function that imports it for itself hands nothing out.
    let for_itself = "def main():\n    from .client import Client\n    return Client()\n";
    assert_eq!(with(for_itself), SURE.replace("static", "inferred"));
}

/// What stands in for a compiled part has its name, and is not it.
#[test]
fn a_module_that_a_package_does_not_have_is_no_file_of_the_repository() {
    let stands_in = ("shop/plain.py", CLIENT);
    let asked = |importer: &str, import: &str, others: &[(&str, &str)]| {
        let files = [&[("shop/__init__.py", ""), stands_in], others].concat();
        asked(importer, import, &files)
    };
    assert_eq!(asked("app.py", "from shop._core import Client", &[]), "");
    assert_eq!(asked("shop/api.py", "from ._core import Client", &[]), "");
    // A folder without an `__init__.py` is a package too.
    let sure = "static Client.ask, static client.Client";
    let folder = [("shop/parts/client.py", CLIENT)];
    assert_eq!(asked("app.py", "from shop.parts.client import Client", &folder), sure);
    assert_eq!(asked("shop/api.py", "from .parts.client import Client", &folder), sure);
    // Nothing here is called so but a file that can be installed under another name.
    let renamed = [("server/src/client.py", CLIENT)];
    let found = asked("app.py", "from shop_server.client import Client", &renamed);
    assert!(!found.contains("static"), "{found}");
}

#[test]
fn a_name_for_a_module_is_no_function_of_that_name() {
    // Two files are called `retain`, and one function elsewhere is too.
    let others = [
        ("a/hooks/retain.py", "def main(): ...\n"),
        ("b/hooks/retain.py", "def main(): ...\n"),
        ("shop/scan.py", "def main(): ...\n"),
        ("shop/__init__.py", ""),
        ("lib/calls.py", "def retain(): ...\n\n\ndef scan(): ...\n"),
    ];
    let used = |import: &str, line: &str| {
        let text = format!("import importlib\n{import}\n\n\ndef run():\n    {line}\n");
        let files = [&others[..], &[("app.py", text.as_str())]].concat();
        [EdgeType::References, EdgeType::Calls].map(|kind| links(&files, "app.run", kind).join(", "))
    };
    let nothing = ["", ""].map(String::from);
    assert_eq!(used("import retain", "importlib.reload(retain)"), nothing);
    assert_eq!(used("from shop import scan", "importlib.reload(scan)"), nothing);
    // What is called is no module.
    assert_eq!(used("from shop import scan", "scan()")[1], "inferred calls.scan");
}

#[test]
fn what_an_import_binds_stands_at_the_top_of_a_file() {
    let files = [
        (
            "shop/models.py",
            "class Order:\n    class Config:\n        def ask(self): ...\n",
        ),
        ("shop/migrations/__init__.py", ""),
        ("migrations/env.py", ""),
    ];
    let text = "from migrations.config import Config\n\n\ndef run():\n    Config()\n";
    let files: Vec<_> = files.iter().copied().chain([("app.py", text)]).collect();
    let open = calls(&files, "app.run").join(", ");
    assert!(!open.contains("Order"), "{open}");
}
