//! The functions of a Rust file and the blocks they are written in.
//!
//! The graph names a method by its type only: `Cart.fmt` may be the one of
//! `Display` or of `Debug`, and of two with one name it keeps the first. A
//! profile says which trait it was, so the headers of the blocks are read here.
//! It goes by lines and indentation, as rustfmt writes them. Code in another form
//! gives a function no block or the wrong one, and then no name fits it.

use crate::code::has_body;
use crate::names::{header, ident};
use std::collections::HashMap;

/// What a function is written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Block {
    Module(String),
    /// `impl Trait for Type`, each without its path. The type is empty when it
    /// has no name (`[T]`) or stands for any type (`impl<T> Trait for T`).
    Impl {
        kind: String,
        of_trait: String,
        by_reference: bool,
    },
    Trait(String),
    Function(String),
    /// A `macro_rules!`: what it writes, and for which types, is not known.
    Macro,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Definition {
    pub line: i64,
    /// Outermost first.
    pub within: Vec<Block>,
}

/// The functions with a body, by name.
#[derive(Debug, Default)]
pub(crate) struct Outline {
    functions: HashMap<String, Vec<Definition>>,
}

impl Outline {
    pub fn named(&self, name: &str) -> &[Definition] {
        self.functions.get(name).map_or(&[], Vec::as_slice)
    }

    pub fn of(lines: &[String]) -> Outline {
        let mut out = Outline::default();
        // The open blocks, each with its indentation.
        let mut open: Vec<(usize, Block)> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let text = line.trim_start();
            let indent = line.len() - text.len();
            if text.starts_with('}') {
                close(&mut open, indent);
                continue;
            }
            let Some((word, rest)) = item(text) else { continue };
            close(&mut open, indent);
            let block = match word {
                "fn" => {
                    let name = ident(rest);
                    if name.is_empty() || !has_body(&rest[name.len()..], &lines[i + 1..], true) {
                        continue;
                    }
                    let definition = Definition {
                        line: i as i64 + 1,
                        within: open.iter().map(|(_, b)| b.clone()).collect(),
                    };
                    out.functions.entry(name.to_string()).or_default().push(definition);
                    Block::Function(name.to_string())
                }
                "impl" => {
                    let (kind, of_trait, by_reference) = header(&until_brace(rest, &lines[i + 1..]));
                    Block::Impl {
                        kind,
                        of_trait,
                        by_reference,
                    }
                }
                "trait" => Block::Trait(ident(rest).to_string()),
                "mod" => Block::Module(ident(rest).to_string()),
                _ => Block::Macro,
            };
            // Deeper than this no one writes by hand, and each function keeps a copy.
            if open.len() < 32 {
                open.push((indent, block));
            }
        }
        out
    }
}

fn close(open: &mut Vec<(usize, Block)>, indent: usize) {
    while open.last().is_some_and(|(at, _)| *at >= indent) {
        open.pop();
    }
}

/// The word that makes an item of a line (`fn`, `impl`, `trait`, `mod`,
/// `macro_rules!`) and what follows it.
fn item(text: &str) -> Option<(&str, &str)> {
    let mut rest = text;
    // Attributes and the words before an item. Each step makes the text shorter.
    for _ in 0..12 {
        rest = rest.trim_start();
        if let Some(word) = ["fn", "impl", "trait", "mod", "macro_rules!"]
            .iter()
            .find(|w| rest.starts_with(**w))
        {
            let after = &rest[word.len()..];
            return after.starts_with([' ', '<']).then(|| (*word, after.trim_start()));
        }
        rest = if let Some(after) = rest.strip_prefix("#[") {
            after.split_once(']')?.1
        } else if let Some(after) = rest.strip_prefix("pub(") {
            after.split_once(')')?.1
        } else if let Some(after) = rest.strip_prefix("extern \"") {
            after.split_once('"')?.1
        } else {
            let words = ["pub ", "const ", "async ", "unsafe ", "default ", "extern "];
            words.iter().find_map(|w| rest.strip_prefix(w))?
        };
    }
    None
}

