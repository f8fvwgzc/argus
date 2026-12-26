//! The tags of HTML, and what Vue, Svelte and Astro write in them.

use super::code::find;
use std::ops::Range;

/// The start of an element: `<li class="row">`, `<OrderCard />`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Tag {
    /// Where its `<` stands.
    pub start: usize,
    pub name: Range<usize>,
    pub attributes: Vec<Attribute>,
    /// The first byte behind the last attribute: `/` or `>`.
    pub close: usize,
    pub closes_itself: bool,
    /// Behind its `>`.
    pub end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Attribute {
    /// Empty for `{name}` and `{...rest}`.
    pub name: Range<usize>,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Value {
    None,
    /// `a="x"`: what stands between the quotes.
    Quoted(Range<usize>),
    /// `a=x`
    Bare(Range<usize>),
    /// `a={x}`: what stands between the braces.
    Code(Range<usize>),
    /// `` a=`x` ``, with the back quotes.
    Template(Range<usize>),
    /// `a="x {y} z"` and `a=x{y}`: what stands between each pair of braces.
    Mixed(Vec<Range<usize>>),
}

/// How a language writes the values of attributes.
pub(super) trait Reads {
    /// The end of the code that starts behind the brace at `at`: where the brace stands
    /// that closes it. `None` when none does.
    fn code(&mut self, at: usize) -> Option<usize>;
    /// Braces are code in a tag: `a={x}`, `{x}`.
    const BRACES: bool;
    /// They are code in quotes too: `a="x {y}"`.
    const IN_QUOTES: bool;
    /// `` a=`x` `` is a template.
    const TEMPLATES: bool;
}

/// Vue has no braces in its tags.
pub(super) struct Plain;

impl Reads for Plain {
    fn code(&mut self, _: usize) -> Option<usize> {
        None
    }
    const BRACES: bool = false;
    const IN_QUOTES: bool = false;
    const TEMPLATES: bool = false;
}

/// Elements that have no end.
const WITHOUT_END: &[&[u8]] = &[
    b"area", b"base", b"br", b"col", b"embed", b"hr", b"img", b"input", b"link", b"meta", b"param", b"source",
    b"track", b"wbr",
];

pub(super) fn has_no_end(name: &[u8]) -> bool {
    WITHOUT_END.contains(&name)
}

/// Whether the `<` at `at` starts an element.
pub(super) fn starts_tag(src: &[u8], at: usize) -> bool {
    src.get(at + 1).is_some_and(u8::is_ascii_alphabetic)
}

/// Reads the tag whose `<` stands at `at`. `None` when it does not end before `end`.
pub(super) fn tag<R: Reads>(src: &[u8], at: usize, end: usize, reads: &mut R) -> Option<Tag> {
    let is_of_name = |b: &u8| !b.is_ascii_whitespace() && !matches!(b, b'/' | b'>');
    let name = at + 1..at + 1 + src[at + 1..end].iter().take_while(|b| is_of_name(b)).count();
    let mut tag = Tag {
        start: at,
        attributes: Vec::new(),
        close: name.end,
        closes_itself: false,
        end,
        name,
    };
    let mut at = tag.name.end;
    loop {
        at = behind_blanks(src, at, end);
        match src[at..end].first()? {
            b'>' => {
                (tag.close, tag.end) = (at, at + 1);
                return Some(tag);
            }
            b'/' if src[at..end].get(1) == Some(&b'>') => {
                (tag.close, tag.closes_itself, tag.end) = (at, true, at + 2);
                return Some(tag);
            }
            b'/' => at += 1,
            b'{' if R::BRACES => {
                let close = reads.code(at + 1)?;
                tag.attributes.push(Attribute {
                    name: at..at,
                    value: Value::Code(at + 1..close),
                });
                at = close + 1;
            }
            _ => {
                let (attribute, behind) = attribute(src, at, end, reads)?;
                tag.attributes.push(attribute);
                at = behind;
            }
        }
    }
}

/// `name`, `name="value"` and the like, and what is behind it.
fn attribute<R: Reads>(src: &[u8], at: usize, end: usize, reads: &mut R) -> Option<(Attribute, usize)> {
    let is_of_name = |i: &usize| {
        let b = src[*i];
        // A name can start with `=` in HTML: something has to be read.
        let is_end = b.is_ascii_whitespace() || b == b'>' || (b == b'=' && *i > at);
        !is_end && !(b == b'/' && src.get(i + 1) == Some(&b'>'))
    };
    let name = at..at + (at..end).take_while(is_of_name).count();
    let equals = behind_blanks(src, name.end, end);
    if src[equals..end].first() != Some(&b'=') {
        let behind = name.end;
        let value = Value::None;
        return Some((Attribute { name, value }, behind));
    }
    let at = behind_blanks(src, equals + 1, end);
    let (value, behind) = value(src, at, end, reads)?;
    Some((Attribute { name, value }, behind))
}

fn value<R: Reads>(src: &[u8], at: usize, end: usize, reads: &mut R) -> Option<(Value, usize)> {
    match src[at..end].first()? {
        quote @ (b'"' | b'\'') if R::IN_QUOTES => {
            let (parts, close) = mixed(src, at + 1, end, reads, |b| b == *quote)?;
            src[close..end].first()?;
            let value = match parts.is_empty() {
                true => Value::Quoted(at + 1..close),
                false => Value::Mixed(parts),
            };
            Some((value, close + 1))
        }
        quote @ (b'"' | b'\'') => {
            let close = find(src, &[*quote], at + 1..end)?;
            Some((Value::Quoted(at + 1..close), close + 1))
        }
        b'`' if R::TEMPLATES => {
            let mut code = super::code::Code::new(src, at..end);
            code.behind_template()?;
            Some((Value::Template(at..code.at), code.at))
        }
        b'{' if R::BRACES => {
            let ends = |b: u8| b.is_ascii_whitespace() || b == b'>' || b == b'/';
            let (parts, close) = mixed(src, at, end, reads, ends)?;
            let value = match parts.as_slice() {
                [only] if only.end + 1 == close => Value::Code(only.clone()),
                _ => Value::Mixed(parts),
            };
            Some((value, close))
        }
        _ => {
            let ends = |b: u8| b.is_ascii_whitespace() || b == b'>';
            if R::BRACES {
                let (parts, close) = mixed(src, at, end, reads, ends)?;
                return Some((Value::Mixed(parts), close));
            }
            let length = src[at..end].iter().take_while(|b| !ends(**b)).count();
            Some((Value::Bare(at..at + length), at + length))
        }
    }
}

/// The code in braces up to a byte that ends the value, and where that stands.
fn mixed<R: Reads>(
    src: &[u8],
    mut at: usize,
    end: usize,
    reads: &mut R,
    ends: impl Fn(u8) -> bool,
) -> Option<(Vec<Range<usize>>, usize)> {
    let mut parts = Vec::new();
    while at < end && !ends(src[at]) {
        if src[at] == b'{' {
            let close = reads.code(at + 1)?;
            parts.push(at + 1..close);
            at = close;
        }
        at += 1;
    }
    Some((parts, at.min(end)))
}

pub(super) fn behind_blanks(src: &[u8], at: usize, end: usize) -> usize {
    at + src[at.min(end)..end]
        .iter()
        .take_while(|b| b.is_ascii_whitespace())
        .count()
}

/// Where the end tag of an element starts whose content is no markup, like that of
/// `<script>`, and what is behind it. A browser and the compilers take the first one, also
/// when it stands in a text of the script.
pub(super) fn end_of_raw(src: &[u8], name: &[u8], at: usize, end: usize) -> Option<(usize, usize)> {
    let mut from = at;
    loop {
        let close = find(src, b"</", from..end)?;
        let behind = close + 2 + name.len();
        let is_it = src.get(close + 2..behind).is_some_and(|n| n.eq_ignore_ascii_case(name))
            && src
                .get(behind)
                .is_none_or(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'>'));
        if is_it && behind <= end {
            let after = find(src, b">", behind..end).map_or(end, |i| i + 1);
            return Some((close, after));
        }
        from = close + 2;
    }
}

