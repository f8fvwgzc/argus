//! Files of Vue, Svelte and Astro: from the script and the markup to the edges.

use argus_core::{EdgeType, ResolveInput};

/// Every call and every use in some files, as `OrderCard.save calls formatMoney`, sorted.
/// One that is not certain has its method behind it.
fn links(files: &[(&str, &str)]) -> Vec<String> {
    let mut input = ResolveInput::default();
    for (path, text) in files {
        let parsed = argus_index::parse_file(path, "shop", text.as_bytes(), "h").unwrap();
        let parsed = parsed.unwrap_or_else(|| panic!("{path} is not read"));
        input.files.extend(parsed.file);
        input.symbols.extend(parsed.symbols.into_iter().map(super::as_stored));
        input.calls.extend(parsed.calls);
        input.imports.extend(parsed.imports);
        input.facts.extend(parsed.facts);
    }
    let name = |id: &str| {
        let Some(symbol) = input.symbols.iter().find(|s| s.id == id) else {
            return id.to_string();
        };
        let module = input
            .symbols
            .iter()
            .find(|s| s.file_path == symbol.file_path && s.kind == "module");
        let module = module.map_or("", |m| m.qualified_name.as_str());
        match symbol.qualified_name.strip_prefix(&format!("{module}.")) {
            Some(rest) => rest.to_string(),
            None => symbol.file_path.clone(),
        }
    };
    let res = argus_resolve::resolve(&input);
    let of_kind = |e: &&argus_core::EdgeRec| matches!(e.edge_type, EdgeType::Calls | EdgeType::References);
    let mut found: Vec<String> = Vec::new();
    for e in res.edges.iter().filter(of_kind) {
        let verb = if e.edge_type == EdgeType::Calls {
            "calls"
        } else {
            "uses"
        };
        let guess = if e.method == "static" {
            String::new()
        } else {
            format!(" ({})", e.method)
        };
        found.push(format!("{} {verb} {}{guess}", name(&e.from), name(&e.to)));
    }
    found.sort();
    found
}

/// `mount(BaseButton)` in a test is a call of the component, like its tag in a template.
#[test]
fn a_test_that_mounts_a_component_runs_it() {
    let test = |head: &str, run: &str| {
        let text = format!(
            "{head}\nimport BaseButton from '../web/components/BaseButton.vue';\ntest('press', () => {{ {run} }});\n"
        );
        links(&[BUTTON, ("tests/button.spec.ts", &text)])
    };
    let (calls, uses) = ("press calls BaseButton", "press uses BaseButton");
    for (head, run) in [
        (
            "import { mount } from '@vue/test-utils';",
            "mount(BaseButton, { props: {} });",
        ),
        (
            "import { shallowMount as draw } from '@vue/test-utils';",
            "draw(BaseButton);",
        ),
        (
            "import { render } from '@testing-library/vue';",
            "const { getByText } = render(BaseButton);",
        ),
        ("", "cy.mount(BaseButton);"),
    ] {
        assert_eq!(test(head, run), [calls, uses], "{run}");
    }
    // What another function does with it is not known.
    for (head, run) in [
        ("import { mount } from './helpers';", "mount(BaseButton);"),
        ("import { stub } from '@vue/test-utils';", "stub(BaseButton);"),
        ("import { mount } from '@vue/test-utils';", "mount({}, BaseButton);"),
    ] {
        assert_eq!(test(head, run), [uses], "{run}");
    }
    let page =
        "import { mount } from 'svelte';\nimport BaseButton from './components/BaseButton.vue';\nmount(BaseButton);\n";
    assert_eq!(links(&[BUTTON, ("web/main.ts", page)]), ["web/main.ts uses BaseButton"]);
}

const BUTTON: (&str, &str) = (
    "web/components/BaseButton.vue",
    "<template><button @click=\"$emit('press')\"><slot/></button></template>\n",
);
const MODAL: (&str, &str) = (
    "web/components/modal/index.vue",
    "<script setup>\nfunction close() {}\n</script>\n<template><slot :close=\"close\"/></template>\n",
);
const MONEY: (&str, &str) = (
    "web/money.ts",
    "export function formatMoney(cents: number) {}\nexport function close() {}\nexport function open() {}\n",
);
const CART: (&str, &str) = (
    "web/stores/cart.ts",
    r#"import { defineStore } from "pinia";
export const useCart = defineStore("cart", {
  state: () => ({ orders: [] }),
  getters: { total: (state) => state.orders.length },
  actions: { add(order) {}, clear() {} },
});
"#,
);

