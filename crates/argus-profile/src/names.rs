//! What profilers call a function, per language, taken apart.

/// A language as far as its names in a profile differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Language {
    Python,
    JavaScript,
    Go,
    Rust,
    Other,
}

pub(crate) fn language(path: &str) -> Language {
    match path.rsplit_once('.').map(|(_, e)| e) {
        Some("py" | "pyi" | "pyx") => Language::Python,
        Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "mts" | "cts" | "vue" | "svelte" | "astro") => {
            Language::JavaScript
        }
        Some("go") => Language::Go,
        Some("rs") => Language::Rust,
        _ => Language::Other,
    }
}

/// A function name of any language but Rust.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Name {
    /// Package, classes and outer functions as far as the name has them, and the function last.
    pub parts: Vec<String>,
    /// The code is a function without a name inside the last part: a closure, a
    /// lambda, a comprehension.
    pub inside: bool,
    /// The top level of a file.
    pub top_level: bool,
}

impl Name {
    fn top_level() -> Name {
        Name {
            top_level: true,
            ..Name::default()
        }
    }

    pub fn last(&self) -> &str {
        self.parts.last().map_or("", String::as_str)
    }
}

pub(crate) fn parse(language: Language, name: &str) -> Name {
    match language {
        Language::Python => python(name),
        Language::JavaScript => javascript(name),
        Language::Go => go(name),
        Language::Rust | Language::Other => other(name),
    }
}

/// `Cart.total`, `load.<locals>.<listcomp>`, `<module>`.
fn python(name: &str) -> Name {
    if name == "<module>" {
        return Name::top_level();
    }
    let mut parts: Vec<String> = name
        .split('.')
        .filter(|p| *p != "<locals>")
        .map(str::to_string)
        .collect();
    let mut inside = false;
    while parts.last().is_some_and(|p| p.starts_with('<')) {
        parts.pop();
        inside = true;
    }
    Name {
        parts,
        inside,
        top_level: false,
    }
}

/// V8's names: `total`, `get size`, `async load`, `Cart.total`, `(anonymous)`.
fn javascript(name: &str) -> Name {
    let mut rest = name;
    while let Some(after) = ["async ", "get ", "set ", "static ", "bound ", "new ", "* "]
        .iter()
        .find_map(|p| rest.strip_prefix(p))
    {
        rest = after;
    }
    let last = rest.rsplit('.').next().unwrap_or_default().trim_start_matches('#');
    if last.is_empty() || last.starts_with(['(', '<']) || last == "anonymous" {
        return Name {
            inside: true,
            ..Name::default()
        };
    }
    Name {
        parts: vec![last.to_string()],
        ..Name::default()
    }
}

/// `github.com/acme/shop/cart.(*Cart).Total.func1` -> cart path, `Cart`, `Total`, inside.
/// The first part is the whole path of the package.
fn go(name: &str) -> Name {
    // The code of a type argument stands in square brackets and holds dots and slashes.
    let mut plain = String::with_capacity(name.len());
    let mut depth = 0usize;
    for c in name.chars() {
        match c {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => plain.push(c),
            _ => {}
        }
    }
    let plain = plain.strip_suffix("-fm").unwrap_or(&plain);
    let start = plain.rfind('/').map_or(0, |i| i + 1);
    let Some(dot) = plain[start..].find('.') else {
        return Name {
            parts: vec![plain.to_string()],
            ..Name::default()
        };
    };
    let mut parts = vec![plain[..start + dot].replace("%2e", ".")];
    let mut inside = false;
    for part in plain[start + dot + 1..].split('.') {
        let part = part.trim_start_matches(['(', '*']).trim_end_matches(')');
        // The body of a loop over a function has its own name: `walk-range1`.
        let (part, loop_body) = match part.split_once("-range") {
            Some((before, _)) => (before, true),
            None => (part, false),
        };
        let numbered = |word: &str| {
            part.strip_prefix(word)
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        };
        inside |= loop_body;
        if numbered("func") || numbered("gowrap") || numbered("deferwrap") || numbered("") || part == "glob" {
            inside = true;
        } else if !part.is_empty() {
            parts.push(part.to_string());
        }
    }
    Name {
        parts,
        inside,
        top_level: false,
    }
}

