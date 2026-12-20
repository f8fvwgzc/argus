//! The names GORM, bun and xorm make when the code writes none: `OrderLine` is
//! the table `order_lines`, `HomeURL` the column `home_url`.

/// Words GORM reads as one, in the order it looks for them.
const INITIALISMS: &[&str] = &[
    "API", "ASCII", "CPU", "CSS", "DNS", "EOF", "GUID", "HTML", "HTTP", "HTTPS", "ID", "IP", "JSON", "LHS", "QPS",
    "RAM", "RHS", "RPC", "SLA", "SMTP", "SSH", "TLS", "TTL", "UID", "UI", "UUID", "URI", "URL", "UTF8", "VM", "XML",
    "XSRF", "XSS",
];

/// The name of a field or struct in the database, by the rule of GORM.
pub(super) fn snake(name: &str) -> String {
    let value = with_plain_initialisms(name);
    let chars: Vec<char> = value.chars().collect();
    let mut out = String::with_capacity(value.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        let before = i.checked_sub(1).map(|p| chars[p]);
        let next = chars.get(i + 1);
        if !c.is_uppercase() {
            out.push(c);
            continue;
        }
        let after_upper = before.is_some_and(char::is_uppercase);
        let inside = next.is_none_or(|n| n.is_uppercase() || n.is_ascii_digit());
        let word_starts = !(after_upper && inside);
        if word_starts && before.is_some_and(|b| b != '_') && next != Some(&'_') {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// The rule of xorm: every capital starts a word (`UserID` is `user_i_d`).
pub(super) fn snake_of_xorm(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

/// `HomeURL` as `HomeUrl`, so that a word is one capital and small letters.
fn with_plain_initialisms(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        match INITIALISMS.iter().find(|w| rest.starts_with(**w)) {
            Some(word) => {
                out.push_str(&word[..1]);
                out.push_str(&word[1..].to_ascii_lowercase());
                rest = &rest[word.len()..];
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// Words that are their own plural.
const UNCOUNTABLE: &[&str] = &[
    "equipment",
    "information",
    "rice",
    "money",
    "species",
    "series",
    "fish",
    "sheep",
    "jeans",
    "police",
    "milk",
    "salt",
    "time",
    "water",
    "paper",
    "food",
    "art",
    "cash",
    "music",
    "help",
    "luck",
    "oil",
    "progress",
    "rain",
    "research",
    "shopping",
    "software",
    "traffic",
];

const IRREGULAR: &[(&str, &str)] = &[
    ("person", "people"),
    ("man", "men"),
    ("child", "children"),
    ("sex", "sexes"),
    ("move", "moves"),
    ("ombie", "ombies"),
    ("goose", "geese"),
    ("foot", "feet"),
    ("moose", "moose"),
    ("tooth", "teeth"),
];

/// Endings and what stands for them in the plural; the first that fits counts.
const ENDINGS: &[(&str, &str)] = &[
    ("quiz", "quizzes"),
    ("matrix", "matrices"),
    ("vertex", "vertices"),
    ("vertix", "vertices"),
    ("index", "indices"),
    ("indix", "indices"),
    ("x", "xes"),
    ("ch", "ches"),
    ("ss", "sses"),
    ("sh", "shes"),
    ("quy", "quies"),
    ("hive", "hives"),
    ("sis", "ses"),
    ("ta", "ta"),
    ("ia", "ia"),
    ("tum", "ta"),
    ("ium", "ia"),
    ("buffalo", "buffaloes"),
    ("tomato", "tomatoes"),
    ("bus", "buses"),
    ("alias", "aliases"),
    ("status", "statuses"),
    ("octopus", "octopi"),
    ("virus", "viri"),
    ("s", "s"),
];

/// The plural of a word in small letters, by the rules of the package GORM and
/// bun use for the names of their tables.
pub(super) fn plural(word: &str) -> String {
    if word.is_empty() || UNCOUNTABLE.contains(&word) {
        return word.to_string();
    }
    for (one, many) in IRREGULAR {
        if word.ends_with(many) {
            return word.to_string();
        }
        if let Some(start) = word.strip_suffix(one) {
            return format!("{start}{many}");
        }
    }
    match word {
        "ox" => return "oxen".to_string(),
        "mouse" => return "mice".to_string(),
        "louse" => return "lice".to_string(),
        "axis" | "testis" => return format!("{}es", &word[..word.len() - 2]),
        _ => {}
    }
    for (one, many) in ENDINGS {
        if let Some(start) = word.strip_suffix(one) {
            return format!("{start}{many}");
        }
    }
    let before = |at: usize| word.chars().rev().nth(at);
    if word.ends_with('y') && before(1).is_some_and(|c| c.is_ascii_lowercase() && !"aeiouy".contains(c)) {
        return format!("{}ies", &word[..word.len() - 1]);
    }
    if word.ends_with("fe") && before(2).is_some_and(|c| c != 'f') {
        return format!("{}ves", &word[..word.len() - 2]);
    }
    if word.ends_with("lf") || word.ends_with("rf") {
        return format!("{}ves", &word[..word.len() - 1]);
    }
    format!("{word}s")
}

/// The singular of a plain plural (`friends`, `categories`), for the column of a
/// join table. Only the common endings: what it is for is a name that is not certain.
pub(super) fn singular(word: &str) -> String {
    for (one, many) in IRREGULAR {
        if let Some(start) = word.strip_suffix(many) {
            return format!("{start}{one}");
        }
    }
    for (many, one) in [
        ("ies", "y"),
        ("sses", "ss"),
        ("xes", "x"),
        ("ches", "ch"),
        ("shes", "sh"),
        ("ses", "s"),
    ] {
        if let Some(start) = word.strip_suffix(many) {
            return format!("{start}{one}");
        }
    }
    match word.strip_suffix('s') {
        Some(start) if !word.ends_with("ss") => start.to_string(),
        _ => word.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_become_snake_case_like_gorm_makes_them() {
        for (name, want) in [
            ("ID", "id"),
            ("Name", "name"),
            ("UserID", "user_id"),
            ("HomeURL", "home_url"),
            ("HTTPServer", "http_server"),
            ("OrderLine", "order_line"),
            ("SKUCode", "sku_code"),
            ("APIKeyV2", "api_key_v2"),
            ("Already_Snake", "already_snake"),
            ("FollowedByID", "followed_by_id"),
            ("MD5", "md5"),
            ("Größe", "größe"),
            ("", ""),
        ] {
            assert_eq!(snake(name), want, "{name}");
        }
    }

    #[test]
    fn words_get_their_plural() {
        for (one, many) in [
            ("user", "users"),
            ("category", "categories"),
            ("day", "days"),
            ("box", "boxes"),
            ("address", "addresses"),
            ("order_status", "order_statuses"),
            ("person", "people"),
            ("child", "children"),
            ("news", "news"),
            ("equipment", "equipment"),
            ("index", "indices"),
            ("analysis", "analyses"),
            ("knife", "knives"),
            ("shelf", "shelves"),
            ("data", "data"),
            ("cache", "caches"),
            ("people", "people"),
            ("", ""),
        ] {
            assert_eq!(plural(one), many, "{one}");
        }
        assert_eq!(singular("friends"), "friend");
        assert_eq!(singular("categories"), "category");
        assert_eq!(singular("people"), "person");
        assert_eq!(singular("class"), "class");
    }
}
