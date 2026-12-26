//! One function as the comparison keeps it: numbers in place of words.

use super::left_out::{self, Why};
use argus_core::{content_hash, fact, kind, lang, store, FactSite, NodeLabel, NodeRec, ParsedFile, SymbolRec};
use argus_index::wording::{Reach, Word, Wording};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

/// Fewer words than this say too little to be compared.
pub(super) const FEWEST_WORDS: u32 = 14;

/// A larger file is written by a machine, or holds data.
const MOST_BYTES: usize = 1024 * 1024;

/// What is kept of one file: its functions, and what its other symbols say
/// about them.
#[derive(Debug, Default)]
pub(super) struct FileKept {
    pub path: String,
    /// Content hash of the file these functions were read from.
    pub hash: String,
    /// Languages whose functions are compared with each other.
    pub family: &'static str,
    /// The functions that are compared, in the order of the file.
    pub functions: Vec<Function>,
    /// How many are not, by reason.
    pub left_out: BTreeMap<Why, usize>,
    /// Functions that say too little, and those whose syntax was not found.
    pub small: usize,
    pub unread: usize,
    /// Every name that is defined here.
    pub names: HashSet<String>,
    /// The comment at its head says that it is a copy of something.
    pub says_copy: bool,
    /// Bases and interfaces of each class, by its qualified name.
    bases: HashMap<String, BTreeSet<String>>,
    /// Types defined here, by name: one type can have methods in two files.
    types: HashSet<String>,
}

#[derive(Debug)]
pub(super) struct Function {
    /// As the graph has it, but for `file_path`, which is that of the file.
    pub node: NodeRec,
    /// Number of words that say something.
    pub words: u32,
    /// Runs of three words, and names and literals, as sorted sets of hashes.
    pub shape: Box<[u32]>,
    pub content: Box<[u32]>,
    /// The same number for the same words, whatever the variables are called.
    pub exact: u64,
    /// The same number for the same literals in the same order.
    pub literals: u64,
    /// Names that it calls, also from inside a function in it, its macros and the
    /// components it renders.
    pub calls: BTreeSet<u32>,
    /// Those of them that are called without an object, or on its own one.
    pub bare_calls: BTreeSet<String>,
    /// Types in its signature that are not the language's own.
    pub types: BTreeSet<String>,
    pub tags: BTreeSet<String>,
    pub uses_self: bool,
    pub needs_object: bool,
    pub reach: Reach,
    /// A comment says that this is a copy of something.
    pub says_copy: bool,
    /// The words of its comments.
    commented: Box<[u32]>,
}

pub(super) fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn short(value: impl Hash) -> u32 {
    (hash_of(value) >> 32) as u32
}

fn set(elements: impl Iterator<Item = u32>) -> Box<[u32]> {
    let mut all: Vec<u32> = elements.collect();
    all.sort_unstable();
    all.dedup();
    all.into_boxed_slice()
}

