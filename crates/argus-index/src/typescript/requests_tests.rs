//! Requests that need more than the call in TypeScript and JavaScript files. Every project
//! here is invented.

use super::parse_typescript;
use argus_core::fact;

/// What a file says about requests, in the order of the lines, and then what it has for
/// others. `load asks GET /orders` has `, else GET /x` for what the call alone says, and a
/// `?` in front of what is not written out. `send is asked: POST /api${0}` is a function
/// that sends to what it is given, and `orderUrl gives /orders/${0}` one that gives an
/// address. `api is a client at /api of other` is made of `other`, which another file has.
fn facts_in(path: &str, source: &str) -> Vec<String> {
    let parsed = parse_typescript(path, "shop", source.as_bytes(), "h").unwrap();
    let kinds = [fact::API_CALL, fact::SENDS, fact::ADDRESS, fact::HTTP_CLIENT];
    let is_told = |kind: &str| [fact::ADDRESS, fact::HTTP_CLIENT].contains(&kind);
    let mut found: Vec<_> = parsed
        .facts
        .iter()
        .filter(|f| kinds.contains(&f.kind.as_str()))
        .collect();
    found.sort_by_key(|f| (is_told(&f.kind), f.line));
    let shown = found.iter().map(|f| {
        let owner = parsed.symbols.iter().find(|s| s.id == f.symbol_id).expect("a symbol");
        let guess = if f.literal { "" } else { "?" };
        let of = |what: &str| {
            if what.is_empty() {
                String::new()
            } else {
                format!(" {what}")
            }
        };
        match f.kind.as_str() {
            fact::API_CALL => match (f.key.as_str(), f.target.as_str()) {
                (key, "") => format!("{} asks {guess}{} {key}", owner.name, f.detail),
                ("", target) => format!("{} asks{} {guess}{target}", owner.name, of(&f.detail)),
                (key, target) => format!("{} asks {guess}{target}, else {} {key}", owner.name, f.detail),
            },
            fact::SENDS => format!("{} is asked:{} {guess}{}", owner.name, of(&f.detail), f.target),
            fact::ADDRESS if f.key == "()" => format!("{} gives {}", owner.name, f.target),
            fact::ADDRESS => format!("{} is {}", f.key, f.target),
            _ => format!(
                "{} is a client{}{}",
                f.key,
                of(&match f.detail.as_str() {
                    "" => String::new(),
                    base => format!("at {guess}{base}"),
                }),
                of(&match f.target.as_str() {
                    "" => String::new(),
                    name => format!("of {name}"),
                })
            ),
        }
    });
    shown.collect()
}

fn facts(source: &str) -> Vec<String> {
    facts_in("src/shop.ts", source)
}

#[test]
fn a_request_says_by_which_client_of_another_file_it_goes() {
    let found = facts(
        r#"
import { api } from "./api";
import backend from "./backend";
import { useApi } from "./hooks";
import * as lib from "./lib";
const { http } = require("./http");
export async function byName() { return api.get("/orders"); }
export async function byType() { return api.get<Order[]>("/orders"); }
export async function byCall() { return api({ url: "/orders", method: "post" }); }
export async function byRequest(data: Order) { return api.request({ url: "/orders", method: "PUT", data }); }
export async function byOtherName() { return backend.delete("/orders/1"); }
export async function byPath(id: string) { return api.get(`orders/${id}`); }
export async function byModule() { return lib.api.get("/orders"); }
export async function byRequire() { return http.get("/orders"); }
export function byHook(id: string) { const api = useApi(); return () => api.post(`/orders/${id}/close`); }
export async function byAlias() { const client = backend; return client.get("/orders"); }
"#,
    );
    assert_eq!(
        found,
        [
            "byName asks api.get(/orders), else GET /orders",
            "byType asks api.get(/orders), else GET /orders",
            "byCall asks api({url:/orders,method:post})",
            "byRequest asks api.request({url:/orders,method:PUT}), else PUT /orders",
            "byOtherName asks backend.delete(/orders/1)",
            "byPath asks GET ?api.get(orders/${})",
            "byModule asks lib.api.get(/orders), else GET /orders",
            "byRequire asks http.get(/orders), else GET /orders",
            "byHook asks ?useApi().post(/orders/${}/close), else POST /orders/${id}/close",
            "byAlias asks backend.get(/orders), else GET /orders",
        ]
    );
}

/// Whether `backend` is a client, and what `cache` is, only their files say.
#[test]
fn a_call_of_something_unknown_does_not_say_that_it_is_a_request() {
    let found = facts(
        r#"
import { cache } from "./cache";
import { current, translate } from "./texts";
import { useRouter } from "./navigation";
import { store } from "some-package";
const items = new Map<string, string>();
export async function cached() { return cache.get("/orders"); }
export async function known() { return items.get("/orders"); }
export async function packaged() { return store.get("/orders"); }
export async function named() { return translate("orders"); }
export async function given(url: string) { return cache.get(await key(url)); }
export async function compared(path: string) { return path.startsWith("/orders") || current().includes("/orders"); }
export async function shown() { return useRouter().push("/orders"); }
"#,
    );
    assert_eq!(found, ["cached asks cache.get(/orders)"]);
}

#[test]
fn an_address_of_another_file_stays_in_the_request_by_its_name() {
    let found = facts(
        r#"
import { ORDERS, API_BASE, ENDPOINTS, orderUrl } from "./api";
import * as urls from "./urls";
export async function byName() { return fetch(ORDERS); }
export async function byBase() { return fetch(`${API_BASE}/orders`); }
export async function bySum(id: string) { return fetch(API_BASE + "/orders/" + id, { method: "DELETE" }); }
export async function byMember() { return fetch(ENDPOINTS.orders.list); }
export async function byKey() { return fetch(ENDPOINTS["orders"]); }
export async function byModule() { return fetch(urls.ORDERS); }
export async function byFunction(id: string) { return fetch(orderUrl(id), { method: "PUT" }); }
export async function byVariable(id: string) { const url = orderUrl(id); return fetch(url); }
export async function byUrl() { return fetch(new URL("/orders", API_BASE)); }
"#,
    );
    assert_eq!(
        found,
        [
            "byName asks GET ?${ORDERS}",
            "byBase asks ?${API_BASE}/orders, else GET ${API_BASE}/orders",
            "bySum asks ?${API_BASE}/orders/${}, else DELETE ${API_BASE}/orders/${id}",
            "byMember asks GET ?${ENDPOINTS.orders.list}",
            "byKey asks GET ?${ENDPOINTS.orders}",
            "byModule asks GET ?${urls.ORDERS}",
            "byFunction asks PUT ?${orderUrl(${})}",
            "byVariable asks GET ?${orderUrl(${})}",
            "byUrl asks ?GET ${}/orders",
        ]
    );
}

/// The client can have a base in front of it, so the request says by which one it goes.
#[test]
fn a_client_is_asked_for_an_address_of_another_file() {
    let found = facts(
        r#"
import { api, send, store } from "./api";
import { ORDERS, ENDPOINTS, orders, order, id } from "./orders";
export async function byName() { return api.get(ORDERS); }
export async function byAnyName() { return api.get(orders.list); }
export async function byFunction() { return api.delete(order("7")); }
export async function byPart() { return api.get(`${ORDERS}/${id}`); }
export async function byPlace(id: string) { return api.put(ORDERS.replace(":id", id), {}); }
export async function byOptions() { return api({ url: orders.list, method: "POST" }); }
export async function ofStore() { return store.get(ORDERS); }
export async function ofStoreByMember() { return store.post(ENDPOINTS.orders, {}); }
export async function ofStoreByAnyName() { return store.get(id); }
export async function ofFunction() { return send(ORDERS, { method: "POST" }); }
export async function ofFunctionByAnyName() { return send(id); }
"#,
    );
    assert_eq!(
        found,
        [
            "byName asks GET ?api.get(${ORDERS})",
            "byAnyName asks GET ?api.get(${orders.list})",
            "byFunction asks DELETE ?api.delete(${order(7)})",
            "byPart asks ?api.get(${ORDERS}/${id}), else GET ${ORDERS}/${id}",
            "byPlace asks PUT ?api.put(${ORDERS},{})",
            "byOptions asks ?api({url:${orders.list},method:POST})",
            "ofStore asks ?store.get(${ORDERS})",
            "ofStoreByMember asks ?store.post(${ENDPOINTS.orders},{})",
            "ofFunction asks ?send(${ORDERS},{method:POST})",
        ]
    );
}

