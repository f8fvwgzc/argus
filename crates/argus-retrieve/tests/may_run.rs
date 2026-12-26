//! Calls through a base class or an interface: `provider.refund()` names the method of the
//! interface and runs that of the object. Who asks about one of those is told of the call,
//! as something that may be so.
use argus_retrieve::ask::{ask, render_answer, AskOptions};
use argus_retrieve::*;
use argus_store::Store;
use std::time::Duration;

fn indexed(files: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("repo");
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let store = Store::open(&dir.path().join("graph.lbug")).unwrap();
    index_repo(&store, &root, &IndexOptions::default()).unwrap();
    (dir, store)
}

/// The id of the one symbol whose full name ends with this.
fn id(store: &Store, name: &str) -> String {
    let last = name.rsplit('.').next().unwrap();
    let mut found = resolve_targets(store, last).unwrap();
    found.retain(|n| format!(".{}", n.qualified_name).ends_with(&format!(".{name}")));
    assert_eq!(found.len(), 1, "{name}: {found:?}");
    found[0].id.clone()
}

/// The lines of an answer behind its title, without the last ones, which every answer has.
fn body(text: &str) -> Vec<String> {
    let is_closing = |l: &&str| l.is_empty() || l.starts_with("services: ") || l.starts_with("commit ");
    let lines = text.lines().skip(1).filter(|l| !is_closing(l));
    lines.map(str::to_string).collect()
}

fn impact_of(store: &Store, name: &str) -> Vec<String> {
    let found = impact(store, &[id(store, name)], &WalkOptions::default()).unwrap();
    body(&render_impact(&found, "", 3000))
}

fn flow(store: &Store, name: &str, downstream: bool) -> Trace {
    trace(store, &id(store, name), downstream, &WalkOptions::default())
        .unwrap()
        .unwrap()
}

fn trace_of(store: &Store, name: &str, downstream: bool) -> Vec<String> {
    body(&render_trace(&flow(store, name, downstream), "", 3000))
}

/// The answer to a question, without its notes.
fn answer(store: &Store, question: &str) -> Vec<String> {
    let opts = AskOptions {
        // Not the two seconds of a person: a busy machine must not change a test.
        time: Duration::from_secs(60),
        ..AskOptions::default()
    };
    let text = render_answer(&ask(store, question, &opts).unwrap());
    let lines = text.lines().take_while(|l| *l != "Notes");
    lines.filter(|l| !l.is_empty()).map(str::to_string).collect()
}

const PROVIDER: &str = "export interface PaymentProvider {
  refund(id: string): Promise<void>;
}
";
const ORDERS: &str = "import { PaymentProvider } from '../payments/provider';

export class OrdersService {
  constructor(private readonly provider: PaymentProvider) {}

  async cancel(id: string): Promise<void> {
    await this.provider.refund(id);
  }
}
";
const HTTP: &str = "export function post(to: string, id: string): void {
  console.log(to, id);
}
";
/// It has a method of the same name and nothing to do with the interface.
const COUPONS: &str = "export class Coupons {
  refund(id: string): string {
    return id;
  }
}
";

fn provider(name: &str) -> String {
    format!(
        "import {{ PaymentProvider }} from './provider';
import {{ post }} from './http';

export class {name}Provider implements PaymentProvider {{
  async refund(id: string): Promise<void> {{
    post('{name}', id);
  }}
}}
"
    )
}

/// An interface, its user, and a class for each name that implements it.
fn shop(providers: &[(&str, &str)]) -> (tempfile::TempDir, Store) {
    let written: Vec<(&str, String)> = providers.iter().map(|(path, name)| (*path, provider(name))).collect();
    let mut files = vec![
        ("src/payments/provider.ts", PROVIDER),
        ("src/payments/http.ts", HTTP),
        ("src/orders/service.ts", ORDERS),
        ("src/coupons.ts", COUPONS),
    ];
    files.extend(written.iter().map(|(path, text)| (*path, text.as_str())));
    indexed(&files)
}

const THREE: [(&str, &str); 3] = [
    ("src/payments/invoice.ts", "Invoice"),
    ("src/payments/paypal.ts", "Paypal"),
    ("src/payments/stripe.ts", "Stripe"),
];

