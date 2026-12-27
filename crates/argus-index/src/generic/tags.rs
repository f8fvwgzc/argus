//! Runs a tags query over a file. The crate `tree_sitter_tags` does this too, but
//! with one cursor over the whole tree: in `a.b().c().d()` every call is written
//! inside the next one and waits for its name until everything in it is read, and
//! for each node the cursor looks at every call that waits. A chain of n calls
//! costs n * n steps. Here a tree is read in pieces of a few levels, so only the
//! calls of one piece can wait at a time.

use anyhow::{bail, Context, Result};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::ops::Range;
use tree_sitter::{Language, Node, Parser, Query, QueryCursor, QueryMatch, QueryPredicateArg, StreamingIterator, Tree};

/// Levels of the tree that are read in one piece. Written code is rarely deeper.
const LEVELS: u32 = 64;

/// A name the query found, and what it names.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Tag<'q> {
    /// The definition or the call the name belongs to, the name included.
    pub range: Range<usize>,
    pub name_range: Range<usize>,
    /// The byte column the name starts in.
    pub column: usize,
    /// The comments the query takes for the doc of a definition.
    pub docs: Option<String>,
    pub is_definition: bool,
    /// `function` for `@definition.function`, `call` for `@reference.call`.
    pub syntax: &'q str,
}

/// What a capture of the query stands for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    Name,
    /// A name that is none (`def` in Elixir), whatever a later pattern says.
    Ignored,
    Doc,
    /// The code a local variable is known in.
    Scope,
    Local,
    Tagged {
        is_definition: bool,
    },
    Other,
}

/// What a pattern of the query asks for besides its captures.
#[derive(Debug, Default)]
struct Pattern {
    /// `#is-not? local`: the name of a local variable is no match.
    not_local: bool,
    /// `#set! local.scope-inherits false`: the scope does not know the variables around it.
    closed: bool,
    /// `#select-adjacent! @doc @x`: only the comments that touch `@x` are its doc.
    adjacent_to: Option<u32>,
    /// `#strip! @doc "..."`: the comment signs are no part of the doc.
    strip: bool,
}

/// A tags query, compiled, with a locals query in front of it.
#[derive(Debug)]
pub(super) struct TagsQuery {
    language: Language,
    query: Query,
    roles: Vec<Role>,
    patterns: Vec<Pattern>,
}

/// One thing a match says, at the place it says it about.
struct Found<'q> {
    at: Range<usize>,
    pattern: usize,
    what: What<'q>,
}

enum What<'q> {
    Scope,
    Local,
    Ignored,
    Tag(Tag<'q>),
}

/// The variables of a scope that is open while the names are gone through.
struct Scope<'s> {
    end: usize,
    closed: bool,
    locals: HashSet<&'s [u8]>,
}

impl TagsQuery {
    pub fn new(language: Language, tags: &str, locals: &str) -> Result<TagsQuery> {
        let query = Query::new(&language, &format!("{locals}{tags}"))?;
        let roles = query
            .capture_names()
            .iter()
            .map(|name| role(name))
            .collect::<Result<_>>()?;
        let patterns = (0..query.pattern_count()).map(|i| pattern(&query, i)).collect();
        Ok(TagsQuery {
            language,
            query,
            roles,
            patterns,
        })
    }

