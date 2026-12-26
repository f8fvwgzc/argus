//! What a file says of the names at its top, for the files that take them from there.

use super::tests::parse;
use argus_core::fact;

/// The [`fact::AT_TOP`] of a file as `name what`, or `name also written`, sorted.
fn told(path: &str, src: &str) -> Vec<String> {
    let parsed = parse(path, src);
    let facts = parsed.facts.iter().filter(|f| f.kind == fact::AT_TOP);
    let mut found: Vec<String> = facts
        .map(|f| {
            assert_eq!(f.symbol_id, parsed.symbols[0].id, "it is said of the module");
            format!("{} {} {}", f.key, f.detail, f.target).trim_end().to_string()
        })
        .collect();
    found.sort();
    found
}

#[test]
fn a_second_name_is_told_with_what_it_is_a_name_of() {
    let src = r#"
import tasks.mail
from shop import orders, Provider as Base
from typing import TypeAlias

def start():
    pass

class Store:
    pass

begin = start
Warehouse: TypeAlias = Store
Config = Base
run = orders.run
send = tasks.mail.send
again = run
"#;
    assert_eq!(
        told("app/names.py", src),
        [
            "Config also Base",
            "Warehouse also Store",
            "again also run",
            "begin also start",
            "run also orders.run",
            "send also tasks.mail.send",
        ]
    );
}

#[test]
fn a_type_with_something_said_about_it_is_a_second_name_of_the_type() {
    let src = r#"
from typing import Annotated, Optional, Union
from fastapi import Depends
from shop import models
from shop.db import Session, get_db

Db = Annotated[Session, Depends(get_db)]
User = Annotated["models.User", Depends(get_db)]
Guest = Annotated[Optional[models.User], Depends(get_db)]
Maybe = Session | None
Either = Union[Session, models.User]
Users = list[models.User]
First = models.USERS[0]
"#;
    assert_eq!(
        told("app/deps.py", src),
        [
            "Db also Session",
            "Guest also models.User",
            "Maybe also Session",
            "User also models.User",
        ]
    );
}

#[test]
fn a_variable_that_can_be_something_else_is_no_second_name() {
    let src = r#"
from shop import orders, other, Store

class Factory:
    def make(self):
        pass

if orders.FAST:
    run = orders.run
else:
    run = other.run

store: Store = orders.store
make = Factory.make
first = orders.runs[0]
made = orders.make()
circle = round_
round_ = circle
later = orders.run

def replace():
    global later
    later = other.run
"#;
    assert_eq!(told("app/names.py", src), [""; 0]);
}

#[test]
fn a_package_tells_its_variables_and_what_it_only_imports_inside() {
    let src = r#"
from .orders import checkout
from . import tasks

__version__ = "1"
__all__ = ["checkout"]
celery = make_celery()

def main():
    from .cli import run
    from .orders import checkout
    run()

def __getattr__(name):
    from .engine import Engine
    return Engine
"#;
    let wanted = ["Engine inside", "celery value", "run inside"];
    assert_eq!(told("shop/__init__.py", src), wanted);
    // Another file cannot have a module of such a name beside it.
    assert_eq!(told("shop/app.py", src), [""; 0]);
}

#[test]
fn a_name_that_an_import_and_something_else_bind_is_told() {
    let src = r#"
try:
    from fast import parse, dump, HAS_FAST
except ImportError:
    dump = None
    HAS_FAST = False
    def parse():
        pass

cache = {}

def clear():
    from fast import cache
    cache()
"#;
    // `dump` is the import or nothing at all. `cache` is only a variable for the others.
    assert_eq!(
        told("app/names.py", src),
        ["HAS_FAST several", "cache value", "parse several"]
    );
}