#[test]
fn a_change_of_a_method_names_who_may_run_it_through_the_interface() {
    let (_dir, store) = shop(&THREE);
    let called = "1 caller(s) of `PaymentProvider.refund` may run";
    assert_eq!(
        impact_of(&store, "StripeProvider.refund"),
        [
            "0 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s).".to_string(),
            format!("{called} this one: OrdersService.cancel src/orders/service.ts:7"),
        ]
    );
    let class = impact_of(&store, "StripeProvider");
    let of_class = format!("{called} one of its methods: OrdersService.cancel src/orders/service.ts:7");
    assert!(class.contains(&of_class), "{class:?}");
    // The method of the interface has a known caller, and three others change with it.
    assert_eq!(
        impact_of(&store, "PaymentProvider.refund")[..2],
        [
            "1 symbol(s) affected in 2 file(s), 1 service(s); 0 test(s).",
            "The same method in 3 type(s) that extend or implement this one: InvoiceProvider.refund \
             src/payments/invoice.ts:5, PaypalProvider.refund src/payments/paypal.ts:5, StripeProvider.refund \
             src/payments/stripe.ts:5",
        ]
    );
    // One name is no relation.
    assert_eq!(
        impact_of(&store, "Coupons.refund"),
        ["0 symbol(s) affected in 1 file(s), 1 service(s); 0 test(s)."]
    );
}

#[test]
fn a_flow_follows_the_only_method_that_a_call_may_run() {
    let (_dir, store) = shop(&[("src/payments/stripe.ts", "Stripe")]);
    assert_eq!(
        trace_of(&store, "OrdersService.cancel", true),
        [
            "hop 1 src/payments/provider.ts from src/orders/service.ts: PaymentProvider.refund 2 at 7",
            "hop 1 src/payments/stripe.ts from src/orders/service.ts [may run]: StripeProvider.refund 5-7 at 7",
            "hop 2 src/payments/http.ts from src/payments/stripe.ts [may run]: post 1-3 at 6",
            "[may run]: reached over a call of the same method of a base type or an interface; which one runs is not in \
             the source.",
        ]
    );
    // The method of the interface has no calls of its own.
    assert_eq!(
        trace_of(&store, "PaymentProvider.refund", true)[..2],
        [
            "hop 1 src/payments/stripe.ts [may run]: StripeProvider.refund 5-7 at 5",
            "hop 2 src/payments/http.ts from src/payments/stripe.ts [may run]: post 1-3 at 6",
        ]
    );
    let chain = render_trace_chain(&flow(&store, "OrdersService.cancel", true), "post", 500).unwrap();
    assert!(
        chain.contains(
            "\nOrdersService.cancel may run StripeProvider.refund at src/orders/service.ts:7\nStripeProvider.refund \
             calls post at src/payments/stripe.ts:6\n"
        ),
        "{chain}"
    );
}

#[test]
fn of_several_methods_a_call_may_run_none_is_followed() {
    let (_dir, store) = shop(&THREE);
    let choices = "a call of `PaymentProvider.refund` may run that of InvoiceProvider, PaypalProvider or \
                   StripeProvider; none is followed";
    assert_eq!(
        trace_of(&store, "OrdersService.cancel", true),
        [
            "hop 1 src/payments/provider.ts from src/orders/service.ts: PaymentProvider.refund 2 at 7",
            choices
        ]
    );
    assert_eq!(trace_of(&store, "PaymentProvider.refund", true), [choices]);
    assert_eq!(
        trace_of(&store, "Coupons.refund", true),
        ["No steps found in the graph."]
    );
}

#[test]
fn what_leads_to_a_method_is_also_who_calls_it_through_the_interface() {
    let (_dir, store) = shop(&THREE);
    let legend = "[may run]: reached over a call of the same method of a base type or an interface; which one runs is \
                  not in the source.";
    assert_eq!(
        trace_of(&store, "StripeProvider.refund", false),
        [
            "hop 1 src/orders/service.ts [may run]: OrdersService.cancel 6-8 at 7",
            legend
        ]
    );
    assert_eq!(
        trace_of(&store, "Coupons.refund", false),
        ["No steps found in the graph."]
    );
}