#[test]
fn what_the_file_says_of_an_address_is_put_together() {
    let found = facts(
        r#"
const API = process.env.API_URL || "http://localhost:3000/api";
const PATHS = Object.freeze({ list: "/orders", one: (id: string) => `/orders/${id}` });
enum Routes { Orders = "/enum/orders" }
export async function byTable() { return fetch(API + PATHS.list); }
export async function byTableFunction(id: string) { return fetch(PATHS.one(id)); }
export async function byEnum() { return fetch(Routes.Orders); }
export async function byQuery(page?: string) { const qs = page ? `?page=${page}` : ""; return fetch(`/orders${qs}`); }
export async function byPage() { return fetch(`${window.location.origin}/orders`); }
export async function either(open: boolean) { return fetch(open ? "/open" : "/closed"); }
export async function onlyWith(id?: string) { return fetch(id ? `/orders/${id}` : null); }
export async function longer(open: boolean) { let url = "/orders"; if (open) url += "?open=1"; return fetch(url); }
export async function other(open: boolean) { let url = "/orders"; if (open) url += "/open"; return fetch(url); }
export async function always() { let url = "/orders"; url = `${url}/open`; return fetch(url); }
"#,
    );
    assert_eq!(
        found,
        [
            "byTable asks ?GET ${process.env.API_URL}/api/orders",
            "byTableFunction asks ?GET /orders/${}",
            "byEnum asks ?GET /enum/orders",
            "byQuery asks ?GET /orders",
            "byPage asks GET /orders",
            "either asks ?GET /open",
            "either asks ?GET /closed",
            "onlyWith asks ?GET /orders/${}",
            "longer asks ?GET /orders",
            "other asks ?GET /orders/open",
            "other asks ?GET /orders",
            "always asks ?GET /orders/open",
        ]
    );
}

#[test]
fn a_function_that_is_given_the_address_has_no_request_of_its_own() {
    let found = facts(
        r#"
import { API_BASE } from "./env";
import { withBase } from "./base";
export async function send(url: string, init?: RequestInit) {
  const res = await fetch(`/api${url}`, init);
  return res.json();
}
export async function based<T>(path: string, init: RequestInit = {}): Promise<T> {
  const res = await fetch(`${API_BASE}${path}`, { ...init, headers: { a: "b" } });
  return res.json();
}
export const whole = async (path: string) => fetch(new URL(path, API_BASE));
export async function create(url: string, body: unknown) { return fetch(url, { method: "POST", body: text(body) }); }
export async function request({ url, method = "GET", data }: Options) {
  return fetch(withBase(url), { method, body: data });
}
export async function load(id: string) { return fetch(`/api/orders/${id}`); }
export async function listOrders() { return send("/orders"); }
export async function addOrder(order: Order) { return send("/orders", { method: "POST", body: order }); }
export async function closeOrder(id: string) { return request({ url: `/orders/${id}`, method: "PATCH" }); }
"#,
    );
    assert_eq!(
        found,
        [
            "send is asked: ${1.method=GET} /api${0}",
            "based is asked: ${1.method=GET} ?${API_BASE}${0}",
            "whole is asked: GET ?${}${0}",
            "create is asked: POST ${0}",
            "request is asked: ${0.method=GET} ?${withBase(${0.url})}",
            "load asks ?GET /api/orders/${id}",
            "listOrders asks send(/orders)",
            "addOrder asks send(/orders,{method:POST})",
            "closeOrder asks ?request({url:/orders/${},method:PATCH})",
        ]
    );
}

#[test]
fn a_function_that_hands_the_address_on_says_to_which_one() {
    let found = facts(
        r#"
import { api } from "./api";
async function send(url: string, init?: RequestInit) { return fetch(url, init); }
export const post = (path: string, body: unknown) => send(`/api${path}`, { method: "POST", body: text(body) });
export const http = { get: (url: string) => send(url), del(url: string) { return send(url, { method: "DELETE" }); } };
export const load = (url: string) => api.get(url).then((answer) => answer.data);
export const all = (options: Options) => api.request(options);
export async function list() { return http.get("/orders"); }
"#,
    );
    assert_eq!(
        found,
        [
            "send is asked: ${1.method=GET} ${0}",
            "post is asked: send(/api${0},{method:POST})",
            "get is asked: send(${0})",
            "del is asked: send(${0},{method:DELETE})",
            "load is asked: GET api.get(${0})",
            "all is asked: ${0.method=GET} api.request(${0})",
            "list asks http.get(/orders), else GET /orders",
        ]
    );
}

#[test]
fn a_name_that_is_taken_out_of_an_object_is_followed() {
    let found = facts(
        r#"
import { useRouter } from "next/navigation";
import { useApi, useRequest } from "./useApi";
import cache from "./cache";
import config, { ROUTES } from "./config";
const PATHS = { orders: { list: "/api/orders" }, users: "/api/users" };
export async function send(options: Options) {
  const { url, method = "GET", data } = options;
  return fetch(`/api${url}`, { method, body: data });
}
export function List() { const { get, post: add } = useApi(); get("/orders"); return () => add("/orders", {}); }
export function Open() { const { push } = useRouter(); return () => push("/orders"); }
export function Cached() { const { get } = cache; return get("/orders"); }
export function Either() { const { get = other } = useApi(); return get("/orders"); }
export function Add() { const request = useRequest(); return () => request({ url: "/orders", method: "post" }); }
export function Path() { const path = usePath(); return path("/orders"); }
export async function base() { const { API_BASE } = config; return fetch(`${API_BASE}/orders`); }
export async function deep() { const { orders: { list } } = ROUTES; return fetch(list); }
export async function here() { const { orders, users } = PATHS; await fetch(users); return fetch(orders.list); }
export async function unknown() { const { url } = await sign(); return fetch(url); }
export async function both() { let { users } = PATHS; if (more()) users = "/api/people"; return fetch(users); }
"#,
    );
    assert_eq!(
        found,
        [
            "send is asked: ${0.method=GET} /api${0.url}",
            "List asks useApi().get(/orders)",
            "List asks useApi().post(/orders,{})",
            "Cached asks cache.get(/orders)",
            "Add asks useRequest()({url:/orders,method:post})",
            "base asks ?${config.API_BASE}/orders, else GET ${API_BASE}/orders",
            "deep asks GET ?${ROUTES.orders.list}",
            "here asks ?GET /api/users",
            "here asks ?GET /api/orders",
            "both asks ?GET /api/users",
            "both asks ?GET /api/people",
        ]
    );
}