/// The header of a block up to its `{`, which may stand some lines further down.
fn until_brace(first: &str, next: &[String]) -> String {
    let mut out = String::new();
    for line in std::iter::once(first).chain(next.iter().map(String::as_str)).take(40) {
        let line = line.split("//").next().unwrap_or(line);
        if let Some((before, _)) = line.split_once('{') {
            out.push_str(before);
            break;
        }
        out.push_str(line.trim());
        out.push(' ');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "\
impl<K: Ord, V> fmt::Debug for shop::Map<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn inner() {}
        inner()
    }
}

impl<'a, F: Fn(&str) -> u8> Reader<'a, F>
where
    F: Clone,
{
    pub(crate) const fn new(
        f: F,
    ) -> Self
    where
        F: Copy,
    {
        Reader { f }
    }
    #[inline] pub async unsafe fn run(self) {}
}

unsafe impl<T: ?Sized + Send> Job for &'a mut T {
    fn run(&self);
    fn run2(&self) { 1 }
}
impl Job for [u8] { }
impl Job for dyn Shape {
    fn run(&self) {}
}
pub trait Job {
    fn run(&self);
    fn twice(&self) {
        self.run()
    }
}
mod parsing {
    impl !Job for Cart {}
    impl Parse for Box<Cart> {
        fn parse() {}
    }
    pub fn free() {}
}
macro_rules! jobs {
    ($($t:ty)*) => {$(
        impl Job for $t {
            fn run(&self) {}
        }
    )*};
}
// fn run() {}
let text = \"fn run() {}\";
function_like! { fn run() {} }
extern \"C\" fn free() {}
";

    fn places(name: &str) -> Vec<String> {
        let lines: Vec<String> = TEXT.lines().map(str::to_string).collect();
        let show = |b: &Block| match b {
            Block::Module(m) => format!("mod {m}"),
            Block::Impl {
                kind,
                of_trait,
                by_reference,
            } => format!("{of_trait} for {}{kind}", if *by_reference { "&" } else { "" }),
            Block::Trait(t) => format!("trait {t}"),
            Block::Function(f) => format!("fn {f}"),
            Block::Macro => "macro".into(),
        };
        let within = |d: &Definition| d.within.iter().map(show).collect::<Vec<_>>().join(" / ");
        Outline::of(&lines)
            .named(name)
            .iter()
            .map(|d| format!("{} {}", d.line, within(d)))
            .collect()
    }

    #[test]
    fn functions_and_their_blocks() {
        for (name, expected) in [
            ("fmt", vec!["2 Debug for Map"]),
            ("inner", vec!["3 Debug for Map / fn fmt"]),
            ("new", vec!["12  for Reader"]),
            ("run", vec!["20  for Reader", "29 Job for ", "47 macro / Job for "]),
            ("run2", vec!["25 Job for &"]),
            ("twice", vec!["33 trait Job"]),
            ("parse", vec!["40 mod parsing / Parse for Box"]),
            ("free", vec!["42 mod parsing", "54 "]),
            ("gone", vec![]),
        ] {
            assert_eq!(places(name), expected, "{name}");
        }
    }

    #[test]
    fn odd_texts_do_no_harm() {
        let deep = (0..4000)
            .map(|i| format!("{}fn f{i}() {{", " ".repeat(i)))
            .collect::<Vec<_>>();
        assert_eq!(Outline::of(&deep).named("f3999")[0].within.len(), 32);
        for text in [
            "impl",
            "impl<",
            "impl<T",
            "fn",
            "fn (",
            "fn é() {",
            "#[",
            "pub(",
            "mod ",
            "}}}}",
            "impl -> > for < {",
            "extern \"",
        ] {
            Outline::of(&[text.to_string()]);
        }
    }
}