/// The value of an attribute that is plain text: `ts` of `lang="ts"`.
pub(super) fn text_of<'s>(src: &'s [u8], tag: &Tag, name: &[u8]) -> Option<&'s [u8]> {
    tag.attributes.iter().find_map(|a| match &a.value {
        Value::Quoted(v) | Value::Bare(v) if &src[a.name.clone()] == name => Some(&src[v.clone()]),
        _ => None,
    })
}

pub(super) fn has(src: &[u8], tag: &Tag, name: &[u8]) -> bool {
    tag.attributes.iter().any(|a| &src[a.name.clone()] == name)
}

#[cfg(test)]
mod tests {
    use super::super::code::closing_brace;
    use super::*;

    struct Braces<'s>(&'s [u8]);

    impl Reads for Braces<'_> {
        fn code(&mut self, at: usize) -> Option<usize> {
            closing_brace(self.0, at, self.0.len())
        }
        const BRACES: bool = true;
        const IN_QUOTES: bool = true;
        const TEMPLATES: bool = true;
    }

    /// The name, each attribute as `name|kind|value`, and what is behind the tag.
    fn read<R: Reads>(src: &str, reads: &mut R) -> Option<(String, Vec<String>, String)> {
        let tag = tag(src.as_bytes(), 0, src.len(), reads)?;
        let attributes = tag.attributes.iter().map(|a| {
            let (kind, parts) = match &a.value {
                Value::None => ("none", vec![]),
                Value::Quoted(v) => ("quoted", vec![v.clone()]),
                Value::Bare(v) => ("bare", vec![v.clone()]),
                Value::Code(v) => ("code", vec![v.clone()]),
                Value::Template(v) => ("template", vec![v.clone()]),
                Value::Mixed(v) => ("mixed", v.clone()),
            };
            let parts: Vec<&str> = parts.into_iter().map(|v| &src[v]).collect();
            format!("{}|{kind}|{}", &src[a.name.clone()], parts.join(","))
        });
        let close = if tag.closes_itself { "/" } else { "" };
        let name = format!("{}{close}", &src[tag.name.clone()]);
        Some((name, attributes.collect(), src[tag.end..].to_string()))
    }

    fn is(name: &str, attributes: &[&str], behind: &str) -> Option<(String, Vec<String>, String)> {
        let attributes = attributes.iter().map(|a| a.to_string()).collect();
        Some((name.to_string(), attributes, behind.to_string()))
    }

    #[test]
    fn a_tag_of_vue_has_its_code_in_quotes() {
        assert_eq!(
            read(
                "<li v-for=\"a in b\" :key='a > 1' @click.stop = \"go\" #item v-else class=x>text",
                &mut Plain
            ),
            is(
                "li",
                &[
                    "v-for|quoted|a in b",
                    ":key|quoted|a > 1",
                    "@click.stop|quoted|go",
                    "#item|none|",
                    "v-else|none|",
                    "class|bare|x",
                ],
                "text"
            )
        );
        assert_eq!(read("<Base.Button/>x", &mut Plain), is("Base.Button/", &[], "x"));
        assert_eq!(read("<a href=/x/y>z", &mut Plain), is("a", &["href|bare|/x/y"], "z"));
        assert_eq!(
            read("<a :b=\"{ c }\" {d}>", &mut Plain),
            is("a", &[":b|quoted|{ c }", "{d}|none|"], "")
        );
    }

    #[test]
    fn a_tag_of_svelte_has_it_in_braces() {
        let src = "<Row {note} {...rest} on:click|once={() => go('>')} class=\"a {b ? \"x\" : 'y'} c\" d=e{f} g={h}/>i";
        assert_eq!(
            read(src, &mut Braces(src.as_bytes())),
            is(
                "Row/",
                &[
                    "|code|note",
                    "|code|...rest",
                    "on:click|once|code|() => go('>')",
                    "class|mixed|b ? \"x\" : 'y'",
                    "d|mixed|f",
                    "g|code|h",
                ],
                "i"
            )
        );
        let src = "<a b=`x ${c({ d: `y` })}` e>";
        assert_eq!(
            read(src, &mut Braces(src.as_bytes())),
            is("a", &["b|template|`x ${c({ d: `y` })}`", "e|none|"], "")
        );
    }

    #[test]
    fn a_tag_that_does_not_end_is_none() {
        for src in ["<a", "<a b", "<a b=", "<a b=\"c>", "<a b={c>", "<a b=`c>", "<a /"] {
            assert_eq!(read(src, &mut Braces(src.as_bytes())), None, "{src}");
        }
        assert_eq!(read("<a b='", &mut Plain), None);
    }

    #[test]
    fn a_script_ends_at_the_first_end_tag() {
        let end =
            |src: &str| end_of_raw(src.as_bytes(), b"script", 0, src.len()).map(|(a, b)| (a, src[b..].to_string()));
        assert_eq!(end("a </b> '</script>' c"), Some((8, "' c".to_string())));
        assert_eq!(end("</scripts></SCRIPT\n>c"), Some((10, "c".to_string())));
        assert_eq!(end("a"), None);
    }
}
