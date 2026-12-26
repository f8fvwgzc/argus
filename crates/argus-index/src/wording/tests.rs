use super::*;
use crate::parse_file;

/// The functions of a file by name, each with its wording.
fn read(path: &str, src: &str) -> Vec<(String, Option<Wording>)> {
    let parsed = parse_file(path, "svc", src.as_bytes(), "h").unwrap().unwrap();
    let functions: Vec<&SymbolRec> = parsed
        .symbols
        .iter()
        .filter(|s| matches!(s.kind.as_str(), kind::FUNCTION | kind::METHOD))
        .collect();
    let read = wording(path, src.as_bytes(), &functions);
    functions.iter().map(|f| f.name.clone()).zip(read).collect()
}

/// The wordings of the functions of a file, by name.
fn of(path: &str, src: &str) -> Vec<(String, Wording)> {
    let found = |(name, w): (String, Option<Wording>)| {
        let w = w.unwrap_or_else(|| panic!("{name} of {path} was not found"));
        (name, w)
    };
    read(path, src).into_iter().map(found).collect()
}

fn one(path: &str, src: &str) -> Wording {
    let mut all = of(path, src);
    assert_eq!(all.len(), 1, "{:?}", all.iter().map(|a| &a.0).collect::<Vec<_>>());
    all.remove(0).1
}

