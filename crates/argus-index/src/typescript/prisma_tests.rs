//! Clients of Prisma in TypeScript and JavaScript files. Every project here is invented.

use super::parse_typescript;
use argus_core::{described, fact};

/// Reads and writes through a client, in the order of the lines, and then the clients that
/// other files can import: `writes order @add`, `db is a client`. A `?` is a client that
/// the file does not show, with the name of its import (`from db`), `?if described` one that
/// is only called like a database, and `?if made` one of which only its own file can say it.
fn facts_in(path: &str, source: &str) -> Vec<String> {
    let parsed = parse_typescript(path, "shop", source.as_bytes(), "h").unwrap();
    let is_use = |detail: &str| [fact::BY_CLIENT, described::BY_CLIENT, described::IF_CLIENT].contains(&detail);
    let mut found: Vec<_> = parsed
        .facts
        .iter()
        .filter(|f| is_use(&f.detail) || f.kind == fact::MODEL_CLIENT)
        .collect();
    found.sort_by_key(|f| (f.kind == fact::MODEL_CLIENT, f.line));
    let shown = found.iter().map(|f| {
        let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
        let from = match f.target.as_str() {
            "" => String::new(),
            name => format!(" from {name}"),
        };
        let guess = match f.detail.as_str() {
            _ if f.literal => "",
            described::BY_CLIENT => "?if described ",
            described::IF_CLIENT => "?if made ",
            _ => "?",
        };
        match f.kind.as_str() {
            fact::MODEL_CLIENT => format!("{} is a client{from}", f.key),
            fact::DB_READ => format!("{guess}reads {}{from} @{}", f.key, owner.name),
            _ => format!("{guess}writes {}{from} @{}", f.key, owner.name),
        }
    });
    shown.collect()
}

fn facts(source: &str) -> Vec<String> {
    facts_in("src/shop.ts", source)
}

#[test]
fn a_client_is_known_by_what_it_is_made_of_and_not_by_its_name() {
    let found = facts(
        r#"
import { PrismaClient } from "@prisma/client";
const store = new PrismaClient({ log: ["query"] });
export async function add(data: Data) { return store.order.create({ data }); }
export async function list() { return store.order.findMany(); }
export async function other() { await cache.order.findMany(); store.$connect(); }
"#,
    );
    assert_eq!(found, ["writes order @add", "reads order @list", "store is a client"]);
}

