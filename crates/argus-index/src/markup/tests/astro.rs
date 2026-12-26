use super::*;

/// What some markup is read as, with single blanks.
fn markup(markup: &str) -> String {
    assert!(!has_error("A.astro", markup), "{}", read_as("A.astro", markup));
    code_of("A.astro", markup).trim_end_matches([';', ' ']).to_string()
}

/// Each markup, and what it is read as.
fn is_read_as(expected: &[(&str, &str)]) {
    for (written, code) in expected {
        assert_eq!(&markup(written), code, "{written}");
    }
}

#[test]
fn the_code_of_the_markup_stays_at_its_place() {
    let src = r#"---
import Base from '../layouts/Base.astro';
const { orders } = Astro.props;
if (!orders) return Astro.redirect('/');
---

<!-- <Old onclick={old}/> -->
<Base title="Orders" client:load {...rest}>
  <h1 class:list={['a', { b }]}>Orders ({orders.length})</h1>
  {
    orders.map((order) => (
      <Row {order} href={`/orders/${order.id}`} client:visible>
        {isNew(order) ? <b>it's new</b> : <Old {...order} />}
      </Row>
    ))
  }
</Base>

<style>
  h1 { color: red }
</style>
"#;
    let read = r#"  ;
import Base from '../layouts/Base.astro';
const { orders } = Astro.props;
if (!orders) return Astro.redirect('/');
{}


;Base;                          ;{   rest};
  ;             ;(['a', { b }]);       ;{orders.length}
 ;{
    orders.map((order) => (
      [Row ,order       ,`/orders/${order.id}`
        ,isNew(order) ? [             ] : [Old ,...order   ]
           ]
    ))
  }


;     ;


"#;
    assert_eq!(read_as("Orders.astro", src), read);
}

#[test]
fn markup_in_code_is_an_array() {
    is_read_as(&[
        ("{a && <b/>}{a ? <B/> : <C d/>}", "{a && [ ]}{a ? [B ] : [C ]}"),
        (
            "{a.map((b) => (<><hr/><B {b} {...c} d={e}>f's {g} (h <i>{i}</i></B></>))}",
            "{a.map((b) => ([ ,B ,b ,...c ,e ,g ,i ]))}",
        ),
        (
            "{a.map((b) => b.map((c) => <A>{c.map((d) => <B e={d}/>)}</A>))}",
            "{a.map((b) => b.map((c) => [A ,c.map((d) => [B ,d ]) ]))}",
        ),
        (
            "{a.map((b) => { const c = b; return <A b={c}/>; })}",
            "{a.map((b) => { const c = b; return [A ,c ]; })}",
        ),
        // Elements beside each other, also behind one that has no end.
        ("{a && <A/> <B/>}", "{a && [A ,B ]}"),
        ("{a && (<p><img src={b}><br><A/></p>)}", "{a && ([ ,b ,A ])}"),
        ("{a && <A b=\"{c}\" d=`e ${f}` g />}", "{a && [A ,`e ${f}` ]}"),
        ("{a && <!-- <B/> --> <A>{/* <B/> */}</A>}", "{a && [ ,A ,/* <B/> */ ]}"),
        (
            "{a && <p><script>b()</script><i is:raw>{c}</i></p>}{d}",
            "{a && [ ]}{d}",
        ),
        // What is no markup.
        ("{a < b && c > d}{a<B>(c)}", "{a < b && c > d}{a<B>(c)}"),
        (
            "{'<A/>'}{`<A>${b}</A>`}{/<a>/.test(b)}",
            "{'<A/>'}{`<A>${b}</A>`}{/<a>/.test(b)}",
        ),
    ]);
}

#[test]
fn what_stands_in_a_tag_in_braces_is_code() {
    is_read_as(&[
        (
            "<a b={c} {d} {...e} f=\"{g}\" h=`i ${j}` k/>",
            "; ;(c);{d};{ e} ;`i ${j}`",
        ),
        (
            "<a b={() => c(d)} e={{ f: g }} set:html={h} i={} {...}/>",
            "; ;(() => c(d)) ;({ f: g }) ;(h) ;{ }",
        ),
        ("<A><B slot=\"c\"/>{(d) => <E f={d}/>}</A>", ";A;;B; ;;{(d) => [E ,d ]}"),
        // What is given to a component can be markup.
        ("<A b={<B c={d}/>}/>", ";A; ;([B ,d ])"),
        ("<slot name=\"a\">{b}</slot>", "; ;{b}"),
    ]);
}

#[test]
fn a_component_has_a_capital_or_a_dot() {
    is_read_as(&[
        ("<Row/><Row.Cell></Row.Cell><row.icon/>", ";Row; ;Row.Cell; ;row.icon"),
        ("<row/><my-row/><My-Row/><a:b/>{c}", "; ; ; ; ; ; ; ;;{c}"),
        (
            "<Fragment set:html={a}/><Astro.self/>{<Fragment/>}",
            "; ;(a); ; ;;{[ ]}",
        ),
    ]);
}

#[test]
fn what_is_no_code_is_left_out() {
    is_read_as(&[
        ("<p title=\"a > b\">it's a < b {c} it's</p>{d}", "; ; ;{c} ;{d}"),
        ("{}{ }{a b}{/* c */}{d}", "; {/* c */}{d}"),
        ("<!-- {a} --><p/><!-- {b} <C/> -->{c}", "/* {a} */; ; ;{c}"),
        ("<style define:vars={{ a }}>b { c: {d} }</style>{e}", "; ;({ a }); ;{e}"),
        ("<pre is:raw>{a}<B/></pre>{c}", "; ; ;{c}"),
        ("<A is:raw>{a}<B/></A>{c}", ";A; ; ;{c}"),
    ]);
}

#[test]
fn markup_that_is_not_understood_costs_only_itself() {
    is_read_as(&[
        ("{a.map((b) => <li>{b}<p>c</li>)}{d}", "{a.map((b) => [ ,b ])}{d}"),
        ("{a.map((b) => <A/>}{c}", ";A; ;{c}"),
        ("{a &&}{a b}{c}", "{c}"),
        ("{a.map((b) => <A b={c d}/>)}{e}", "{e}"),
        ("{a}<b c={d", "{a}"),
        ("</p>{a}{", ";{a}"),
    ]);
    // Nobody writes code in markup in code so deep. It is left out, and ends nothing.
    let deep = |levels: usize| format!("{}a{}{{b}}", "{<A>".repeat(levels), "</A>}".repeat(levels));
    assert!(markup(&deep(60)).ends_with("{b}"));
    markup(&deep(20_000));
}

/// The code of the frontmatter, and what the rest of the file is read as.
fn frontmatter(src: &str) -> (String, String) {
    let script = script("A.astro", src.as_bytes()).unwrap();
    let Some(part) = script.notes.scripts.first() else {
        return (String::new(), code_of("A.astro", src));
    };
    assert_eq!(part.top, Top::Component);
    let rest = String::from_utf8(script.text[part.range.end..].to_vec()).unwrap();
    let words: Vec<&str> = rest.split_whitespace().collect();
    (src[part.range.clone()].to_string(), words.join(" "))
}

#[test]
fn the_frontmatter_ends_at_a_line_of_its_own() {
    for (src, code, rest) in [
        ("---\na\n---\n{b}", "\na\n", "{} {b}"),
        ("---\n---\n{b}", "\n", "; {b}"),
        // Something can stand in front of it, and behind its end.
        ("\u{feff}\n<!-- c -->\n---\na\n  ---{b}", "\na\n  ", "{};{b}"),
        // The sign can be a part of the code.
        ("---\na(`\n---\n`)\n---\n{b}", "\na(`\n---\n`)\n", "{} {b}"),
        ("---\n/*\n---\n*/\n---\n{b}", "\n/*\n---\n*/\n", "{} {b}"),
        ("---\nlet a = 1; a--- 1\n---\n{b}", "\nlet a = 1; a--- 1\n", "{} {b}"),
        // It has no end, or a text in it has none.
        ("---\na\n<p>{b}</p>", "\na", "; ;{b}"),
        ("---\na", "\na", ""),
        ("---\na = '\n---\n{b}", "\na = '\n", "{} {b}"),
        // It is none in the markup.
        ("<p>\n---\n{b}", "", "; ;\n{b}"),
    ] {
        assert_eq!(frontmatter(src), (code.to_string(), rest.to_string()), "{src}");
    }
}

#[test]
fn a_script_of_the_page_has_names_of_its_own() {
    is_read_as(&[
        (
            "<script>import a from 'b'; a()</script>{c}",
            "{ ;import a from 'b'; a(); } ;{c}",
        ),
        ("<script is:inline type=\"module\">\na()\n</script>", "{ ;\na()\n{}}"),
        (
            "<script define:vars={{ a, b: c }}>a()</script>",
            "{ ;({ a, b: c });a(); }",
        ),
        ("<script src=\"./a.ts\"></script>{b}", "import \"./a.ts\"; ;{b}"),
        ("<p><script src='./a.ts' /></p>{b}", "; ;import './a.ts';; ;{b}"),
        ("<script src={a}>b()</script>", "; ;(a)"),
        ("<script></script>{a}", "; ; ;{a}"),
        (
            "<script type=\"application/ld+json\">{ \"a\": b() }</script>{c}",
            "; ; ;{c}",
        ),
        ("<script type=\"application/json\" set:html={a(b)}/>", "; ;(a(b))"),
    ]);
    // One that starts a line is found behind all that is broken.
    for broken in ["<p a={b\n", "{a.map(\n", "<!-- \n", "<a b='\n"] {
        let src = format!("---\n---\n{}\n<script>\nf()\n</script>\n", broken.repeat(80));
        assert!(code_of("A.astro", &src).ends_with("{ ;\nf()\n{}}"), "{broken}");
    }
}

#[test]
fn line_ends_of_windows_and_other_signs_stay_where_they_are() {
    let src = "---\r\nimport a from 'b';\r\nconst c = '\u{1f389}'\r\n---\r\n<p title=\"\u{1f44b}\">\u{1f389}{a('\u{1f389}')}</p>\r\n\
        {c\r\n  .map((d) =>\r\n    <b>\u{1f44b}\r\n{e(d)}</b>)}\r\n";
    let read = read_as("A.astro", src);
    let line = |code: &str| read.lines().position(|line| line.contains(code));
    let written = |code: &str| src.lines().position(|line| line.contains(code));
    for code in [
        "import a from 'b';",
        "const c = '\u{1f389}'",
        "a('\u{1f389}')",
        "  .map((d) =>",
        "e(d)",
    ] {
        assert!(line(code).is_some() && line(code) == written(code), "{code}");
    }
    assert!(!has_error("A.astro", src));
}