#[test]
fn a_component_of_vue_uses_what_its_script_imports() {
    let barrel = "export { default as BaseButton } from \"./BaseButton.vue\";\nexport { default as AppModal } from \"./modal\";\n";
    let card = r#"<template>
  <article @click="open">
    <base-button @press="cart.add(order)">{{ formatMoney(cart.total) }}</base-button>
    <AppModal v-if="isOpen" #default="{ close }"><p @click="close()"/></AppModal>
    <OrderCard v-for="part in order.parts" :order="part"/>
    <not-known/>
  </article>
</template>
<script setup lang="ts">
import { BaseButton, AppModal } from "@/components";
import { formatMoney } from "@/money";
import { useCart } from "@/stores/cart";
const props = defineProps<{ order: Order }>();
const cart = useCart();
function open() { cart.clear(); }
</script>
"#;
    let settings = r#"{ "compilerOptions": { "paths": { "@/*": ["./web/*"] } } }"#;
    let files = [
        BUTTON,
        MODAL,
        MONEY,
        CART,
        ("web/components/index.ts", barrel),
        ("web/OrderCard.vue", card),
        ("tsconfig.json", settings),
    ];
    assert_eq!(
        links(&files),
        [
            "Modal uses Modal.close",
            "OrderCard calls BaseButton",
            "OrderCard calls Modal",
            "OrderCard calls formatMoney",
            "OrderCard calls useCart",
            "OrderCard calls useCart.add",
            "OrderCard uses BaseButton",
            "OrderCard uses Modal",
            "OrderCard uses OrderCard.open",
            "OrderCard uses useCart.total",
            "OrderCard.open calls useCart.clear",
        ]
    );
}

#[test]
fn the_functions_of_the_options_call_each_other_on_this() {
    let list = r#"<template>
  <base-button @press="reload">{{ total }} {{ price(1) }}</base-button>
</template>
<script>
import BaseButton from "./components/BaseButton.vue";
import { formatMoney, open } from "./money";
export default {
  components: { BaseButton },
  data: () => ({ rows: [] }),
  computed: {
    total() { return this.rows.length; },
    label() { return this.total + 1; },
  },
  watch: {
    total() { this.close(); },
  },
  created() { this.reload(); this.open(); },
  methods: {
    price: formatMoney,
    reload() { return [1].map(() => this.close()); },
    close() { window.setTimeout(this.reload, 10); },
  },
};
</script>
"#;
    assert_eq!(
        links(&[BUTTON, MONEY, ("web/OrderList.vue", list)]),
        [
            "OrderList calls BaseButton",
            "OrderList uses BaseButton",
            "OrderList uses OrderList.reload",
            "OrderList uses OrderList.total",
            "OrderList uses formatMoney",
            "OrderList.close uses OrderList.reload",
            "OrderList.created calls OrderList.reload",
            "OrderList.label uses OrderList.total",
            "OrderList.reload calls OrderList.close",
            "OrderList.watch.total calls OrderList.close",
        ]
    );
}

#[test]
fn the_routes_of_vue_use_the_components_that_they_load() {
    let router = r#"import Home from "./views/Home.vue";
export const routes = [
  { path: "/", component: Home },
  { path: "/orders", component: () => import("./views/Orders.vue") },
  { path: "/gone", component: () => import("./views/Gone.vue") },
];
"#;
    let view = "<template><p/></template>\n";
    let files = [
        ("web/router.ts", router),
        ("web/views/Home.vue", view),
        ("web/views/Orders.vue", view),
    ];
    assert_eq!(links(&files), ["routes uses Home", "routes uses Orders"]);
}

#[test]
fn a_function_of_a_component_is_not_found_by_its_name_alone() {
    let other = "import { useX } from \"x\";\nconst { close } = useX();\nexport function f(box) { close(); box.close(); reset(); }\n";
    assert_eq!(links(&[MODAL, ("web/other.ts", other)]), ["Modal uses Modal.close"]);
}

const EMPTY: &str = "<template><p/></template>\n";

