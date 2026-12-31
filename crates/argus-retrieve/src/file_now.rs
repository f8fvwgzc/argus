//! A file as it is now, beside what the graph has of it.
//!
//! The lines in the graph are those of the last index run, and a file can change at any
//! moment after it. A piece cut out of a changed file at the old lines has the right name
//! above the wrong text. So whoever shows lines of a file compares it with the graph
//! first; when the two differ, this one file is read again here.
//!
//! Nothing that is not to be shown ([`withhold`]) comes out of it, also when an older
//! graph has it in a source.

use crate::definitions::{self, Lines};
use crate::same::node_of;
use anyhow::Result;
use argus_core::inside::read_inside;
use argus_core::secrets::{leads_to_secret, looks_secret};
use argus_core::{content_hash, FileInfo, NodeRec, SymbolRec};
use argus_index::withhold;
use argus_store::GraphStore;
use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};

/// A larger file that the graph does not have is not read for its definitions: it is
/// data, or a machine wrote it.
const UNKNOWN_UP_TO: usize = 2 * 1024 * 1024;

pub struct FileNow {
    root: PathBuf,
    path: String,
    bytes: Vec<u8>,
    hash: String,
    /// `None` when the graph does not have the file.
    indexed: Option<FileInfo>,
    text: OnceCell<String>,
    definitions: OnceCell<Vec<Definition>>,
    /// The lines of what is written once more under the same name, by the id of the first.
    further: OnceCell<HashMap<String, Vec<Lines>>>,
}

struct Definition {
    node: NodeRec,
    /// Its source, cut when it is long. `None` when the graph has it.
    body: Option<String>,
}

impl FileNow {
    /// `None` when there is no such file any more, or when it cannot be read. One that a link
    /// leads to out of `root` is none of it, and neither is one that a link with a harmless name
    /// leads to while it is likely to hold passwords.
    pub fn read(store: &dyn GraphStore, root: &Path, path: &str) -> Result<Option<FileNow>> {
        if !looks_secret(path) && leads_to_secret(root, path) {
            return Ok(None);
        }
        let Ok(bytes) = read_inside(root, path) else {
            return Ok(None);
        };
        Ok(Some(FileNow {
            root: root.to_path_buf(),
            path: path.to_string(),
            hash: content_hash(&bytes),
            bytes,
            indexed: store.file_info(path)?,
            text: OnceCell::new(),
            definitions: OnceCell::new(),
            further: OnceCell::new(),
        }))
    }

    /// True when the graph was made of this very text, so that its lines are right for it.
    pub fn is_indexed(&self) -> bool {
        self.indexed.as_ref().is_some_and(|file| file.content_hash == self.hash)
    }

    pub fn text(&self) -> &str {
        let read = || withhold(&self.path, &String::from_utf8_lossy(&self.bytes)).into_owned();
        self.text.get_or_init(read)
    }

    /// What the file defines, where it stands now, in the order of the lines. An outer
    /// definition comes before the one that starts on the same line.
    pub fn symbols(&self, store: &dyn GraphStore) -> Result<impl Iterator<Item = &NodeRec>> {
        Ok(self.definitions(store)?.iter().map(|d| &d.node))
    }

    /// The definition that the graph has as `was`, where it stands now. `None` when
    /// nothing of that name is found in the file any more.
    pub fn place_of(&self, store: &dyn GraphStore, was: &NodeRec) -> Result<Option<&NodeRec>> {
        let named = self.symbols(store)?.filter(|n| n.qualified_name == was.qualified_name);
        let named: Vec<&NodeRec> = named.collect();
        // A function that became a class, say, is another symbol with the same name.
        let same = named.iter().find(|n| n.id == was.id);
        Ok(same.or(named.first()).copied())
    }

    /// Where a definition is written once more under its name: an overload, the setter of a
    /// property, the same for another system.
    pub fn further_of(&self, store: &dyn GraphStore, id: &str) -> Result<&[Lines]> {
        let definitions = self.definitions(store)?;
        let ids = || definitions.iter().map(|d| d.node.id.clone()).collect::<Vec<_>>();
        // A text that was read again has said it already.
        let further = self.further.get_or_init(|| definitions::others(store, &ids()));
        Ok(further.get(id).map_or(&[], Vec::as_slice))
    }

    /// The whole source of a definition that [`symbols`](Self::symbols) or
    /// [`place_of`](Self::place_of) gave.
    pub fn source_of(&self, store: &dyn GraphStore, node: &NodeRec) -> Result<String> {
        let read = self.definitions(store)?.iter().find(|d| d.node.id == node.id);
        let kept = match read.and_then(|d| d.body.clone()) {
            Some(body) => Some(body),
            None => store.symbol_body(&node.id)?,
        };
        let from = usize::try_from(node.start_line).unwrap_or(1).max(1);
        let to = usize::try_from(node.end_line).unwrap_or(from).max(from);
        // A long source is kept cut, and that of a whole file is not kept.
        if let Some(whole) = kept.filter(|body| body.lines().count() > to - from) {
            return Ok(withhold(&self.path, &whole).into_owned());
        }
        Ok(self.lines(from, to))
    }

    /// Lines `from` to `to`, counted from 1.
    pub fn lines(&self, from: usize, to: usize) -> String {
        let text = self.text();
        let lines = text
            .lines()
            .skip(from.saturating_sub(1))
            .take((to + 1).saturating_sub(from));
        lines.collect::<Vec<_>>().join("\n")
    }

    fn definitions(&self, store: &dyn GraphStore) -> Result<&[Definition]> {
        if let Some(found) = self.definitions.get() {
            return Ok(found);
        }
        let stored = match self.is_indexed() {
            true => store.symbols_of_file(&self.path)?,
            false => Vec::new(),
        };
        let of_graph = |node| Definition { node, body: None };
        // Each file in the graph has a symbol for itself. There is none for the moment in
        // which an index run writes the file.
        let found = match stored.is_empty() {
            true => self.read_again(),
            false => stored.into_iter().map(of_graph).collect(),
        };
        Ok(self.definitions.get_or_init(|| found))
    }

    /// Whether the graph is without this file for good, and not because it is new.
    fn is_kept_out(&self) -> bool {
        let is_large = || self.bytes.len() > UNKNOWN_UP_TO;
        self.indexed.is_none() && (is_large() || argus_index::is_left_out(&self.root, &self.path))
    }

    /// The definitions of the text itself, in the order in which the graph gives them.
    fn read_again(&self) -> Vec<Definition> {
        if self.is_kept_out() {
            return Vec::new();
        }
        let service = self.indexed.as_ref().map_or("", |file| &file.service);
        let read = || argus_index::parse_file(&self.path, service, &self.bytes, &self.hash);
        // A file that breaks the reader has no definitions.
        let parsed = catch_unwind(AssertUnwindSafe(read)).ok().and_then(Result::ok);
        let (mut symbols, facts) = parsed
            .flatten()
            .map(|file| (file.symbols, file.facts))
            .unwrap_or_default();
        let _ = self.further.set(definitions::of_facts(facts));
        let place = |s: &SymbolRec| (s.start_line, Reverse(s.end_line));
        symbols.sort_by(|a, b| place(a).cmp(&place(b)).then_with(|| a.id.cmp(&b.id)));
        let of_text = |s: SymbolRec| Definition {
            node: node_of(&s),
            body: Some(s.body),
        };
        symbols.into_iter().map(of_text).collect()
    }
}