#[test]
fn the_way_from_one_to_another_goes_over_a_call_that_may_run_it() {
    let (_dir, store) = shop(&THREE);
    assert_eq!(
        answer(&store, "how does OrdersService.cancel reach StripeProvider.refund"),
        [
            "`OrdersService.cancel` may reach `StripeProvider.refund` in 2 steps, through `PaymentProvider.refund`. A \
             call of `PaymentProvider.refund` may run any of 3 methods, and `StripeProvider.refund` is one of them.",
            "The way, step by step, if that one runs (unknown)",
            "  1. OrdersService.cancel calls PaymentProvider.refund  src/orders/service.ts:7",
            "  2. PaymentProvider.refund may run StripeProvider.refund  src/payments/stripe.ts:5",
        ]
    );
    // The same from the interface on, and further than the method.
    let from_interface = answer(&store, "how does PaymentProvider.refund reach post");
    assert_eq!(
        from_interface[2..],
        [
            "  1. PaymentProvider.refund may run InvoiceProvider.refund  src/payments/invoice.ts:5",
            "  2. InvoiceProvider.refund calls post  src/payments/invoice.ts:6",
        ]
    );
    let none = answer(&store, "how does OrdersService.cancel reach Coupons.refund");
    assert_eq!(
        none,
        ["The graph knows no way from `OrdersService.cancel` to `Coupons.refund`."]
    );
}

#[test]
fn who_calls_a_method_and_who_uses_its_class_are_told_of_the_calls_that_may_run_it() {
    let (_dir, store) = shop(&THREE);
    assert_eq!(
        answer(&store, "who calls StripeProvider.refund"),
        [
            "No known call names `StripeProvider.refund` itself. 1 call is of the same method of a base type or an \
             interface and may run this one.",
            "Calls of the same method of a base type or an interface, which may run this one (unknown)",
            "  OrdersService.cancel calls PaymentProvider.refund  src/orders/service.ts:7",
        ]
    );
    let change = answer(&store, "what breaks if I change StripeProvider.refund");
    assert!(
        change[0].starts_with("No known call names `StripeProvider.refund` itself. 1 call is of the same method "),
        "{change:?}"
    );
    for question in ["who uses StripeProvider", "what depends on StripeProvider"] {
        let class = answer(&store, question);
        assert!(
            class[0].ends_with(
                " 1 call is of the same method of a base type or an interface and may run one of its methods."
            ),
            "{class:?}"
        );
    }
    assert_eq!(
        answer(&store, "who calls Coupons.refund"),
        ["The graph knows no caller of `Coupons.refund`."]
    );
}

#[test]
fn the_neighbours_of_a_method_are_also_who_calls_it_through_the_interface() {
    let (_dir, store) = shop(&THREE);
    let deps = |name: &str| {
        let found = dependencies(&store, &id(&store, name)).unwrap().unwrap();
        body(&render_deps(&found, "", 3000))
    };
    let expected = [
        "1 caller(s) of `PaymentProvider.refund` may run this one: OrdersService.cancel src/orders/service.ts:7",
        "## Uses (1), at lines of src/payments/stripe.ts",
        "CALLS src/payments/http.ts: post 1-3 at 6",
    ];
    assert_eq!(deps("StripeProvider.refund"), expected);
    // Its own caller is told as that, and one name is no relation.
    assert!(!deps("PaymentProvider.refund").join("\n").contains("may run"));
    assert_eq!(deps("Coupons.refund"), ["No edges in the graph."]);
}