#[test]
fn what_the_options_name_is_what_the_markup_means() {
    let functions = (
        "web/lib/orders.ts",
        "export function fmt() {}\nexport function open() {}\nexport function pick() {}\n\
         export function money() {}\nexport function notify() {}\nexport function wide() {}\n",
    );
    let icon = ("web/ui/Icon.vue", "<template><i/></template>\n");
    let row = ("web/ui/Row.vue", "<template><b/></template>\n");
    let cell = ("web/ui/Cell.vue", "<template><b/></template>\n");
    let list = (
        "web/List.vue",
        r#"<script>
import Icon from "./ui/Icon.vue";
import Row from "./ui/Row.vue";
import { fmt, open, pick } from "./lib/orders";
export default {
  components: { Icon: Row, Cell: Icon },
  props: ["fmt"],
  inject: ["notify"],
  data() {
    return { open: () => 1, wide: false };
  },
  methods: { money: pick },
};
</script>
<template>
  <Icon /><Cell />
  {{ fmt(1) }} {{ open() }} {{ wide() }} {{ money(2) }}
  <b @click="notify()" />
</template>
"#,
    );
    assert_eq!(
        links(&[functions, icon, row, cell, list]),
        [
            "List calls Icon",
            "List calls Row",
            "List calls notify (inferred)",
            "List uses Icon",
            "List uses Row",
            "List uses pick",
        ]
    );
}

#[test]
fn a_component_that_an_app_registers_is_known_in_every_template() {
    let main = r#"import { createApp, defineAsyncComponent } from "vue";
import App from "./App.vue";
import BaseButton from "./components/BaseButton.vue";
import Bar from "./charts/Bar.vue";
import Line from "./charts/Line.vue";
import { formatMoney } from "./money";
const app = createApp(App);
app.component("BaseButton", BaseButton).component("Money", formatMoney);
app.component("order-modal", defineAsyncComponent(() => import("./components/modal/index.vue")));
app.component("Chart", Bar);
app.component("Chart", Line);
"#;
    let page = "<template>\n  <base-button/><OrderModal/><Chart/><Money/><Note/>\n  {{ open() }}\n</template>\n";
    let files = [
        BUTTON,
        MODAL,
        MONEY,
        ("web/main.ts", main),
        ("web/App.vue", page),
        ("web/charts/Bar.vue", EMPTY),
        ("web/charts/Line.vue", EMPTY),
        // Nothing says that every template knows it.
        ("web/components/Note.vue", EMPTY),
    ];
    let of_the_page = |link: &String| link.starts_with("App ");
    let found: Vec<String> = links(&files).into_iter().filter(of_the_page).collect();
    assert_eq!(found, ["App calls BaseButton (inferred)", "App calls Modal (inferred)"]);
}

#[test]
fn what_is_registered_in_angular_is_no_component_of_a_template() {
    let main = "import { hero } from \"./hero\";\nangular.module(\"app\").component(\"heroDetail\", hero);\napp.component(\"heroDetail\", hero);\n";
    let files = [
        ("web/main.js", main),
        ("web/hero.js", "export const hero = { templateUrl: \"hero.html\" };\n"),
        ("web/App.vue", "<template><hero-detail/></template>\n"),
    ];
    assert_eq!(links(&files), ["web/main.js uses hero"]);
}

