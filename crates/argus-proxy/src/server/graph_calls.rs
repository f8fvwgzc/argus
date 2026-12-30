//! What the address of the graph tools says of a turn that an agent does for a team's
//! workspace: `?repo=<folder>&also=<folder>&also=<folder>&memory=off`. Such a turn can have
//! several repositories, and a tool answers from one graph at a time.

use super::{percent_decode, query_value};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// The files that the calls among `messages` name by their full paths, in their order.
pub(super) fn named_paths(messages: &[Value]) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    for m in messages {
        if m.get("method").and_then(Value::as_str) != Some("tools/call") {
            continue;
        }
        let args = argus_mcp::arguments(m.get("params").unwrap_or(&Value::Null));
        let values: Vec<&Value> = match &args {
            Value::Object(o) => o.values().collect(),
            other => vec![other],
        };
        for v in values {
            let texts: Vec<&str> = match v {
                Value::String(s) => vec![s.as_str()],
                Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            paths.extend(
                texts
                    .into_iter()
                    .map(|t| PathBuf::from(t.trim()))
                    .filter(|p| p.is_absolute()),
            );
        }
    }
    paths
}

/// The folders that the address names, the one in `repo` first.
pub(super) fn named_folders(query: &str) -> Vec<PathBuf> {
    let also = query.split('&').filter_map(|part| part.strip_prefix("also="));
    let repo = query_value(query, "repo").map(PathBuf::from);
    repo.into_iter()
        .chain(also.map(|folder| PathBuf::from(percent_decode(folder))))
        .collect()
}

/// The one of them that the calls among `messages` are about: with several, the one that a
/// path decides. Else the one in `repo`.
pub(super) fn folder_asked(query: &str, messages: &[Value]) -> Option<PathBuf> {
    decided(query, messages).or_else(|| query_value(query, "repo").map(PathBuf::from))
}

/// Of several folders in the address the nearest one that holds the first full path which lies
/// in any of them.
fn decided(query: &str, messages: &[Value]) -> Option<PathBuf> {
    let folders = named_folders(query);
    if folders.len() < 2 {
        return None;
    }
    let there = |folder: &PathBuf| Some((folder.canonicalize().ok()?, folder.clone()));
    let there: Vec<(PathBuf, PathBuf)> = folders.iter().filter_map(there).collect();
    let nearest = |path: PathBuf| {
        let holding = there.iter().filter(|(folder, _)| path.starts_with(folder));
        holding.max_by_key(|(folder, _)| folder.components().count())
    };
    let paths = named_paths(messages);
    let found = paths.iter().filter_map(|path| real(path)).find_map(nearest);
    found.map(|(_, folder)| folder.clone())
}

/// Whether the address has several folders and nothing in the calls says which one is meant:
/// the first one answers, and that has to be said. Else "there is none" is taken for all.
pub(super) fn is_open(query: &str, messages: &[Value]) -> bool {
    named_folders(query).len() > 1 && decided(query, messages).is_none()
}

/// `path` without links as far as it is there: a call can name a place in a file behind its
/// path, or a file that is not written yet.
fn real(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|there| {
        let rest = path.strip_prefix(there).ok()?;
        let stays = rest.components().all(|part| matches!(part, Component::Normal(_)));
        there.canonicalize().ok().filter(|_| stays).map(|real| real.join(rest))
    })
}

/// Whether the address closes the memory of this computer to its client.
pub(super) fn is_without_memory(query: &str) -> bool {
    query_value(query, "memory").as_deref() == Some("off")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn call(args: Value) -> Value {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "x", "arguments": args } })
    }

    #[test]
    fn a_full_path_in_one_of_the_folders_decides() {
        let dir = tempfile::tempdir().unwrap();
        let at = |path: &str| dir.path().join(path);
        for folder in ["shop/copies/shop-login/src", "pay demo/src", "pay demo 2"] {
            fs::create_dir_all(at(folder)).unwrap();
        }
        fs::write(at("pay demo/src/pay.ts"), "").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(at("pay demo"), at("link")).unwrap();
        let text = |path: &str| at(path).to_string_lossy().replace(' ', "%20");
        let query = format!(
            "repo={}&also={}&also={}&memory=off",
            text("shop"),
            text("shop/copies/shop-login"),
            text("pay demo")
        );
        let asked = |args: Value| folder_asked(&query, &[call(args)]);
        let full = |path: &str| at(path).to_string_lossy().into_owned();
        // As the folder is named, whatever stands behind the path.
        assert_eq!(
            asked(json!({ "file": full("pay demo/src/pay.ts") })),
            Some(at("pay demo"))
        );
        assert_eq!(
            asked(json!({ "file": full("pay demo/src/new.ts:10-20") })),
            Some(at("pay demo"))
        );
        #[cfg(unix)]
        assert_eq!(asked(json!({ "file": full("link/src/pay.ts") })), Some(at("pay demo")));
        // A copy that lies in the folder of its repository is the nearer one.
        assert_eq!(
            asked(json!({ "file": full("shop/copies/shop-login/src/a.ts") })),
            Some(at("shop/copies/shop-login"))
        );
        assert_eq!(asked(json!({ "file": full("shop/src/a.ts") })), Some(at("shop")));
        assert_eq!(
            asked(json!({ "symbols": ["total", full("pay demo/src")] })),
            Some(at("pay demo"))
        );
        // The first path that lies in one of them.
        let both = json!({ "symbols": ["/elsewhere/a.ts", full("pay demo/src/pay.ts"), full("shop/a.ts")] });
        assert_eq!(asked(both), Some(at("pay demo")));
        // No path in any of them: the address has the last word.
        for args in [
            json!({ "query": "pay" }),
            json!({ "file": "src/pay.ts" }),
            json!({ "file": full("pay demo 2/a.ts") }),
            json!({ "file": full("pay demo/../../a.ts") }),
            json!({ "file": full("pay demo/gone/../../../a.ts") }),
        ] {
            assert_eq!(asked(args.clone()), Some(at("shop")), "{args}");
            assert!(is_open(&query, &[call(args.clone())]), "{args}");
        }
        assert!(!is_open(&query, &[call(json!({ "file": full("shop/src/a.ts") }))]));
        assert_eq!(
            folder_asked(&query, &[json!({ "method": "tools/list" })]),
            Some(at("shop"))
        );
        let named = [at("shop"), at("shop/copies/shop-login"), at("pay demo")];
        assert_eq!(named_folders(&query), named);
        // With one folder nothing is asked, also of one that is not there; without one the
        // caller finds it in another way.
        let paying = [call(json!({ "file": full("pay demo/src/pay.ts") }))];
        let one = format!("repo={}", text("gone"));
        assert_eq!(folder_asked(&one, &paying), Some(at("gone")));
        assert_eq!(folder_asked("", &paying), None);
        assert!(!is_open(&one, &[call(json!({ "query": "pay" }))]) && !is_open("", &paying));
        assert!(is_without_memory(&query) && !is_without_memory(&one));
    }
}
