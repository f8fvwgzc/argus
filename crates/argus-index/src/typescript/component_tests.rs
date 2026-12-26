//! Files of Vue, Svelte and Astro. Every project here is invented.

use super::{parse_component, parse_typescript};
use argus_core::{bound, fact, kind, ParsedFile, SymbolRec};

fn parse(path: &str, src: &str) -> ParsedFile {
    parse_component(path, "shop", src.as_bytes(), "h").unwrap()
}

/// The name of a symbol in its file; `^` for the file itself.
fn name(parsed: &ParsedFile, id: &str) -> String {
    let symbol = |id: &str| parsed.symbols.iter().find(|s| s.id == id);
    let Some(found) = symbol(id) else { return id.to_string() };
    let module = &parsed.symbols[0].qualified_name;
    match found.qualified_name.strip_prefix(&format!("{module}.")) {
        Some(rest) if found.kind != kind::MODULE => rest.to_string(),
        _ => "^".to_string(),
    }
}

/// Every symbol but the file, with its lines.
fn symbols(parsed: &ParsedFile) -> Vec<String> {
    let own = parsed.symbols.iter().filter(|s| s.kind != kind::MODULE);
    own.map(|s| format!("{} {} {}-{}", s.kind, name(parsed, &s.id), s.start_line, s.end_line))
        .collect()
}

/// Who calls what in which line, and what the name means there where the file says it.
fn calls(parsed: &ParsedFile) -> Vec<String> {
    let shown = parsed.calls.iter().map(|c| {
        let on = if c.receiver.is_empty() { "" } else { "." };
        let first = c
            .receiver
            .split(['.', '('])
            .next()
            .filter(|r| !r.is_empty())
            .unwrap_or(&c.name);
        let said = |f: &&argus_core::FactSite| {
            let key = if first == "self" { "this" } else { first };
            f.kind == fact::BOUND && f.symbol_id == c.caller_id && f.line == c.line && f.key == key
        };
        let meant = parsed
            .facts
            .iter()
            .find(said)
            .map(|f| format!(" = {}", name(parsed, &f.detail)));
        let caller = name(parsed, &c.caller_id);
        format!(
            "{}: {caller} {}{on}{}{}",
            c.line,
            c.receiver,
            c.name,
            meant.unwrap_or_default()
        )
    });
    shown.collect()
}

/// The names that are used without a call: by whom, and how.
fn uses(parsed: &ParsedFile) -> Vec<String> {
    let said = parsed.facts.iter().filter(|f| f.kind == fact::REFERENCE);
    said.map(|f| {
        format!("{}: {} {} {}", f.line, name(parsed, &f.symbol_id), f.key, f.detail)
            .trim_end()
            .to_string()
    })
    .collect()
}

/// What the file says of a kind: by whom, and what.
fn facts(parsed: &ParsedFile, kind: &str) -> Vec<String> {
    let said = parsed.facts.iter().filter(|f| f.kind == kind);
    said.map(|f| {
        format!("{}: {} {} {}", f.line, name(parsed, &f.symbol_id), f.key, f.detail)
            .trim_end()
            .to_string()
    })
    .collect()
}

fn symbol<'p>(parsed: &'p ParsedFile, wanted: &str) -> &'p SymbolRec {
    let is_it = |s: &&SymbolRec| s.kind != kind::MODULE && name(parsed, &s.id) == wanted;
    parsed
        .symbols
        .iter()
        .find(is_it)
        .unwrap_or_else(|| panic!("no {wanted}"))
}

const ORDER_CARD: &str = r#"<script setup lang="ts">
// One order in the list.
import { computed } from "vue";
import type { Order } from "../types";
import BaseButton from "./BaseButton.vue";
import { formatMoney } from "../money";
import { useCart } from "../stores/cart";

interface Props {
  order: Order;
}
const LIMIT = 3;
const props = defineProps<Props>();
const cart = useCart();
const total = computed(() => formatMoney(props.order.total));
function open(id: string) {
  cart.show(id);
}
const close = () => cart.clear();
</script>