#[test]
fn a_request_whose_answer_is_asked_for_is_one_too() {
    let found = facts(
        r#"
import { api } from "./api";
import { send } from "./send";
import { orderUrl } from "./urls";
export async function follow() { const { data } = await api.get("/orders"); return api.get(data.next); }
export async function first() { const { data } = await send("/orders"); return send(`/orders/${data.id}`); }
export async function upload() { const url = await api.get("/uploads"); return api.put(url); }
export async function start() { const url = await send<string>("/uploads"); return api.put(url); }
export async function given() { const { url } = await send("/uploads"); return fetch(url); }
function load() { return send("/orders"); }
export async function again() { const next = await load(); return api.get(next); }
export async function one(id: string) { const url = orderUrl(id); return api.get(url); }
"#,
    );
    assert_eq!(
        found,
        [
            "follow asks api.get(/orders), else GET /orders",
            "first asks send(/orders)",
            "first asks ?send(/orders/${})",
            "upload asks api.get(/uploads), else GET /uploads",
            "upload asks PUT ?api.put(${api.get(/uploads)})",
            "start asks send(/uploads)",
            "start asks PUT ?api.put(${send(/uploads)})",
            "given asks send(/uploads)",
            "load asks send(/orders)",
            "one asks GET ?api.get(${orderUrl(${})})",
        ]
    );
}

/// Its options are often taken apart: what is left has the method, if that has no name of
/// its own.
#[test]
fn what_is_left_of_the_options_has_the_method() {
    let of = |parameters: &str, options: &str| {
        let function = format!("export const send = (path, {parameters}) => fetch(`/api${{path}}`, {options});");
        facts(&function).join("; ")
    };
    for (parameters, options, method) in [
        (
            "{ body, ...init } = {}",
            "{ ...init, body: JSON.stringify(body) }",
            "${1.method=GET}",
        ),
        ("{ token, ...init }", "init", "${1.method=GET}"),
        (
            "{ method = \"POST\", ...rest }",
            "{ method, ...rest }",
            "${1.method=POST}",
        ),
        (
            "{ method = \"POST\", ...rest }",
            "{ ...rest, method }",
            "${1.method=POST}",
        ),
        ("{ method, ...rest }", "rest", "GET"),
        ("{ token, ...init }", "{ ...init, method: \"PUT\" }", "PUT"),
        ("...init", "init", "ANY"),
    ] {
        let expected = format!("send is asked: {method} /api${{0}}");
        assert_eq!(of(parameters, options), expected, "{parameters}, {options}");
    }
    let taken =
        "export async function send(options) { const { url, params, ...rest } = options; return fetch(url, rest); }";
    assert_eq!(facts(taken), ["send is asked: ${0.method=GET} ${0.url}"]);
}

/// As a generator writes it from a description of the API. The options could have another
/// address, so what is written there is not certain.
#[test]
fn a_function_with_an_address_of_its_own_only_hands_the_rest_on() {
    let found = facts(
        r#"
import type { Client, Options } from "./client";
import { client } from "./client.gen";
export const listItems = <T extends boolean = false>(options: Options<ListItemsData, T>) =>
  (options.client ?? client).get<ListItems, unknown, T>({ url: "/orders/{order_id}/items", ...options });
export const addItem = (options: Options<AddItemData>) =>
  (options.client ?? client).post({ url: "/orders/{order_id}/items", ...options, headers: { a: "b" } });
"#,
    );
    assert_eq!(
        found,
        [
            "listItems asks GET ?client.get({url:/orders/${}/items,...${}})",
            "addItem asks POST ?client.post({url:/orders/${}/items,...${}})",
        ]
    );
}

#[test]
fn the_functions_of_a_class_send_too() {
    let found = facts(
        r#"
export class Client {
  constructor(private baseUrl: string) {}
  private async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    return fetch(`${this.baseUrl}${path}`, { method, body: JSON.stringify(body) });
  }
  orders() { return this.request("GET", "/v1/orders"); }
  add(order: Order) { return this.request("POST", "/v1/orders", order); }
  other() { return this.missing("/v1/orders"); }
}
export class Users extends Base {
  list() { return this.fetchApi("/v1/users"); }
  async get<T>(path: string) { return super.get<T>(`/v1${path}`); }
}
"#,
    );
    assert_eq!(
        found,
        [
            "request is asked: ${0=GET} ?${this.baseUrl}${1}",
            "orders asks this.request(GET,/v1/orders)",
            "add asks this.request(POST,/v1/orders,${})",
            "list asks this.fetchApi(/v1/users)",
            "get is asked: super.get(/v1${0})",
        ]
    );
}

/// Nothing else in the file has to do with requests.
#[test]
fn a_file_that_only_hands_an_address_on_is_read() {
    for (code, asked) in [
        ("get(path) { return send(path); }", "send(${0})"),
        ("get(URL) { return send(URL); }", "send(${0})"),
        ("get(orderHref) { return send(orderHref); }", "send(${0})"),
    ] {
        let source = format!("const send = require(\"./send\");\nclass Shop {{ {code} }}\n");
        assert_eq!(
            facts_in("src/shop.js", &source),
            [format!("get is asked: {asked}")],
            "{code}"
        );
    }
}

/// After a refresh the same is asked again, and the refresh is a request of the function.
#[test]
fn a_function_can_also_have_a_request_of_its_own() {
    let found = facts(
        r#"
export async function send(path: string) {
  const run = () => fetch("/api" + path, { method: "POST" });
  const first = await run();
  if (first.status === 401) { await fetch("/api/refresh", { method: "POST" }); return run(); }
  return first;
}
"#,
    );
    assert_eq!(found, ["send is asked: POST /api${0}", "send asks POST /api/refresh"]);
}

/// Generators of clients write one function that sends the requests of all the others.
#[test]
fn a_generated_client_hands_its_options_on() {
    let found = facts(
        r#"
import Axios from "axios";
const shared = Axios.create({ baseURL: "/api" });
const urlOf = (config: Config, options: Options): string => {
  const path = options.url.replace(/{(.*?)}/g, (part, name) => encodeURI(options.path[name]) ?? part);
  const url = `${config.BASE}${path}`;
  if (options.query) return `${url}${queryString(options.query)}`;
  return url;
};
export const sendRequest = async (config: Config, options: Options, url: string) => {
  const request: RequestInit = { method: options.method, signal: signalOf(options) };
  return await fetch(url, request);
};
export const request = <T>(config: Config, options: Options): Cancelable<T> => {
  return new Cancelable(async (resolve) => { resolve(await sendRequest(config, options, urlOf(config, options))); });
};
export const send = <T>(config: Options, options?: Options): Promise<T> => shared({ ...config, ...options, signal });
"#,
    );
    assert_eq!(
        found,
        [
            "sendRequest is asked: ${1.method=GET} ${2}",
            "request is asked: sendRequest(${0},${1},${0.BASE}${1.url})",
            "send is asked: ${1.method=${0.method=GET}} /api/${1.url=${0.url}}",
            "urlOf gives ${0.BASE}${1.url}",
        ]
    );
}

/// By what it is given, or by its type.
#[test]
fn what_stands_for_fetch_sends_too() {
    let found = facts(
        r#"
import fetch from "node-fetch";
import { fetch as other } from "./other";
type Fetch = typeof fetch;
export async function byDefault(ask = fetch) { return ask("/orders"); }
export async function byOption(options: Options) {
  const ask = options.ask ?? globalThis.fetch;
  return ask("/orders", { method: "POST" });
}
export async function byPiece({ ask = fetch.bind(window) }) { return ask("/orders/open"); }
export async function byCopy(options: Options) {
  const ask: typeof fetch = options.ask ?? ((input, init) => globalThis.fetch(input, init));
  return ask("/orders/copy");
}
export async function byType(ask: typeof fetch) { return ask("/orders"); }
export async function byAlias(ask: Fetch, path: string) { return ask("/orders" + path); }
export class Shop {
  constructor(options: Options) { this.ask = options.ask || fetch; }
  load() { return this.ask("/orders"); }
}
export async function byNothing(ask: Ask) { return ask("/orders"); }
export async function byOther(ask = other) { return ask("/orders"); }
const own: typeof fetch = (path, init) => fetch("/api" + path, init);
export async function byOwn() { return own("/orders"); }
"#,
    );
    assert_eq!(
        found,
        [
            "byDefault asks GET /orders",
            "byOption asks POST /orders",
            "byPiece asks GET /orders/open",
            "byCopy asks GET /orders/copy",
            "byType asks GET /orders",
            "byAlias is asked: GET /orders${1}",
            "load asks GET /orders",
            "own is asked: ${1.method=GET} /api${0}",
            "byOwn asks own(/orders)",
        ]
    );
}