/// The words as one line: `v` for a local name, quotes around a text.
fn line(w: &Wording) -> String {
    let word = |w: &Word| match w {
        Word::Local(_) => "v".to_string(),
        Word::Own => "OWN".to_string(),
        Word::Name(s) | Word::Number(s) | Word::Sign(s) => s.clone(),
        Word::Text(s) => format!("'{s}'"),
        Word::Quiet(s) => format!("~{s}"),
    };
    w.words.iter().map(word).collect::<Vec<_>>().join(" ")
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

#[test]
fn a_rust_function_keeps_what_it_calls_and_loses_what_it_names_itself() {
    let w = one(
        "src/a.rs",
        "/// Adds up.\npub fn total(rows: &[Row], limit: u32) -> Option<Sum> {\n    // the first ones\n    \
         let mut sum = 0;\n    for row in rows.iter().take(limit) {\n        sum += row.price * 1_000u64;\n    }\n    \
         println!(\"{sum}\");\n    Some(total(sum)?)\n}\n",
    );
    assert_eq!(
        line(&w),
        "v = 0 for v in v . iter . take v v += v . price * 1000 println ! '{sum}' Some OWN v ~?"
    );
    assert_eq!(w.parameters, ["rows", "limit"]);
    assert_eq!(w.types, set(&["Option", "Row", "Sum", "u32"]));
    assert_eq!(w.macros, set(&["println"]));
    assert!(w.comments.contains("Adds up.") && w.comments.contains("the first ones"));
    assert_eq!(w.reach, Reach::Package);
    assert!(!w.uses_self && !w.named_by_others && !w.conditional);
}

#[test]
fn rust_says_where_a_name_is_not_the_authors_choice() {
    let src = "struct A;\nimpl Show for A {\n    fn show(&self) -> u32 {\n        self.x\n    }\n}\n\
               impl A {\n    pub(super) fn own(&self) -> u32 {\n        self.x\n    }\n}\n\
               #[cfg(unix)]\nfn place() -> u32 {\n    1\n}\n#[cfg(test)]\nmod tests {\n    fn help() -> u32 {\n        2\n    }\n}\n";
    let all = of("src/a.rs", src);
    let by = |name: &str| &all.iter().find(|a| a.0 == name).unwrap().1;
    assert!(by("show").named_by_others && by("show").uses_self);
    assert!(!by("own").named_by_others && by("own").uses_self);
    assert_eq!(by("own").reach, Reach::File);
    assert!(by("own").needs_object && !by("place").needs_object);
    assert!(by("place").conditional && by("help").conditional && !by("own").conditional);
}

#[test]
fn a_component_has_its_tags_and_its_texts() {
    let w = one(
        "src/card.tsx",
        "export const Card = ({ title }: Props) => {\n  const label = `${title} of ${shop.name}`;\n  \
         return <Dialog open={false}><b>Are you\n      sure?</b><Button size=\"sm\">{label}</Button></Dialog>;\n};\n",
    );
    assert_eq!(w.tags, set(&["Button", "Dialog"]));
    assert_eq!(w.types, set(&["Props"]));
    let words = line(&w);
    assert!(words.starts_with("v = '{} of {}' ${ title ${ shop . name"), "{words}");
    assert!(
        words.contains("'Are you sure?'") && words.contains("size = 'sm'"),
        "{words}"
    );
    assert_eq!(w.reach, Reach::Package);
}

#[test]
fn typescript_hands_out_what_it_exports() {
    let src = "function a(x: string) {\n  return x.trim();\n}\nfunction b(x: string) {\n  return x.trim();\n}\n\
               export { a };\nexport class C {\n  run(n = 3) {\n    return this.x + n;\n  }\n  private hide() {\n    return 1;\n  }\n}\n";
    let all = of("src/a.ts", src);
    let reach: Vec<(&str, Reach)> = all.iter().map(|(n, w)| (n.as_str(), w.reach)).collect();
    assert_eq!(
        reach,
        [
            ("a", Reach::Package),
            ("b", Reach::File),
            ("run", Reach::Package),
            ("hide", Reach::File)
        ]
    );
    let run = &all[2].1;
    assert!(run.uses_self);
    assert_eq!(run.defaults, ["3"]);
    // A predefined type is a type and no text.
    assert_eq!(all[0].1.types, set(&["string"]));
    assert_eq!(
        of(
            "src/a.js",
            "function a(x) {\n  return x.trim();\n}\nmodule.exports = { a };\n"
        )[0]
        .1
        .reach,
        Reach::Package
    );
}

/// A type named with its package is the same type as without it.
#[test]
fn the_package_in_front_of_a_type_is_no_type() {
    let rust = one(
        "src/a.rs",
        "fn parse(at: i64) -> anyhow::Result<chrono::DateTime<Utc>> {\n    Ok(read(at)?)\n}\n",
    );
    assert_eq!(rust.types, set(&["DateTime", "Result", "Utc", "i64"]));
    let go = one(
        "shop/a.go",
        "package shop\n\nfunc statusOf(c providers.Call) providers.Status {\n\treturn c.Status\n}\n",
    );
    assert_eq!(go.types, set(&["Call", "Status"]));
}

#[test]
fn a_python_function_loses_its_docstring() {
    let w = one(
        "shop/a.py",
        "def _total(rows, limit: int = 20) -> Sum:\n    \"\"\"Adds up, a copy of other.\"\"\"\n    s = 0\n    \
         for row in rows:\n        s += row[\"price\"]\n    self.s = s\n    return f\"{s} of {limit}\"\n",
    );
    assert_eq!(
        line(&w),
        "v = 0 for v in v : v += v [ 'price' ] self . s = v ~return 'f\"{} of {}\"' v v"
    );
    assert!(w.comments.contains("a copy of other"));
    assert_eq!(w.parameters, ["rows", "limit"]);
    assert_eq!(w.defaults, ["20"]);
    assert_eq!(w.types, set(&["Sum", "int"]));
    assert_eq!(w.reach, Reach::File);
}

#[test]
fn a_go_method_uses_its_receiver() {
    let src = "package shop\n\nfunc (c *Cart) Total(limit int) (int, error) {\n\tsum := 0\n\tfor _, row := range c.rows {\n\t\t\
               sum += row.Price\n\t}\n\treturn sum, nil\n}\n\nfunc add(a, b int) int {\n\treturn a + b\n}\n";
    let all = of("shop/a.go", src);
    assert_eq!(
        line(&all[0].1),
        "v := 0 for v v := range self . rows v += v . Price ~return v nil"
    );
    assert!(all[0].1.uses_self && !all[1].1.uses_self);
    assert_eq!((all[0].1.reach, all[1].1.reach), (Reach::Package, Reach::Folder));
    assert_eq!(all[1].1.parameters, ["a", "b"]);
}

#[test]
fn java_kotlin_and_csharp_name_their_members_without_this() {
    let java = of(
        "a/A.java",
        "class A {\n  public int total(List<Row> rows) {\n    int sum = 0;\n    for (Row row : rows) {\n      sum += row.price();\n    }\n    \
         return sum + offset;\n  }\n  private static int twice(int n) {\n    return n * 2;\n  }\n  @Override\n  public String toString() {\n    return name;\n  }\n}\n",
    );
    assert_eq!(
        line(&java[0].1),
        "int v = 0 for Row v : v v += v . price ~return v + offset"
    );
    let uses: Vec<bool> = java.iter().map(|a| a.1.uses_self).collect();
    assert_eq!(uses, [true, false, true]);
    assert!(java[0].1.needs_object && !java[1].1.needs_object);
    assert_eq!(java[1].1.reach, Reach::File);
    assert!(java[2].1.named_by_others && !java[0].1.named_by_others);

    let kotlin = of(
        "a/A.kt",
        "class A {\n  fun total(rows: List<Row>): Int {\n    var sum = 0\n    for (row in rows) {\n      sum += row.price\n    }\n    \
         return sum + offset\n  }\n  private fun twice(n: Int): Int {\n    return n * 2\n  }\n}\n",
    );
    assert!(kotlin[0].1.uses_self && !kotlin[1].1.uses_self, "{kotlin:?}");
    assert_eq!((kotlin[0].1.reach, kotlin[1].1.reach), (Reach::Package, Reach::File));
    assert!(
        line(&kotlin[0].1).starts_with("v = 0 for v in v v += v . price"),
        "{}",
        line(&kotlin[0].1)
    );

    let csharp = of(
        "a/A.cs",
        "class A {\n  public int Total(List<Row> rows) {\n    var sum = 0;\n    foreach (var row in rows) {\n      sum += row.Price;\n    }\n    \
         return Round(sum);\n  }\n  static int Twice(int n) {\n    return n * 2;\n  }\n}\n",
    );
    assert!(csharp[0].1.uses_self && !csharp[1].1.uses_self);
    assert_eq!((csharp[0].1.reach, csharp[1].1.reach), (Reach::Package, Reach::File));
    assert!(
        line(&csharp[0].1).contains("v += v . Price ~return Round v"),
        "{}",
        line(&csharp[0].1)
    );
}

#[test]
fn brackets_that_change_the_result_are_not_lost() {
    let with = one("a.py", "def f(a, b, c):\n    return (a + b) * c\n");
    let without = one("a.py", "def f(a, b, c):\n    return a + b * c\n");
    assert_ne!(with.words, without.words);
}

#[test]
fn scala_binds_names_in_loops_and_lambdas() {
    let body = "for ((a, b) <- rows if a > 1; c = b + 1) {\n      use(rows.map(x => x + c))\n    }";
    let w = one(
        "a.scala",
        &format!("object A {{\n  def total(rows: Rows): Unit = {{\n    {body}\n  }}\n}}\n"),
    );
    let names: Vec<&str> = w
        .words
        .iter()
        .filter_map(|w| match w {
            Word::Name(n) if n.chars().all(char::is_alphabetic) => Some(n.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["use", "map"], "{}", line(&w));
    assert!(w.words.contains(&Word::Sign("+".to_string())), "{}", line(&w));
    let alone = "object A {\n  def total(a: Int): Int = {\n    a + 1\n  }\n}\n";
    assert!(!one("a.scala", alone).uses_self);
}

#[test]
fn php_parameters_have_their_sign() {
    let w = one(
        "a.php",
        "<?php\nfunction total(int $a, $b = 3) {\n  return $a + $b;\n}\n",
    );
    assert_eq!(
        (w.parameters, w.defaults),
        (vec!["$a".to_string(), "$b".to_string()], vec!["3".to_string()])
    );
}

/// A small function of every other language, so that none is left out without a word.
#[test]
fn every_language_with_functions_is_read() {
    let files = [
        ("a.c", "int total(int a, int b) {\n  return a + b * 2;\n}\n"),
        ("a.cpp", "int Cart::total(int a) {\n  return a + rows;\n}\n"),
        ("a.rb", "def total(a)\n  a + 2\nend\n"),
        ("a.php", "<?php\nfunction total($a) {\n  return $a + 2;\n}\n"),
        ("a.swift", "func total(a: Int) -> Int {\n  return a + 2\n}\n"),
        (
            "a.scala",
            "object A {\n  def total(a: Int): Int = {\n    a + 2\n  }\n}\n",
        ),
        ("a.dart", "int total(int a) {\n  return a + 2;\n}\n"),
        ("a.lua", "function total(a)\n  return a + 2\nend\n"),
        ("a.sh", "total() {\n  echo \"$1\" 2\n}\n"),
        ("a.ex", "defmodule A do\n  def total(a) do\n    a + 2\n  end\nend\n"),
        ("a.hs", "total a = a + 2\n"),
        ("a.ml", "let total a = a + 2\n"),
        ("a.zig", "fn total(a: i32) i32 {\n    return a + 2;\n}\n"),
        ("a.jl", "function total(a)\n    a + 2\nend\n"),
        ("a.r", "total <- function(a) {\n  a + 2\n}\n"),
        (
            "a.groovy",
            "class A {\n  int total(int a) {\n    return a + 2\n  }\n}\n",
        ),
        (
            "a.sol",
            "contract A {\n  function total(uint a) public returns (uint) {\n    return a + 2;\n  }\n}\n",
        ),
        ("a.erl", "total(A) -> A + 2.\n"),
        ("a.pl", "sub total {\n  return $_[0] + 2;\n}\n"),
        ("a.ps1", "function Total($a) {\n  return $a + 2\n}\n"),
        ("a.fs", "let total a = a + 2\n"),
        ("a.gleam", "pub fn total(a) {\n  a + 2\n}\n"),
        ("a.elm", "total a =\n    a + 2\n"),
        ("a.nix", "{ total = a: a + 2; }\n"),
        ("a.clj", "(defn total [a] (+ a 2))\n"),
        ("a.luau", "local function total(a)\n  return a + 2\nend\n"),
    ];
    for (path, src) in files {
        let all = of(path, src);
        assert!(!all.is_empty(), "no function in {path}");
        for (name, w) in all {
            let says = w.words.iter().any(|w| matches!(w, Word::Number(n) if n == "2"));
            assert!(says || path == "a.cpp", "{path} {name}: {}", line(&w));
        }
    }
    // Their variables are known.
    for (path, src) in &files[..6] {
        let w = one(path, src);
        assert!(
            w.words.iter().any(|w| matches!(w, Word::Local(_))),
            "{path}: {}",
            line(&w)
        );
    }
}

/// The functions of a file with markup: the component itself is its whole file, and no
/// function that can be compared.
fn in_component(path: &str, src: &str) -> Vec<(String, Wording)> {
    let (component, others): (Vec<_>, Vec<_>) = read(path, src).into_iter().partition(|(_, w)| w.is_none());
    assert_eq!(component.len(), 1, "{path}: {component:?}");
    others.into_iter().map(|(name, w)| (name, w.unwrap())).collect()
}

/// The names of those of which something holds.
fn that(all: &[(String, Wording)], holds: impl Fn(&Wording) -> bool) -> Vec<&str> {
    let found = all.iter().filter(|(_, w)| holds(w));
    found.map(|(name, _)| name.as_str()).collect()
}

#[test]
fn a_function_of_a_component_uses_what_the_component_holds() {
    let vue = "<template>\n  <b @click=\"turn\">{{ own() }}</b>\n</template>\n\n<script setup lang=\"ts\">\n\
               const props = defineProps<{ cents: number }>()\nconst { page, next: go } = usePages()\nconst LIMIT = 40\n\n\
               function price(cents: number): string {\n  return (cents / 100).toFixed(2)\n}\n\
               function own() {\n  return price(props.cents)\n}\n\
               const turn = () => go(page.value)\n\
               const cut = (text: string) => text.slice(0, LIMIT)\n</script>\n";
    let all = in_component("src/Card.vue", vue);
    assert_eq!(that(&all, |_| true), ["price", "own", "turn", "cut"]);
    assert_eq!(line(&all[0].1), "~return ~( v / 100 . toFixed 2");
    assert_eq!(that(&all, |w| w.uses_self), ["own", "turn"]);
    assert!(that(&all, |w| w.reach != Reach::File || w.named_by_others || w.needs_object).is_empty());

    let svelte = "<script module>\n  export function money(cents) {\n    return cents / 100;\n  }\n</script>\n\
                  <script>\n  import { cart } from \"./cart\";\n  export let title;\n  let open = false;\n  $: long = title.length;\n  \
                  export function show() {\n    open = true;\n  }\n  const wide = () => long > 3;\n  \
                  const empty = (rows) => rows.length === 0;\n  const add = () => $cart.push(1);\n</script>\n\
                  <button on:click={show}>{title}</button>\n";
    let all = in_component("src/Card.svelte", svelte);
    assert_eq!(that(&all, |_| true), ["money", "show", "wide", "empty", "add"]);
    assert_eq!(that(&all, |w| w.uses_self), ["show", "wide"]);
    // What the component exports is called on it, and cannot be imported.
    assert_eq!(that(&all, |w| w.reach != Reach::File), ["money"]);

    let astro = "---\nconst { title } = Astro.props;\nconst big = (text) => text.toUpperCase();\n\
                 const here = () => Astro.url.pathname;\n---\n<h1>{big(title)} {here()}</h1>\n\
                 <script>\n  const menu = document.querySelector(\"nav\");\n  \
                 function toggle() {\n    menu.hidden = !menu.hidden;\n  }\n  toggle();\n</script>\n";
    let all = in_component("src/pages/about.astro", astro);
    assert_eq!(that(&all, |_| true), ["big", "here", "toggle"]);
    assert_eq!(that(&all, |w| w.uses_self), ["here", "toggle"]);
}

#[test]
fn vue_gives_some_functions_their_names() {
    let vue = "<script>\nexport function even(index) {\n  return index % 2 === 0\n}\nexport default {\n  \
               data() {\n    return { page: 1 }\n  },\n  computed: {\n    last() {\n      return this.page - 1\n    },\n  },\n  \
               watch: {\n    page(value) {\n      track(value)\n    },\n  },\n  \
               methods: {\n    save: async function (order) {\n      await send(order)\n    },\n  },\n}\n</script>\n";
    let all = in_component("src/List.vue", vue);
    assert_eq!(that(&all, |_| true), ["even", "data", "last", "page", "save"]);
    assert_eq!(that(&all, |w| w.named_by_others), ["data", "page"]);
    assert_eq!(that(&all, |w| w.uses_self), ["last"]);
    assert_eq!(that(&all, |w| w.reach != Reach::File), ["even"]);
}