#[test]
fn tests_that_reach_the_method_of_the_interface_may_reach_the_one_of_a_type() {
    let test = "import { OrdersService } from '../src/orders/service';
import { PaymentProvider } from '../src/payments/provider';

test('cancels', async () => {
  await new OrdersService(null).cancel('1');
});

test('refunds', async () => {
  const provider: PaymentProvider = null;
  await provider.refund('1');
});
";
    let stripe = provider("Stripe");
    let (_dir, store) = indexed(&[
        ("src/payments/provider.ts", PROVIDER),
        ("src/payments/http.ts", HTTP),
        ("src/orders/service.ts", ORDERS),
        ("src/coupons.ts", COUPONS),
        ("src/payments/stripe.ts", &stripe),
        ("tests/orders.test.ts", test),
    ]);
    assert_eq!(
        answer(&store, "which tests cover StripeProvider.refund"),
        [
            "The graph knows no test that reaches `StripeProvider.refund`. 2 tests reach a call of the same method of a \
             base type or an interface, which may run this one.",
            "Tests that reach a call of the same method of a base type or an interface, which may run this one (unknown)",
            "  refunds calls PaymentProvider.refund  tests/orders.test.ts:10",
            "  cancels reaches OrdersService.cancel, which calls that of a base type or an interface  \
             tests/orders.test.ts:4",
            "      cancels calls OrdersService.cancel  tests/orders.test.ts:5",
            "      OrdersService.cancel calls PaymentProvider.refund  src/orders/service.ts:7  (not known)",
        ]
    );
    assert_eq!(
        answer(&store, "which tests cover Coupons.refund"),
        ["The graph knows no test that reaches `Coupons.refund`."]
    );
}

const SHELF: &str = "from typing import Protocol


class Shelf(Protocol):
    def put(self, key: str) -> None: ...

    def take(self, key: str) -> str: ...


class Clock(Protocol):
    def stop(self) -> None: ...


def keep(shelf: Shelf, clock: Clock) -> None:
    shelf.put('a')
    clock.stop()
";
/// It has all methods of `Shelf` and of `Clock`, and names neither.
const DISK: &str = "class Disk:
    def put(self, key: str) -> None:
        print(key)

    def take(self, key: str) -> str:
        return key

    def stop(self) -> None:
        print('stop')
";

#[test]
fn a_call_on_a_protocol_may_run_a_class_that_has_its_methods_and_does_not_name_it() {
    let tray = "class Tray:
    def put(self, key: str) -> None:
        print(key)
";
    // A test makes the object that it calls.
    let test = "from shop.shelf import Shelf


def test_put(shelf: Shelf) -> None:
    shelf.put('b')
";
    let (_dir, store) = indexed(&[
        ("shop/shelf.py", SHELF),
        ("shop/disk.py", DISK),
        ("shop/tray.py", tray),
        ("tests/test_shelf.py", test),
    ]);
    assert_eq!(
        answer(&store, "who calls Disk.put"),
        [
            "No known call names `Disk.put` itself. 1 call is of the same method of a base type or an interface and may \
             run this one.",
            "Calls of the same method of a base type or an interface, which may run this one (unknown)",
            "  keep calls Shelf.put  shop/shelf.py:15",
        ]
    );
    let text = render_answer(&ask(&store, "who calls Disk.put", &AskOptions::default()).unwrap());
    let note = "\n  The class fits the interface `Shelf` by its methods, without naming it. Calls in tests are not \
                listed for that.\n";
    assert!(text.contains(note), "{text}");
    assert_eq!(
        impact_of(&store, "Disk.put")[1],
        "1 caller(s) of `Shelf.put` may run this one: keep shop/shelf.py:15"
    );
    let way = answer(&store, "how does keep reach Disk.put");
    assert_eq!(
        way[0],
        "`keep` may reach `Disk.put` in 2 steps, through `Shelf.put`. A call of `Shelf.put` may run `Disk.put`."
    );
    // `Tray` lacks a method, and many classes have a `stop` that is not meant.
    for name in ["Tray.put", "Disk.stop"] {
        let known = format!("The graph knows no caller of `{name}`.");
        assert_eq!(answer(&store, &format!("who calls {name}")), [known]);
    }
}

#[test]
fn a_class_fits_an_interface_of_its_own_package_only() {
    let pages = "export interface PageClient {
  listPages(): string[];
  close?(): void;
}

export function show(client: PageClient): string[] {
  return client.listPages();
}
";
    let client = "export class HttpClient {
  listPages(): string[] {
    return [];
  }
}
";
    let java = "package shop;