    /// Every tag of a file, one for each name, in the order of the names. When
    /// several patterns tag one name, the first of them in the query counts.
    pub fn tags(&self, tree: &Tree, src: &[u8]) -> Vec<Tag<'_>> {
        self.tags_in_pieces(tree, src, LEVELS)
    }

    /// The syntax tree of a file in the language of the query.
    pub fn parse(&self, src: &[u8]) -> Result<Tree> {
        let mut parser = Parser::new();
        parser.set_language(&self.language)?;
        crate::within::parse(&mut parser, src).context("the file was not parsed")
    }

    fn tags_in_pieces(&self, tree: &Tree, src: &[u8], levels: u32) -> Vec<Tag<'_>> {
        let mut found = self.found(tree.root_node(), src, levels);
        // Outer before inner, so that a scope is open when its variables come.
        found.sort_by_key(|f| (f.at.start, Reverse(f.at.end), f.pattern));
        let mut tags = self.named(found, src);
        tags.sort_by_key(|t| (t.name_range.start, t.name_range.end));
        tags
    }

    /// Everything the query matches in the tree, read in pieces of `levels` levels.
    fn found<'q>(&'q self, root: Node, src: &[u8], levels: u32) -> Vec<Found<'q>> {
        let mut found = Vec::new();
        let mut cursor = QueryCursor::new();
        cursor.set_max_start_depth(Some(levels));
        let mut pieces = vec![root];
        while let Some(piece) = pieces.pop() {
            let mut matches = cursor.matches(&self.query, piece, src);
            while let Some(m) = matches.next() {
                // What starts at the top of a piece was found at the bottom of the
                // piece above, where the comments next to it are seen too.
                if piece == root || m.captures().iter().all(|c| c.node != piece) {
                    self.read(m, src, &mut found);
                }
            }
            drop(matches);
            pieces.extend(nodes_below(piece, levels));
        }
        found
    }

    /// Adds what one match says.
    fn read<'q>(&'q self, m: &QueryMatch, src: &[u8], found: &mut Vec<Found<'q>>) {
        let pattern = &self.patterns[m.pattern_index];
        let mut name = None;
        let mut tagged = None;
        let mut ignored = false;
        let mut docs = Vec::new();
        for c in m.captures() {
            let mut say = |what| {
                found.push(Found {
                    at: c.node.byte_range(),
                    pattern: m.pattern_index,
                    what,
                })
            };
            match self.roles[c.index as usize] {
                Role::Scope => say(What::Scope),
                Role::Local => say(What::Local),
                Role::Name => name = Some(c.node),
                Role::Ignored => (name, ignored) = (Some(c.node), true),
                Role::Doc => docs.push(c.node),
                Role::Tagged { is_definition } => tagged = Some((c, is_definition)),
                Role::Other => {}
            }
        }
        let Some(name) = name else { return };
        let what = match tagged {
            Some(_) if name.has_error() => return,
            Some((c, is_definition)) => {
                let beside = m.captures().iter().find(|c| Some(c.index) == pattern.adjacent_to);
                if let Some(beside) = beside {
                    docs.drain(..first_adjacent(&docs, beside.node));
                }
                let whole = c.node.byte_range();
                What::Tag(Tag {
                    range: whole.start.min(name.start_byte())..whole.end.max(name.end_byte()),
                    name_range: name.byte_range(),
                    column: name.start_position().column,
                    docs: doc_text(&docs, src, pattern.strip),
                    is_definition,
                    syntax: self.syntax(c.index),
                })
            }
            None if ignored => What::Ignored,
            None => return,
        };
        found.push(Found {
            at: name.byte_range(),
            pattern: m.pattern_index,
            what,
        });
    }

    fn syntax(&self, capture: u32) -> &str {
        let name = self.query.capture_names()[capture as usize];
        name.split_once('.').map_or(name, |(_, syntax)| syntax)
    }

    /// The tags that count among what was found, which is sorted by place.
    fn named<'q>(&self, found: Vec<Found<'q>>, src: &[u8]) -> Vec<Tag<'q>> {
        let mut tags: Vec<Tag> = Vec::new();
        let mut open: Vec<Scope> = Vec::new();
        let mut last: Option<Range<usize>> = None;
        for Found { at, pattern, what } in found {
            while open.last().is_some_and(|s| s.end <= at.start) {
                open.pop();
            }
            match what {
                What::Scope => open.push(Scope {
                    end: at.end,
                    closed: self.patterns[pattern].closed,
                    locals: HashSet::new(),
                }),
                What::Local => {
                    if let Some(scope) = open.last_mut() {
                        scope.locals.insert(&src[at]);
                    }
                }
                What::Tag(_) if self.patterns[pattern].not_local && is_local(&open, &src[at.clone()]) => {}
                // An earlier pattern spoke of this name.
                _ if last.as_ref() == Some(&at) => {}
                What::Ignored => last = Some(at),
                What::Tag(tag) => {
                    last = Some(at);
                    tags.push(tag);
                }
            }
        }
        tags
    }
}

/// True for a variable of the innermost open scope, or of one around it as far
/// as the scopes inside let it through.
fn is_local(open: &[Scope], name: &[u8]) -> bool {
    for scope in open.iter().rev() {
        if scope.locals.contains(name) {
            return true;
        }
        if scope.closed {
            return false;
        }
    }
    false
}