<template>
  <article class="card" @click="open(order.id)">
    <base-button v-for="line in order.lines" :key="line.id" @click="close">{{ formatMoney(line.price) }}</base-button>
    <BaseButton @click="cart.add(order)" :label="$t('add')" />
    <router-link to="/">{{ total }}</router-link>
  </article>
</template>
"#;

#[test]
fn a_component_is_one_symbol_with_the_code_of_its_script_and_its_markup() {
    let parsed = parse("src/OrderCard.vue", ORDER_CARD);
    assert_eq!(
        symbols(&parsed),
        [
            "function OrderCard 1-28",
            "interface Props 9-11",
            "function OrderCard.open 16-18",
            "function OrderCard.close 19-19",
        ]
    );
    assert_eq!(
        calls(&parsed),
        [
            "13: OrderCard defineProps",
            "14: OrderCard useCart",
            "15: OrderCard computed",
            "15: OrderCard formatMoney",
            "17: OrderCard.open cart.show",
            "19: OrderCard.close cart.clear",
            "23: OrderCard open",
            "24: OrderCard BaseButton",
            "24: OrderCard formatMoney",
            "25: OrderCard BaseButton",
            "25: OrderCard cart.add",
            "25: OrderCard $t",
        ]
    );
    assert_eq!(
        uses(&parsed),
        [
            "24: OrderCard BaseButton",
            "24: OrderCard close",
            "25: OrderCard BaseButton",
            "10: Props Order type",
            "13: OrderCard Props type",
        ]
    );
    // The library brings `$t` and `defineProps` along; what the component is given is no global.
    let globals = parsed.facts.iter().find(|f| f.key == bound::GLOBALS).unwrap();
    assert_eq!(globals.target, "$t\ndefineProps");
}

#[test]
fn what_is_shown_of_a_component_is_the_text_of_its_file() {
    let parsed = parse("src/OrderCard.vue", ORDER_CARD);
    let component = symbol(&parsed, "OrderCard");
    assert_eq!(
        component.signature,
        "component OrderCard: const props = defineProps<Props>()"
    );
    assert_eq!(component.doc, "One order in the list.");
    assert_eq!(component.body, ORDER_CARD);
    assert_eq!(
        symbol(&parsed, "OrderCard.close").body,
        "const close = () => cart.clear();"
    );
    assert_eq!(facts(&parsed, fact::DEFAULT_EXPORT), ["1: OrderCard OrderCard"]);
    assert_eq!(facts(&parsed, fact::STORE), ["1: OrderCard component"]);
}

const CHECKOUT: &str = r#"<!-- Where an order is paid. -->
<template>
  <base-button @click="pay">{{ money(total) }} {{ formatMoney(total) }}</base-button>
  <p @click="cart.clear()">{{ label(1) }} {{ helper() }} {{ formatDate(day) }}</p>
</template>

<script>
import BaseButton from "./BaseButton.vue";
import { formatDate, formatMoney } from "../money";
import { useCart } from "../stores/cart";

const helper = () => 1;

export default defineComponent({
  components: { BaseButton },
  props: { order: { type: Object, required: true } },
  setup() {
    const cart = useCart();
    function pay() {
      cart.checkout();
    }
    return { cart, pay };
  },
  data() {
    return { open: false };
  },
  computed: {
    total() {
      return helper() + this.fee();
    },
    name: {
      get() {
        return this.total;
      },
      set(value) {
        this.close(value);
      },
    },
  },
  watch: {
    open(value) {
      this.close();
    },
    "order.id": {
      handler() {
        this.fee();
      },
      deep: true,
    },
  },
  created() {
    window.addEventListener("resize", this.fee);
    this.rows.forEach(function () {
      this.close();
    });
  },
  methods: {
    formatDate,
    money: formatMoney,
    fee() {
      return 1;
    },
    close() {
      const done = () => this.fee();
      done();
    },
    label: (n) => n,
  },
});
</script>
"#;

