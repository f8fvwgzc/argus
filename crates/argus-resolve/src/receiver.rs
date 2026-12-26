//! What a call is made on, as the call has it, cut into its steps:
//! `self.store.files(x)` is `self`, `store` and a call of `files`.
//!
//! The types that facts name are written the same way (`Store::open()`,
//! `common.Config`), so they are read here too.

/// Receivers are kept up to this many characters. What is longer lost its end,
/// and with it what the member is called on.
const KEPT: usize = 80;

/// One name of a receiver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Step<'t> {
    pub name: &'t str,
    pub is_call: bool,
    /// What stands between the parentheses of a call.
    pub given: &'t str,
    /// The value is taken out of what is around it: `open(path)?`.
    pub is_taken_out: bool,
    /// The text up to and with the name: `crate::store` at `store`.
    pub path: &'t str,
}

/// A receiver, or a type that a fact names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Written<'t> {
    /// `Owner` of `((Owner) found).name()`: the steps are made on it.
    pub cast: Option<&'t str>,
    pub steps: Vec<Step<'t>>,
}

/// With the `#` of a private field of JavaScript: `this.#store`.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '@' | '#')
}

/// Where the bracket that opens `text` is closed, without the brackets in texts.
fn closing(text: &str) -> Option<usize> {
    let mut open: Vec<char> = Vec::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '(' => open.push(')'),
            '[' => open.push(']'),
            '<' if text.starts_with('<') => open.push('>'),
            '{' => open.push('}'),
            ')' | ']' | '}' | '>' => {
                if open.last() == Some(&c) {
                    open.pop();
                    if open.is_empty() {
                        return Some(at);
                    }
                } else if c != '>' {
                    return None;
                }
            }
            '"' | '\'' | '`' => {
                let rest = &text[at + 1..];
                // A `'` can also be the start of a lifetime.
                if let Some(end) = end_of_text(rest, c) {
                    let until = at + 1 + end;
                    while chars.clone().next().is_some_and(|(i, _)| i <= until) {
                        chars.next();
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn end_of_text(rest: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    rest.char_indices()
        .find(|(_, c)| {
            let ends = *c == quote && !escaped;
            escaped = *c == '\\' && !escaped;
            ends
        })
        .map(|(at, _)| at)
}

/// A type without its arguments: `Map` of `Map<String, Owner>`.
fn without_arguments(written: &str) -> &str {
    written.split(['<', '[']).next().unwrap_or(written).trim()
}

/// Whether a text is the name of a type and nothing else.
fn is_type(text: &str) -> bool {
    let name = without_arguments(text.trim().trim_end_matches(['?', '!']));
    !name.is_empty() && name.chars().all(|c| is_word(c) || matches!(c, '.' | ':'))
}

impl<'t> Written<'t> {
    /// `None` for what is no chain of names: a text, an index, a sum.
    pub fn of(text: &'t str) -> Option<Written<'t>> {
        if text.chars().count() >= KEPT {
            return None;
        }
        Written::read(text.trim(), 4)
    }

    fn read(text: &'t str, depth: u8) -> Option<Written<'t>> {
        let text = text.trim_start_matches(['&', '*']).trim_start();
        let text = text.strip_prefix("mut ").unwrap_or(text);
        if !text.starts_with('(') {
            return Written::chain(text);
        }
        let close = closing(text)?;
        let inner = text[1..close].trim();
        let rest = text[close + 1..].trim_start_matches(['!', '?']);
        let mut before = match depth {
            0 => return None,
            _ => Written::group(inner, depth - 1)?,
        };
        if rest.is_empty() {
            return Some(before);
        }
        let behind = Written::chain(rest.strip_prefix('.')?)?;
        before.steps.extend(behind.steps);
        Some(before)
    }

    /// What is between parentheses: `(Owner) found`, `found as Owner`,
    /// `await repository.load()`, `new Owner(name)`.
    fn group(inner: &'t str, depth: u8) -> Option<Written<'t>> {
        if inner.starts_with('(') {
            let close = closing(inner)?;
            let (ty, behind) = (&inner[1..close], inner[close + 1..].trim());
            let starts_value = behind.starts_with(|c: char| is_word(c) || c == '(');
            if starts_value && is_type(ty) {
                return Some(Written::cast(ty));
            }
        }
        for sign in [" as? ", " as "] {
            let Some((value, ty)) = inner.rsplit_once(sign) else {
                continue;
            };
            // `(store as any).load()` only keeps the compiler quiet.
            return match ty.trim() {
                "any" => Written::read(value.trim(), depth),
                ty => is_type(ty).then(|| Written::cast(ty)),
            };
        }
        if let Some(waited) = inner.strip_prefix("await ") {
            let mut found = Written::read(waited.trim(), depth)?;
            found.steps.last_mut()?.is_taken_out = true;
            return Some(found);
        }
        Written::read(inner.strip_prefix("new ").unwrap_or(inner), depth)
    }

    fn cast(ty: &'t str) -> Written<'t> {
        Written {
            cast: Some(without_arguments(ty.trim().trim_end_matches(['?', '!']))),
            steps: Vec::new(),
        }
    }

    fn chain(text: &'t str) -> Option<Written<'t>> {
        let mut steps = Vec::new();
        let mut at = 0;
        loop {
            let rest = &text[at..];
            let len = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
            if len == 0 || rest.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            let mut step = Step {
                name: &rest[..len],
                is_call: false,
                given: "",
                is_taken_out: false,
                path: &text[..at + len],
            };
            at += len;
            // Type arguments stand before the parentheses, and for Rust behind `::`.
            for sign in ["::<", "<", "["] {
                let Some(behind) = text[at..].strip_prefix(sign) else {
                    continue;
                };
                let open = text.len() - behind.len() - 1;
                let close = open + closing(&text[open..])?;
                // `items[0]`: one of them, and not what it is in.
                if sign == "[" && !text[close + 1..].starts_with('(') {
                    return None;
                }
                at = close + 1;
                break;
            }
            if text[at..].starts_with('(') {
                let close = at + closing(&text[at..])?;
                step.given = text[at + 1..close].trim();
                step.is_call = true;
                at = close + 1;
            }
            let signs = text[at..].len() - text[at..].trim_start_matches(['?', '!']).len();
            step.is_taken_out = signs > 0;
            at += signs;
            if text[at..].starts_with('(') {
                return None;
            }
            steps.push(step);
            if text[at..].is_empty() {
                return Some(Written { cast: None, steps });
            }
            let sign = ["::", "->", "."].into_iter().find(|s| text[at..].starts_with(s))?;
            at += sign.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The steps of a text; a call has `()` behind it, and `?` what is taken out.
    fn steps(text: &str) -> Option<String> {
        let found = Written::of(text)?;
        let steps = found.steps.iter().map(|s| {
            let call = if s.is_call { "()" } else { "" };
            format!("{}{call}{}", s.name, if s.is_taken_out { "?" } else { "" })
        });
        let cast = found.cast.map(|c| format!("({c})"));
        Some(cast.into_iter().chain(steps).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn a_receiver_is_cut_into_fields_and_calls() {
        for (text, want) in [
            ("mapper", "mapper"),
            ("self.store.files", "self store files"),
            ("owners.findById(id, \") (\")", "owners findById()"),
            ("Store::open(p)?", "Store open()?"),
            ("store.find::<Order>(1)", "store find()"),
            ("listOf<Int>(1)", "listOf()"),
            ("owner?.pet!!", "owner? pet?"),
            ("common.New[int](db).Orders", "common New() Orders"),
            ("$this->store", "$this store"),
            ("this@Outer.store", "this@Outer store"),
        ] {
            assert_eq!(steps(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn a_cast_and_a_wait_say_what_is_in_the_parentheses() {
        for (text, want) in [
            ("((Owner) found)", "(Owner)"),
            ("((Owner<Pet>) find(x)).pets()", "(Owner) pets()"),
            ("(found as Owner)", "(Owner)"),
            ("(found as? shop.Owner)", "(shop.Owner)"),
            ("(await store.load(id))", "store load()?"),
            ("(new Owner(name))", "Owner()"),
            ("(&self.store)", "self store"),
            ("(*store).files", "store files"),
        ] {
            assert_eq!(steps(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn what_is_no_chain_of_names_is_not_read() {
        for text in [
            "",
            "\"text\"",
            "items[0]",
            "(a + b)",
            "(a ?: b)",
            "a.",
            "f(x",
            "handlers(x)(y)",
            "3",
            "a b",
            "(Owner) found",
        ] {
            assert_eq!(steps(text), None, "{text}");
        }
        let long = format!("store.find({})", "x".repeat(KEPT));
        assert_eq!(steps(&long), None, "its end may be cut off");
    }

    #[test]
    fn a_call_keeps_what_it_is_given() {
        let found = Written::of("useCart(.cart.items).open( a, b(c) )").expect("a chain");
        let given: Vec<&str> = found.steps.iter().map(|s| s.given).collect();
        assert_eq!(given, [".cart.items", "a, b(c)"]);
    }

    #[test]
    fn the_first_steps_are_a_path() {
        let found = Written::of("crate::store::Store::open(p).files").expect("a chain");
        assert_eq!(found.steps[0].path, "crate");
        assert_eq!(found.steps[2].path, "crate::store::Store");
    }
}