/// `com.acme.Cart.total`, `acme::Cart::total(int)`, `Acme.Shop.Cart/total`,
/// `Cart#total`, `block in total`, `Cart.lambda$total$0`.
fn other(name: &str) -> Name {
    let mut rest = name.trim();
    let mut inside = false;
    for word in ["block in ", "rescue in ", "ensure in "] {
        if let Some(after) = rest.strip_prefix(word) {
            (rest, inside) = (after, true);
        }
    }
    if rest.starts_with("block (") {
        if let Some((_, after)) = rest.split_once(" in ") {
            (rest, inside) = (after, true);
        }
    }
    if matches!(rest, "<main>" | "<top (required)>" | "{main}" | "<module>") {
        return Name::top_level();
    }
    // Without the types of the arguments. `<init>` and `<clinit>` are names.
    let end = rest
        .char_indices()
        .skip(1)
        .find(|(_, c)| *c == '(')
        .map_or(rest.len(), |(i, _)| i);
    let rest = without_generics(&rest[..end]);
    let mut parts: Vec<String> = Vec::new();
    let mut rest = rest
        .split(['.', ':', '#', '/', '\\', '!', '$'])
        .filter(|p| !p.is_empty())
        .peekable();
    while let Some(part) = rest.next() {
        if part == "lambda" && rest.peek().is_some() {
            inside = true;
            continue;
        }
        if part.bytes().all(|b| b.is_ascii_digit()) {
            inside = true;
            continue;
        }
        parts.push(part.to_string());
    }
    // A Java constructor carries the name of its class in the code.
    if parts.last().is_some_and(|p| p == "<init>") {
        parts.pop();
        parts.extend(parts.last().cloned());
    }
    Name {
        parts,
        inside,
        top_level: false,
    }
}

