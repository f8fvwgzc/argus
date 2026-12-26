use super::*;

/// What the markup of a template is read as, with single blanks.
fn template(markup: &str) -> String {
    let src = format!("<template>{markup}</template>");
    assert!(!has_error("A.vue", &src), "{}", read_as("A.vue", &src));
    code_of("A.vue", &src)
}

#[test]
fn the_code_of_a_template_stays_at_its_place() {
    let src = r#"<script setup lang="ts">
import OrderCard from "./OrderCard.vue";
const cart = useCart();
</script>

<template>
  <!-- <OldCard @click="old()"/> -->
  <h1 class="title">Orders {{ count(orders) }}</h1>
  <order-card
    v-for="order in orders"
    :key="order.id"
    :order="order" @open="open(order.id)"
  >
    <template #footer="{ total }">{{ total }}</template>
  </order-card>
</template>

<style>
h1 { color: red }
</style>
"#;
    let read = r#"                       ;
import OrderCard from "./OrderCard.vue";
const cart = useCart();
{}



  ;                ;       ;( count(orders) );
  {OrderCard
    ;let   order ;( orders)
        ;(order.id)
          ;(order)      ;(open(order.id))
  ;
    {        ;let      { total };;;( total );}
  }





"#;
    assert_eq!(read_as("Orders.vue", src), read);
}

/// Each markup, and what it is read as in a template.
fn is_read_as(expected: &[(&str, &str)]) {
    for (markup, code) in expected {
        assert_eq!(&template(markup), code, "{markup}");
    }
}

#[test]
fn an_element_that_gives_names_is_a_block() {
    is_read_as(&[
        ("<li v-for=\"n in 10\" />", "{ ;let n ;( 10) }"),
        ("<li v-for='x in xs'></li>", "{ ;let x ;( xs);}"),
        (
            "<li v-for=\"(value, key, i) of map\"/>",
            "{ ;let value, key, i ;( map)}",
        ),
        (
            "<li v-for=\"{ a, b: [c] } of rows('x in y')\"/>",
            "{ ;let { a, b: [c] } ;( rows('x in y'))}",
        ),
        ("<Row #top /><Row #a=\"{ b }\"/>", "{Row; } {Row;let { b };}"),
        ("<Row :a=\"b\" #c=\"{ d }\"/>", "{Row; ;(b);let { d };}"),
        ("<Row v-slot=\"row\">{{ row }}</Row>", "{Row;let row;;;( row );}"),
        ("<Row v-slot:a=\"{ b = 1, ...c }\"/>", "{Row;let { b = 1, ...c };}"),
        // What has no end tag ends with what it is in.
        (
            "<ul><li v-for=\"a in b\"><li v-for=\"c in d\">{{ c }}</ul>{{ e }}",
            "; ;{ ;let a ;( b);{ ;let c ;( d);;( c );}} ;( e );",
        ),
        (
            "<img v-for=\"a in b\"><p v-for=\"c in d\">{{ a }}",
            "{ ;let a ;( b)}{ ;let c ;( d);;( a );}",
        ),
    ]);
}

#[test]
fn the_value_of_a_directive_is_code() {
    is_read_as(&[
        (
            "<b v-if=\"a\" v-else :c=\"d\" v-bind:e.sync=\"f\"/>",
            "; ;(a) ;(d) ;(f);",
        ),
        (
            "<b :class=\"[a, { b: c }]\" :[d]=\"e\" v-model='f'/>",
            "; ;([a, { b: c }]) ;(e) ;(f);",
        ),
        (
            "<b @a=\"b\" v-on:c=\"d()\" v-on=\"{ e: f }\" @[g]=\"h\"/>",
            "; ;(b) ;(d()) ;({ e: f }) ;(h);",
        ),
        (
            "<b @a=\"b(); c()\" @d=\"if (e) f()\" @g @h=\"\"/>",
            "; ;{b(); c()} ;{if (e) f()} ;",
        ),
        (
            "<b @a=\"async () => { await b(); }\"/>",
            "; ;(async () => { await b(); });",
        ),
        (
            "<b @a=\"c = 1\" @b='emit(\"x\")' :d=\"/* e */ f\"/>",
            "; ;(c = 1) ;(emit(\"x\")) ;(/* e */ f);",
        ),
        ("<b a=\"b\" c={d} href=/e/f title=\"{{ g }}\"/>", "; ;"),
        ("{{ { a: 1 } }}{{ }}{{ `}` }}", ";( { a: 1 } ); ;( `}` );"),
    ]);
}

#[test]
fn what_is_no_code_is_left_out() {
    is_read_as(&[
        ("<!-- {{ a }} <Row/> -->{{ b }}", ";( b );"),
        ("<pre v-pre>{{ a }}<Row :b=\"c\"/><pre></pre></pre>{{ d }}", ";( d );"),
        ("<Row v-pre :a=\"b\"/>{{ c }}", ";( c );"),
        (
            "<script>a()</script><style>b { c: d }</style>{{ e }}",
            "; ; ; ; ;( e );",
        ),
        ("a < b && c > d <3 <- {{ e }}", ";( e );"),
        ("</p>{{ a }}</div>", ";( a );"),
    ]);
}