const NUXT: (&str, &str) = ("shop/package.json", r#"{ "devDependencies": { "nuxt": "^3.15.0" } }"#);

#[test]
fn nuxt_knows_a_component_by_its_folders() {
    let page = r##"<script setup lang="ts">
import { MediaCard as Picture } from "#components";
</script>
<template>
  <BaseButton/>
  <LazyMediaCard/>
  <Picture/>
  <card-title/>
  <Card/>
  <NuxtLink/>
</template>
"##;
    let files = [
        NUXT,
        ("shop/pages/index.vue", page),
        ("shop/components/base/BaseButton.vue", EMPTY),
        ("shop/components/media/Card.vue", EMPTY),
        // Found by its file alone, when the settings say so.
        ("shop/components/ui/card/CardTitle.vue", EMPTY),
        // Two of them are called `Card`, and it is the whole name of none.
        ("shop/components/ui/card/Card.vue", EMPTY),
        // Another project.
        ("admin/components/NuxtLink.vue", EMPTY),
        ("admin/views/Home.vue", "<template><BaseButton/></template>\n"),
    ];
    assert_eq!(
        links(&files),
        [
            "Pages calls BaseButton (inferred)",
            "Pages calls Card (inferred)",
            "Pages calls CardTitle (inferred)",
            "Pages uses Card (inferred)",
        ]
    );
}

#[test]
fn nuxt_knows_the_functions_of_some_folders() {
    let page = r#"<script setup lang="ts">
const { orders, reload } = useOrders();
const watch = ref(false);
const days = orders.map(formatDate);
useDeep();
</script>
<template>
  <p @click="reload()">{{ formatDate(1) }} {{ toMoney(1) }}</p>
</template>
"#;
    let orders = "export function useOrders() {\n  function reload() {}\n  return { reload };\n}\n";
    let files = [
        NUXT,
        ("shop/pages/index.vue", page),
        ("shop/composables/useOrders.ts", orders),
        ("shop/composables/orders/deep.ts", "export function useDeep() {}\n"),
        ("shop/utils/date.ts", "export function formatDate(day: string) {}\n"),
        (
            "shop/utils/to-money.ts",
            "export default (cents: number) => `${cents}`;\n",
        ),
        (
            "shop/server/utils/date.ts",
            "export function formatDate(day: Date) {}\n",
        ),
        (
            "shop/server/api/orders.ts",
            "export default () => formatDate(new Date());\n",
        ),
        // A name of Vue, and nothing that Nuxt looks into.
        ("shop/lib/vue.ts", "export function ref(x) {}\n"),
    ];
    assert_eq!(
        links(&files),
        [
            "Pages calls default (inferred)",
            "Pages calls formatDate (inferred)",
            "Pages calls useOrders (inferred)",
            "Pages calls useOrders.reload (inferred)",
            "Pages uses formatDate (inferred)",
            "default calls formatDate (inferred)",
        ]
    );
}

/// A script of the page has names of its own, and so has each function in the markup.
#[test]
fn a_page_of_astro_uses_what_its_frontmatter_imports() {
    let page = r#"---
import { Card, Chart } from "../components";
import Base from "../layouts/Base.astro";
import { byDate, load, money } from "../lib/orders";
import type { Order } from "../lib/orders";
const orders: Order[] = (await load()).sort(byDate);
const row = (order: Order) => money(order.total);
if (!orders.length) return Astro.redirect("/empty");
---
<Base title={money(1)}>
  {orders.map((order) => <Card {order} text={row(order)}>{order.isNew ? <Chart client:load /> : "none"}</Card>)}
  {orders.map((money) => <li>{money(1)} {row}</li>)}
</Base>
<script>
  import { toggle } from "../scripts/menu";
  function open() { toggle(); }
  document.addEventListener("click", open);
</script>
<script src="../scripts/all.ts"></script>
"#;
    let orders = r#"export interface Order { total: number }
export async function load(): Promise<Order[]> { return []; }
export function byDate(a: Order, b: Order) { return 0; }
export function money(cents: number) {}
export class Api { redirect(path: string) {} }
"#;
    let parts =
        "export { default as Card } from \"./Card.astro\";\nexport { default as Chart } from \"./Chart.vue\";\n";
    let files = [
        ("src/pages/index.astro", page),
        ("src/components/index.ts", parts),
        (
            "src/components/Card.astro",
            "---\nconst { text } = Astro.props;\n---\n<b>{text}</b>\n",
        ),
        ("src/components/Chart.vue", "<template><svg/></template>\n"),
        ("src/layouts/Base.astro", "<html><slot /></html>\n"),
        ("src/lib/orders.ts", orders),
        ("src/scripts/menu.ts", "export function toggle() {}\n"),
        ("src/scripts/all.ts", "import { toggle } from \"./menu\";\ntoggle();\n"),
    ];
    assert_eq!(
        links(&files),
        [
            "Pages calls Base",
            "Pages calls Card",
            "Pages calls Chart",
            "Pages calls Pages.row",
            "Pages calls load",
            "Pages calls money",
            "Pages uses Base",
            "Pages uses Card",
            "Pages uses Chart",
            "Pages uses Order",
            "Pages uses Pages.open",
            "Pages uses Pages.row",
            "Pages uses byDate",
            "Pages.open calls toggle",
            "Pages.row calls money",
            "Pages.row uses Order",
            "byDate uses Order",
            "load uses Order",
            "src/scripts/all.ts calls toggle",
        ]
    );
}

/// `$refs.form` and `Astro.locals.users` hold what the project puts there.
#[test]
fn what_a_framework_gives_to_a_component_is_none_of_the_project() {
    let api = r#"export class Api {
  redirect(path: string) {}
  render(name: string) {}
  commit(name: string) {}
  validate() {}
  reload() {}
}
"#;
    let astro = r#"---
if (Astro.props.a) return Astro.redirect("/a");
const html = await Astro.slots.render("default");
await Astro.locals.users.reload();
---
<p set:html={html} />
"#;
    let vue = r#"<script>
export default { methods: { save() { this.$store.commit("a"); this.$refs.form.validate(); } } };
</script>
<template><p @click="$store.commit('b')">{{ $emit("a") }}</p></template>
"#;
    let files = [("src/api.ts", api), ("src/Page.astro", astro), ("src/Form.vue", vue)];
    assert_eq!(
        links(&files),
        [
            "Form.save calls Api.validate (inferred)",
            "Page calls Api.reload (inferred)",
        ]
    );
}