fn role(capture: &str) -> Result<Role> {
    Ok(match capture {
        "name" => Role::Name,
        "ignore" => Role::Ignored,
        "doc" => Role::Doc,
        "local.scope" => Role::Scope,
        "local.definition" => Role::Local,
        _ if capture.starts_with("definition.") => Role::Tagged { is_definition: true },
        _ if capture.starts_with("reference.") => Role::Tagged { is_definition: false },
        "local.reference" => Role::Other,
        _ => bail!("no capture is called @{capture}"),
    })
}

fn pattern(query: &Query, index: usize) -> Pattern {
    let mut pattern = Pattern {
        not_local: query
            .property_predicates(index)
            .iter()
            .any(|(p, holds)| !holds && p.key.as_ref() == "local"),
        closed: query
            .property_settings(index)
            .iter()
            .any(|p| p.key.as_ref() == "local.scope-inherits" && p.value.as_deref() == Some("false")),
        ..Pattern::default()
    };
    for p in query.general_predicates(index) {
        match (p.operator.as_ref(), p.args.get(1)) {
            ("select-adjacent!", Some(QueryPredicateArg::Capture(to))) => pattern.adjacent_to = Some(*to),
            ("strip!", _) => pattern.strip = true,
            _ => {}
        }
    }
    pattern
}

/// The nodes `levels` below `top` that hold others.
fn nodes_below<'t>(top: Node<'t>, levels: u32) -> Vec<Node<'t>> {
    let mut found = Vec::new();
    let mut cursor = top.walk();
    loop {
        let node = cursor.node();
        let left = levels - cursor.depth();
        if left == 0 {
            if node.child_count() > 0 {
                found.push(node);
            }
        // With fewer nodes in it than levels to go, it does not reach that deep.
        } else if node.descendant_count() > left as usize && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
}

/// The first of `docs` from which on each comment ends on the line above the
/// next one, and the last one right above `beside`.
fn first_adjacent(docs: &[Node], beside: Node) -> usize {
    let mut row = beside.start_position().row;
    let mut first = docs.len();
    while first > 0 && docs[first - 1].end_position().row + 1 >= row {
        first -= 1;
        row = docs[first].start_position().row;
    }
    first
}