#[test]
fn the_functions_of_the_options_are_symbols_of_the_component() {
    let parsed = parse("src/CheckoutView.vue", CHECKOUT);
    assert_eq!(
        symbols(&parsed),
        [
            "function CheckoutView 1-70",
            "function helper 12-12",
            "function CheckoutView.setup 17-23",
            "function CheckoutView.setup.pay 19-21",
            "function CheckoutView.data 24-26",
            "function CheckoutView.total 28-30",
            "function CheckoutView.name 32-34",
            "function CheckoutView.watch.open 41-43",
            "function CheckoutView.watch.order_id 45-47",
            "function CheckoutView.created 51-56",
            "function CheckoutView.fee 60-62",
            "function CheckoutView.close 63-66",
            "function CheckoutView.close.done 64-64",
            "function CheckoutView.label 67-67",
        ]
    );
    assert_eq!(facts(&parsed, fact::DEFINITIONS), ["32: CheckoutView.name 2 35-37"]);
    let component = symbol(&parsed, "CheckoutView");
    let given = "component CheckoutView: props: { order: { type: Object, required: true } }";
    assert_eq!(
        (component.signature.as_str(), component.doc.as_str()),
        (given, "Where an order is paid.")
    );
}

#[test]
fn the_markup_sees_only_what_the_options_name() {
    let parsed = parse("src/CheckoutView.vue", CHECKOUT);
    assert_eq!(
        calls(&parsed),
        [
            "3: CheckoutView BaseButton",
            // It is an import under another name, and `formatMoney` is no name of the component.
            "3: CheckoutView money = value",
            "3: CheckoutView formatMoney = none",
            "4: CheckoutView cart.clear",
            "4: CheckoutView label",
            "4: CheckoutView helper = none",
            "4: CheckoutView formatDate",
            "14: CheckoutView defineComponent",
            "18: CheckoutView.setup useCart",
            "20: CheckoutView.setup.pay cart.checkout",
            "29: CheckoutView.total helper",
            "29: CheckoutView.total self.fee",
            "36: CheckoutView.name self.close",
            "42: CheckoutView.watch.open self.close",
            "46: CheckoutView.watch.order_id self.fee",
            "52: CheckoutView.created window.addEventListener",
            "53: CheckoutView.created this.rows.forEach",
            // Whatever the function is called on.
            "54: CheckoutView.created self.close = value",
            "64: CheckoutView.close.done self.fee",
            "65: CheckoutView.close done",
        ]
    );
    assert_eq!(
        uses(&parsed),
        [
            "3: CheckoutView BaseButton",
            "3: CheckoutView pay",
            "3: CheckoutView total",
            "22: CheckoutView.setup pay value",
            "33: CheckoutView.name this.total",
            "52: CheckoutView.created this.fee",
            "58: CheckoutView formatDate value",
            "59: CheckoutView formatMoney value",
        ]
    );
}

#[test]
fn a_component_can_have_another_name_in_the_markup() {
    let src = r#"<script>
import Icon from "./Icon.vue";
import Row from "./Row.vue";
export default {
  components: { Icon: Row, "app-cell": Icon, Row },
};
</script>
<template>
  <Icon />
  <app-cell><Row /></app-cell>
</template>
"#;
    let parsed = parse("src/Rows.vue", src);
    assert_eq!(calls(&parsed), ["9: Rows Row", "10: Rows Icon", "10: Rows Row"]);
    assert_eq!(
        uses(&parsed),
        ["5: Rows Row value", "5: Rows Icon value", "10: Rows Row"]
    );
    // Vue asks `<script setup>` first.
    let src = r#"<script>
import Old from "./Old.vue";
export default { components: { Button: Old, AppIcon: Old } };
</script>
<script setup>
import Button from "./Button.vue";
</script>
<template><Button /><AppIcon /></template>
"#;
    assert_eq!(calls(&parse("src/Page.vue", src)), ["8: Page Button", "8: Page Old"]);
}

