//! Collapsed stacks, one per line: `main;parse;read 12`.
//!
//! py-spy writes `name (file:line)` as a frame, inferno and async-profiler mark
//! the kind of a frame at its end (`_[j]`), and some tools write the library
//! before the name (`` libc.so.6`malloc ``).

use crate::profile::{Builder, Format, Frame, Head, Profile, Unit, ROOT};
use anyhow::{bail, ensure, Context, Result};
use std::collections::HashMap;

pub(super) fn read(bytes: &[u8]) -> Result<Profile> {
    let text = std::str::from_utf8(bytes).context("The folded stacks are not UTF-8 text.")?;
    let mut builder = Builder::new();
    let mut known: HashMap<&str, u32> = HashMap::new();
    let mut samples = 0.0f64;
    for (i, row) in rows(text) {
        let Some((stack, weight)) = split(row) else {
            bail!(
                "Line {} does not end with a number, so the file is cut off or not a list of stacks.",
                i + 1
            )
        };
        let mut call = ROOT;
        for part in stack.split(';').filter(|p| !p.is_empty()) {
            let frame = match known.get(part) {
                Some(id) => *id,
                None => {
                    let id = builder.frame(frame(part))?;
                    known.insert(part, id);
                    id
                }
            };
            call = builder.callee(call, frame)?;
        }
        ensure!(call != ROOT, "Line {} holds a number and no stack.", i + 1);
        builder.weigh(call, weight)?;
        samples += weight;
    }
    let mut head = Head::new(Format::Folded, Unit::Samples);
    head.samples = samples as u64;
    builder.finish(head)
}

/// The lines that hold a stack, with their number from 0.
fn rows(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, l)| (i, l.trim_end()))
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
}

/// The stack and the number behind its last space.
fn split(row: &str) -> Option<(&str, f64)> {
    let (stack, number) = row.rsplit_once([' ', '\t'])?;
    let digits = number
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'));
    let number = number.parse().ok().filter(|_| digits)?;
    Some((stack, number))
}

/// True for text whose first line is a stack with a number.
pub(super) fn looks_folded(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(4096)];
    if head.iter().any(|b| *b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t')) {
        return false;
    }
    std::str::from_utf8(bytes).is_ok_and(|text| {
        let first = rows(text).next();
        first.is_some_and(|(_, row)| split(row).is_some_and(|(stack, _)| !stack.trim().is_empty()))
    })
}

/// One frame as it is written between two semicolons.
fn frame(text: &str) -> Frame {
    // py-spy names a subprocess with its command line, which may hold anything.
    if let Some(rest) = text.strip_prefix("process ") {
        if rest.starts_with(|c: char| c.is_ascii_digit()) && rest.contains(':') {
            return Frame::named("process");
        }
    }
    if let Some((name, place)) = split_place(text) {
        let (file, line) = match place.rsplit_once(':') {
            Some((file, line)) if !file.is_empty() && is_number(line) => {
                (file, line.parse().ok().and_then(super::line))
            }
            _ => (place, None),
        };
        if is_library(place) {
            return Frame {
                library: Some(place.to_string()),
                ..Frame::named(name)
            };
        }
        if line.is_some() || file.contains('/') || file.starts_with('<') {
            return Frame {
                file: Some(file.to_string()),
                line,
                ..Frame::named(name)
            };
        }
    }
    let name = without_mark(text);
    match name.split_once('`') {
        Some((library, name)) if !library.is_empty() && !name.is_empty() && !library.contains(['<', '(', ' ']) => {
            Frame {
                library: Some(library.to_string()),
                ..Frame::named(name)
            }
        }
        _ => Frame::named(name),
    }
}