const SVELTE: (&str, &str) = (
    "package.json",
    r#"{ "devDependencies": { "@sveltejs/kit": "^2.15.0", "svelte": "^5.16.0" } }"#,
);
const SVELTE_ROW: (&str, &str) = (
    "src/lib/Row.svelte",
    r#"<script module>
  export const sizes = { small: 1 };
  export function focus() {}
</script>
<script>
  export let order;
  export function flash() {}
</script>
<li on:click={flash}><slot {order}/></li>
"#,
);
const SVELTE_CART: (&str, &str) = (
    "src/lib/cart.ts",
    r#"import { writable } from "svelte/store";
export const cart = writable([]);
export const theme = { ...writable("light"), toggle() {}, filter() {} };
export function money(cents: number) {}
export function vat(cents: number) {}
"#,
);

#[test]
fn a_component_of_svelte_uses_what_its_scripts_import() {
    let list = r#"<script lang="ts">
  import * as shop from "$lib/cart";
  import { cart as basket, money, theme } from "$lib/cart";
  import Row, { focus, sizes } from "$lib/Row.svelte";
  import { Counter } from "./counter.svelte";
  const counter = new Counter();
  $: open = $basket.filter((order) => order.open);
  function clear() {
    $basket = [];
    theme.toggle();
  }
</script>

{#each open as money}
  <Row order={money} on:click={() => counter.add(sizes.small)}>{money()}</Row>
{:else}
  <button on:click={clear} use:focus>{money(0)} {$theme.filter()}</button>
{/each}
{#await import("./Chart.svelte") then { default: Chart }}<Chart/>{/await}
<Row>{#snippet focus()}{shop.vat(1)}{/snippet}{@render focus()}</Row>
"#;
    let counter = "export class Counter {\n  count = $state(0);\n  add(by = 1) { this.count += by; }\n}\n";
    let files = [
        SVELTE,
        SVELTE_ROW,
        SVELTE_CART,
        ("src/routes/List.svelte", list),
        ("src/routes/Chart.svelte", "<svg/>\n"),
        ("src/routes/counter.svelte.ts", counter),
    ];
    assert_eq!(
        links(&files),
        [
            "List calls Counter",
            "List calls Counter.add",
            "List calls Row",
            "List calls money",
            "List calls vat",
            "List uses Chart",
            "List uses List.clear",
            "List uses Row",
            "List uses cart",
            "List uses focus",
            "List uses sizes",
            "List uses theme",
            "List.clear calls theme.toggle",
            "List.clear uses cart",
            "List.clear uses theme",
            "Row uses Row.flash",
        ]
    );
}

#[test]
fn a_page_of_sveltekit_leads_to_what_loads_its_data() {
    let page = r#"<script lang="ts">
  let { data } = $props();
</script>
<form method="POST" action="?/create">{data.id}<button formaction="?/remove">x</button></form>
<form method="POST" action="?/mark-all"></form>
"#;
    let server = r#"import { create, load as loadOrders } from "$lib/orders";
export const load = async () => loadOrders();
export const actions = {
  create,
  remove: async () => {},
  "mark-all": () => {},
} satisfies Actions;
"#;
    let of = |page: &str| -> Vec<String> {
        let files = [
            SVELTE,
            (
                "src/lib/orders.ts",
                "export function create() {}\nexport function load() {}\n",
            ),
            ("src/routes/orders/+page.svelte", page),
            ("src/routes/orders/+page.server.ts", server),
            (
                "src/routes/orders/+page.ts",
                "export const load = ({ data }) => data;\n",
            ),
            // Another page, and one without a file beside it.
            ("src/routes/+page.server.ts", "export const load = () => {};\n"),
            ("src/routes/about/+page.svelte", page),
        ];
        links(&files).into_iter().filter(|link| link.starts_with('+')).collect()
    };
    assert_eq!(
        of(page),
        [
            // An action whose name is no name of TypeScript has no symbol of its own.
            "+page uses actions",
            "+page uses actions.remove",
            "+page uses create",
            "+page uses load",
            "+page uses load",
        ]
    );
    let other = "<form method=\"POST\"/>\n";
    assert_eq!(of(other), ["+page uses actions"]);
}