/// `Map<String, List<Item>>` -> `Map`. `<init>` and `<clinit>` stay.
fn without_generics(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut depth = 0usize;
    for (i, c) in text.char_indices() {
        match c {
            '<' if depth == 0 && (text[i..].starts_with("<init>") || text[i..].starts_with("<clinit>")) => out.push(c),
            '<' => depth += 1,
            '>' if depth == 0 => out.push(c),
            '>' => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// A Rust name with its type arguments taken away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct RustName {
    /// Crate, modules, and the functions or the type the last one is written in,
    /// when the name is a plain path. For `<T as Trait>::f` only what follows: `f`.
    pub path: Vec<String>,
    /// The type in front: `T` of `<T as Trait>::f` or `<T>::f`, as a path.
    pub owner: Vec<String>,
    /// The trait, as a path.
    pub of_trait: Vec<String>,
    /// The type or the trait has arguments (`From<u8>`), so one type may have
    /// several blocks for it.
    pub arguments: bool,
    /// For `module::<impl Trait for T>::f`: the module the block stands in.
    pub module: Vec<String>,
    /// The code of a closure or an `async` block inside the function.
    pub inside: bool,
    /// The type is a reference: the standard library has many such blocks of its own.
    pub by_reference: bool,
    /// The name has a type that is no path (`dyn Shape`, `[T]`, `fn()`), or a
    /// numbered block (`{impl#2}`): only lines can place it.
    pub unclear: bool,
}

/// Takes a Rust name apart, or `None` when it is not one (no `::`).
pub(crate) fn rust(name: &str) -> Option<RustName> {
    let demangled;
    let mut name = name;
    if let Some(plain) = demangle_legacy(name) {
        demangled = plain;
        name = &demangled;
    }
    if !name.contains("::") {
        return None;
    }
    // The hash at the end of older names.
    if let Some((before, hash)) = name.rsplit_once("::h") {
        if hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            name = before;
        }
    }
    let mut out = RustName::default();
    // A closure called through a trait is written around its own name:
    // `<shop::main::{closure#0} as core::ops::function::FnOnce<()>>::call_once`.
    for _ in 0..8 {
        let Some((inner, rest)) = leading_type(name) else { break };
        out.arguments = inner.contains('<');
        let (kind, of_trait) = match split_as(inner) {
            Some((kind, of_trait)) => (kind, plain_path(of_trait)),
            None => (inner, Vec::new()),
        };
        let (kind, by_reference) = without_reference(kind);
        if is_function_trait(&of_trait) && kind.contains("{closure") {
            name = kind;
            out.inside = true;
            continue;
        }
        out.by_reference = by_reference;
        out.of_trait = of_trait;
        // `<<T as A>::B as C>::f` starts with a type only the compiler knows.
        out.owner = if kind.starts_with('<') {
            Vec::new()
        } else {
            plain_path(kind)
        };
        out.unclear = out.owner.is_empty();
        let (path, inside, numbered) = without_blocks(segments(rest));
        out.path = path;
        out.inside |= inside;
        out.unclear |= numbered;
        return Some(out);
    }
    // `module::<impl Trait for T>::f`
    if let Some(at) = name.find("::<impl ").filter(|at| !name[..*at].contains('<')) {
        if let Some((inner, rest)) = leading_type(&name[at + 2..]) {
            let inner = &inner["impl ".len()..];
            out.arguments = inner.contains('<');
            let (of_trait, kind) = match find_outside(inner, " for ") {
                Some(i) => (plain_path(&inner[..i]), &inner[i + " for ".len()..]),
                None => (Vec::new(), inner),
            };
            let (kind, by_reference) = without_reference(kind);
            let (path, inside, _) = without_blocks(segments(rest));
            out.module = segments(&name[..at]);
            out.owner = plain_path(kind);
            out.unclear = out.owner.is_empty();
            out.of_trait = of_trait;
            out.by_reference = by_reference;
            out.path = path;
            out.inside |= inside;
            return Some(out);
        }
    }
    let (path, inside, numbered) = without_blocks(segments(name));
    out.path = path;
    out.inside |= inside;
    out.unclear = numbered;
    Some(out)
}

/// `_ZN4shop4cart5total17h0123456789abcdefE` -> `shop::cart::total`. Names of
/// C++ look alike but end without the hash. The newer form, `_R...`, is not read.
fn demangle_legacy(name: &str) -> Option<String> {
    let mut rest = name.strip_prefix("__ZN").or(name.strip_prefix("_ZN"))?;
    let mut parts: Vec<String> = Vec::new();
    while !rest.starts_with('E') {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let length: usize = rest.get(..digits)?.parse().ok()?;
        let part = rest.get(digits..digits.checked_add(length)?)?;
        rest = rest.get(digits + length..)?;
        parts.push(part.to_string());
    }
    let hash = parts.pop()?;
    (hash.len() == 17 && hash.starts_with('h') && hash[1..].bytes().all(|b| b.is_ascii_hexdigit())).then(|| {
        let plain: Vec<String> = parts.iter().map(|p| unescape(p)).collect();
        plain.join("::")
    })
}

/// `_$LT$shop..Cart$u20$as$u20$core..fmt..Debug$GT$` -> `<shop::Cart as core::fmt::Debug>`
fn unescape(part: &str) -> String {
    let part = if part.starts_with("_$") { &part[1..] } else { part };
    let mut out = String::with_capacity(part.len());
    let mut rest = part;
    while let Some(c) = rest.chars().next() {
        if let Some(after) = rest.strip_prefix("..") {
            out.push_str("::");
            rest = after;
            continue;
        }
        if c == '$' {
            if let Some((code, after)) = rest[1..].split_once('$') {
                let known = match code {
                    "LT" => Some('<'),
                    "GT" => Some('>'),
                    "RF" => Some('&'),
                    "BP" => Some('*'),
                    "LP" => Some('('),
                    "RP" => Some(')'),
                    "C" => Some(','),
                    "SP" => Some('@'),
                    _ => code
                        .strip_prefix('u')
                        .and_then(|h| u32::from_str_radix(h, 16).ok())
                        .and_then(char::from_u32),
                };
                if let Some(known) = known {
                    out.push(known);
                    rest = after;
                    continue;
                }
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Byte position of each character that is outside every bracket, and the
/// character. The `>` of `->` closes nothing.
fn outside(text: &str) -> impl Iterator<Item = (usize, char, i32)> + '_ {
    let mut depth = 0i32;
    let mut before = ' ';
    text.char_indices().map(move |(i, c)| {
        let opens = matches!(c, '<' | '(' | '[' | '{');
        let closes = matches!(c, ')' | ']' | '}') || (c == '>' && before != '-');
        before = c;
        if closes {
            depth -= 1;
        }
        let at = depth;
        if opens {
            depth += 1;
        }
        (i, c, at)
    })
}

fn find_outside(text: &str, wanted: &str) -> Option<usize> {
    outside(text)
        .find(|(i, _, depth)| *depth == 0 && text[*i..].starts_with(wanted))
        .map(|(i, _, _)| i)
}

/// `<A<B> as C>::d` -> (`A<B> as C`, `d`)
fn leading_type(name: &str) -> Option<(&str, &str)> {
    if !name.starts_with('<') {
        return None;
    }
    let (end, _, _) = outside(name).find(|(i, c, depth)| *i > 0 && *c == '>' && *depth == 0)?;
    Some((&name[1..end], name[end + 1..].trim_start_matches(':')))
}

fn split_as(inner: &str) -> Option<(&str, &str)> {
    find_outside(inner, " as ").map(|i| (&inner[..i], &inner[i + " as ".len()..]))
}

fn without_reference(kind: &str) -> (&str, bool) {
    let mut rest = kind.trim();
    let mut found = false;
    while let Some(after) = ["&mut ", "&", "*const ", "*mut "]
        .iter()
        .find_map(|p| rest.strip_prefix(p))
    {
        rest = after.trim_start();
        found = true;
    }
    (rest, found)
}

/// The parts of a path, without type arguments. Blocks (`{closure#0}`) stay.
fn segments(path: &str) -> Vec<String> {
    let mut parts = vec![String::new()];
    let mut block = false;
    for (_, c, depth) in outside(path) {
        let keep = if depth == 0 && c == '{' {
            block = true;
            true
        } else if block {
            block = !(depth == 0 && c == '}');
            true
        } else if depth == 0 && c == ':' {
            if parts.last().is_some_and(|p| !p.is_empty()) {
                parts.push(String::new());
            }
            false
        } else {
            depth == 0 && !matches!(c, '<' | '>' | '(' | ')' | '[' | ']')
        };
        if let Some(last) = parts.last_mut().filter(|_| keep) {
            last.push(c);
        }
    }
    parts.retain(|p| !p.is_empty());
    parts
}

/// The parts of a path, or nothing when the text is not a plain path (`dyn Shape`, `[u8]`, `fn()`).
fn plain_path(text: &str) -> Vec<String> {
    let parts = segments(text);
    let is_word = |p: &String| {
        let mut chars = p.chars();
        chars.next().is_some_and(|c| c.is_alphabetic() || c == '_') && chars.all(|c| c.is_alphanumeric() || c == '_')
    };
    let starts_well = text.starts_with(|c: char| c.is_alphabetic() || c == '_');
    if starts_well && !text.starts_with("fn(") && parts.iter().all(is_word) {
        parts
    } else {
        Vec::new()
    }
}

/// The path without `{...}` parts: whether one was a closure, and whether one was a numbered `impl`.
fn without_blocks(parts: Vec<String>) -> (Vec<String>, bool, bool) {
    let (mut inside, mut numbered) = (false, false);
    let parts = parts
        .into_iter()
        .filter_map(|p| match p.find('{') {
            None => Some(p),
            // `call_once{{vtable.shim}}`
            Some(at) if at > 0 => Some(p[..at].to_string()),
            Some(_) => {
                if p.starts_with("{impl") {
                    numbered = true;
                } else {
                    inside = true;
                }
                None
            }
        })
        .collect();
    (parts, inside, numbered)
}

/// Type, trait and whether the type is a reference, of what follows `impl` in the
/// header of a block. The type is empty when it has no name or is a type argument.
pub(crate) fn header(text: &str) -> (String, String, bool) {
    let text = text.trim_start();
    let (arguments, rest) = leading_type(text).unwrap_or(("", text));
    // `leading_type` takes the colons behind it too; here is a space.
    let rest = rest.trim_start();
    let rest = find_outside(rest, " where ").map_or(rest, |i| &rest[..i]);
    let (of_trait, kind) = match find_outside(rest, " for ") {
        Some(i) => (&rest[..i], &rest[i + " for ".len()..]),
        None => ("", rest),
    };
    let last = |text: &str| plain_path(text.trim()).pop().unwrap_or_default();
    let (kind, by_reference) = without_reference(kind);
    let kind = kind
        .strip_prefix('\'')
        .map_or(kind, |k| k.split_once(' ').map_or("", |(_, k)| k));
    let kind = last(kind.trim_start().trim_start_matches("mut "));
    let is_argument = |a: &str| ident(a.trim()) == kind;
    let kind = if !kind.is_empty() && split_outside(arguments, ',').any(is_argument) {
        String::new()
    } else {
        kind
    };
    (kind, last(of_trait.trim_start_matches(['!', '?'])), by_reference)
}

/// The word a text begins with.
pub(crate) fn ident(text: &str) -> &str {
    let end = text
        .find(|c: char| !c.is_alphanumeric() && c != '_')
        .unwrap_or(text.len());
    &text[..end]
}

/// The parts of a text between the signs that stand outside of every bracket.
fn split_outside(text: &str, sign: char) -> impl Iterator<Item = &str> {
    let mut cuts: Vec<usize> = outside(text)
        .filter(|(_, c, depth)| *depth == 0 && *c == sign)
        .map(|(i, _, _)| i)
        .collect();
    cuts.push(text.len());
    let mut from = 0;
    cuts.into_iter().map(move |at| {
        let part = &text[from.min(at)..at];
        from = at + sign.len_utf8();
        part
    })
}

fn is_function_trait(of_trait: &[String]) -> bool {
    matches!(of_trait.last().map(String::as_str), Some("Fn" | "FnMut" | "FnOnce"))
}

/// A name of Rust in the short form people say: `Vec::push`, `str::to_lowercase`.
pub(crate) fn short_rust(name: &RustName) -> String {
    let mut parts: Vec<&str> = Vec::new();
    parts.extend(name.owner.last().map(String::as_str));
    parts.extend(name.path.iter().map(String::as_str));
    let from = parts.len().saturating_sub(2);
    parts[from..].join("::")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(language: Language, name: &str) -> (String, bool, bool) {
        let n = parse(language, name);
        (n.parts.join("|"), n.inside, n.top_level)
    }

    #[test]
    fn python_names() {
        let cases = [
            ("total", "total", false, false),
            ("Cart.total", "Cart|total", false, false),
            ("load.<locals>.row", "load|row", false, false),
            ("load.<locals>.<listcomp>", "load", true, false),
            ("load.<locals>.<lambda>.<locals>.<genexpr>", "load", true, false),
            ("<lambda>", "", true, false),
            ("<module>", "", false, true),
        ];
        for (name, p, inside, top) in cases {
            assert_eq!(parts(Language::Python, name), (p.to_string(), inside, top), "{name}");
        }
    }

    #[test]
    fn javascript_names() {
        let cases = [
            ("total", "total", false),
            ("get size", "size", false),
            ("static async load", "load", false),
            ("Cart.total", "total", false),
            ("#total", "total", false),
            ("(anonymous)", "", true),
            ("Object.<anonymous>", "", true),
            ("<instance_members_initializer>", "", true),
            ("", "", true),
        ];
        for (name, p, inside) in cases {
            assert_eq!(
                parts(Language::JavaScript, name),
                (p.to_string(), inside, false),
                "{name}"
            );
        }
    }

    #[test]
    fn go_names() {
        let cases = [
            ("main.main", "main|main", false),
            ("main.(*Index).Find", "main|Index|Find", false),
            (
                "github.com/acme/shop/cart.Cart.Total",
                "github.com/acme/shop/cart|Cart|Total",
                false,
            ),
            ("gopkg.in/yaml%2ev3.Unmarshal", "gopkg.in/yaml.v3|Unmarshal", false),
            (
                "main.Map[go.shape.struct { a/b.c int },go.shape.int]",
                "main|Map",
                false,
            ),
            ("main.(*Tree[go.shape.int]).Walk", "main|Tree|Walk", false),
            ("main.build.func1", "main|build", true),
            ("main.build.func1.2", "main|build", true),
            ("main.main.build.func2", "main|main|build", true),
            ("main.run.gowrap1", "main|run", true),
            ("main.walk-range1", "main|walk", true),
            ("main.walk.func1-range2", "main|walk", true),
            ("main.(*Index).Find-fm", "main|Index|Find", false),
            ("main.glob..func1", "main", true),
            ("main.init.0", "main|init", true),
            ("main.funcs", "main|funcs", false),
            ("main.function1", "main|function1", false),
            (
                "cmd/compile/internal/ssa.Compile",
                "cmd/compile/internal/ssa|Compile",
                false,
            ),
            ("gosave_systemstack_switch", "gosave_systemstack_switch", false),
        ];
        for (name, p, inside) in cases {
            assert_eq!(parts(Language::Go, name), (p.to_string(), inside, false), "{name}");
        }
    }

    #[test]
    fn names_of_other_languages() {
        let cases = [
            ("com.acme.shop.Cart.total", "com|acme|shop|Cart|total", false),
            ("com/acme/shop/Cart.total", "com|acme|shop|Cart|total", false),
            ("com.acme.Cart.lambda$total$0", "com|acme|Cart|total", true),
            (
                "com.acme.Outer$Inner.run(int, java.util.List)",
                "com|acme|Outer|Inner|run",
                false,
            ),
            ("com.acme.Cart.<init>", "com|acme|Cart|Cart", false),
            ("com.acme.Cart.<clinit>", "com|acme|Cart|<clinit>", false),
            (
                "acme::Cart<int>::total(std::vector<int>) const",
                "acme|Cart|total",
                false,
            ),
            (
                "Acme.Shop!Acme.Shop.Cart.Total(int32)",
                "Acme|Shop|Acme|Shop|Cart|Total",
                false,
            ),
            ("Cart#total", "Cart|total", false),
            ("block in Cart#total", "Cart|total", true),
            ("block (2 levels) in total", "total", true),
        ];
        for (name, p, inside) in cases {
            assert_eq!(parts(Language::Other, name), (p.to_string(), inside, false), "{name}");
        }
        assert!(parse(Language::Other, "<main>").top_level);
    }

    /// owner | trait | module | path | flags
    fn rusty(name: &str) -> String {
        let n = rust(name).unwrap();
        let flags = [(n.inside, 'i'), (n.by_reference, 'r'), (n.unclear, 'u')];
        let flags: String = flags.iter().filter(|(on, _)| *on).map(|(_, c)| *c).collect();
        format!(
            "{}|{}|{}|{}|{flags}",
            n.owner.join(":"),
            n.of_trait.join(":"),
            n.module.join(":"),
            n.path.join(":")
        )
    }

    #[test]
    fn rust_names() {
        let cases = [
            ("shop::cart::total", "|||shop:cart:total|"),
            ("shop::cart::total::<u8, shop::Cart>", "|||shop:cart:total|"),
            ("shop::cart::total::h0123456789abcdef", "|||shop:cart:total|"),
            ("shop::cart::Cart<T>::total", "|||shop:cart:Cart:total|"),
            ("<shop::cart::Cart<f64>>::total", "shop:cart:Cart|||total|"),
            (
                "<shop::cart::Word as core::cmp::Ord>::cmp",
                "shop:cart:Word|core:cmp:Ord||cmp|",
            ),
            (
                "<shop::cart::Cart as core::convert::From<alloc::vec::Vec<u8>>>::from",
                "shop:cart:Cart|core:convert:From||from|",
            ),
            (
                "<&shop::Cart as core::fmt::Debug>::fmt",
                "shop:Cart|core:fmt:Debug||fmt|r",
            ),
            (
                "<f64 as shop::matrix::Scalar>::from_u64",
                "f64|shop:matrix:Scalar||from_u64|",
            ),
            ("shop::main::{closure#0}", "|||shop:main|i"),
            ("shop::main::{{closure}}::h0123456789abcdef", "|||shop:main|i"),
            (
                "<shop::main::{closure#0} as core::ops::function::FnOnce<(usize,)>>::call_once",
                "|||shop:main|i",
            ),
            (
                "<shop::main::{closure#0} as core::ops::function::FnOnce<()>>::call_once::{shim:vtable#0}",
                "|||shop:main|i",
            ),
            ("<shop::Cart>::load::{closure#0}::{closure#1}", "shop:Cart|||load|i"),
            (
                "<<shop::Cart as shop::Store>::Row as core::fmt::Debug>::fmt",
                "|core:fmt:Debug||fmt|u",
            ),
            ("<dyn shop::Shape>::area", "|||area|u"),
            ("<[shop::Cart]>::sort", "|||sort|u"),
            (
                "<fn() as core::ops::function::FnOnce<()>>::call_once",
                "|core:ops:function:FnOnce||call_once|u",
            ),
            ("shop::matrix::{impl#2}::mul", "|||shop:matrix:mul|u"),
            (
                "shop::show::<impl core::fmt::Display for shop::cart::Cart>::fmt",
                "shop:cart:Cart|core:fmt:Display|shop:show|fmt|",
            ),
            (
                "core::ops::function::FnOnce::call_once{{vtable.shim}}",
                "|||core:ops:function:FnOnce:call_once|",
            ),
            (
                "std::panicking::try::do_call::<shop::run::{closure#0}, ()>",
                "|||std:panicking:try:do_call|",
            ),
            (
                "core::iter::map::<fn(u8) -> shop::Cart>::next",
                "|||core:iter:map:next|",
            ),
        ];
        for (name, expected) in cases {
            assert_eq!(rusty(name), expected, "{name}");
        }
        assert!(rust("malloc").is_none());
    }

    #[test]
    fn older_mangled_names_of_rust() {
        assert_eq!(rusty("__ZN4shop4cart5total17h0123456789abcdefE"), "|||shop:cart:total|");
        let word = "_ZN58_$LT$shop..Word$u20$as$u20$core..cmp..Ord$GT$3cmp17h0123456789abcdefE";
        let fixed = word.replace("58", &"_$LT$shop..Word$u20$as$u20$core..cmp..Ord$GT$".len().to_string());
        assert_eq!(rusty(&fixed), "shop:Word|core:cmp:Ord||cmp|");
        for name in [
            "_ZN3foo3barEv",
            "_ZN",
            "_ZN99999999999999999999x",
            "_ZN5totalE",
            "_ZN4\u{e9}\u{e9}\u{e9}E",
        ] {
            assert!(demangle_legacy(name).is_none(), "{name}");
        }
    }

    #[test]
    fn odd_names_do_no_harm() {
        for name in [
            "",
            "::",
            "<",
            ">",
            "<<<<::",
            "a::<",
            "}{::",
            "->::>",
            "<a as b",
            "::<impl ",
            "a::<impl >::b",
            "\u{1F600}::<\u{1F600}>",
        ] {
            rust(name);
            for language in [Language::Python, Language::JavaScript, Language::Go, Language::Other] {
                parse(language, name);
            }
        }
        let deep = "<".repeat(100_000) + "::" + &">".repeat(100_000);
        rust(&deep);
        other(&deep);
    }

    #[test]
    fn short_names_of_rust() {
        let short = |name: &str| short_rust(&rust(name).unwrap());
        assert_eq!(short("alloc::vec::Vec<u8>::push"), "Vec::push");
        assert_eq!(short("<alloc::vec::Vec<u8>>::push"), "Vec::push");
        assert_eq!(short("core::str::<impl str>::to_lowercase"), "str::to_lowercase");
        assert_eq!(short("<str>::to_lowercase"), "str::to_lowercase");
        assert_eq!(short("core::ptr::drop_in_place::<shop::Cart>"), "ptr::drop_in_place");
    }
}