/// `name` and `place` of `name (place)`. The place may itself hold brackets.
fn split_place(text: &str) -> Option<(&str, &str)> {
    let inner = text.strip_suffix(')')?;
    let mut open = 1usize;
    for (i, c) in inner.char_indices().rev() {
        match c {
            ')' => open += 1,
            '(' => open -= 1,
            _ => {}
        }
        if open == 0 {
            let name = inner[..i].strip_suffix(' ')?;
            return (!name.is_empty() && i + 1 < inner.len()).then(|| (name, &inner[i + 1..]));
        }
    }
    None
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// `libc.so.6`, `python312.dll`: where `py-spy --native` places a frame of compiled code.
fn is_library(place: &str) -> bool {
    !place.contains(' ') && (place.contains(".so") || [".dylib", ".dll", ".pyd"].iter().any(|e| place.ends_with(e)))
}

/// Without the mark for the kind of a frame: `_[j]` jitted, `_[i]` inlined, `_[k]` kernel, `_[w]` waker.
fn without_mark(name: &str) -> &str {
    let bytes = name.as_bytes();
    match bytes {
        [_, .., b'_', b'[', kind, b']'] if b"jikw01".contains(kind) => &name[..name.len() - 4],
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> (String, Option<String>, Option<u32>, Option<String>) {
        let f = frame(text);
        (f.name, f.file, f.line, f.library)
    }

    #[test]
    fn frames_of_different_tools() {
        let s = |x: &str| Some(x.to_string());
        let cases = [
            (
                "total (/srv/shop/cart.py:12)",
                ("total".into(), s("/srv/shop/cart.py"), Some(12), None),
            ),
            ("total (shop/cart.py)", ("total".into(), s("shop/cart.py"), None, None)),
            (
                "total (cart (copy).py:7)",
                ("total".into(), s("cart (copy).py"), Some(7), None),
            ),
            (
                "<module> (<string>:1)",
                ("<module>".into(), s("<string>"), Some(1), None),
            ),
            ("memcpy (libc.so.6)", ("memcpy".into(), None, None, s("libc.so.6"))),
            ("total", ("total".into(), None, None, None)),
            (
                "com/acme/Cart.total_[j]",
                ("com/acme/Cart.total".into(), None, None, None),
            ),
            (
                "libsystem_malloc.dylib`free",
                ("free".into(), None, None, s("libsystem_malloc.dylib")),
            ),
            (
                "acme::Cart::total(int)",
                ("acme::Cart::total(int)".into(), None, None, None),
            ),
            (
                "<fn(i32) as core::ops::Fn<(i32,)>>::call",
                ("<fn(i32) as core::ops::Fn<(i32,)>>::call".into(), None, None, None),
            ),
            ("thread (0x7F3A)", ("thread (0x7F3A)".into(), None, None, None)),
            (
                "process 412:\"python3 pay.py --key s3cret\"",
                ("process".into(), None, None, None),
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(parsed(text), expected, "{text}");
        }
    }

    #[test]
    fn stacks_with_the_same_start_share_their_calls() {
        let p = read(b"main;parse 3\n\n# a comment\nmain;parse;read 2\nmain 1\nmain;parse 4\r\n").unwrap();
        let nodes: Vec<(&str, f64, f64)> = p
            .nodes
            .iter()
            .map(|n| (p.frames[n.frame as usize].name.as_str(), n.own, n.total))
            .collect();
        assert_eq!(
            nodes,
            [
                ("(all)", 0.0, 10.0),
                ("main", 1.0, 10.0),
                ("parse", 7.0, 9.0),
                ("read", 2.0, 2.0)
            ]
        );
        assert_eq!((p.samples, p.unit, p.sampled), (10, Unit::Samples, true));
    }

    #[test]
    fn a_line_without_a_number_is_named() {
        let error = |text: &str| format!("{:#}", read(text.as_bytes()).unwrap_err());
        assert!(error("main 1\nmain;par").starts_with("Line 2 does not end with a number"));
        assert!(error("main x1").starts_with("Line 1 does not end with a number"));
        assert_eq!(error(" 12"), "Line 1 holds a number and no stack.");
        assert!(error("main -4").contains("negative weights"));
        assert!(error("main 1e999").contains("not a number"));
        assert_eq!(error("main 0\n"), "The profile holds no samples.");
    }
}
