//! The columns in an expression.

/// A part of an expression: a column, by its place in the table, or the text
/// between two columns. With the place instead of the name, a column that gets
/// another name has it in every expression at once.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Piece {
    Column(usize),
    Text(String),
}

/// Cuts an expression at the columns it names. What stands in single quotes is
/// a value; a name can stand in other quotes.
pub(super) fn pieces(text: &str, column: impl Fn(&str) -> Option<usize>) -> Vec<Piece> {
    if let Some(c) = column(text.trim()) {
        return vec![Piece::Column(c)];
    }
    let mut found = Vec::new();
    let mut done = 0;
    let mut cut = |from: usize, to: usize| {
        if let Some(c) = column(&text[from..to]) {
            if done < from {
                found.push(Piece::Text(text[done..from].to_string()));
            }
            found.push(Piece::Column(c));
            done = to;
        }
    };
    // Where the word or the quoted text that is being read starts.
    let mut word: Option<usize> = None;
    let mut quoted: Option<(char, usize)> = None;
    for (at, c) in text.char_indices() {
        if let Some((quote, from)) = quoted {
            if c == quote {
                if quote != '\'' {
                    cut(from, at);
                }
                quoted = None;
            }
            continue;
        }
        if c.is_alphanumeric() || c == '_' || c == '$' {
            word.get_or_insert(at);
            continue;
        }
        if let Some(from) = word.take() {
            cut(from, at);
        }
        if matches!(c, '\'' | '"' | '`') {
            quoted = Some((c, at + c.len_utf8()));
        }
    }
    if let Some(from) = word {
        cut(from, text.len());
    }
    if done < text.len() {
        found.push(Piece::Text(text[done..].to_string()));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expression with `<0>` for the first column and so on.
    fn cut(text: &str) -> String {
        let columns = ["email", "größe", "order id"];
        let found = pieces(text, |name| columns.iter().position(|c| *c == name.to_lowercase()));
        let text = found.iter().map(|piece| match piece {
            Piece::Column(c) => format!("<{c}>"),
            Piece::Text(text) => text.clone(),
        });
        text.collect()
    }

    #[test]
    fn columns_are_words_and_never_in_a_value() {
        assert_eq!(cut("lower(Email)"), "lower(<0>)");
        assert_eq!(cut("\"email\" DESC"), "\"<0>\" DESC");
        assert_eq!(cut(" Email "), "<0>");
        assert_eq!(cut("Order Id"), "<2>");
        assert_eq!(cut("`order id` > 1 AND größe"), "`<2>` > 1 AND <1>");
        for text in [
            "",
            "email_hash",
            "data->>'email'",
            "name = 'it''s email'",
            "'email",
            "\"email",
        ] {
            assert_eq!(cut(text), text);
        }
        assert_eq!(cut("email=email or 'x' = email"), "<0>=<0> or 'x' = <0>");
    }
}