/// Languages that call each other's functions.
fn family(lang: &'static str) -> &'static str {
    match lang {
        script if lang::is_script(script) => lang::TYPESCRIPT,
        lang::CUDA => lang::CPP,
        other => other,
    }
}

/// True when a file of this path has functions that are compared.
pub(super) fn is_code(path: &str) -> bool {
    argus_index::lang_of(path).is_some_and(|l| !argus_index::is_document(l))
}

/// Reads the functions of a file. A file that cannot be read as code has none.
pub(super) fn read_file(path: &str, src: &[u8]) -> FileKept {
    let mut kept = FileKept {
        path: path.to_string(),
        hash: content_hash(src),
        family: argus_index::lang_of(path).map_or("", family),
        ..FileKept::default()
    };
    if src.len() > MOST_BYTES || !is_code(path) {
        return kept;
    }
    let Ok(Some(parsed)) = argus_index::parse_file(path, "", src, &kept.hash) else {
        return kept;
    };
    // The component that a file is would be a function around all others.
    let is_component = |f: &&FactSite| f.kind == fact::STORE && f.key == store::COMPONENT;
    let component = parsed.facts.iter().find(is_component).map(|f| &f.symbol_id);
    let is_compared = |s: &&SymbolRec| is_function(s) && component != Some(&s.id);
    let functions: Vec<&SymbolRec> = parsed.symbols.iter().filter(is_compared).collect();
    let of_place = left_out::place(path, src);
    kept.says_copy = left_out::says_copy(&left_out::head_comment(src));
    let read = argus_index::wording::wording(path, src, &functions);
    for (symbol, wording) in functions.iter().zip(read) {
        let Some(wording) = wording else {
            kept.unread += 1;
            continue;
        };
        let is_nested = functions.iter().any(|f| {
            f.id != symbol.id
                && f.start_line <= symbol.start_line
                && symbol.end_line <= f.end_line
                && (f.end_line - f.start_line) > (symbol.end_line - symbol.start_line)
        });
        if number_of_words(&wording) < FEWEST_WORDS {
            kept.small += 1;
        } else if let Some(why) = why_not(symbol, &wording, of_place, is_nested) {
            *kept.left_out.entry(why).or_default() += 1;
        } else {
            kept.functions.push(Function::of(symbol, &wording, &parsed));
        }
    }
    let defined = parsed.symbols.iter().filter(|s| s.kind != kind::MODULE);
    kept.names = defined.map(|s| s.name.clone()).collect();
    kept.keep_classes(&parsed, src);
    kept
}

/// A file without functions that are known.
pub(super) fn without_functions(path: &str, hash: String) -> FileKept {
    FileKept {
        path: path.to_string(),
        hash,
        ..FileKept::default()
    }
}

pub(super) fn is_function(s: &SymbolRec) -> bool {
    matches!(s.kind.as_str(), kind::FUNCTION | kind::METHOD)
}

/// Why a function is not compared with others.
fn why_not(symbol: &SymbolRec, w: &Wording, of_place: Option<Why>, is_nested: bool) -> Option<Why> {
    if symbol.is_test {
        Some(Why::Test)
    } else if of_place.is_some() {
        of_place
    } else if is_nested {
        Some(Why::Nested)
    } else if w.named_by_others {
        Some(Why::NamedByOthers)
    } else {
        w.conditional.then_some(Why::Conditional)
    }
}

/// The words that say something.
fn said(w: &Wording) -> impl Iterator<Item = &Word> {
    w.words.iter().filter(|w| !matches!(w, Word::Quiet(_)))
}

fn number_of_words(w: &Wording) -> u32 {
    said(w).count() as u32
}

impl FileKept {
    fn keep_classes(&mut self, parsed: &ParsedFile, src: &[u8]) {
        let owners: HashSet<String> = self.functions.iter().filter_map(Function::owner).collect();
        for class in parsed.symbols.iter().filter(|s| owners.contains(&s.qualified_name)) {
            let bases = parsed
                .facts
                .iter()
                .filter(|f| f.symbol_id == class.id && matches!(f.kind.as_str(), fact::INHERITS | fact::IMPLEMENTS));
            let bases = bases.map(|f| last(&f.key).to_string()).filter(|b| !says_nothing(b));
            self.bases.insert(class.qualified_name.clone(), bases.collect());
        }
        let text = String::from_utf8_lossy(src);
        let mut before = "";
        for word in text
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .filter(|w| !w.is_empty())
        {
            if matches!(
                before,
                "struct" | "enum" | "class" | "type" | "union" | "record" | "protocol"
            ) {
                self.types.insert(word.to_string());
            }
            before = word;
        }
    }

    /// The bases of the class a method is in.
    pub fn bases_of(&self, f: &Function) -> Option<&BTreeSet<String>> {
        self.bases.get(&f.owner()?)
    }

    pub fn defines(&self, f: &Function) -> bool {
        f.owner().is_some_and(|o| self.types.contains(last(&o)))
    }
}

/// Bases that only say what kind of class it is.
fn says_nothing(base: &str) -> bool {
    matches!(
        base,
        "object" | "ABC" | "Protocol" | "Generic" | "BaseModel" | "Enum" | "str" | "Exception" | "Error"
    )
}

/// `Cart` of `shop.cart.Cart`, `Base` of `models::Base<T>`.
fn last(name: &str) -> &str {
    let plain = name.split(['<', '[', '(']).next().unwrap_or(name).trim_end();
    plain.rsplit(['.', ':', '\\']).next().unwrap_or(plain)
}

impl Function {
    fn of(symbol: &SymbolRec, w: &Wording, parsed: &ParsedFile) -> Function {
        let signs: Vec<u32> = said(w).map(sign).collect();
        let shape = if signs.len() < 3 {
            set(signs.iter().copied())
        } else {
            set(signs.windows(3).map(short))
        };
        let inside = |line: i64| symbol.start_line <= line && line <= symbol.end_line;
        let calls: Vec<_> = parsed.calls.iter().filter(|c| inside(c.line)).collect();
        let bare = calls.iter().filter(|c| c.receiver.is_empty() || c.receiver == "self");
        let others = w.macros.iter().map(|m| short(("macro", m)));
        let tags = w.tags.iter().map(|t| short(("tag", t)));
        Function {
            node: node_of(symbol),
            words: number_of_words(w),
            shape,
            content: set(said(w).filter_map(content)),
            exact: exact(w),
            literals: hash_of(literals(w)),
            calls: calls
                .iter()
                .map(|c| short(("call", &c.name)))
                .chain(others)
                .chain(tags)
                .collect(),
            bare_calls: bare.map(|c| c.name.clone()).chain(w.tags.iter().cloned()).collect(),
            types: w.types.iter().filter(|t| is_own_type(t)).cloned().collect(),
            tags: w.tags.clone(),
            uses_self: w.uses_self,
            needs_object: w.needs_object,
            reach: w.reach,
            says_copy: left_out::says_copy(&w.comments),
            commented: set(words_of(&w.comments).map(|w| short(("word", w)))),
        }
    }

    /// The qualified name of the class it is a method of.
    pub fn owner(&self) -> Option<String> {
        let (owner, _) = self.node.qualified_name.rsplit_once('.')?;
        (self.node.kind == kind::METHOD).then(|| owner.to_string())
    }

    /// A comment of it names `other`.
    pub fn mentions(&self, other: &Function) -> bool {
        let name = other.node.name.as_str();
        name.len() > 3 && name != self.node.name && self.commented.binary_search(&short(("word", name))).is_ok()
    }
}

fn words_of(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '$')
        .filter(|w| w.len() > 3)
}