interface Store {
    void put(String key);
    String take(String key);
}

class Keeper {
    void keep(Store store) {
        store.put(\"a\");
    }
}

class Disk {
    void put(String key) {}
    String take(String key) { return key; }
}
";
    let (_dir, store) = indexed(&[
        ("web/package.json", "{\n  \"name\": \"web\"\n}\n"),
        ("web/src/pages.ts", pages),
        ("web/src/http/client.ts", client),
        ("cli/package.json", "{\n  \"name\": \"cli\"\n}\n"),
        ("cli/src/remote.ts", &client.replace("HttpClient", "RemoteClient")),
        ("shop/Store.java", java),
    ]);
    assert_eq!(
        answer(&store, "who calls HttpClient.listPages")[2..],
        ["  show calls PageClient.listPages  web/src/pages.ts:7"]
    );
    // In Java a class says what it implements.
    for name in ["RemoteClient.listPages", "Disk.put"] {
        let known = format!("The graph knows no caller of `{name}`.");
        assert_eq!(answer(&store, &format!("who calls {name}")), [known]);
    }
}

/// `Locked` names `Shelf`, so an object of it is none of a class that does not.
#[test]
fn an_object_of_a_type_that_names_the_protocol_is_none_of_a_class_that_only_fits_it() {
    let locked = "from shop.shelf import Shelf


class Locked(Shelf):
    def lock(self) -> None:
        self.put('b')


def close(locked: Locked) -> None:
    locked.put('c')
";
    let (_dir, store) = indexed(&[
        ("shop/shelf.py", SHELF),
        ("shop/disk.py", DISK),
        ("shop/locked.py", locked),
    ]);
    let told = answer(&store, "who calls Disk.put");
    assert_eq!(told[2..], ["  keep calls Shelf.put  shop/shelf.py:15"]);
    assert_eq!(
        answer(&store, "who calls Shelf.put")
            .iter()
            .filter(|l| l.contains(" calls "))
            .count(),
        3
    );
}

/// The file of `Disk` names one of the two, so it does not mean the other. The file of `Drum` names none.
#[test]
fn of_two_protocols_with_one_name_the_one_that_the_file_of_the_class_names_is_meant() {
    let disk = format!(
        "from shop.shelf import Shelf


{DISK}

def open_disk() -> Shelf:
    return Disk()
"
    );
    let (_dir, store) = indexed(&[
        ("shop/shelf.py", SHELF),
        ("depot/shelf.py", &SHELF.replace("keep", "store")),
        ("shop/disk.py", &disk),
        ("shop/drum.py", &DISK.replace("Disk", "Drum")),
    ]);
    let shop = "  keep calls Shelf.put  shop/shelf.py:15";
    let depot = "  store calls Shelf.put  depot/shelf.py:15";
    assert_eq!(answer(&store, "who calls Disk.put")[2..], [shop]);
    assert_eq!(answer(&store, "who calls Drum.put")[2..], [depot, shop]);
}