#[test]
fn functions_of_packages_send_like_fetch() {
    let found = facts(
        r#"
import { fetchEventSource } from "@microsoft/fetch-event-source";
import useSWR from "swr";
export const useOrders = () => useFetch("/api/orders");
export const useOrder = (id: string) => useLazyFetch(() => `/api/orders/${id}`, { method: "PUT" });
export const useUsers = () => useFetch("/users", { baseURL: "/api" });
export const useChat = () => fetchEventSource("/api/chat", { method: "POST", onmessage });
export const useList = (id: string) => useSWR(["/api/list", id], ([path, id]) => load(`${path}/${id}`));
export const useOne = (id?: string) => useSWR(() => (id ? `/api/list/${id}` : null), load);
export const useLast = (id?: string) => useSWR(() => { if (!id) return null; return "/api/last"; }, load);
export const useSome = (id?: string) => useSWR(() => { if (!id) return "/api/some"; return "/api/other"; }, load);
"#,
    );
    assert_eq!(
        found,
        [
            "useOrders asks GET /api/orders",
            "useOrder asks ?PUT /api/orders/${}",
            "useUsers asks GET /api/users",
            "useChat asks POST /api/chat",
            "useOne asks ?GET /api/list/${id}",
            "useLast asks ?GET /api/last",
        ]
    );
    // One of the project can do anything.
    let own = r#"
import { useFetch } from "./hooks";
export const useOrders = () => useFetch("/api/orders");
"#;
    let found = facts(own);
    assert_eq!(found[0], "useOrders asks useFetch(/api/orders)");
}

/// What a browser sends without `fetch`.
#[test]
fn a_stream_of_events_and_a_beacon_are_requests() {
    let found = facts(
        r#"
import { API } from "./env";
export const watch = () => new EventSource("/api/events");
export const again = () => new EventSource(`${API}/events?last=1`, { withCredentials: true });
export const leave = (visit: Visit) => navigator.sendBeacon("/api/visits", JSON.stringify(visit));
export const other = () => new EventLog("/api/events");
"#,
    );
    assert_eq!(
        found,
        [
            "watch asks GET /api/events",
            "again asks ?${API}/events, else GET ${API}/events?last=1",
            "leave asks POST /api/visits",
        ]
    );
}

#[test]
fn a_request_can_be_made_before_it_is_sent() {
    let found = facts(
        r#"
export async function list() { const request = new Request("/api/orders"); return fetch(request); }
export async function add(order: Order) {
  return fetch(new Request("/api/orders", { method: "POST", body: JSON.stringify(order) }));
}
export async function send(path: string, init?: RequestInit) { return fetch(new Request("/api" + path, init)); }
export async function handle(request: Request) { return fetch(new Request(request, { headers })); }
"#,
    );
    assert_eq!(
        found,
        [
            "list asks ?GET /api/orders",
            "add asks POST /api/orders",
            "send is asked: ${1.method=GET} /api${0}",
            "handle is asked: ${0.method=GET} ${0}",
        ]
    );
}

/// The body of a request can have such a name as well.
#[test]
fn a_base_can_stand_in_the_call() {
    let found = facts(
        r#"
import axios from "axios";
export const list = () => axios.get("/orders", { baseURL: "/api" });
export const add = (order: Order) => axios.post("/orders", order, { baseURL: "/api" });
export const login = () => axios({ baseURL: "/api", url: "/login", method: "post" });
export const save = () => axios.post("/settings", { baseURL: "http://localhost:11434" });
export const away = () => axios.get("/orders", { baseURL: read() });
"#,
    );
    assert_eq!(
        found,
        [
            "list asks GET /api/orders",
            "add asks POST /api/orders",
            "login asks POST /api/login",
            "save asks POST /settings",
            "away asks ?${}/orders, else GET /orders",
        ]
    );
}

/// `createClient("/api")` in the file says what `base` is for the functions in it. A function
/// that is called with different things has none.
#[test]
fn a_function_that_makes_others_has_what_the_file_gives_it() {
    let found = facts(
        r#"
export function createClient(base: string) {
  const request = async (path: string, init?: RequestInit) => fetch(`${base}${path}`, init);
  return {
    get: (path: string) => request(path),
    orders: () => request("/orders"),
    open: () => fetch(`${base}/orders/open`),
  };
}
export const api = createClient("/api");
const makeLoader = (base: string) => { const load = (path: string) => fetch(base + path); return load; };
export const loadOrders = makeLoader("/orders");
export const loadUsers = makeLoader("/users");
export async function loadAll(base: string, ids: string[]) { return ids.map((id) => fetch(`${base}/list/${id}`)); }
loadAll("/lists", []);
"#,
    );
    assert_eq!(
        found,
        [
            "request is asked: ${1.method=GET} ?/api${0}",
            "createClient asks request(/orders)",
            "createClient asks ?GET /api/orders/open",
            "load is asked: GET ?${base}${0}",
            "loadAll asks ?GET ${base}/list/${id}",
            "api is a client at ?/api",
            "createClient() is a client at ?/api",
        ]
    );
}

/// Its functions are no symbols, and so it is told as a client.
#[test]
fn an_object_that_a_function_makes_is_a_client() {
    let found = facts(
        r#"
import axios from "axios";
const BASE = "/api";
export const useHttp = () => {
  const send = (path: string, init?: RequestInit) => fetch(`${BASE}${path}`, init);
  const post = (path: string, body: unknown) => send(`/v1${path}`, { method: "POST", body });
  return { get(path: string) { return send(`/v1${path}`); }, post, base: BASE };
};
export const makeStore = () => ({ get: (key: string) => values[key], set: (key: string) => send(key) });
export const makeTwo = () => ({ get: (path: string) => axios.get("/a" + path), put: (path: string) => axios.put("/b" + path) });
export const makePart = () => ({ get: (id: string) => axios.get(`/orders/${id}/items`) });
"#,
    );
    let clients: Vec<_> = found.iter().filter(|fact| fact.contains(" is a client")).collect();
    assert_eq!(clients, ["useHttp() is a client at ?/api/v1"]);
}

/// One function makes the clients of several services.
#[test]
fn a_client_can_be_made_of_what_a_function_is_given() {
    let found = facts(
        r#"
import axios from "axios";
import { createHttp } from "./http";
export const createApi = (baseURL: string) => axios.create({ baseURL, timeout: 100 });
export function createOther({ base = "/other" }: Options = {}) { const api = axios.create({ baseURL: base }); return api; }
const makeV2 = (service: string) => createApi(`/v2${service}`);
export const orders = createApi("/orders");
export const users = makeV2("/users");
export const other = createOther();
export const http = createHttp("/http", { timeout: 100 });
export const plain = createHttp({ timeout: 100 });
export const list = () => orders.get("/list");
"#,
    );
    assert_eq!(
        found,
        [
            "http asks createHttp(/http,{})",
            "list asks ?GET /orders/list",
            "createApi() is a client at ?${0}",
            "createOther() is a client at ?${0.base=/other}",
            "http is a client of createHttp(/http,{})",
            "makeV2() is a client at ?/v2${0}",
            "orders is a client at ?/orders",
            "other is a client at ?/other",
            "plain is a client of createHttp()",
            "users is a client at ?/v2/users",
        ]
    );
}