#[test]
fn markup_that_is_not_understood_costs_only_itself() {
    is_read_as(&[
        ("{{ a( }}{{ b }}", ";( b );"),
        ("{{ a b }}<p @c=\"d e\" :f=\"g\"/>", "; ;(g);"),
        ("<p :a=\"b &amp;&amp; c\" :d=\"e\"/>", "; ;(e);"),
        (
            "<p v-for=\"a\"><p v-for=\"in b\"/><p v-for=\"c inn d\"/></p>{{ e }}",
            "{ ;{ } { } } ;( e );",
        ),
        ("<p v-for=\"a b in c\">{{ d }}</p>", "{ ;;( d );}"),
        ("<Row #a=\"b c\">{{ d }}</Row>", "{Row; ;;( d );}"),
        ("{{ a }}{{ b", ";( a );"),
        ("{{ a }}<p :b=\"c", ";( a );"),
        ("<é/><Row.é/><a.b/>{{ c }}", ";Row.é; ;a.b; ;( c );"),
    ]);
}

#[test]
fn a_component_has_the_name_that_the_script_has_for_it() {
    let code = |tag: &str| {
        let src = format!(
            "<template><{tag}/></template>\n<script>\nimport {{ OrderCard, menuItem, Label, Form }}\n</script>"
        );
        let read = code_of("A.vue", &src);
        read.lines().next().unwrap().trim_matches([';', ' ']).to_string()
    };
    for (tag, name) in [
        ("OrderCard", "OrderCard"),
        ("order-card", "OrderCard"),
        ("orderCard", "OrderCard"),
        ("menu-item", "menuItem"),
        ("MenuItem", "MenuItem"),
        ("Form.Field", "Form.Field"),
        ("Label", "Label"),
        // One of HTML, of SVG or of the library.
        ("label", ""),
        ("clipPath", ""),
        ("feBlend", ""),
        ("svg:rect", ""),
        ("router-link", ""),
        ("KeepAlive", ""),
        ("component", ""),
        // Another file can make it known everywhere.
        ("base-button", "BaseButton"),
    ] {
        assert_eq!(code(tag), name, "{tag}");
    }
}

#[test]
fn the_scripts_stand_anywhere_in_the_file() {
    let read = |src: &str| {
        let script = script("A.vue", src.as_bytes()).unwrap();
        let parts = script.notes.scripts.iter();
        let parts: Vec<(&str, Top)> = parts.map(|p| (src[p.range.clone()].trim(), p.top)).collect();
        (
            parts
                .into_iter()
                .map(|(code, top)| format!("{top:?} {code}"))
                .collect::<Vec<_>>(),
            script.is_typed,
        )
    };
    let both = "<script lang=\"ts\">\nexport const a = 1\n</script>\n<script setup lang=\"ts\">b()</script>\n";
    let is = |parts: &[&str]| parts.iter().map(|p| p.to_string()).collect::<Vec<_>>();
    assert_eq!(read(both), (is(&["Module export const a = 1", "Component b()"]), true));
    let turned =
        "<script setup>b()</script><template><p/></template><SCRIPT></SCRIPT><script>export default {}</script>";
    assert_eq!(
        read(turned),
        (is(&["Component b()", "Module export default {}"]), false)
    );
    // A text with the end tag in it ends the script, as it does for Vue.
    let cut = "<script setup>const end = '<\\/script>'; b('</script>')</script>";
    assert_eq!(read(cut), (is(&["Component const end = '<\\/script>'; b('"]), false));
    assert_eq!(read("<script setup>\nb()"), (is(&["Component b()"]), false));
    // Blocks of other tools say nothing.
    assert_eq!(
        read("<docs>\n<script>a()</script>\n</docs><template lang=\"pug\">\np {{ a }}\n</template>"),
        (is(&[]), false)
    );
}

#[test]
fn a_template_ends_where_a_script_starts_a_line() {
    let src = "<template>\n<ul>\n<li v-for=\"a in b\">{{ c }}\n<p :d=\"e\n<script setup>\nf()\n</script>\n";
    assert_eq!(code_of("A.vue", src), "; ;\n;\nf()\n{}");
}

/// However much is broken in front of it.
#[test]
fn a_script_is_read_behind_all_markup() {
    for broken in [
        "<template><p :a=\"b\n",
        "<template\n",
        "<!-- \n",
        "<docs>\n",
        "<a b='\n",
    ] {
        let src = format!("{}\n<script setup>\nf()\n</script>\n", broken.repeat(80));
        assert!(code_of("A.vue", &src).ends_with("f()\n{}"), "{broken}");
    }
}

#[test]
fn a_script_of_another_file_is_an_import() {
    let src = "<script lang=\"ts\" src=\"./order.ts\"></script>\n<script src='./b.js'/>\n";
    assert_eq!(code_of("A.vue", src), "import \"./order.ts\";;\nimport './b.js';");
}

#[test]
fn a_file_without_script_and_markup_is_no_component() {
    let component = |src: &str| script("src/order-card.vue", src.as_bytes()).unwrap().notes.component;
    assert_eq!(component("<style>\n.a { color: red }\n</style>\n"), None);
    assert_eq!(component(""), None);
    assert_eq!(component("<template><p/></template>"), Some("OrderCard".to_string()));
    assert_eq!(component("<script>\n</script>"), Some("OrderCard".to_string()));
}

#[test]
fn line_ends_of_windows_and_other_signs_stay_where_they_are() {
    let src = "<template>\r\n  <p :title=\"a\">\u{1f44b}\u{1f3fd} {{ b(\"\u{1f389}\") }}</p>\r\n</template>\r\n<script>\r\nc()\r\n</script>";
    let script = script("A.vue", src.as_bytes()).unwrap();
    let text = String::from_utf8(script.text).unwrap();
    let place = |code: &str| (src.find(code), text.find(code));
    for code in ["a", "b(\"\u{1f389}\")", "c()"] {
        let (written, read) = place(code);
        assert!(read.is_some(), "{code}");
        assert_eq!(written.filter(|_| code != "a"), read.filter(|_| code != "a"), "{code}");
    }
    assert_eq!(text.matches("\r\n").count(), 5);
}
