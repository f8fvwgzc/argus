//! C#: ASP.NET Core routes, Entity Framework Core models and migrations, SQL
//! text run through Dapper or ADO.NET, HTTP clients and message libraries.
//!
//! C# files rarely import the framework they use: `global using` directives and
//! the implicit usings of the SDK stand in another file. So a name counts as the
//! framework's when the type it is used on is written in this file (`HttpClient
//! http`, `this IEndpointRouteBuilder app`) or when only the framework has it
//! (`DbSet<Order>`, `[HttpGet("x")]` on a controller).
//!
//! The file is walked once, without recursion: [`walk`] knows what the names in
//! scope stand for, the other modules read one framework each.

mod clients;
mod controllers;
mod endpoints;
mod entities;
mod fields;
mod fluent;
mod identity;
mod messages;
mod migrations;
mod names;
mod queries;
mod sql;
mod strings;
mod syntax;
mod walk;

use super::{Found, Source};

/// What a file has to contain for the reader to find anything in it.
const WORDS: &[&str] = &[
    "get;",
    "record ",
    "Controller",
    "Map",
    "Endpoint",
    "EntityType",
    "ModelBuilder",
    "MigrationBuilder",
    "Context",
    "DbSet",
    "UserManager",
    "SignInManager",
    "RoleManager",
    "HttpClient",
    "HttpRequestMessage",
    "Refit",
    "Publish",
    "Produce",
    "Consume",
    "Subscribe",
    "Create",
    "SELECT",
    "INSERT",
    "UPDATE",
    "DELETE",
    "select ",
    "insert ",
    "update ",
    "delete ",
    "Query",
    "Execute",
];

/// Whether the text can have anything for [`read`].
pub(crate) fn may_have(text: &str) -> bool {
    WORDS.iter().any(|w| text.contains(w))
}

pub(crate) fn read(src: &Source) -> Found {
    if is_generated(src.path) || is_test(src) {
        return Found::default();
    }
    walk::Reader::new(src).read()
}

/// What the EF tools write next to a migration: the model once more.
fn is_generated(path: &str) -> bool {
    path.ends_with(".Designer.cs") || path.ends_with("ModelSnapshot.cs")
}

/// Code of a test project. Its routes, tables and calls are made up for the test.
fn is_test(src: &Source) -> bool {
    let folders = src.path.rsplit_once('/').map_or("", |(folders, _)| folders);
    let in_test_project = folders.split('/').any(|f| {
        let f = f.trim_end_matches(".cs");
        f.ends_with("Tests") || f.ends_with(".Test") || f.ends_with(".tests") || f.ends_with(".test")
    });
    in_test_project
        || src.symbols.first().is_some_and(|module| module.is_test)
        || [
            "using Xunit;",
            "using NUnit.Framework;",
            "using Microsoft.VisualStudio.TestTools.UnitTesting;",
        ]
        .iter()
        .any(|u| src.text.contains(u))
}