#[test]
fn the_verbs_of_a_client_can_be_capitals() {
    let found = facts(
        r#"
import createClient from "openapi-fetch";
import { client, store } from "./client";
const api = createClient<paths>({ baseUrl: "/api" });
export const own = (id: string) => api.GET("/orders/{id}", { params: { path: { id } } });
export const other = (body: Order) => client.POST("/orders", { body });
export const none = () => store.GET("/orders");
export { api };
"#,
    );
    assert_eq!(
        found,
        [
            "own asks GET /api/orders/${}",
            "other asks client.POST(/orders,{})",
            "none asks store.GET(/orders)",
            "api is a client at /api",
        ]
    );
}

/// `urlOf(path, params)`: what stands behind the path is no address. Alone it is one, whatever
/// it is called.
#[test]
fn a_query_can_be_handed_on_beside_the_address() {
    let found = facts(
        r#"
import { urlOf } from "./urls";
export const send = (method: string, path: string, options: Options = {}) =>
  fetch(urlOf(path, options.params), { method, body: options.body });
export const two = (service: string, path: string) => fetch(urlOf(service, path));
export const search = (query: string) => fetch(query);
"#,
    );
    assert_eq!(
        found,
        [
            "send is asked: ${0=GET} ?${urlOf(${1},${2.params})}",
            "two asks GET ?${urlOf(${},${})}",
            "search is asked: ${0.method=GET} ${0}",
        ]
    );
}

#[test]
fn a_client_can_stand_for_an_argument_that_is_not_given() {
    let found = facts(
        r#"
import axios from "axios";
import { shared } from "./http";
export async function list(api: AxiosInstance = shared) { return api.get("/orders"); }
export class Shop {
  constructor(private client = axios.create({ baseURL: "/api" }), private http = shared) {}
  load() { return this.client.get("/orders"); }
  open() { return this.http.get("/orders/open"); }
}
"#,
    );
    assert_eq!(
        found,
        [
            "list asks shared.get(/orders), else GET /orders",
            "load asks GET /api/orders",
            "open asks shared.get(/orders/open), else GET /orders/open",
        ]
    );
}