/// The text of the comments, one after the other.
fn doc_text(docs: &[Node], src: &[u8], strip: bool) -> Option<String> {
    let texts: Vec<&str> = docs
        .iter()
        .filter_map(|d| std::str::from_utf8(&src[d.byte_range()]).ok())
        .map(|t| if strip { without_signs(t) } else { t })
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

/// A comment without the signs around it. The queries write them as a regular
/// expression: `^//\s*` in Go, `^#\s*` in Ruby, `^\(\*+\s*|\s*\*+\)$` in OCaml.
/// No other query strips.
fn without_signs(comment: &str) -> &str {
    if let Some(text) = comment.strip_prefix("//").or_else(|| comment.strip_prefix('#')) {
        return text.trim_start();
    }
    let stars = |t: &str| t.starts_with('*');
    let text = match comment.strip_prefix('(') {
        Some(text) if stars(text) => text.trim_start_matches('*').trim_start(),
        _ => return comment,
    };
    match text.strip_suffix(')') {
        Some(t) if t.ends_with('*') => t.trim_end_matches('*').trim_end(),
        _ => text,
    }
}

#[cfg(test)]
mod tests {
    use super::super::grammars::{by_extension, Query as Written};
    use super::*;

    fn query(ext: &str) -> (Language, String, &'static str) {
        let g = by_extension(ext).unwrap();
        let tags = match g.query {
            Written::Crate { ours, theirs } => format!("{ours}\n{theirs}"),
            Written::Own(q) => q.to_string(),
        };
        (g.language.into(), tags, g.locals)
    }

    /// The fields of a [`Tag`].
    type Fields = (Range<usize>, Range<usize>, usize, Option<String>, bool, String);

    /// The tags the crate `tree_sitter_tags` reads, without the names it ignores.
    fn of_the_crate(ext: &str, src: &str) -> Vec<Fields> {
        let (language, tags, locals) = query(ext);
        let config = tree_sitter_tags::TagsConfiguration::new(language, &tags, locals).unwrap();
        let mut context = tree_sitter_tags::TagsContext::new();
        let (tags, _) = context.generate_tags(&config, src.as_bytes(), None).unwrap();
        let mut tags: Vec<_> = tags
            .map(|t| t.unwrap())
            .filter(|t| t.range.start != usize::MAX)
            .map(|t| {
                let syntax = config.syntax_type_name(t.syntax_type_id).to_string();
                (
                    t.range,
                    t.name_range,
                    t.span.start.column,
                    t.docs,
                    t.is_definition,
                    syntax,
                )
            })
            .collect();
        tags.sort_by_key(|t| (t.1.start, t.1.end));
        tags
    }

    const SOURCES: [(&str, &str); 6] = [
        (
            "rs",
            "/// Adds up.\nfn total() -> u8 { cart().items(1).map(|i| price(i)).sum::<u8>() }\nimpl Cart { fn new() -> Cart { Cart::of(vec![a(1)]) } }\n",
        ),
        (
            "go",
            "package shop\n\n// Total adds up.\n//\n//  # Every item counts.\nfunc Total() int { return cart().Items(1).Sum(price(2)) }\n\n/* Pay pays. */\nfunc (c *Cart) Pay() { c.bank.Send(c.Total()) }\n",
        ),
        (
            "rb",
            "limit = 3\nlimit\n# far away\n\n# A cart.\n#   Two lines.\nclass Cart\n  # Adds up.\n  def total(tax, sum = 0)\n    items.map { |item| price(item) + extra }.each do |x|\n      x.add(tax, limit)\n      sum = x\n    end.last(sum)\n  end\n  def tax=(value)\n    item\n  end\nend\n",
        ),
        (
            "ml",
            "(** Adds up. *)\nlet total items = List.fold_left (fun a b -> a + price b) 0 items\n\n(* A shop. **)\nmodule Shop = struct\n  (** Pays. *)\n  let pay x = send (total x)\nend\n",
        ),
        (
            "ex",
            "defmodule Shop.Cart do\n  def total(items), do: items |> Enum.map(&price/1) |> Enum.sum()\n  defp price(item), do: item.price\nend\n",
        ),
        (
            "cpp",
            "TEST(Cart, Adds) { cart().add(1).add(price(2)); }\nint Cart::total() const { return items().sum(); }\n",
        ),
    ];

    #[test]
    fn the_tags_are_those_of_the_crate_however_small_the_pieces_are() {
        for (ext, src) in SOURCES {
            let expected = of_the_crate(ext, src);
            assert!(expected.len() > 4, "{ext}: {expected:?}");
            let (language, tags, locals) = query(ext);
            let query = TagsQuery::new(language, &tags, locals).unwrap();
            for levels in [1, 2, 3, 7, LEVELS] {
                let tree = query.parse(src.as_bytes()).unwrap();
                let tags: Vec<_> = query
                    .tags_in_pieces(&tree, src.as_bytes(), levels)
                    .into_iter()
                    .map(|t| {
                        (
                            t.range,
                            t.name_range,
                            t.column,
                            t.docs,
                            t.is_definition,
                            t.syntax.to_string(),
                        )
                    })
                    .collect();
                assert_eq!(tags, expected, "{ext} in pieces of {levels} levels");
            }
        }
    }

    #[test]
    fn comment_signs_are_stripped_as_the_queries_write_them() {
        for (comment, text) in [
            ("//  # Adds up.", "# Adds up."),
            ("/* Adds up. */", "/* Adds up. */"),
            ("#Adds up", "Adds up"),
            ("=begin\nAdds up\n=end", "=begin\nAdds up\n=end"),
            ("(** Adds (up). **)", "Adds (up)."),
            ("(*)", ")"),
            ("(**)", ")"),
            ("(* *)", ""),
        ] {
            assert_eq!(without_signs(comment), text, "{comment}");
        }
    }

    #[test]
    fn a_capture_no_one_reads_is_an_error() {
        let rust = Language::from(tree_sitter_rust::LANGUAGE);
        let error = TagsQuery::new(rust, "(function_item name: (_) @nam) @definition.function", "").unwrap_err();
        assert!(error.to_string().contains("@nam"), "{error}");
    }
}