/// `= none` for a name that is not that of the function of the file, and `= value` for
/// one that the markup gives something else.
#[test]
fn a_name_that_the_markup_gives_hides_what_is_called_so() {
    let src = r#"<script setup>
import { pick, open } from "./orders";
function close() {}
function row() {}
</script>
<template>
  <Row v-for="close in rows" @click="close(row)" />
  <Row @click="close()" #default="{ row, open }">
    {{ row(1) }} {{ open() }} {{ close() }}
    <Cell #name="pick">{{ pick() }}</Cell>
    {{ pick(2) }} {{ [1].map((close) => close()) }}
  </Row>
  {{ row() }} {{ open() }}
</template>
"#;
    let parsed = parse("src/Rows.vue", src);
    let is_rendered = |c: &String| c.ends_with(" Row") || c.ends_with(" Cell");
    let called: Vec<String> = calls(&parsed).into_iter().filter(|c| !is_rendered(c)).collect();
    assert_eq!(
        called,
        [
            "7: Rows close = value",
            "8: Rows close",
            "9: Rows row = value",
            "9: Rows open = value",
            "9: Rows close",
            "10: Rows pick = value",
            "11: Rows pick",
            "11: Rows [1].map",
            "11: Rows close = value",
            "13: Rows row",
            "13: Rows open",
        ]
    );
    // Only what the markup itself names is no function of another file.
    let of_markup = parsed.facts.iter().filter(|f| f.target == bound::IN_MARKUP);
    let names: Vec<(&str, i64)> = of_markup.map(|f| (f.key.as_str(), f.line)).collect();
    assert_eq!(
        names,
        [("close", 7), ("row", 9), ("open", 9), ("pick", 10), ("close", 11)]
    );
}

#[test]
fn a_script_beside_the_setup_is_the_top_of_the_file() {
    let src = r#"<template><p @click="save()">{{ label() }}{{ LIMIT }}</p></template>
<script setup lang="ts">
import { load } from "./orders";
export interface Given { id: string }
type Row = { id: string };
const props = defineProps<Given>();
const PAGE = 20;
async function save(row: Row) { await load(PAGE, LIMIT); }
</script>
<script lang="ts">
export const LIMIT = 100;
export function label() { return LIMIT; }
export default { inheritAttrs: false, methods: { reset() {} } };
</script>
"#;
    let parsed = parse("src/order-row.vue", src);
    assert_eq!(
        symbols(&parsed),
        [
            "function OrderRow 1-14",
            "interface Given 4-4",
            "type Row 5-5",
            "function OrderRow.save 8-8",
            "constant LIMIT 11-11",
            "function label 12-12",
            "function OrderRow.reset 13-13",
        ]
    );
    let called = [
        "1: OrderRow save",
        "1: OrderRow label",
        "6: OrderRow defineProps",
        "8: OrderRow.save load",
    ];
    assert_eq!(calls(&parsed), called);
    assert_eq!(facts(&parsed, fact::DEFAULT_EXPORT), ["1: OrderRow OrderRow"]);
}

#[test]
fn a_class_can_be_the_component() {
    let src = r#"<template><p @click="hide" v-show="isOpen">{{ title() }} {{ track(name) }}</p></template>
<script lang="ts">
import { Component, Vue } from "vue-property-decorator";
import { track } from "./track";

@Component({ components: {} })
export default class Modal extends Vue {
  isOpen = false;
  get name(): string {
    return track("modal");
  }
  title = () => this.name;
  hide(): void {
    this.isOpen = false;
    this.title();
  }
}
</script>
"#;
    let parsed = parse("src/Modal.vue", src);
    assert_eq!(
        symbols(&parsed),
        [
            "function Modal 1-18",
            "function Modal.name 9-11",
            "function Modal.title 12-12",
            "function Modal.hide 13-16",
        ]
    );
    assert_eq!(
        calls(&parsed),
        [
            "1: Modal title",
            "1: Modal track = none",
            "6: Modal Component",
            "10: Modal.name track",
            "15: Modal.hide self.title",
        ]
    );
    let used = uses(&parsed);
    assert_eq!(used, ["1: Modal hide", "1: Modal name"]);
}

const TABLE: &str = r#"<!--
@component
A table of orders.
-->
<script module lang="ts">
  import { writable } from "svelte/store";
  export const open = writable(0);
  export function toggle() { open.set(1); }
</script>

<script lang="ts">
  import { cart, total, filters } from "./cart";
  import { tooltip } from "./tooltip";
  import Row from "./Row.svelte";
  export let rows: Order[] = [];
  export let title: string;
  $: shown = $cart.filter((row) => matches(row));
  function matches(row: Order) {
    return row.id === $filters.id && title;
  }
  export function clear() {
    $cart = [];
    $open += 1;
  }