#[test]
fn a_client_of_another_file_is_named_by_its_import() {
    let found = facts(
        r#"
import { db } from "./db";
import { store } from "./store";
import * as clients from "./clients";
import { connect } from "./connect";
export async function add(data: Data) {
  await db.order.create({ data });
  await clients.db.order.update({ data });
  await clients.main.order.update({ data });
  await store.order.create({ data });
  await connect().order.upsert({ data });
  await (await connectDb()).order.delete({ data });
}
"#,
    );
    let expected = [
        "?if described writes order from db @add",
        "?if described writes order from clients.db @add",
        // Nothing is called like a client here: `store.order.create(...)` can be anything.
        "?if made writes order from clients.main @add",
        "?if made writes order from store @add",
        "?if made writes order from connect() @add",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_transaction_gives_the_same_client() {
    let found = facts(
        r#"
import { PrismaClient } from "@prisma/client";
import { db } from "./db";
const own = new PrismaClient();
export async function pay(id: string) {
  await own.$transaction(async (q) => {
    await q.order.update({ where: { id } });
    await Promise.all([1].map((n) => q.payment.create({ data: { id, n } })));
  });
  await db.$transaction((tx) => tx.order.delete({ where: { id } }), { timeout: 5 });
  await db.transaction((q) => q.order.delete({ where: { id } }));
  await db.$transaction([db.order.count()]);
}
"#,
    );
    let expected = [
        "writes order @pay",
        "writes payment @pay",
        "?if described writes order from db @pay",
        "?if described reads order from db @pay",
        "own is a client",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_type_says_that_something_is_a_client() {
    let found = facts(
        r#"
import type { Prisma, PrismaClient as Client } from "@prisma/client";
import { DataService } from "./data.service";
import { PrismaService } from "./prisma.service";
type Tx = Omit<Client, "$connect" | "$transaction">;
export type Either = Prisma.TransactionClient | null;
export async function one(q: Prisma.TransactionClient) { return q.order.count(); }
export async function two(q: Tx) { return q.order.count(); }
export async function three(q: Readonly<Either>) { return q.order.count(); }
export async function four(q: Map<string, Client>) { return q.order.count(); }
export class Orders {
  private main: Client;
  constructor(private readonly q: PrismaService, private readonly data: DataService) {}
  five() { return this.main.order.count(); }
  six() { return this.q.order.count(); }
  seven() { return this.data.order.count(); }
}
"#,
    );
    let expected = [
        "reads order @one",
        "reads order @two",
        "reads order @three",
        "reads order @five",
        "?reads order from PrismaService @six",
        "?if made reads order from DataService @seven",
        "Either is a client",
        "Tx is a client",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_client_that_is_kept_between_two_loads_is_one() {
    let found = facts(
        r#"
import { PrismaClient } from "@/generated/prisma";
const createClient = () => {
  if (!url) { return; }
  return new PrismaClient({ url }).$extends(accelerate());
};
const kept = globalThis as unknown as { client?: ReturnType<typeof createClient> };
export const db = kept.client ?? createClient();
if (dev) kept.client = db;
export let old: ReturnType<typeof createClient>;
let late;
if (dev) { late = global.late; } else { late = new PrismaClient(); }
export { late as lateDb };
export default db;
export const wide = db.$extends(softDelete);
export const names = db.order.fields;
"#,
    );
    let expected = [
        "createClient() is a client",
        "db,default is a client",
        "late,lateDb is a client",
        "old is a client",
        "wide is a client",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_class_and_a_client_can_be_made_of_one_of_another_file() {
    let found = facts(
        r#"
import { Injectable } from "@nestjs/common";
import { PrismaClient } from "@prisma/client";
import { Base } from "./base";
import { prisma } from "./prisma";
import { options } from "./options";
@Injectable()
export class DataService extends PrismaClient<Options> implements OnModuleInit {
  load() { return this.order.findMany(); }
}
export class Data extends Base {}
export class More extends DataService {}
export const db = prisma.$extends(softDelete);
export const own = options.db;
export function connect() { return prisma; }
"#,
    );
    let expected = [
        "DataService is a client",
        "More is a client",
        "connect() is a client from prisma",
        "db is a client from prisma",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_class_that_a_file_exports_as_its_default_is_named_as_there() {
    let whole = facts(
        r#"
import { PrismaClient } from "@prisma/client";
export default class DataService extends PrismaClient {}
"#,
    );
    assert_eq!(whole, ["DataService is a client"]);
    let made = facts(
        r#"
import { PrismaClient } from "@prisma/client";
export default function connect() { return new PrismaClient(); }
"#,
    );
    assert_eq!(made, ["connect() is a client"]);
}

#[test]
fn a_client_that_nothing_shows_is_a_guess_by_its_name() {
    let found = facts(
        r#"
import Dexie from "dexie";
export async function list({ ctx }) { return ctx.db.order.findMany(); }
export async function save({ ctx }) { return ctx.prisma.order.create({ data: {} }); }
export async function local() { const db = new Dexie("local"); return db.order.count(); }
export async function none({ ctx }) { return ctx.api.order.create({ data: {} }); }
export async function add(tx, api) {
  await tx.order.create({ data: {} });
  await api.order.create({ data: {} });
  await tx.query.orders.findMany();
  await tx.select().from(orders);
  await tx.order.validate();
}
"#,
    );
    let expected = [
        "?if described reads order @list",
        "?writes order @save",
        // The resolver sees whether that is a class of a library.
        "?if described reads order from Dexie @local",
        "?if described writes order @add",
    ];
    assert_eq!(found, expected);
}

#[test]
fn a_name_that_is_hidden_is_not_the_client_of_the_file() {
    let found = facts(
        r#"
import { PrismaClient } from "@prisma/client";
import { prisma } from "./prisma";
const store = new PrismaClient();
export async function one(store: Store) { return store.order.findMany(); }
export async function two(prisma: Store) { return prisma.order.findMany(); }
export async function three() { const store = shelf(); return store.order.findMany(); }
"#,
    );
    // The name still speaks for one of Prisma, as a guess.
    assert_eq!(found, ["?reads order @two", "store is a client"]);
}

#[test]
fn clients_are_read_in_javascript_too() {
    let found = facts_in(
        "src/orders.js",
        r#"
const { PrismaClient } = require("@prisma/client");
const store = new PrismaClient();
class Orders {
  constructor(client) { this.client = client; this.store = store; }
  all() { return this.client.order.findMany(); }
  add(data) { return this.store.order.create({ data }); }
}
async function pay(id, q = store) { await q.order.update({ where: { id } }); }
module.exports = { store, second: store, Orders };
"#,
    );
    let expected = [
        "?if described reads order @all",
        "writes order @add",
        "writes order @pay",
        "store,second is a client",
    ];
    assert_eq!(found, expected);
    let whole = facts_in(
        "src/client.mjs",
        r#"
import client from "@prisma/client";
const { PrismaClient } = client;
export default new PrismaClient();
"#,
    );
    assert_eq!(whole, ["default is a client"]);
}

#[test]
fn a_circle_of_names_ends() {
    let found = facts(
        r#"
import { PrismaClient } from "@prisma/client";
let a = b, b = a;
function f() { return g(); }
function g() { return f(); }
type A = B; type B = A;
class C extends D {} class D extends C {}
export async function add(x: A, y: C) {
  await a.order.create({}); await f().order.create({}); await x.order.create({}); await y.order.create({});
}
"#,
    );
    assert!(found.is_empty(), "{found:?}");
}