pub(crate) fn node_of(s: &SymbolRec) -> NodeRec {
    NodeRec {
        id: s.id.clone(),
        label: NodeLabel::Symbol,
        name: s.name.clone(),
        qualified_name: s.qualified_name.clone(),
        kind: s.kind.clone(),
        signature: s.signature.clone(),
        doc: s.doc.clone(),
        file_path: s.file_path.clone(),
        service: s.service.clone(),
        start_line: s.start_line,
        end_line: s.end_line,
        is_test: s.is_test,
    }
}

/// Characters of a text that count, so that a long template is one difference.
const TEXT_CHARS: usize = 80;

/// A text as it counts for the likeness: how it is laid out does not.
fn plain(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").chars().take(TEXT_CHARS).collect()
}

fn sign(word: &Word) -> u32 {
    match word {
        Word::Local(_) => short(("local", "")),
        Word::Own => short(("own", "")),
        Word::Text(t) => short(("text", plain(t))),
        Word::Name(s) | Word::Number(s) | Word::Sign(s) => short(("word", s)),
        Word::Quiet(s) => short(("quiet", s)),
    }
}

/// A name from outside or a literal that says something.
fn content(word: &Word) -> Option<u32> {
    match word {
        Word::Name(n) => Some(short(("name", n))),
        Word::Text(t) if !t.trim().is_empty() => Some(short(("literal", plain(t)))),
        Word::Number(n) if n.len() > 1 => Some(short(("literal", n))),
        _ => None,
    }
}

/// The literals in their order, with the values that are words.
pub(super) fn literals(w: &Wording) -> Vec<&str> {
    let in_body = w.words.iter().filter_map(|w| match w {
        Word::Text(s) | Word::Number(s) => Some(s.as_str()),
        Word::Sign(s) => ["true", "false", "True", "False", "null", "nil", "None", "undefined"]
            .contains(&s.as_str())
            .then_some(s.as_str()),
        _ => None,
    });
    w.defaults.iter().map(String::as_str).chain(in_body).collect()
}

/// A number for the words of a function with each variable named by its place:
/// two functions with one number say the same, word for word.
fn exact(w: &Wording) -> u64 {
    let mut places: HashMap<&str, usize> = HashMap::new();
    for p in &w.parameters {
        let next = places.len();
        places.entry(p).or_insert(next);
    }
    let mut hasher = DefaultHasher::new();
    (w.parameters.len(), &w.defaults, &w.blocks, &w.decorators).hash(&mut hasher);
    for word in &w.words {
        match word {
            Word::Local(name) => {
                let next = places.len();
                ("local", *places.entry(name).or_insert(next)).hash(&mut hasher);
            }
            other => other.hash(&mut hasher),
        }
    }
    hasher.finish()
}

/// False for the types every program has, and for a type parameter (`T`).
fn is_own_type(name: &str) -> bool {
    const COMMON: &[&str] = &[
        "Any",
        "Arc",
        "Array",
        "ArrayList",
        "Awaitable",
        "BTreeMap",
        "BTreeSet",
        "Bool",
        "Boolean",
        "Box",
        "Byte",
        "Callable",
        "Char",
        "Collection",
        "Cow",
        "DateTime",
        "Dict",
        "Double",
        "Error",
        "Exception",
        "Float",
        "Guid",
        "HashMap",
        "HashSet",
        "IEnumerable",
        "IList",
        "Int",
        "Integer",
        "Iterable",
        "Iterator",
        "List",
        "Long",
        "Map",
        "MutableList",
        "MutableMap",
        "None",
        "Number",
        "Object",
        "Option",
        "Optional",
        "Path",
        "PathBuf",
        "Promise",
        "Rc",
        "Record",
        "Result",
        "Self",
        "Sequence",
        "Set",
        "Some",
        "Str",
        "String",
        "Task",
        "Tuple",
        "Type",
        "UUID",
        "Union",
        "Unit",
        "Value",
        "Vec",
        "Void",
    ];
    name.starts_with(char::is_uppercase) && name.len() > 1 && COMMON.binary_search(&name).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_common_types_are_in_order() {
        // `binary_search` finds only what is sorted.
        assert!(!is_own_type("Any") && !is_own_type("Void") && !is_own_type("Vec") && !is_own_type("BTreeMap"));
        assert!(!is_own_type("T") && !is_own_type("u32"));
        assert!(is_own_type("Order"));
    }
}