</script>

{#snippet cell(row, matches)}
  <b onclick={() => matches(row)}>{total(row)}</b>
{/snippet}
{#each shown as row (row.id)}
  <Row {row} on:click={clear} let:toggle>{@render cell(row, matches)}{toggle()}</Row>
{/each}
<p use:tooltip={title} onclick={toggle}>{$total(1)} {cell(1)} {open(2)}</p>
"#;

#[test]
fn a_component_of_svelte_has_the_functions_of_its_script() {
    let parsed = parse("src/order-table.svelte", TABLE);
    assert_eq!(
        symbols(&parsed),
        [
            "function OrderTable 1-33",
            "constant open 7-7",
            "function toggle 8-8",
            "function OrderTable.matches 18-20",
            "function OrderTable.clear 21-24",
        ]
    );
    let component = symbol(&parsed, "OrderTable");
    let given = "component OrderTable: export let rows: Order[] = []; export let title: string";
    assert_eq!(
        (component.signature.as_str(), component.doc.as_str()),
        (given, "A table of orders.")
    );
    assert_eq!(component.body, TABLE);
    assert_eq!(
        symbol(&parsed, "OrderTable.clear").body,
        "export function clear() {\n    $cart = [];\n    $open += 1;\n  }"
    );
    assert_eq!(facts(&parsed, fact::DEFAULT_EXPORT), ["1: OrderTable OrderTable"]);
}

/// `$cart.filter(…)` calls nothing of the store `cart`, and `$cart = []` leaves it a store.
#[test]
fn the_markup_of_svelte_uses_what_its_scripts_have() {
    let parsed = parse("src/order-table.svelte", TABLE);
    assert_eq!(
        calls(&parsed),
        [
            "7: open writable",
            "8: toggle open.set",
            "17: OrderTable matches",
            // What the snippet is given, and the component inside of `Row`.
            "28: OrderTable matches = value",
            "28: OrderTable total",
            "31: OrderTable Row",
            "31: OrderTable cell = value",
            "31: OrderTable toggle = value",
            "33: OrderTable total",
            "33: OrderTable cell = value",
            "33: OrderTable open",
        ]
    );
    assert_eq!(
        uses(&parsed),
        [
            "17: OrderTable cart value",
            "19: OrderTable.matches filters value",
            "22: OrderTable.clear cart value",
            "23: OrderTable.clear open value",
            "31: OrderTable Row",
            "31: OrderTable clear",
            "31: OrderTable matches",
            "33: OrderTable tooltip",
            "33: OrderTable toggle",
        ]
    );
}

/// What SvelteKit joins by the names of files.
#[test]
fn a_page_of_sveltekit_names_what_loads_its_data() {
    let of = |path: &str, src: &str| {
        let parsed = parse(path, src);
        let said = parsed.facts.iter().filter(|f| f.detail == fact::AS_EXPORT);
        said.map(|f| format!("{}: {} of {}", f.line, f.key, f.target))
            .collect::<Vec<_>>()
    };
    let page = "<script lang=\"ts\">\n  let { data, form }: Props = $props();\n</script>\n\n\
        <form method=\"POST\" action=\"?/create\">{data.id}</form>\n";
    assert_eq!(
        of("src/routes/+page.svelte", page),
        [
            "2: load of ./+page.server",
            "2: load of ./+page",
            "5: actions.create of ./+page.server",
        ]
    );
    // Only a page has actions, and another file is no page.
    assert_eq!(
        of("src/routes/+layout@.svelte", page),
        ["2: load of ./+layout.server", "2: load of ./+layout"]
    );
    assert_eq!(of("src/lib/Page.svelte", page), [""; 0]);
    let loads = |script: &str| {
        let page = format!("<script>{script}</script>\n");
        !of("src/routes/+page.svelte", &page).is_empty()
    };
    for script in [
        "export let data;",
        "let { form, data = {} } = $props();",
        "const props = $props();",
        "import { page } from '$app/state'; const id = page.data.id;",
        "import { page } from '$app/stores'; $: id = $page.data.id;",
    ] {
        assert!(loads(script), "{script}");
    }
    for script in [
        "export let form = data;",
        "let { form, dataset } = $props();",
        "let data = 1;",
        "import { page } from './book'; page.data;",
    ] {
        assert!(!loads(script), "{script}");
    }
}

const PAGE: &str = r#"---
/** One order and what belongs to it. */
import Base from "../../layouts/Base.astro";
import Row from "../../components/Row.astro";
import { byDate, load } from "../../orders";

export const prerender = true;
export async function getStaticPaths() {
  return (await load()).map((order) => ({ params: { id: order.id }, props: { order } }));
}
export interface Props {
  order: Order;
}

const { order } = Astro.props;
if (!order) return Astro.redirect("/orders");
function label(text: string) {
  return text.trim();
}
const rows = order.rows.sort(byDate);
---

<Base title={label(order.name)}>
  {rows.map((label) => <li><Row {label} href={`/orders/${label.id}`} client:load />{label()}</li>)}
  {rows.length > 1 && <Row label={label("more")} render={() => <Base>{label("less")}</Base>} />}
</Base>

<script>
  import { toggle } from "../../menu";
  function open(label: Event) {
    toggle(label);
  }
  document.addEventListener("click", open);
</script>
"#;

#[test]
fn a_page_of_astro_has_the_functions_of_its_frontmatter_and_its_scripts() {
    let path = "src/pages/orders/[id].astro";
    let parsed = parse(path, PAGE);
    assert_eq!(
        symbols(&parsed),
        [
            "function [id] 1-34",
            "function getStaticPaths 8-10",
            "interface Props 11-13",
            "function [id].label 17-19",
            "function [id].open 30-32",
        ]
    );
    let page = symbol(&parsed, "[id]");
    assert_eq!(
        (page.signature.as_str(), page.doc.as_str()),
        (
            "component [id]: const { order } = Astro.props",
            "One order and what belongs to it."
        )
    );
    assert_eq!(page.body, PAGE);
    assert_eq!(
        calls(&parsed),
        [
            "9: getStaticPaths (await load()).map",
            "9: getStaticPaths load",
            "16: [id] Astro.redirect",
            "18: [id].label text.trim",
            "20: [id] order.rows.sort",
            "23: [id] Base",
            "23: [id] label",
            "24: [id] rows.map",
            "24: [id] Row",
            // What the function in the markup is given, and no function of the page.
            "24: [id] label = value",
            "25: [id] Row",
            "25: [id] label",
            "25: [id] Base",
            "25: [id] label",
            "31: [id].open toggle",
            "33: [id] document.addEventListener",
        ]
    );
    assert_eq!(
        uses(&parsed),
        [
            "20: [id] byDate",
            "23: [id] Base",
            "24: [id] Row",
            "25: [id] Row",
            "25: [id] Base",
            "33: [id] open",
        ]
    );
}

#[test]
fn a_component_that_is_loaded_later_is_named_by_its_file() {
    let of = |path: &str, src: &str| {
        let parsed = crate::parse_file(path, "shop", src.as_bytes(), "h").unwrap().unwrap();
        let said = parsed.facts.iter().filter(|f| f.detail == fact::AS_EXPORT);
        said.map(|f| format!("{}: {} {} {}", f.line, name(&parsed, &f.symbol_id), f.key, f.target))
            .collect::<Vec<_>>()
    };
    let src = r#"export const routes = [
  { path: "/", component: () => import("@/views/Home.vue") },
  { path: "/raw", component: () => import("./Home.vue?raw") },
  { path: "/orders", lazy: () => import("./Orders") },
];
"#;
    assert_eq!(of("src/router.ts", src), ["2: routes default @/views/Home.vue"]);
    let src = "<script setup>\nconst Map = defineAsyncComponent(() => import('./Map.vue'));\n</script>\n";
    assert_eq!(of("src/Page.vue", src), ["2: Page default ./Map.vue"]);
}

#[test]
fn an_app_gives_its_components_their_names() {
    let plugin = r#"import { defineAsyncComponent } from "vue";
import BaseButton from "./BaseButton.vue";
import Note from "./Note.vue";
export default (app) => {
  app.component("base-button", BaseButton).component(Note.name, Note);
  app.component("AppModal", defineAsyncComponent(() => import("./AppModal.vue")));
  app.component(name, BaseButton);
  app.component("Inline", { template: "<p/>" });
  app.component("BaseButton");
  app.directive("focus", BaseButton);
};
"#;
    let registered = |path: &str, src: &str| -> Vec<String> {
        let parsed = parse_typescript(path, "shop", src.as_bytes(), "h").unwrap();
        let said = parsed.facts.iter().filter(|f| f.kind == fact::COMPONENT);
        said.map(|f| format!("{}: {} {} {}", f.line, f.key, f.detail, f.target))
            .collect()
    };
    assert_eq!(
        registered("web/plugin.js", plugin),
        [
            "5: Note  Note",
            "5: BaseButton  BaseButton",
            "6: AppModal export ./AppModal.vue",
        ]
    );
    // Something else is registered with the same word.
    let angular = "import { hero } from \"./hero\";\nangular.module(\"app\").component(\"heroDetail\", hero);\n";
    assert_eq!(registered("web/main.js", angular), [""; 0]);
}

#[test]
fn a_file_with_only_a_style_has_no_component() {
    for src in ["<style>\n.a { color: red }\n</style>\n", "", "\n", "# Text\n"] {
        let parsed = parse("src/Theme.vue", src);
        assert_eq!(symbols(&parsed), [""; 0], "{src}");
        assert_eq!((parsed.calls.len(), parsed.facts.len()), (0, 0), "{src}");
    }
}

/// The beginnings of a file, and the file without one byte, as an editor leaves it.
#[test]
fn every_part_of_a_file_can_be_read() {
    let vue = "<template>\n<Row #a=\"{ b }\" v-for='c of d' @e=\"f(); g()\">\u{1f44b}{{ h(`${i}`) }}<template #j=\"k\"/></Row>\n\
        <!-- <l> --><m v-pre>{{ n }}</m></template>\n<script setup lang=\"ts\">\nconst o = '</b>' // p\n</script>\n\
        <script>export default { methods: { q() { this.q() } } }</script>";
    let svelte = "<!-- @component a -->\n<script module>let b; export const c = () => $b;</script>\n<script lang=\"ts\">\n\
        let { d } = $props(); const e = '</b>'; $b.f = () => { d(); };\n</script>\n{#each $b as { f }, g (f)}\n<A.B {d} \
        h=\"i {f} j\" let:k={{ l }} use:m={n} on:o>\u{1f44b}{@render d?.(l)}</A.B>{:else}{@const p = q}{p}{/each}\n\
        {#await r then s}{s}{:catch}{t}{/await}{#snippet u(v)}{#if v}{v}{:else if w}{w}{/if}{/snippet}<style>x{}</style>";
    let astro = "---\nimport A from './A.astro' // a\nconst { b } = Astro.props; if (b) return `---`\n---\n<!-- <c> -->\n\
        <A.B {b} {...c} d={() => e(`${b}`)} f=`g ${b}`>\u{1f44b}{b.map((h) => (<><i k={h}/>{h ? <A/> : /* } */ '</A>'}</>))}\n\
        </A.B><script define:vars={{ b }}>let m = '<!--'; m()</script><style>x{}</style><p is:raw>{</p>{b}";
    for (path, src) in [
        ("src/A.vue", vue),
        ("src/+page.svelte", svelte),
        ("src/pages/index.astro", astro),
    ] {
        let src = src.replace('\n', "\r\n");
        for at in 0..src.len() {
            let start = src.as_bytes()[..at].to_vec();
            let without = [&src.as_bytes()[..at], &src.as_bytes()[at + 1..]].concat();
            for part in [start, without] {
                let parsed = parse_component(path, "shop", &part, "h").unwrap();
                let lines = part.iter().filter(|b| **b == b'\n').count() as i64 + 1;
                let is_in = |s: &SymbolRec| 0 < s.start_line && s.start_line <= s.end_line && s.end_line <= lines;
                assert!(parsed.symbols.iter().all(is_in), "{at}");
            }
        }
    }
}
