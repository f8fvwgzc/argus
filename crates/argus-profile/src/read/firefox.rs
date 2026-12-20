//! The processed format of the Firefox Profiler, which samply writes too.
//!
//! The file is a set of tables, each stored by column; rows point at each other
//! by number. Older files keep the tables in every thread, newer ones in `shared`.

use crate::profile::{Builder, Format, Frame, Head, Profile, Unit, ROOT};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Deserializer};
use std::collections::HashMap;

/// The number of a row; -1 for none, which the file writes as `null` or -1.
#[derive(Clone, Copy)]
struct Row(i64);

impl<'de> Deserialize<'de> for Row {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Ok(Row(Option::<f64>::deserialize(d)?.map_or(-1, |n| n as i64)))
    }
}

/// The number in a column, or -1 when the column ends before that row.
fn cell(column: &[Row], row: usize) -> i64 {
    column.get(row).map_or(-1, |r| r.0)
}

/// As [`cell`], for a number that is a row itself.
fn link(column: &[Row], row: usize) -> Option<usize> {
    usize::try_from(cell(column, row)).ok()
}

#[derive(Deserialize)]
struct File {
    meta: Meta,
    #[serde(default)]
    libs: Vec<Library>,
    threads: Vec<Tables>,
    #[serde(default)]
    shared: Option<Tables>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Meta {
    #[serde(default)]
    start_time: f64,
    #[serde(default)]
    product: String,
    #[serde(default)]
    oscpu: Option<String>,
    #[serde(default)]
    preprocessed_profile_version: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default)]