#[test]
fn a_function_whose_address_is_not_one_argument_says_nothing() {
    let found = facts(
        r#"
export async function two(base: string, path: string) { return fetch(`${base}${path}`); }
export async function changed(path: string) { return fetch(sign(path)); }
export async function none(path: string) { return other(path); }
export async function calls() { return none("/orders"); }
"#,
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_function_that_looks_something_up_sends_nothing() {
    let found = facts(
        r#"
import { localizeApiError } from "./errors";
const pending = new Set<string>();
const byPath = new Map<string, Order>();
export function close(id: string) { return pending.delete(id); }
export function find(path: string) { return byPath.get(path); }
export async function answer(request: NextRequest) { return localizeApiError(request, { error: "none" }); }
"#,
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn a_method_that_is_given_only_in_some_cases_is_not_known() {
    let found = facts(
        r#"
export async function signed(url: string, init?: RequestInit) {
  return fetch(url, { ...init, headers: headers(), ...(agent ? { agent } : {}) });
}
export async function filled(url: string, init?: RequestInit) { return fetch(url, { ...(init ?? {}) }); }
export async function sometimes(url: string, body?: string) {
  return fetch(url, { ...(body && { method: "POST", body }) });
}
export async function either(url: string, body?: string) { return fetch(url, body ? { method: "POST", body } : {}); }
"#,
    );
    assert_eq!(
        found,
        [
            "signed is asked: ${1.method=GET} ${0}",
            "filled is asked: ${1.method=GET} ${0}",
            "sometimes is asked: ANY ${0}",
            "either is asked: ANY ${0}",
        ]
    );
}

#[test]
fn what_a_fetcher_is_given_is_what_it_sends() {
    let found = facts(
        r#"
import useSWR from "swr";
import { api, fetcher, load } from "./api";
export function useOrders() { return useSWR("/orders", fetcher); }
export function useOrder(id?: string) { return useSWR(id ? `/orders/${id}` : null, (url) => load(url)); }
export function useUsers() { return useSWR("/users"); }
export function useItems() { return useSWR("/items", (path) => fetch("/api" + path).then((r) => r.json())); }
export function useRows() { return useSWR("/rows", (path) => api.get(path)); }
export function useData(path: string) { return useSWR(path, fetcher); }
export function useMore(path: string) { return useSWR(path, (url: string) => fetch(`/more${url}`)); }
export function useTitle() { return useSWR("/title", () => "Orders"); }
export function useStats() { return useSWR("/stats", (url) => fetch(url).then((r) => r.json())); }
export function useSaved() { return useSWR("/saved", (url) => fetch(url, { method: "post" })); }
"#,
    );
    assert_eq!(
        found,
        [
            "useOrders asks ?fetcher(/orders), else GET /orders",
            "useOrder asks ?load(/orders/${}), else GET /orders/${id}",
            "useUsers asks ?GET /users",
            "useItems asks ?GET /api/items",
            "useRows asks ?api.get(/rows), else GET /rows",
            "useData is asked: GET ?fetcher(${0})",
            "useMore is asked: GET ?/more${0}",
            "useTitle asks ?GET /title",
            "useStats asks ?GET /stats",
            "useSaved asks ?POST /saved",
        ]
    );
}

/// `new Client("/api")` stands in the file of the class, or it says what counts when
/// nothing is given.
#[test]
fn a_class_asks_behind_what_it_is_made_with() {
    let of = |constructor: &str, made: &str| {
        let class = format!(
            "class Client {{\n  private url: string;\n  {constructor}\n  \
             get(path: string) {{ return fetch(`${{this.url}}${{path}}`); }}\n}}\n{made}\n"
        );
        facts(&class).join("; ")
    };
    let kept = "constructor(url: string) { this.url = url; }";
    let field = "constructor(private readonly url = \"/api\") {}";
    let options = "constructor(options: Options = {}) { this.url = options.url ?? \"/api\"; }";
    let env = "new Client(process.env.API_URL || \"http://localhost:3000/api\")";
    for (constructor, made, asked) in [
        (kept, "export const api = new Client(\"/api\");", "GET ?/api${0}"),
        (kept, env, "GET ?${process.env.API_URL}/api${0}"),
        (kept, "", "GET ?${url}${0}"),
        (field, "", "GET ?${this.url}/api${0}"),
        (field, "export const api = new Client();", "GET ?/api${0}"),
        (field, "export const api = new Client(\"/v2\");", "GET ?/v2${0}"),
        (options, "", "GET ?${options.url}/api${0}"),
        (options, "new Client({ token: \"a\" });", "GET ?/api${0}"),
        (options, "new Client({ url: \"/v2\" });", "GET ?/v2${0}"),
        // It is one of two, and nobody says which.
        (
            kept,
            "new Client(\"/a\"); new Client(\"/b\");",
            "GET ?/a${0}; get is asked: GET ?/b${0}",
        ),
    ] {
        assert_eq!(
            of(constructor, made),
            format!("get is asked: {asked}"),
            "{constructor} {made}"
        );
    }
}

/// The methods of the class that it extends put it in front, whatever they are.
#[test]
fn what_a_class_hands_to_the_one_that_it_extends_is_in_front() {
    let of = |constructor: &str| {
        let class = format!(
            "import {{ Base }} from \"./base\";\nexport class Orders extends Base {{\n  {constructor}\n  \
             list() {{ return this.get(\"/orders\"); }}\n  one(path: string) {{ return this.get(path); }}\n}}\n"
        );
        facts(&class).join("; ")
    };
    for (constructor, list, one) in [
        ("constructor() { super(\"/api\"); }", "/api/orders", "/api/${0}"),
        (
            "constructor() { super({ baseURL: \"/api\" }); }",
            "/api/orders",
            "/api/${0}",
        ),
        (
            "constructor(options: Options) { log(); super(options); }",
            "/orders",
            "${0}",
        ),
        ("constructor() { super(\"orders\"); }", "/orders", "${0}"),
        ("", "/orders", "${0}"),
    ] {
        let expected = format!("list asks this.get({list}); one is asked: this.get({one})");
        assert_eq!(of(constructor), expected, "{constructor}");
    }
}

/// `http.get` of msw says what is given back in place of the server.
#[test]
fn a_mock_sends_no_request() {
    let found = facts(
        r#"
import { http } from "msw";
import * as msw from "msw";
import { http as client } from "./http";
export const handlers = [
  http.get("/api/orders", () => HttpResponse.json([])),
  msw.http.get("/api/orders/:id", () => HttpResponse.json({})),
  http.post("https://api.example.com/orders", () => HttpResponse.json({})),
];
export const load = () => client.get("/api/orders");
"#,
    );
    assert_eq!(found, ["load asks client.get(/api/orders), else GET /api/orders"]);
}

#[test]
fn a_method_of_a_class_itself_sends_too() {
    let found = facts(
        r#"
export class Api {
  static get(path: string) { return fetch("/api" + path); }
  static orders() { return Api.get("/orders"); }
}
export async function load() { return Api.get("/orders/open"); }
export async function none() { return Api.missing("/orders"); }
"#,
    );
    assert_eq!(
        found,
        [
            "get is asked: GET /api${0}",
            "orders asks Api.get(/orders), else GET /orders",
            "load asks Api.get(/orders/open), else GET /orders/open",
        ]
    );
}

/// The default speaks for the path of the address that is set, and it can be another one.
#[test]
fn a_guess_at_the_front_leaves_what_the_call_alone_says() {
    let found = facts(
        r#"
const API = process.env.API_URL || "http://localhost:3000/api";
const HOST = "http://localhost:3000/api";
const post = { method: "POST" };
export async function guessed() { return fetch(`${API}/orders`); }
export async function known() { return fetch(`${HOST}/orders`); }
export async function added() { return fetch(`${API}/orders`, post); }
"#,
    );
    assert_eq!(
        found,
        [
            "guessed asks ?${process.env.API_URL}/api/orders, else GET ${API}/orders",
            "known asks ?GET http://localhost:3000/api/orders",
            "added asks ?${process.env.API_URL}/api/orders, else POST ${API}/orders",
        ]
    );
}

/// A test asks the program that it has, which is not to be started for that.
#[test]
fn a_test_sends_requests_to_its_program() {
    let found = facts(
        r#"
import request from "supertest";
import { other } from "other";
import { app } from "./app";
export const agent = request.agent(app);
const server = request("http://localhost:3000/api");
export const http = () => request(app.getHttpServer());
export async function lists() { await request(app).get("/orders").expect(200); }
export async function adds() { await request(app).post("/orders").send({ url: "/x" }).expect(201); }
export async function shows(id: string) { await agent.get(`/orders/${id}`).expect("Content-Type", "/json/"); }
export async function whole() { await server.delete("/orders/1"); }
export async function nest() { await http().get("/orders"); }
export async function helper(path: string) { return request(app).get(path); }
export async function none() { return other(app).get("/orders"); }
"#,
    );
    assert_eq!(
        found,
        [
            "lists asks GET /orders",
            "adds asks POST /orders",
            "shows asks ?GET /orders/${}",
            "whole asks ?DELETE http://localhost:3000/api/orders/1",
            "nest asks GET /orders",
            "helper is asked: GET ${0}",
            "agent is a client",
            "http() is a client",
        ]
    );
}

/// Hono and Fastify have a function of their own for that.
#[test]
fn a_program_is_asked_by_its_own_name_too() {
    let found = facts(
        r#"
import { Hono } from "hono";
import { server } from "./server";
const app = new Hono();
export async function lists() { return app.request("/orders"); }
export async function adds() { return app.request("/orders", { method: "POST", body: "{}" }); }
export async function shows(id: string) { return server.inject({ method: "GET", url: `/orders/${id}` }); }
export async function whole() { return server.inject("/orders"); }
const bus = new EventEmitter();
export async function none() { bus.request("/orders"); bus.inject("/orders"); }
export async function called() { return server.request({ method: "tools/list" }); }
"#,
    );
    assert_eq!(
        found,
        [
            "lists asks GET /orders",
            "adds asks POST /orders",
            "shows asks ?server.inject({method:GET,url:/orders/${}}), else GET /orders/${id}",
            "whole asks server.inject(/orders), else GET /orders",
        ]
    );
}

/// `@acme/client` can be a package of the same repository.
#[test]
fn a_package_with_an_owner_can_be_one_of_the_project() {
    let found = facts(
        r#"
import { backend, send } from "@acme/shared";
import { redirect } from "next/navigation";
export async function byClient() { return backend.get("/orders"); }
export async function byFunction() { return send("/orders", { method: "POST" }); }
export async function away() { redirect("/orders"); }
"#,
    );
    assert_eq!(
        found,
        [
            "byClient asks backend.get(/orders)",
            "byFunction asks send(/orders,{method:POST})",
        ]
    );
}

/// `api.defaults.baseURL = "/api"`: the base is set after the client is made.
#[test]
fn a_base_can_be_set_later() {
    let found = facts(
        r#"
import axios from "axios";
export const api = axios.create({ timeout: 1000 });
api.defaults.baseURL = "/api";
axios.defaults.baseURL = process.env.API_URL;
export async function first() { return api.get("/orders"); }
export async function second() { return axios.get("/orders"); }
"#,
    );
    assert_eq!(
        found,
        [
            "first asks ?GET /api/orders",
            "second asks ?${process.env.API_URL}/orders, else GET /orders",
            "api is a client at ?/api",
        ]
    );
}

#[test]
fn a_client_that_is_made_in_the_file_has_its_base_in_front() {
    let found = facts(
        r#"
import axios from "axios";
import ky from "ky";
import { API_BASE } from "./env";
import { http } from "./http";
const api = axios.create({ baseURL: "/api" });
const quick = ky.create({ prefixUrl: "/api/" });
const orders = quick.extend({ prefixUrl: "/api/orders" });
const based = axios.create({ baseURL: `${API_BASE}/v1` });
const plain = axios.create({ timeout: 1000 });
const more = http.extend({ prefixUrl: "/api/more" });
export async function byAxios() { return api.get("/orders"); }
export async function byCall() { return api({ url: "/orders", method: "DELETE" }); }
export async function byKy() { return quick.get("orders").json(); }
export async function byOther(id: string) { return orders.post(`${id}/close`); }
export async function byBase() { return based.get("/orders"); }
export async function without() { return plain.get("/orders"); }
export async function whole() { return api.get("https://shop.example/orders"); }
export async function byMore() { return more.get("open"); }
export async function unknown(url: string) { return api.get(url.trim()); }
"#,
    );
    let asked: Vec<&String> = found.iter().filter(|found| found.contains(" asks ")).collect();
    assert_eq!(
        asked,
        [
            "byAxios asks GET /api/orders",
            "byCall asks DELETE /api/orders",
            "byKy asks GET /api/orders",
            "byOther asks ?POST /api/orders/${}/close",
            "byBase asks ?${API_BASE}/v1/orders, else GET ${API_BASE}/v1/orders",
            "without asks GET /orders",
            "whole asks GET https://shop.example/orders",
            "byMore asks GET /api/more/open",
        ]
    );
}

#[test]
fn a_client_in_a_field_has_its_base_in_front_too() {
    let found = facts(
        r#"
import axios, { AxiosInstance } from "axios";
import { API_BASE, ORDERS } from "./env";
export class Orders {
  private client: AxiosInstance;
  constructor() { this.client = axios.create({ baseURL: "/api" }); }
  list() { return this.client.get("/orders"); }
  one(id: string) { return this.client.get(`/orders/${id}`); }
  named() { return this.client.get(ORDERS); }
}
export class Users {
  private readonly http = axios.create({ baseURL: `${API_BASE}/v2` });
  private plain = axios.create();
  list() { return this.http.get("/users"); }
  other() { return this.plain.get("/users"); }
}
"#,
    );
    assert_eq!(
        found,
        [
            "list asks GET /api/orders",
            "one asks ?GET /api/orders/${id}",
            "named asks GET ?/api/${ORDERS}",
            "list asks ?GET ${API_BASE}/v2/users",
            "other asks GET /users",
        ]
    );
}

#[test]
fn a_file_says_which_clients_it_has_for_others() {
    let found = facts(
        r#"
import axios from "axios";
import ky from "ky";
import { env } from "./env";
import { shared, http } from "./shared";
import { baseSchema } from "./schemas";
export const api = axios.create({ baseURL: "/api" });
const inner = axios.create({ baseURL: `${env.API_URL}/v1` });
const hidden = axios.create({ baseURL: "/hidden" });
export { inner as backend };
export const plain = ky.create({ timeout: 100 });
export const orders = plain.extend({ prefixUrl: "/api/orders" });
export const quick = http.extend({ hooks: {} });
export const more = shared.extend({ prefixUrl: "/api/more" });
export const orderSchema = baseSchema.extend({ id: string(), prefix: string() });
export function useApi() { return api; }
export const createClient = () => { const client = axios.create({ baseURL: "/v2" }); return client; };
export default api;
"#,
    );
    assert_eq!(
        found,
        [
            "api,default is a client at /api",
            "createClient() is a client at /v2",
            "inner,backend is a client at ?${env.API_URL}/v1",
            "more is a client at /api/more of shared",
            "orders is a client at /api/orders",
            "plain is a client",
            "quick is a client of http",
            "useApi() is a client at /api",
        ]
    );
    let common = "const axios = require('axios');\nmodule.exports = axios.create({ baseURL: '/api' });\n";
    assert_eq!(facts_in("src/api.js", common), ["default is a client at /api"]);
    let nameless = "import ky from 'ky';\nexport default ky.create({ prefixUrl: '/api' });\n";
    assert_eq!(facts_in("src/api.js", nameless), ["default is a client at /api"]);
}

#[test]
fn a_file_says_which_addresses_it_has_for_others() {
    let found = facts(
        r#"
import { API_BASE } from "./env";
export const ORDERS = "/api/orders";
export const API_URL = process.env.API_URL || "http://localhost:3000/api";
export const USERS = `${API_BASE}/users`;
export const NAME = "shop";
export const ROUTES = { orders: { list: "/orders", one: (id: string) => `/orders/${id}` }, title: "Orders" } as const;
export enum Api { Orders = "/api/orders", Users = "/api/users" }
export let changing = "/api/first";
changing = "/api/second";
const hidden = "/api/hidden";
export function orderUrl(id: string) { return `/api/orders/${id}`; }
export const bankApi = (id: string, suffix = "") => `/api/banks/${encodeURIComponent(id)}${suffix}`;
export function title(order: Order) { return order.title; }
export function withBase(path: string) { if (/^http/.test(path)) return path; return `${base()}${path}`; }
"#,
    );
    assert_eq!(
        found,
        [
            "API_URL is ${process.env.API_URL}/api",
            "Api is {Orders:/api/orders,Users:/api/users}",
            "ORDERS is /api/orders",
            "ROUTES is {orders:{list:/orders}}",
            "USERS is ${API_BASE}/users",
            "one gives /orders/${0}",
            "orderUrl gives /api/orders/${0}",
            "bankApi gives /api/banks/${}${1=}",
            "withBase gives ${}${0}",
        ]
    );
}

/// `const { client, ORDERS } = require("./api")`
#[test]
fn what_common_js_exports_is_told_by_each_name() {
    let source = r#"
const axios = require("axios");
const client = axios.create({ baseURL: "/api" });
const USERS = "/api/users";
const BASE = "/api";
const hidden = "/api/hidden";
module.exports = {
  client,
  USERS,
  people: USERS,
  ORDERS: "/api/orders",
  PATHS: { items: "/api/items" },
  BASE: read() || BASE,
  title: "Orders",
};
"#;
    let of_all = "{USERS:/api/users,people:/api/users,ORDERS:/api/orders,PATHS:{items:/api/items},BASE:${}/api}";
    assert_eq!(
        facts_in("src/api.js", source),
        [
            "ORDERS is /api/orders",
            "PATHS is {items:/api/items}",
            "USERS,people is /api/users",
            "client is a client at /api",
            &format!("default is {of_all}"),
        ]
    );
}

#[test]
fn what_gives_a_client_is_told_however_it_is_exported() {
    for (code, name) in [
        ("export function createClient() { return MADE; }", "createClient()"),
        ("export const createClient = () => MADE;", "createClient()"),
        ("export default () => MADE;", "default()"),
        ("exports.createClient = () => MADE;", "createClient()"),
        ("module.exports = { createClient: () => MADE };", "createClient()"),
        (
            "module.exports = { createClient() { return MADE; } };",
            "createClient()",
        ),
        ("module.exports = function () { return MADE; };", "default()"),
        (
            "module.exports = function createClient() { return MADE; };",
            "default()",
        ),
    ] {
        let made = code.replace("MADE", r#"axios.create({ baseURL: "/api" })"#);
        let source = format!("const axios = require(\"axios\");\n{made}\n");
        assert_eq!(
            facts_in("src/clients.js", &source),
            [format!("{name} is a client at /api")],
            "{code}"
        );
    }
}

/// A slash is put in front when there is none, and the base can be empty.
#[test]
fn a_function_that_puts_a_base_in_front_gives_the_path_behind_something() {
    let found = facts(
        r#"
function withSlash(path: string): string { if (!path) return "/"; return path.startsWith("/") ? path : `/${path}`; }
function base(value = process.env.BASE_PATH): string {
  if (!value) return "";
  return withSlash(value).replace(/\/$/, "");
}
export function withBase(path: string): string {
  if (/^[a-z]+:/.test(path) || path.startsWith("//")) return path;
  const front = base();
  const whole = withSlash(path);
  if (!front) return whole;
  return whole.startsWith(`${front}/`) ? whole : `${front}${whole}`;
}
"#,
    );
    assert_eq!(
        found,
        [
            "withSlash gives /${0}",
            "base gives ",
            "base gives /${0}",
            "withBase gives ${}/${0}",
        ]
    );
}

#[test]
fn a_text_that_needs_itself_comes_to_an_end() {
    let found = facts(
        r#"
export async function empty() { return fetch(`${null}/orders${undefined}`); }
export async function itself() { let url = url + "/orders"; return fetch(url); }
export function first(path: string) { return second(path); }
export function second(path: string) { return first(path); }
export const api = createApi();
function createApi() { return other(); }
function other() { return createApi(); }
export async function circle() { return fetch(first("/orders")); }
export async function nothing() { return fetch(); }
"#,
    );
    assert_eq!(found, ["empty asks ?GET ${null}/orders${undefined}"]);
}

/// The body of a request can have thirty members, and nobody needs them.
#[test]
fn a_request_with_a_long_body_is_told_too() {
    let members = |count: usize| {
        let all = (0..count).map(|n| format!("someFieldOfIt{n}: value{n}"));
        all.collect::<Vec<_>>().join(", ")
    };
    let source = format!(
        "import {{ api }} from \"./api\";\nimport {{ send }} from \"./send\";\n\
         export async function add() {{ return api.post(\"/orders\", {{ {0} }}); }}\n\
         export async function put() {{ return send(\"/orders\", {{ {0}, method: \"PUT\" }}); }}\n\
         export async function whole() {{ return send({{ ...rest, {0}, url: \"/orders\" }}); }}\n\
         export async function few() {{ return send(\"/orders\", {{ {1}, method: \"PUT\" }}); }}\n\
         export async function long() {{ return api.get(\"/{2}\"); }}\n",
        members(30),
        members(2),
        "orders/".repeat(100),
    );
    let long = "orders/".repeat(100);
    assert_eq!(
        facts(&source),
        [
            "add asks api.post(/orders,{...${}}), else POST /orders".to_string(),
            "put asks send(/orders,{...${},method:PUT})".to_string(),
            "whole asks ?send({...${},...${},url:/orders})".to_string(),
            "few asks send(/orders,{someFieldOfIt0:${},someFieldOfIt1:${},method:PUT})".to_string(),
            // The call alone says enough.
            format!("long asks GET /{long}"),
        ]
    );
}

/// An app can have all its addresses in one object.
#[test]
fn an_object_can_have_hundreds_of_addresses() {
    let members: String = (0..280)
        .map(|n| format!("  order{n}: `${{BASE}}/order{n}`,\n"))
        .collect();
    let found = facts(&format!(
        "import {{ API }} from \"./config\";\nconst BASE = `${{API}}/v1`;\nexport const ROUTES = {{\n{members}}};\n"
    ));
    assert_eq!(found.len(), 1);
    assert!(found[0].starts_with("ROUTES is {order0:${API}/v1/order0,order1:${API}/v1/order1,"));
    assert!(found[0].ends_with(",order279:${API}/v1/order279}"), "{}", found[0]);
}

/// `html += "<li>"` hundreds of times is no address, and is not put together again for each
/// use of it.
#[test]
fn a_text_with_hundreds_of_pieces_is_no_address() {
    let of = |count: usize| {
        let lines = "  url += \"/items\";\n  send(url);\n".repeat(count);
        let load =
            format!("export async function load() {{\n  let url = \"/orders\";\n{lines}  return fetch(url);\n}}\n");
        facts(&format!("import {{ send }} from \"./send\";\n{load}"))
    };
    assert_eq!(
        of(1),
        ["load asks ?send(/orders/items)", "load asks ?GET /orders/items"]
    );
    assert_eq!(of(2_000), Vec::<String>::new());
}

/// `(path) => other(path + path)`, forty times: the text would fill the memory.
#[test]
fn functions_that_repeat_what_they_are_given_come_to_an_end() {
    let first = "export const url0 = (path: string) => `/a${path}`;\n".to_string();
    let more = (1..40).map(|n| format!("export const url{n} = (path: string) => url{}(path + path);\n", n - 1));
    let source = std::iter::once(first).chain(more).collect::<String>();
    let found = facts(&format!(
        "{source}export async function load() {{ return fetch(url2(\"/b\")); }}\n\
         export async function never() {{ return fetch(url39(\"/b\")); }}\n"
    ));
    assert_eq!(found[0], "load asks ?GET /a/b/b/b/b");
    assert!(!found.iter().any(|fact| fact.starts_with("never")), "{found:?}");
    assert!(found.contains(&"url1 gives /a${0}${0}".to_string()));
}

#[test]
fn names_that_stand_for_each_other_say_nothing() {
    let found = facts(
        r#"
const a = b;
const b = a;
const self = self;
const { q } = q;
const list = { of: list };
class Api { url = this.url; get(path: string) { return fetch(this.url + path); } }
const one = () => two();
const two = () => one();
const made = made.extend({ prefixUrl: made });
function walk(base: string) { const step = (path: string) => fetch(base + path); walk(base + base); return step; }
export async function load() {
  a.get("/orders"); self.get("/orders"); q("/orders"); list.of.get("/orders"); made.get("/orders");
  fetch(one()); fetch(a + "/orders"); fetch(list.of + "/orders"); fetch(self);
}
"#,
    );
    assert_eq!(
        found,
        [
            "get is asked: GET ?${}${0}",
            "step is asked: GET ?${}${}${0}",
            "load asks ?GET ${a}/orders",
            "load asks ?GET ${list.of}/orders",
        ]
    );
}

/// Files of random lines in which a few names stand for each other in every way: the reader
/// comes to an end, and says the same of the same file.
#[test]
fn whatever_the_names_stand_for_the_reader_comes_to_an_end() {
    let mut seed: u64 = 7;
    let mut random = |most: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % most as u64) as usize
    };
    let names = ["a", "b", "api", "url", "send", "Client"];
    let values = [
        "NAME",
        "NAME.NAME",
        "NAME(NAME)",
        "NAME()",
        "`${NAME}/x${NAME}`",
        "NAME + NAME",
        "NAME || \"/b\"",
        "{ NAME: NAME, ...NAME }",
        "{ NAME, url: \"/a\" }",
        "NAME.create({ baseURL: NAME })",
        "(NAME) => fetch(NAME, NAME)",
        "(NAME = NAME) => NAME.get(NAME)",
        "({ NAME = NAME }) => NAME(NAME)",
        "new NAME(NAME)",
        "NAME ? NAME : NAME",
        "NAME.extend({ prefixUrl: `${NAME}/v1` })",
        "useSWR(NAME, (NAME) => NAME(NAME))",
        "(NAME) => ({ get: (NAME) => NAME(NAME), post(NAME) { return fetch(NAME + NAME); }, put: NAME })",
        "NAME ?? fetch",
        "new Request(NAME, { ...NAME })",
    ];
    let lines = [
        "const NAME = VALUE;",
        "export const NAME = VALUE;",
        "NAME = VALUE;",
        "NAME += VALUE;",
        "NAME.defaults.baseURL = VALUE;",
        "function NAME(NAME, NAME) { return VALUE; }",
        "export async function NAME({ NAME }) { NAME = VALUE; return NAME.post(VALUE, VALUE); }",
        "class NAME extends NAME { NAME = VALUE; constructor(private NAME = VALUE) { this.NAME = VALUE; } \
         NAME(NAME) { return this.NAME(VALUE); } get(NAME) { return fetch(this.NAME + NAME); } }",
        "import NAME, { NAME } from \"./NAME\";",
        "const { NAME, NAME: NAME, NAME: { NAME = VALUE }, ...NAME } = VALUE;",
        "module.exports = { NAME, NAME: VALUE };",
        "function NAME(NAME) { const NAME = (NAME) => fetch(NAME + NAME); NAME(VALUE); return { get: NAME }; }",
        "NAME.get(VALUE);",
        "NAME(VALUE);",
    ];
    for _ in 0..100 {
        let mut source = String::from("import useSWR from \"swr\";\n");
        for _ in 0..12 {
            let mut line = lines[random(lines.len())].to_string();
            while line.contains("VALUE") {
                line = line.replacen("VALUE", values[random(values.len())], 1);
            }
            while line.contains("NAME") {
                line = line.replacen("NAME", names[random(names.len())], 1);
            }
            source.push_str(&line);
            source.push('\n');
        }
        assert_eq!(facts(&source), facts(&source), "{source}");
    }
}
