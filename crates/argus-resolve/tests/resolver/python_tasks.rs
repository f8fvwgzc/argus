//! `send.delay(7)` and `app.send_task("shop.tasks.send")` are calls of the task `send`.

use crate::support::{edge, edges_from, expect, run, Repo};
use argus_core::{fact, EdgeType};

/// `app.py` with a function `main`, and `shop/tasks.py` with the functions `send`, a task,
/// and `tidy`, which is none.
fn shop() -> (Repo, String, String, String) {
    let mut r = Repo::new();
    r.file("app.py", "");
    r.file("shop/tasks.py", "");
    let main = r.function("app.py", "main");
    let send = r.function("shop/tasks.py", "send");
    let tidy = r.function("shop/tasks.py", "tidy");
    r.fact(&send, fact::TASK, "shared_task", "", 1, true);
    (r, main, send, tidy)
}

/// `main` sends the task that is called so.
fn sends(r: &mut Repo, main: &str, name: &str, literal: bool) {
    r.fact(main, fact::QUEUE_PUBLISH, name, "topic", 5, literal);
}

#[test]
fn what_gives_a_task_to_a_worker_calls_it() {
    let (mut r, main, send, tidy) = shop();
    r.import("app.py", "shop.tasks", "send", "send_mail");
    r.import("app.py", "shop.tasks", "tidy", "tidy");
    // `send_mail.delay(7)`
    r.call(&main, "send_mail", "delay", 3);
    // Not with a function that is no task.
    r.call(&main, "tidy", "delay", 4);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &send, "static", 0.90);
    assert!(edge(&res, EdgeType::References, &main, &send).is_none());
    assert!(edge(&res, EdgeType::Calls, &main, &tidy).is_none());

    // `tasks.send.s(7)`, and in the file itself
    let (mut r, main, send, _) = shop();
    r.import("app.py", "shop", "tasks", "tasks");
    r.call(&main, "tasks.send", "s", 3);
    let own = r.function("shop/tasks.py", "again");
    r.call(&own, "send", "apply_async", 9);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &send, "static", 0.90);
    expect(&res, EdgeType::Calls, &own, &send, "static", 0.95);
}

#[test]
fn a_task_is_not_found_by_its_name_alone() {
    let (mut r, main, send, _) = shop();
    // `send` is a variable here, or comes from a library.
    r.call(&main, "send", "delay", 3);
    r.import("app.py", "mailer", "send", "send_mail");
    r.call(&main, "send_mail", "delay", 4);
    // Something else that a task can be asked for.
    r.import("app.py", "shop.tasks", "send", "send_later");
    r.call(&main, "send_later", "cancel", 5);
    assert!(edge(&run(&r), EdgeType::Calls, &main, &send).is_none());
}

#[test]
fn a_task_that_is_sent_by_its_path_is_called() {
    let (mut r, main, send, tidy) = shop();
    sends(&mut r, &main, "shop.tasks.send", true);
    sends(&mut r, &main, "shop.tasks.tidy", true);
    let res = run(&r);
    expect(&res, EdgeType::Calls, &main, &send, "static", 0.90);
    assert!(edge(&res, EdgeType::Calls, &main, &tidy).is_none());

    // A name that is put together says nothing.
    let (mut r, main, _, _) = shop();
    sends(&mut r, &main, "shop.tasks.send", false);
    assert!(edges_from(&run(&r), EdgeType::Calls, &main).is_empty());
}

#[test]
fn a_task_that_has_a_name_is_called_by_it() {
    let (mut r, main, _, tidy) = shop();
    r.fact(&tidy, fact::TASK, "orders.tidy", fact::HAS_NAME, 1, true);
    sends(&mut r, &main, "orders.tidy", true);
    expect(&run(&r), EdgeType::Calls, &main, &tidy, "static", 0.90);

    // The path of a task that has another name is none of its names.
    let (mut r, main, _, tidy) = shop();
    r.fact(&tidy, fact::TASK, "orders.tidy", fact::HAS_NAME, 1, true);
    sends(&mut r, &main, "shop.tasks.tidy", true);
    assert!(edges_from(&run(&r), EdgeType::Calls, &main).is_empty());

    // Two tasks with one name.
    let (mut r, main, send, tidy) = shop();
    r.fact(&tidy, fact::TASK, "orders.tidy", fact::HAS_NAME, 1, true);
    r.fact(&send, fact::TASK, "orders.tidy", fact::HAS_NAME, 1, true);
    sends(&mut r, &main, "orders.tidy", true);
    assert!(edges_from(&run(&r), EdgeType::Calls, &main).is_empty());
}

#[test]
fn a_task_of_another_project_is_a_guess() {
    let mut r = Repo::new();
    r.file("web/app.py", "web");
    r.file("worker/shop/tasks.py", "worker");
    let main = r.function("web/app.py", "main");
    let send = r.function("worker/shop/tasks.py", "send");
    r.fact(&send, fact::TASK, "shared_task", "", 1, true);
    sends(&mut r, &main, "shop.tasks.send", true);
    expect(&run(&r), EdgeType::Calls, &main, &send, "inferred", 0.50);

    // Its own project has a file of that name, and the task is not in it.
    r.file("web/shop/tasks.py", "web");
    let own = r.function("web/shop/tasks.py", "send_later");
    r.fact(&own, fact::TASK, "shared_task", "", 1, true);
    expect(&run(&r), EdgeType::Calls, &main, &send, "inferred", 0.50);

    // Two of them have this path.
    r.file("other/shop/tasks.py", "other");
    let other = r.function("other/shop/tasks.py", "send");
    r.fact(&other, fact::TASK, "shared_task", "", 1, true);
    assert!(edges_from(&run(&r), EdgeType::Calls, &main).is_empty());
}