/// The graph has a link from the caller to the method of the only class below the type, and that is
/// a guess. It rests on the type, and not on a name.
#[test]
fn the_function_of_an_object_that_is_written_for_an_interface_may_run_too() {
    let object = |name: &str| {
        format!(
            "import type {{ PaymentProvider }} from './provider';
import {{ post }} from './http';

export const {name}: PaymentProvider = {{
  refund: async (id: string) => {{
    post('{name}', id);
  }},
}};
"
        )
    };
    let (card, bill) = (object("card"), object("bill"));
    let files = |more: &[(&'static str, &str)]| {
        let mut files = vec![
            ("src/payments/provider.ts", PROVIDER),
            ("src/payments/http.ts", HTTP),
            ("src/orders/service.ts", ORDERS),
        ];
        files.extend(more);
        indexed(&files)
    };
    // Which of two runs is not known, so each may.
    let (_dir, store) = files(&[("src/payments/card.ts", &card), ("src/payments/bill.ts", &bill)]);
    assert_eq!(
        answer(&store, "who calls card.refund"),
        [
            "The graph knows no caller of `card.refund`. 1 call is of the same method of a base type or an interface \
             and may run this one.",
            "Calls of the same method of a base type or an interface, which may run this one (unknown)",
            "  OrdersService.cancel calls PaymentProvider.refund  src/orders/service.ts:7",
        ]
    );
    assert_eq!(
        trace_of(&store, "OrdersService.cancel", true)[1],
        "a call of `PaymentProvider.refund` may run that of bill or card; none is followed"
    );
    // The only one is linked, as a guess that says what it rests on.
    let (_dir, store) = files(&[("src/payments/card.ts", &card)]);
    assert_eq!(
        answer(&store, "who calls card.refund")[..2],
        [
            "The graph knows no certain caller of `card.refund`. 1 caller may be, through a base type: \
             `OrdersService.cancel`.",
            "Callers, through a base type (maybe)",
        ]
    );
    // A function that stands alone has nothing above it.
    assert_eq!(
        answer(&store, "who calls post")[0],
        "`post` has 1 caller: `card.refund`."
    );
}

#[test]
fn a_guess_over_a_base_type_is_told_as_that() {
    let store = "from abc import ABC, abstractmethod


class Store(ABC):
    @abstractmethod
    def ready(self): ...


class SqlStore(Store):
    def ready(self):
        return 1
";
    let service = "from shop.store import Store


class Service:
    def __init__(self, store: Store):
        self.store = store

    def open_bank(self):
        return self.store.ready()


def warm(thing):
    return thing.open_bank()
";
    let test = "from shop.service import Service


def test_open():
    assert Service(None).open_bank()
";
    let (_dir, store) = indexed(&[
        ("shop/__init__.py", ""),
        ("shop/store.py", store),
        ("shop/service.py", service),
        ("tests/test_service.py", test),
    ]);
    assert_eq!(
        answer(&store, "who calls SqlStore.ready"),
        [
            "The graph knows no certain caller of `SqlStore.ready`. 1 caller may be, through a base type: \
             `Service.open_bank`.",
            "Callers, through a base type (maybe)",
            "  Service.open_bank calls SqlStore.ready  shop/service.py:9",
        ]
    );
    let calls = answer(&store, "what does Service.open_bank call");
    assert!(
        calls[0].ends_with(" 1 more may be called, through a base type: `SqlStore.ready`."),
        "{calls:?}"
    );
    let way = answer(&store, "how does Service.open_bank reach SqlStore.ready");
    assert!(
        way[0].ends_with(" in 1 step. One of the steps goes through a base type."),
        "{way:?}"
    );
    assert_eq!(
        way[2],
        "  1. Service.open_bank calls SqlStore.ready (through a base type)  shop/service.py:9"
    );
    let tests = answer(&store, "which tests cover SqlStore.ready");
    assert_eq!(
        tests[0],
        "The graph knows no test that certainly reaches `SqlStore.ready`. 1 test may, over a call through a base \
         type: `test_open`."
    );
    // A guess by the name stays one.
    let by_name = answer(&store, "who calls Service.open_bank");
    assert!(by_name[0].contains(", matched by name only: `warm`."), "{by_name:?}");
}

const DRIVERS: &str = r#"
class Driver:
    def __init__(self, url):
        self.url = url

    def run(self, query):
        raise NotImplementedError

    def explain(self, query):
        return self.run("explain " + query)


class SqlDriver(Driver):
    def __init__(self, url):
        super().__init__(url)

    def run(self, query):
        return [query]

    def first(self, query):
        return self.run(query)[0]


class LoggedDriver(SqlDriver):
    def run(self, query):
        return super().run(query)


class GraphDriver(Driver):
    def run(self, query):
        return Driver.run(self, query)


class CachedDriver(Driver):
    def __init__(self, inner: Driver):
        self.inner = inner

    def run(self, query):
        return self.inner.run(query)
"#;
const REPORT: &str = "from shop.drivers import Driver


def report(driver: Driver):
    return driver.run('select 1')
";

#[test]
fn what_a_call_is_made_on_says_whose_method_it_may_run() {
    let (_dir, store) = indexed(&[
        ("shop/__init__.py", ""),
        ("shop/drivers.py", DRIVERS),
        ("shop/report.py", REPORT),
    ]);
    let may_run = |name: &str| -> Vec<String> {
        let lines = impact_of(&store, name).into_iter();
        lines.filter(|l| l.contains("may run")).collect()
    };
    let explain = "Driver.explain shop/drivers.py:10";
    let cached = "CachedDriver.run shop/drivers.py:39";
    let report = "report shop/report.py:5";
    // `self.run()` in `SqlDriver` runs on a `LoggedDriver` too, `super().run()` never does.
    assert_eq!(
        may_run("LoggedDriver.run"),
        [format!(
            "4 caller(s) of `Driver.run`, `SqlDriver.run` may run this one: {explain}, SqlDriver.first \
             shop/drivers.py:21, {cached}, {report}"
        )]
    );
    // It is no `SqlDriver`, and `Driver.run(self, query)` runs that of the base.
    assert_eq!(
        may_run("GraphDriver.run"),
        [format!(
            "3 caller(s) of `Driver.run` may run this one: {explain}, {cached}, {report}"
        )]
    );
    // What a wrapper calls on the object inside it is not itself.
    assert_eq!(
        may_run("CachedDriver.run"),
        [format!(
            "2 caller(s) of `Driver.run` may run this one: {explain}, {report}"
        )]
    );
    // A constructor makes its own type.
    assert_eq!(may_run("LoggedDriver"), may_run_a_method(&may_run("LoggedDriver.run")));
    assert!(may_run("SqlDriver.__init__").is_empty());
}

const PROVIDERS: &str = "
class Provider:
    def refund(self, amount):
        raise NotImplementedError

    def describe(self):
        return 'pays'


class BankProvider(Provider):
    def refund(self, amount):
        return amount

    def describe(self):
        return 'bank'


class CardProvider(Provider):
    def refund(self, amount):
        return 0


class GoldProvider(CardProvider):
    def describe(self):
        return 'gold'
";
const TELLERS: &str = "from shop.base import BankProvider, CardProvider, Provider


def tell(provider: Provider):
    return provider.describe()


def tell_card(card: CardProvider):
    return card.describe()


def tell_new():
    return CardProvider().describe()


def tell_made():
    card = CardProvider()
    return card.describe()


def tell_two(provider: Provider):
    card = CardProvider()
    return card.describe() + provider.describe()
";

/// An object of a type beside the one that is asked about never runs its method.
#[test]
fn an_object_that_is_known_to_be_of_a_sister_type_runs_nothing_here() {
    let (_dir, store) = indexed(&[
        ("shop/__init__.py", ""),
        ("shop/base.py", PROVIDERS),
        ("shop/tell.py", TELLERS),
    ]);
    let may_run = |name: &str| -> Vec<String> {
        let lines = answer(&store, &format!("who calls {name}")).into_iter();
        lines.filter(|l| l.contains(" calls Provider.")).collect()
    };
    let calls = |all: &[(&str, u32)]| -> Vec<String> {
        let row = |(who, line): &(&str, u32)| format!("  {who} calls Provider.describe  shop/tell.py:{line}");
        all.iter().map(row).collect()
    };
    assert_eq!(
        may_run("BankProvider.describe"),
        calls(&[("tell", 5), ("tell_two", 23)])
    );
    // What is written as a card can be a gold one, `CardProvider().describe()` cannot. Of a
    // variable the graph has the type, and not that its object was made of just that.
    assert_eq!(
        may_run("GoldProvider.describe"),
        calls(&[("tell", 5), ("tell_card", 9), ("tell_made", 18), ("tell_two", 23)])
    );
}

fn may_run_a_method(lines: &[String]) -> Vec<String> {
    let of_class = |l: &String| l.replace("may run this one", "may run one of its methods");
    lines.iter().map(of_class).collect()
}

#[test]
fn a_method_that_only_a_test_has_is_not_what_the_code_runs() {
    let fake = ("tests/fake.test.ts", "Fake");
    let (_dir, store) = shop(&[("src/payments/stripe.ts", "Stripe"), fake]);
    let down = trace_of(&store, "OrdersService.cancel", true);
    assert!(
        down[1].ends_with(" [may run]: StripeProvider.refund 5-7 at 7"),
        "{down:?}"
    );
    assert!(!down.iter().any(|l| l.contains("Fake")), "{down:?}");
    let (_dir, store) = shop(&[fake]);
    assert_eq!(
        trace_of(&store, "OrdersService.cancel", true),
        ["hop 1 src/payments/provider.ts from src/orders/service.ts: PaymentProvider.refund 2 at 7"]
    );
}

#[test]
fn many_callers_are_counted_by_file_and_not_followed() {
    let run = "from shop.drivers import Driver\n\n";
    let call = |i: usize| format!("\ndef use_{i}(driver: Driver):\n    return driver.run('{i}')\n\n");
    let many = run.to_string() + &(0..19).map(call).collect::<String>();
    let two = run.to_string() + &(19..21).map(call).collect::<String>();
    let test = run.to_string() + &call(21);
    let (_dir, store) = indexed(&[
        ("shop/__init__.py", ""),
        ("shop/drivers.py", DRIVERS),
        ("shop/two.py", &two),
        ("shop/many.py", &many),
        ("tests/test_driver.py", &test),
    ]);
    let files = "shop/many.py (19), shop/drivers.py (2), shop/two.py (2), tests/test_driver.py (1)";
    assert_eq!(
        impact_of(&store, "GraphDriver.run")[1],
        format!("24 caller(s) of `Driver.run` may run this one, 1 of them in tests: {files}")
    );
    assert_eq!(
        trace_of(&store, "GraphDriver.run", false),
        [format!(
            "24 caller(s) of `Driver.run` may run `GraphDriver.run`, not followed, 1 of them in tests: {files}"
        )]
    );
}

#[test]
fn a_call_of_the_type_above_in_java_and_c_sharp_runs_that_one() {
    let java = |name: &str, head: &str, body: &str| {
        format!("package shop;\n\npublic class {name} {head} {{\n  public void charge(int cents) {{\n    {body}\n  }}\n}}\n")
    };
    let sharp = |name: &str, head: &str, body: &str| {
        format!("namespace Shop;\n\npublic class {name} : {head}\n{{\n    public {body}\n}}\n")
    };
    let (_dir, store) = indexed(&[
        (
            "src/main/java/shop/Gateway.java",
            "package shop;\n\npublic interface Gateway {\n  void charge(int cents);\n}\n",
        ),
        (
            "src/main/java/shop/Card.java",
            &java("Card", "implements Gateway", "return;"),
        ),
        (
            "src/main/java/shop/Loud.java",
            &java("Loud", "extends Card", "super.charge(cents);"),
        ),
        (
            "src/main/java/shop/Checkout.java",
            "package shop;\n\npublic class Checkout {\n  private final Gateway gateway;\n\n  public void pay() {\n    \
             gateway.charge(5);\n  }\n}\n",
        ),
        (
            "net/IStore.cs",
            "namespace Shop;\n\npublic interface IStore\n{\n    void Save(string id);\n}\n",
        ),
        (
            "net/SqlStore.cs",
            &sharp("SqlStore", "IStore", "virtual void Save(string id) { }"),
        ),
        (
            "net/SafeStore.cs",
            &sharp("SafeStore", "SqlStore", "override void Save(string id) { base.Save(id); }"),
        ),
        (
            "net/Cart.cs",
            "namespace Shop;\n\npublic class Cart\n{\n    private readonly IStore _store;\n\n    public void Close()\n    \
             {\n        _store.Save(\"1\");\n    }\n}\n",
        ),
    ]);
    let may_run = |name: &str| -> Vec<String> {
        let lines = impact_of(&store, name).into_iter();
        lines.filter(|l| l.contains("may run")).collect()
    };
    assert_eq!(
        may_run("Loud.charge"),
        ["1 caller(s) of `Gateway.charge` may run this one: Checkout.pay src/main/java/shop/Checkout.java:7"]
    );
    assert_eq!(
        may_run("SafeStore.Save"),
        ["1 caller(s) of `Shop.IStore.Save` may run this one: Shop.Cart.Close net/Cart.cs:9"]
    );
}
