use super::*;

/// What some markup is read as beside a script of TypeScript, with single blanks.
fn markup(markup: &str) -> String {
    let src = format!("{markup}<script lang=\"ts\"></script>");
    assert!(!has_error("A.svelte", &src), "{}", read_as("A.svelte", &src));
    code_of("A.svelte", &src).trim_end_matches([';', ' ']).to_string()
}

/// Each markup, and what it is read as.
fn is_read_as(expected: &[(&str, &str)]) {
    for (written, code) in expected {
        assert_eq!(&markup(written), code, "{written}");
    }
}

#[test]
fn the_code_of_the_markup_stays_at_its_place() {
    let src = r#"<script lang="ts">
  import Row from './Row.svelte';
  let { orders } = $props();
</script>

<!-- <Old onclick={old}/> -->
<h1 class="title">Orders ({orders.length})</h1>
{#each orders as order, i (order.id)}
  <Row {order} on:open={() => open(order)} label="{i}. order"
    let:total>
    {total}
  </Row>
{:else if x}
  <p>{@html none()}</p>
{/each}

<style>
  h1 { color: red }
</style>
"#;
    let read = r#"                 ;
  import Row from './Row.svelte';
  let { orders } = $props();
{}


;                ;       ;{orders.length}
{let $=orders ,  order, i ;order.id ;
  {Row;{order}        ;(() => open(order))       ;{i}
   ;let total;
   ;{total}
  }
}{        x;
  ; ;{      none()}
}




"#;
    assert_eq!(read_as("Orders.svelte", src), read);
}

#[test]
fn a_block_gives_names_to_what_is_in_it() {
    is_read_as(&[
        ("{#if a}{b}{:else if c}{d}{:else}{e}{/if}", "{ a;{b}}{ c;{d}}{ ;{e}}"),
        ("{#key a.b}{c}{/key}", "{ a.b;{c}}"),
        ("{#each a as b}{b}{:else}{c}{/each}", "{let $=a , b;{b}}{ ;{c}}"),
        (
            "{#each a.rows as { b, c: [d] }, i (b.id)}{d}{/each}",
            "{let $=a.rows , { b, c: [d] }, i ;b.id ;{d}}",
        ),
        (
            "{#each a as B[] as b (f(b))}{b}{/each}",
            "{let $=a as B[] , b ;f(b) ;{b}}",
        ),
        ("{#each { length: 8 }, i}{i}{/each}", "{let $={ length: 8 }, i;{i}}"),
        (
            "{#await a}{b}{:then c}{c}{:catch d}{d}{/await}",
            "{ a;{b}}{ let c;{c}}{ let d;{d}}",
        ),
        ("{#await a() then { b }}{b}{/await}", "{ a() ;let { b };{b}}"),
        ("{#await a catch b}{b}{/await}", "{ a ;let b;{b}}"),
        ("{#await a then}{b}{/await}", "{ a ; ;{b}}"),
        (
            "{#snippet a(b: C, { d })}{b}{/snippet}",
            ";function a(b: C, { d }){{b}}",
        ),
        // What is named in an element is known only there.
        (
            "<A>{a}{#snippet b()}{c}{/snippet}{@render b()}</A>{b}",
            "{A;{a};function b(){{c}} ;{ b()}} ;{b}",
        ),
        ("<p>{#if a}{@const b = c}{b}{/if}</p>", "; ;{ a;; const b = c;{b}}"),
        ("<p>{let a = b}{a}</p>{a}", "{ ;;let a = b;{a}} ;{a}"),
        (
            "{#each a as b}{#each b as c}{c}{/each}{/each}",
            "{let $=a , b;{let $=b , c;{c}} }",
        ),
    ]);
}

#[test]
fn what_stands_in_braces_is_code() {
    is_read_as(&[
        ("{a}{ b ? c : d }{`${e}`}", "{a}{ b ? c : d }{`${e}`}"),
        ("{@render a()}{@html b}{@debug c, d}", "{ a()}{ b}{ c, d}"),
        ("{@const a = b}{const c = d}{a}", "; const a = b;;const c = d;{a}"),
        ("<A {b} {...c} {@attach d(e)}/>", ";A;{b};{ c};{ d(e)}"),
        (
            "<b c={d} e=\"{f}\" g='h {i} {j}' k=l{m} />",
            "; ;(d) ;{f} ;{i};{j} ;{m}",
        ),
        ("<b c={{ d: e }} f={`}`} g={h as I}/>", "; ;({ d: e }) ;(`}`) ;(h as I)"),
        ("<b c=\"{'}'}\" d={/}/.test(e)}/>", "; ;{'}'} ;(/}/.test(e))"),
    ]);
}

#[test]
fn a_directive_names_a_function_or_a_name() {
    is_read_as(&[
        (
            "<b use:a use:b.c={d} transition:e|global in:f={{ y: 1 }}/>",
            "; ;a; ;;b.c;(d) ;e; ;;f;({ y: 1 })",
        ),
        (
            "<b on:c on:d={e} on:f|once={g} onclick={h} {onkeydown}/>",
            "; ;(e) ;(g) ;(h);{onkeydown}",
        ),
        (
            "<b bind:c bind:d={e.f} class:g class:h={i} style:--j={k}/>",
            "; ;(e.f) ;(i) ;(k)",
        ),
        (
            "<A let:b let:c={d} let:e={{ f }}>{b}{d}{f}</A>{b}",
            "{A;let b;let d;;let { f };;{b}{d}{f}} ;{b}",
        ),
        ("<A let:b/>{b}", "{A;let b};{b}"),
    ]);
}

#[test]
fn a_component_has_a_capital_or_a_dot() {
    is_read_as(&[
        ("<Row/><Row.Cell></Row.Cell><row.icon/>", ";Row; ;Row.Cell; ;row.icon"),
        ("<row/><my-row a={b}/><slot name=\"c\">{d}</slot>", "; ; ; ;(b); ; ;{d}"),
        ("<svelte:self a={b}/><svelte:component this={C}/>", "; ;(b); ; ;(C)"),
        ("<svelte:head>{a}</svelte:head><svelte:options tag=\"b\"/>", "; ;{a}"),
    ]);
}

#[test]
fn what_is_no_code_is_left_out() {
    is_read_as(&[
        ("<p title=\"a > b\">it's {c} it's</p>{d}", "; ; ;{c} ;{d}"),
        ("{}{ }{a b}{/* c */}{d}", "; {/* c */}{d}"),
        ("<!-- {a} --><p/><!-- {b} <C/> -->{c}", "/* {a} */; ; ;{c}"),
        ("<style>a { b: c }</style>{d}", ";{d}"),
        ("<svelte:head><script>a({b})</script></svelte:head>{c}", "; ; ;{c}"),
        ("<p>{a}<br>{b}<img c={d}></p>", "; ;{a}; ;{b}; ;(d)"),
    ]);
}

#[test]
fn markup_that_is_not_understood_costs_only_itself() {
    is_read_as(&[
        ("{/if}{:else}{a}", ";{a}"),
        (
            "<ul>{#each a as b}<li>{b}{/each}</ul>{c}",
            "; ;{let $=a , b;; ;{b}} ;{c}",
        ),
        ("{#if a}<b>{c}{:else}{d}{/if}</b>{e}", "{ a;; ;{c}}{ ;{d}} ;{e}"),
        ("{a}<b c={d", "{a}"),
        ("{a}{#if b}{c}", "{a}"),
        ("{#x a}{b}{/x}", "{ a;{b}}"),
        ("{@const a b}{c}", "{c}"),
    ]);
    // A script that starts a line begins anew.
    let src = "{#if a}\n<ul b={c}>{d}\n<p e={f\n<script>\ng({ h })\n</script>\n{i}\n";
    assert_eq!(code_of("A.svelte", src), ";\ng({ h })\n{}\n{i}");
}

/// However much is broken in front of it.
#[test]
fn a_script_is_read_behind_all_markup() {
    for broken in [
        "<p a={b\n",
        "{#if a",
        "<!-- \n",
        "</p\n",
        "<a b='\n",
        "{#if a}<style>\n",
    ] {
        let src = format!("{}\n<script>\nf()\n</script>\n", broken.repeat(80));
        assert!(code_of("A.svelte", &src).ends_with("f()\n{}"), "{broken}");
    }
}

#[test]
fn a_script_is_the_top_of_the_file_or_the_inside_of_the_component() {
    let scripts = |src: &str| {
        let script = script("A.svelte", src.as_bytes()).unwrap();
        let of = |part: &Part| (src[part.range.clone()].to_string(), part.top);
        (script.notes.scripts.iter().map(of).collect::<Vec<_>>(), script.is_typed)
    };
    let is = |parts: &[(&str, Top)]| {
        parts
            .iter()
            .map(|(text, top)| (text.to_string(), *top))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        scripts("<script module lang=\"ts\">a()</script>\n<p/><script>b()</script>"),
        (is(&[("a()", Top::Module), ("b()", Top::Instance)]), true)
    );
    assert_eq!(
        scripts("<script>a()</script><script context=\"module\">b()</script>"),
        (is(&[("a()", Top::Instance), ("b()", Top::Module)]), false)
    );
    // One in the markup is only a script of the page.
    assert_eq!(scripts("<div><script>a()</script></div>"), (is(&[]), false));
    assert_eq!(
        scripts("<script lang='ts'>\nconst a = \"</script>\";"),
        (is(&[("\nconst a = \"", Top::Instance)]), true)
    );
}

/// The code of a script, with `^` in front of each name that is a store.
fn stores(code: &str) -> String {
    let src = format!("<script>{code}</script>");
    let script = script("A.svelte", src.as_bytes()).unwrap();
    let mut places: Vec<usize> = script.notes.stores.iter().copied().collect();
    places.sort_unstable();
    let mut text = String::from_utf8(script.text).unwrap();
    for at in places {
        text.replace_range(at - 1..at, "^");
    }
    let code = text.trim().trim_start_matches(';').trim_end_matches(['{', '}', ';']);
    code.to_string()
}

#[test]
fn a_name_with_a_dollar_is_what_a_store_holds() {
    for (code, read) in [
        ("import { a } from 'b'; c($a)", "import { a } from 'b'; c(^a)"),
        ("let a; $a.b = $a + { $a }.c", "let a; ^a.b = ^a + { ^a }.c"),
        // No name of the script, a word of Svelte, and a text.
        ("let a; $b + $$props.a + '$a'", "let a; $b + $$props.a + '$a'"),
        (
            "let state = $state(0), derived = $derived(state)",
            "let state = $state(0), derived = $derived(state)",
        ),
        ("let a; $: b = `${$a}`; f.$a", "let a; $: b = `${^a}`; f.$a"),
    ] {
        assert_eq!(stores(code), read, "{code}");
    }
}

#[test]
fn the_forms_of_a_page_name_its_actions() {
    let actions = |markup: &str| {
        let script = script("+page.svelte", markup.as_bytes()).unwrap();
        let names = script.notes.actions.into_iter().map(|(_, name)| name);
        names.collect::<Vec<_>>()
    };
    for (markup, names) in [
        ("<form method=\"POST\" action=\"?/create\"/>", ["create"].as_slice()),
        ("<form method=post action='?/mark-all&a={b}'/>", &["mark-all"]),
        ("<form action={`?/create`}/>", &["create"]),
        ("<button formaction=\"?/remove\"/>", &["remove"]),
        ("<form method=\"POST\"/>", &["default"]),
        ("<form/><form method=\"GET\"/><a action=\"?/create\"/>", &[]),
        ("<form method=\"POST\" action=\"/orders?/create\"/>", &[]),
        ("<form method=\"POST\" action=\"?/{name}\"/>", &[]),
    ] {
        assert_eq!(actions(markup), names, "{markup}");
    }
}

#[test]
fn line_ends_of_windows_and_other_signs_stay_where_they_are() {
    let src =
        "<script>\r\nimport a from 'b';\r\n</script>\r\n<p title=\"\u{1f44b} {$a}\">\u{1f389}{c('\u{1f389}')}</p>\r\n\
        {#each\r\n  $a as b\r\n}{b}{/each}";
    let read = read_as("A.svelte", src);
    let line = |code: &str| read.lines().position(|line| line.contains(code));
    let written = |code: &str| src.lines().position(|line| line.contains(code));
    for code in ["import a from 'b';", "c('\u{1f389}')", "{b}"] {
        assert!(line(code).is_some() && line(code) == written(code), "{code}");
    }
    assert!(read.ends_with("{let $\n = a ,  b\n;{b}}\n"), "{read}");
}
