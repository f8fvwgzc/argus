//! C#: parameters, fields, primary constructors, results, interfaces and
//! extension methods.

use super::{calls, facts};
use argus_core::fact;

const STORE: (&str, &str) = (
    "Data/Store.cs",
    r#"namespace Shop.Data;
public class Files { public void LoadAll() {} }
public class Base { public void KeepAll() {} }
public class Store : Base
{
    public Files Files { get; set; }
    public void LoadAll() {}
    public Files Rows() => null;
    public async Task<Files> LaterAsync() => null;
    public static Store Open(string path) => null;
}
"#,
);

const CACHE: (&str, &str) = (
    "Data/Cache.cs",
    "namespace Shop.Data;\npublic class Cache { public void LoadAll() {} public void KeepAll() {} }\n",
);

/// A `Store` too, in a namespace that nobody uses.
const OLD: (&str, &str) = (
    "Old/Store.cs",
    "namespace Shop.Old;\npublic class Store { public void LoadAll() {} public void OldRows() {} }\n",
);

const SOURCE: (&str, &str) = (
    "Data/ISource.cs",
    "namespace Shop.Data;\npublic interface ISource { int ReadAll(); }\n",
);

const ADDED: (&str, &str) = (
    "Data/Added.cs",
    r#"namespace Shop.Data;
public static class Added
{
    public static string Labelled(this Store store) => "";
    public static string Counted(this ISource source) => "";
    public static string Listed(this IEnumerable<Store> all) => "";
}
"#,
);

fn disk(path: &str, class: &str) -> (String, String) {
    (
        path.to_string(),
        format!("namespace Shop.Data;\npublic class {class} : ISource {{ public int ReadAll() => 1; }}\n"),
    )
}

fn csharp(body: &str) -> Vec<String> {
    with(&[], body)
}

/// What `body` calls in a method `Run` of a class that has a `Store`.
fn with(more: &[(String, String)], body: &str) -> Vec<String> {
    let text = format!(
        r#"using Shop.Data;
using StackExchange.Redis;
namespace Shop.Web;
public class Page(Store given, ILogger<Page> logger)
{{
    private readonly Store _store = given;
    private readonly IDatabase _client;
    public async Task Run(Store store, IDatabase client, ISource source, List<Store> all, dynamic any)
    {{
        {body}
    }}
}}
"#
    );
    let mut files = vec![STORE, CACHE, OLD, SOURCE, ADDED, ("Web/Page.cs", text.as_str())];
    files.extend(more.iter().map(|(path, text)| (path.as_str(), text.as_str())));
    calls(&files, "Page.Run")
}

#[test]
fn the_type_says_which_class_is_called() {
    assert_eq!(csharp("store.LoadAll();"), ["static Store.LoadAll"]);
    assert_eq!(csharp("_store.LoadAll();"), ["static Store.LoadAll"]);
    assert_eq!(csharp("this._store.LoadAll();"), ["static Store.LoadAll"]);
    assert_eq!(csharp("given.LoadAll();"), ["static Store.LoadAll"]);
    assert_eq!(csharp("store.KeepAll();"), ["static Base.KeepAll"]);
    assert_eq!(csharp("store.Files.LoadAll();"), ["static Files.LoadAll"]);
    assert_eq!(csharp("_store.Files.LoadAll();"), ["static Files.LoadAll"]);
    assert_eq!(
        csharp("store.Rows().LoadAll();"),
        ["static Files.LoadAll", "static Store.Rows"]
    );
    assert_eq!(
        csharp("(await store.LaterAsync()).LoadAll();"),
        ["static Files.LoadAll", "static Store.LaterAsync"]
    );
    assert_eq!(
        csharp("var rows = await store.LaterAsync(); rows.LoadAll();"),
        ["static Files.LoadAll", "static Store.LaterAsync"]
    );
    assert_eq!(
        csharp("var opened = Store.Open(\"x\"); opened.LoadAll();"),
        ["static Store.LoadAll", "static Store.Open"]
    );
    assert_eq!(
        csharp("foreach (var one in all) { one.LoadAll(); }"),
        ["static Store.LoadAll"]
    );
}

#[test]
fn a_call_that_is_left_out_for_null_is_a_call() {
    assert_eq!(csharp("store?.LoadAll();"), ["static Store.LoadAll"]);
    assert_eq!(csharp("store?.Files?.LoadAll();"), ["static Files.LoadAll"]);
    assert_eq!(csharp("store?.Files.LoadAll();"), ["static Files.LoadAll"]);
    assert_eq!(csharp("client?.OldRows();"), [""; 0]);
}

#[test]
fn an_interface_leads_to_the_one_class_that_has_it() {
    let named = "static ISource.ReadAll";
    let one = disk("Data/Disk.cs", "Disk");
    let two = disk("Data/Net.cs", "Net");
    assert_eq!(csharp("source.ReadAll();"), [named]);
    assert_eq!(
        with(std::slice::from_ref(&one), "source.ReadAll();"),
        ["inferred Disk.ReadAll", named]
    );
    assert_eq!(with(&[one, two], "source.ReadAll();"), [named]);
}

#[test]
fn a_method_that_is_added_to_a_type_is_called_on_that_type() {
    assert_eq!(csharp("store.Labelled();"), ["inferred Added.Labelled"]);
    assert_eq!(csharp("source.Counted();"), ["inferred Added.Counted"]);
    let one = disk("Data/Disk.cs", "Disk");
    assert_eq!(
        with(&[one], "var disk = new Disk(); disk.Counted();"),
        ["inferred Added.Counted", "static Data.Disk"]
    );
    // `List` is an `IEnumerable`, which is not written in the repository.
    assert_eq!(csharp("all.Listed();"), ["inferred Added.Listed"]);
    // A type of a library is never a `Store`, and a `Store` is no `ISource`.
    assert_eq!(csharp("client.Labelled();"), [""; 0]);
    assert_eq!(csharp("logger.Labelled();"), [""; 0]);
    assert_eq!(csharp("store.Counted();"), [""; 0]);
}

#[test]
fn what_has_another_type_is_not_called() {
    assert_eq!(csharp("store.OldRows();"), [""; 0]);
    assert_eq!(csharp("client.OldRows();"), [""; 0]);
    assert_eq!(csharp("_client.OldRows();"), [""; 0]);
    assert_eq!(csharp("logger.LoadAll();"), [""; 0]);
    // An inner name hides the outer one.
    assert_eq!(
        csharp("any.Each((dynamic store) => store.OldRows());"),
        ["inferred Store.OldRows"]
    );
    assert_eq!(csharp("{ IDatabase given = client; given.OldRows(); }"), [""; 0]);
    assert_eq!(csharp("any.OldRows();"), ["inferred Store.OldRows"]);
    assert_eq!(csharp("any.LoadAll();"), ["unresolved unresolved:LoadAll"]);
}

#[test]
fn a_variable_hides_the_field_of_a_base_class() {
    let text = "namespace Shop;\npublic class Page : View\n{\n    public void Show(object any)\n    {\n        store.Load();\n    }\n    public void Hide(object any)\n    {\n        object store = any;\n        store.Load();\n    }\n}\n";
    assert_eq!(facts("Page.cs", text, fact::BOUND), ["11 store value"]);
    // Without a base class nothing can ask for it.
    assert_eq!(facts("Page.cs", &text.replace(" : View", ""), fact::BOUND), [""; 0]);
}
