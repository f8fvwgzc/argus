//! Chains of calls whose points end the lines, as Go writes them:
//!
//! ```go
//! rows := db.
//!     Select("id").
//!     From("orders")
//! ```

use argus_core::lang;
use std::borrow::Cow;

/// Languages in which a line that ends with a point goes on in the next one. In others the
/// point ends a definition (Erlang), or joins two texts (PHP) or two functions (Haskell).
const LANGS: [&str; 13] = [
    lang::GO,
    lang::JAVA,
    lang::KOTLIN,
    lang::SCALA,
    lang::GROOVY,
    lang::CSHARP,
    lang::SWIFT,
    lang::DART,
    lang::RUBY,
    lang::RUST,
    lang::C,
    lang::CPP,
    lang::CUDA,
];

/// The source with each of these points in front of the name on the next line, where most
/// languages have it (`db` and below it `.Select("id")`). Every other byte keeps its place.
pub(super) fn with_points_below<'s>(src: &'s [u8], lang: &str, comment: &str) -> Cow<'s, [u8]> {
    let mut moved = Cow::Borrowed(src);
    if !LANGS.contains(&lang) {
        return moved;
    }
    let mut start = 0;
    for line in src.split_inclusive(|b| *b == b'\n') {
        let next = start + line.len();
        let text = line.trim_ascii_end();
        let point = start + text.len().saturating_sub(1);
        start = next;
        // `0..` begins a range, and a comment ends with a point too.
        let is_open = text.ends_with(b".") && !text.ends_with(b"..");
        if !is_open || String::from_utf8_lossy(text).contains(comment) {
            continue;
        }
        let name = next + src[next..].iter().take_while(|b| b.is_ascii_whitespace()).count();
        let is_name = |b: &u8| b.is_ascii_alphabetic() || *b == b'_' || !b.is_ascii();
        if src.get(name).is_some_and(is_name) {
            let moved = moved.to_mut();
            moved[point] = b' ';
            moved[name - 1] = b'.';
        }
    }
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(src: &str) -> String {
        let moved = with_points_below(src.as_bytes(), lang::GO, "//");
        assert_eq!(moved.len(), src.len());
        String::from_utf8(moved.into_owned()).unwrap()
    }

    #[test]
    fn a_point_at_the_end_of_a_line_stands_in_front_of_the_next_name() {
        assert_eq!(
            moved("db.\n\tSelect(1).\n\n\tFrom(2)\n"),
            "db \n.Select(1) \n\n.From(2)\n"
        );
        assert_eq!(moved("db.\nSelect(1)"), "db .Select(1)");
        assert_eq!(moved("db.  \r\n  Select(1)"), "db   \r\n .Select(1)");
    }

    #[test]
    fn other_points_stay_where_they_are() {
        for src in [
            "// The one that is given.\n\tload(1)\n",
            "load() // It is loaded.\nload(1)\n",
            "for i in 0..\n  load(3)\n",
            "db.\n\t(x)\n",
            "db\n\t.Select(1)\n",
            "db.",
            "db.\n\n",
            ".",
            "",
        ] {
            assert_eq!(moved(src), src);
        }
        let php = "$a = 'x'.\n  load(1);\n";
        assert!(matches!(
            with_points_below(php.as_bytes(), lang::PHP, "//"),
            Cow::Borrowed(_)
        ));
    }
}