#[derive(Default)]
struct Library {
    name: String,
    debug_name: String,
    code_id: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Samples {
    stack: Vec<Row>,
    weight: Option<Vec<f64>>,
    weight_type: Option<String>,
    #[serde(rename = "threadCPUDelta")]
    cpu: Option<Vec<Option<f64>>>,
}

/// A thread, or `shared`, which has the same tables and no samples.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Tables {
    samples: Samples,
    stack_table: Option<Stacks>,
    frame_table: Option<Frames>,
    func_table: Option<Functions>,
    resource_table: Option<Resources>,
    string_array: Option<Vec<String>>,
    sources: Option<Sources>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Stacks {
    prefix: Vec<Row>,
    frame: Vec<Row>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Frames {
    address: Vec<Row>,
    func: Vec<Row>,
    line: Vec<Row>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Functions {
    name: Vec<Row>,
    resource: Vec<Row>,
    file_name: Vec<Row>,
    source: Vec<Row>,
    line_number: Vec<Row>,
    column_number: Vec<Row>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Resources {
    lib: Vec<Row>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Sources {
    filename: Vec<Row>,
}

/// samply's `.syms.json`: the names behind the addresses of each library.
#[derive(Deserialize)]
struct SymbolFile {
    string_table: Vec<String>,
    data: Vec<LibrarySymbols>,
}

#[derive(Deserialize)]
struct LibrarySymbols {
    debug_name: String,
    #[serde(default)]
    code_id: Option<String>,
    symbol_table: Vec<Symbol>,
    #[serde(default)]
    known_addresses: Vec<(u64, usize)>,
}

#[derive(Deserialize)]
struct Symbol {
    rva: u64,
    #[serde(default)]
    size: Option<u64>,
    symbol: usize,
    /// One chain of inlined calls for the whole symbol, the innermost first. It
    /// belongs to one address only, so neither the chain nor its lines are used.
    /// The last one is the symbol itself, and its file is right for all of it when
    /// it has a line: without one, the file is that of some inlined code.
    #[serde(default)]
    frames: Option<Vec<Inlined>>,
}

#[derive(Deserialize)]
struct Inlined {
    #[serde(default)]
    function: Option<usize>,
    #[serde(default)]
    file: Option<usize>,
    #[serde(default)]
    line: Option<u32>,
}

/// The names of one library, found by address.
struct Names<'a> {
    strings: &'a [String],
    known: HashMap<u64, usize>,
    by_address: Vec<(u64, usize)>,
    symbols: &'a [Symbol],
}

impl Names<'_> {
    /// Name and file of the function at an address.
    fn at(&self, address: i64) -> Option<(&str, Option<&str>)> {
        let address = u64::try_from(address).ok()?;
        let index = self.known.get(&address).copied().or_else(|| {
            let after = self.by_address.partition_point(|(start, _)| *start <= address);
            let (start, index) = *self.by_address.get(after.checked_sub(1)?)?;
            let size = self.symbols.get(index)?.size?;
            (address - start < size).then_some(index)
        })?;
        let symbol = self.symbols.get(index)?;
        let name = self.strings.get(symbol.symbol)?;
        let last = symbol.frames.as_ref().and_then(|f| f.last());
        let file = last
            .filter(|f| f.function == Some(symbol.symbol) && f.line.is_some())
            .and_then(|f| self.strings.get(f.file?));
        Some((name, file.map(String::as_str)))
    }
}

pub(super) fn read(bytes: &[u8], symbols: Option<&[u8]>) -> Result<Profile> {
    let file: File = super::json(bytes)?;
    ensure!(
        file.meta.preprocessed_profile_version.is_some(),
        "This is a raw profile of Firefox. Open it in profiler.firefox.com and save it from there."
    );
    let symbols: Option<SymbolFile> = match symbols {
        Some(bytes) => Some(super::json(&super::unpack(bytes)?).context("The .syms.json file cannot be read")?),
        None => None,
    };
    let names = library_names(&file.libs, symbols.as_ref());

    let weight_type = |t: &Tables| t.samples.weight_type.clone().unwrap_or_else(|| "samples".into());
    let chosen = file
        .threads
        .iter()
        .find(|t| !t.samples.stack.is_empty())
        .map(weight_type);
    let (unit, factor) = match chosen.as_deref() {
        None | Some("samples") => (Unit::Samples, 1.0),
        Some("tracing-ms") => (Unit::Nanoseconds, 1e6),
        Some("bytes") => (Unit::Bytes, 1.0),
        Some(other) => bail!("The profile counts in the unknown unit {other:?}."),
    };
    let mut head = Head::new(Format::Firefox, unit);
    let mut builder = Builder::new();
    let mut named = false;
    let (mut asleep, mut other_units) = (0u64, 0u64);
    // The stacks of `shared` are the same for every thread.
    let mut shared_calls: Option<Vec<u32>> = None;
    for thread in &file.threads {
        if thread.samples.stack.is_empty() {
            continue;
        }
        if Some(weight_type(thread)) != chosen {
            other_units += 1;
            continue;
        }
        let tables = Joined {
            own: thread,
            shared: file.shared.as_ref(),
            libs: &file.libs,
            names: &names,
        };
        let own_stacks = thread.stack_table.is_some();
        let made;
        let calls = match &shared_calls {
            Some(calls) if !own_stacks => calls,
            _ => {
                made = tables.calls(&mut builder, &mut named)?;
                if own_stacks {
                    &made
                } else {
                    &*shared_calls.insert(made)
                }
            }
        };
        let samples = &thread.samples;
        for (i, stack) in samples.stack.iter().enumerate() {
            let Ok(stack) = usize::try_from(stack.0) else { continue };
            let Some(&call) = calls.get(stack) else {
                bail!("The profile refers to stack {stack}, but holds only {}.", calls.len())
            };
            let weight = match &samples.weight {
                Some(weights) => *weights.get(i).context("The profile has fewer weights than samples.")?,
                None => 1.0,
            };
            // The profiler also writes a thread that waits; only its processor time says so.
            let cpu = samples.cpu.as_ref().and_then(|c| c.get(i).copied().flatten());
            if cpu == Some(0.0) {
                asleep += 1;
                continue;
            }
            builder.weigh(call, weight * factor)?;
            if weight > 0.0 {
                let samples = if unit == Unit::Samples { weight as u64 } else { 1 };
                head.samples = head.samples.saturating_add(samples);
            }
        }
    }
    ensure!(
        named || head.samples == 0,
        "The recording holds only addresses and no function names. Record with `samply record --unstable-presymbolicate` and import the file together with its `.syms.json`."
    );
    if asleep > 0 {
        head.notes
            .push(format!("{asleep} samples of threads that waited are left out."));
    }
    if other_units > 0 {
        head.notes.push(format!(
            "{other_units} threads of this file count in another unit and are left out."
        ));
    }
    head.recorded_at = Some(file.meta.start_time as i64).filter(|t| *t > 0);
    let system = file.meta.oscpu.unwrap_or_default();
    head.recorded_on = [file.meta.product, system]
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(", ");
    builder.finish(head)
}

/// The tables one thread uses: its own, or the shared ones.
struct Joined<'a> {
    own: &'a Tables,
    shared: Option<&'a Tables>,
    libs: &'a [Library],
    names: &'a HashMap<&'a str, Names<'a>>,
}

impl<'a> Joined<'a> {
    fn table<T>(&self, pick: impl Fn(&'a Tables) -> Option<&'a T>, name: &str) -> Result<&'a T> {
        let found = pick(self.own).or_else(|| self.shared.and_then(&pick));
        found.with_context(|| format!("The profile has no table `{name}`."))
    }

    /// The call of every row of the stack table.
    fn calls(&self, builder: &mut Builder, named: &mut bool) -> Result<Vec<u32>> {
        let stacks = self.table(|t| t.stack_table.as_ref(), "stackTable")?;
        let frames = self.table(|t| t.frame_table.as_ref(), "frameTable")?;
        let functions = self.table(|t| t.func_table.as_ref(), "funcTable")?;
        let strings = self.table(|t| t.string_array.as_ref(), "stringArray")?;
        let mut known: Vec<Option<u32>> = vec![None; frames.func.len()];
        let mut calls: Vec<u32> = Vec::with_capacity(stacks.frame.len());
        for (i, frame) in stacks.frame.iter().enumerate() {
            let caller = match link(&stacks.prefix, i) {
                None => ROOT,
                Some(prefix) => *calls
                    .get(prefix)
                    .context("A stack of the profile refers to a later one.")?,
            };
            let row = usize::try_from(frame.0).ok().filter(|f| *f < known.len());
            let Some(row) = row else {
                bail!(
                    "The profile refers to frame {}, but holds only {}.",
                    frame.0,
                    known.len()
                )
            };
            let id = match known[row] {
                Some(id) => id,
                None => {
                    let frame = self.frame(frames, functions, strings, row)?;
                    *named |= !is_address(&frame.name);
                    *known[row].insert(builder.frame(frame)?)
                }
            };
            calls.push(builder.callee(caller, id)?);
        }
        Ok(calls)
    }

    fn frame(&self, frames: &Frames, functions: &Functions, strings: &[String], row: usize) -> Result<Frame> {
        let function = link(&frames.func, row).filter(|f| *f < functions.name.len());
        let function = function.context("A frame of the profile has no function.")?;
        let text = |index: Option<usize>| index.and_then(|i| strings.get(i)).filter(|t| !t.is_empty()).cloned();
        let name = text(link(&functions.name, function)).unwrap_or_else(|| "(unnamed)".into());
        let resources = self
            .own
            .resource_table
            .as_ref()
            .or(self.shared.and_then(|s| s.resource_table.as_ref()));
        let library = link(&functions.resource, function)
            .and_then(|r| link(&resources?.lib, r))
            .and_then(|l| self.libs.get(l))
            .map(|l| {
                if l.debug_name.is_empty() {
                    l.name.clone()
                } else {
                    l.debug_name.clone()
                }
            });
        if is_address(&name) {
            let names = library.as_deref().and_then(|l| self.names.get(l));
            if let Some((name, file)) = names.and_then(|n| n.at(cell(&frames.address, row))) {
                return Ok(Frame {
                    file: file.map(str::to_string),
                    library,
                    ..Frame::named(name)
                });
            }
        }
        let sources = self.shared.and_then(|s| s.sources.as_ref());
        let file = text(link(&functions.file_name, function))
            .or_else(|| text(link(&sources?.filename, link(&functions.source, function)?)));
        Ok(Frame {
            name,
            file,
            line: super::line(cell(&frames.line, row)),
            start: super::line(cell(&functions.line_number, function)),
            column: u32::try_from(cell(&functions.column_number, function)).ok(),
            library,
        })
    }
}

/// `0x1a2b`: what a profiler writes for code it has no name for.
fn is_address(name: &str) -> bool {
    name.strip_prefix("0x")
        .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// The names per library. Symbols of another build of a library are not used.
fn library_names<'a>(libs: &'a [Library], symbols: Option<&'a SymbolFile>) -> HashMap<&'a str, Names<'a>> {
    let mut out = HashMap::new();
    let Some(file) = symbols else { return out };
    for library in &file.data {
        let Some(used) = libs.iter().find(|l| l.debug_name == library.debug_name) else {
            continue;
        };
        if let (Some(a), Some(b)) = (&used.code_id, &library.code_id) {
            if !a.eq_ignore_ascii_case(b) {
                continue;
            }
        }
        let mut by_address: Vec<(u64, usize)> = library
            .symbol_table
            .iter()
            .enumerate()
            .map(|(i, s)| (s.rva, i))
            .collect();
        by_address.sort_unstable();
        out.insert(
            library.debug_name.as_str(),
            Names {
                strings: &file.string_table,
                known: library.known_addresses.iter().copied().collect(),
                by_address,
                symbols: &library.symbol_table,
            },
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARED: &str = r#"{"meta":{"startTime":1796000000123.5,"product":"shop","oscpu":"macOS 26","preprocessedProfileVersion":57},
        "libs":[{"name":"shop","debugName":"shop","codeId":"AB"}],
        "shared":{"stringArray":["main","total","http://localhost/cart.js","0x40","0x99"],
          "stackTable":{"length":4,"prefix":[null,0,1,0],"frame":[0,1,2,3]},
          "frameTable":{"length":4,"address":[-1,-1,64,153],"func":[0,1,2,3],"line":[3,14,null,null]},
          "funcTable":{"length":4,"name":[0,1,3,4],"resource":[-1,-1,0,0],"source":[0,0,null,null],"lineNumber":[1,12,null,null],"columnNumber":[1,9,null,null]},
          "resourceTable":{"length":1,"lib":[0]},
          "sources":{"filename":[2]}},
        "threads":[
          {"name":"A","samples":{"stack":[1,2,3,null,0],"weight":null,"weightType":"samples","threadCPUDelta":[null,5,5,5,0]}},
          {"name":"B","samples":{"stack":[2],"weight":[3],"weightType":"samples"}},
          {"name":"C","samples":{"stack":[2],"weight":[3],"weightType":"bytes"}}]}"#;

    const SYMBOLS: &str = r#"{"string_table":["UNKNOWN","shop::price","/srv/shop/src/price.rs","shop::tax","/srv/shop/src/tax.rs"],
        "data":[{"debug_name":"shop","code_id":"ab","symbol_table":[
            {"rva":48,"size":32,"symbol":1,"frames":[{"function":3,"file":4,"line":9},{"function":1,"file":2,"line":70}]},
            {"rva":153,"size":8,"symbol":3,"frames":[{"function":3,"file":2}]}],
          "known_addresses":[]}]}"#;

    fn rows(p: &Profile) -> Vec<(&str, f64)> {
        p.nodes
            .iter()
            .map(|n| (p.frames[n.frame as usize].name.as_str(), n.own))
            .collect()
    }

    #[test]
    fn shared_tables_and_the_symbol_file_give_names() {
        let p = read(SHARED.as_bytes(), Some(SYMBOLS.as_bytes())).unwrap();
        assert_eq!(
            rows(&p),
            [
                ("(all)", 0.0),
                ("main", 0.0),
                ("total", 1.0),
                ("shop::price", 4.0),
                ("shop::tax", 1.0)
            ]
        );
        assert_eq!((p.samples, p.notes.len()), (6, 2));
        assert_eq!(
            (p.recorded_at, p.recorded_on.as_str()),
            (Some(1_796_000_000_123), "shop, macOS 26")
        );
        let frame = |name: &str| p.frames.iter().find(|f| f.name == name).unwrap();
        assert_eq!((frame("total").line, frame("total").start), (Some(14), Some(12)));
        assert_eq!(frame("total").file.as_deref(), Some("http://localhost/cart.js"));
        // The file of the symbol itself, and no line: the chain belongs to one address only.
        assert_eq!(frame("shop::price").file.as_deref(), Some("/srv/shop/src/price.rs"));
        assert_eq!(frame("shop::price").line, None);
        // Without a line, the file is that of some inlined code.
        assert_eq!(frame("shop::tax").file, None);
    }

    #[test]
    fn names_of_another_build_are_not_used() {
        let p = read(SHARED.as_bytes(), Some(SYMBOLS.replace("\"ab\"", "\"cd\"").as_bytes())).unwrap();
        assert!(rows(&p).iter().all(|(name, _)| *name != "shop::price"));
    }

    #[test]
    fn tables_in_the_thread_are_read_too() {
        let text = r#"{"meta":{"preprocessedProfileVersion":30},"threads":[{"samples":{"stack":[1,1,0]},
            "stringArray":["main","total","cart.js"],"stackTable":{"prefix":[null,0],"frame":[0,1]},
            "frameTable":{"func":[0,1],"line":[null,4]},"funcTable":{"name":[0,1],"fileName":[null,2],"resource":[-1,-1]}}]}"#;
        let p = read(text.as_bytes(), None).unwrap();
        assert_eq!(rows(&p), [("(all)", 0.0), ("main", 1.0), ("total", 2.0)]);
        assert_eq!(p.frames[2].file.as_deref(), Some("cart.js"));
    }

    #[test]
    fn wrong_files_say_what_is_wrong() {
        let nameless = SHARED.replace("\"main\",\"total\"", "\"0x1\",\"0x2\"");
        let cases = [
            (nameless, "only addresses"),
            (
                SHARED.replace("\"preprocessedProfileVersion\":57", "\"version\":24"),
                "raw profile of Firefox",
            ),
            (
                SHARED.replace("\"prefix\":[null,0,1,0]", "\"prefix\":[null,3,1,0]"),
                "refers to a later one",
            ),
            (
                SHARED.replace("\"frame\":[0,1,2,3]", "\"frame\":[0,1,2,9]"),
                "frame 9, but holds only 4",
            ),
            (
                SHARED.replace("\"stack\":[2],\"weight\":[3]", "\"stack\":[8],\"weight\":[3]"),
                "stack 8, but holds only 4",
            ),
            (
                SHARED.replace("\"stack\":[2],\"weight\":[3]", "\"stack\":[2],\"weight\":[]"),
                "fewer weights than samples",
            ),
            (SHARED.replace("stackTable", "stacks"), "no table `stackTable`"),
            (
                SHARED.replace("\"func\":[0,1,2,3]", "\"func\":[0,1,2,7]"),
                "has no function",
            ),
        ];
        for (text, expected) in cases {
            let error = format!("{:#}", read(text.as_bytes(), None).unwrap_err());
            assert!(error.contains(expected), "{error} / {expected}");
        }
        let error = format!("{:#}", read(SHARED.as_bytes(), Some(b"{}")).unwrap_err());
        assert!(error.contains(".syms.json file cannot be read"), "{error}");
    }
}
