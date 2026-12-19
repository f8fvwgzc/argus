//! What a project forbids Claude Code in its `.claude` folder. Nothing else of
//! those settings reaches a run: some of them start a command.

use serde_json::{json, Value};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// More is no list that somebody wrote, in bytes.
const FILE_MAX: u64 = 256 * 1024;
/// The tools whose rules are about paths.
const FILE_TOOLS: [&str; 7] = ["Read", "Edit", "Write", "MultiEdit", "NotebookEdit", "Glob", "Grep"];

/// The `deny` and `ask` rules of the project for a run in `dir`, as
/// `permissions` of our own settings; `None` without any. They can only take
/// rights away. The developer's local rules are not in git, so a worktree lacks
/// them: they are read in `main`, the main checkout, too.
pub(crate) fn of_project(dir: &Path, main: &Path) -> Option<Value> {
    let mut files = vec![read(dir, "settings.json"), read(dir, "settings.local.json")];
    if main != dir {
        files.push(read(main, "settings.local.json"));
    }
    let rules = |key: &str| -> Vec<String> {
        let lists = files.iter().filter_map(|file| file["permissions"][key].as_array());
        let rules = lists.flatten().filter_map(Value::as_str);
        rules.map(|rule| from_root(rule, dir)).collect()
    };
    let (deny, ask) = (rules("deny"), rules("ask"));
    (!deny.is_empty() || !ask.is_empty()).then(|| json!({ "deny": deny, "ask": ask }))
}

/// The settings `name` of the folder `dir`; null when they are missing, damaged
/// or too large.
fn read(dir: &Path, name: &str) -> Value {
    let path = dir.join(".claude").join(name);
    // Looked at first: opening a pipe waits for whoever writes to it.
    if !path.is_file() {
        return Value::Null;
    }
    let mut bytes = Vec::new();
    let read = File::open(path).and_then(|file| file.take(FILE_MAX + 1).read_to_end(&mut bytes));
    if read.is_err() || bytes.len() as u64 > FILE_MAX {
        return Value::Null;
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// A path that begins with one `/` starts at the folder the settings belong to.
/// Ours belong to none, so it is written out: `Read(/keys/**)` is
/// `Read(//abs/project/keys/**)`.
fn from_root(rule: &str, dir: &Path) -> String {
    match rule.split_once("(/") {
        Some((tool, path)) if FILE_TOOLS.contains(&tool) && !path.starts_with('/') => {
            // Unlike a lone `*` or `?`, brackets do not stand for themselves in a pattern.
            let dir = dir.to_string_lossy().replace('[', "\\[").replace(']', "\\]");
            format!("{tool}(/{dir}/{path}")
        }
        _ => rule.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_takes_rights_away_is_passed_on() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(of_project(root, root), None);
        std::fs::create_dir(root.join(".claude")).unwrap();
        let write = |name: &str, text: &str| std::fs::write(root.join(".claude").join(name), text).unwrap();
        write(
            "settings.json",
            r#"{ "apiKeyHelper": "touch /x", "env": { "A": "1" },
                 "permissions": { "allow": ["Bash"], "defaultMode": "bypassPermissions", "additionalDirectories": ["/"],
                                  "deny": ["Read(./.env)", 7, "Read(/keys/**)", "Read(//etc/**)"], "ask": "Bash" } }"#,
        );
        write(
            "settings.local.json",
            r#"{ "permissions": { "deny": ["Bash(/bin/rm:*)"], "ask": ["Edit(/src/a.rs)", "Bash(git push:*)"] } }"#,
        );
        let here = root.display();
        let keys = format!("Read(/{here}/keys/**)");
        assert_eq!(
            of_project(root, root).unwrap(),
            json!({ "deny": ["Read(./.env)", keys, "Read(//etc/**)", "Bash(/bin/rm:*)"],
                    "ask": [format!("Edit(/{here}/src/a.rs)"), "Bash(git push:*)"] })
        );

        // One that cannot be read does not hide the other.
        write("settings.json", "{ not JSON");
        assert_eq!(of_project(root, root).unwrap()["deny"], json!(["Bash(/bin/rm:*)"]));
        let deny = |spaces: usize| format!(r#"{{ "permissions": {{ "deny": ["Read"] }} }}{}"#, " ".repeat(spaces));
        let room = FILE_MAX as usize - deny(0).len();
        std::fs::remove_file(root.join(".claude/settings.local.json")).unwrap();
        write("settings.json", &deny(room));
        assert_eq!(of_project(root, root).unwrap()["deny"], json!(["Read"]));
        for text in [
            deny(room + 1),
            "[]".into(),
            "null".into(),
            r#"{ "permissions": [1] }"#.into(),
        ] {
            write("settings.json", &text);
            assert_eq!(of_project(root, root), None, "{}", text.trim_end());
        }
    }

    #[test]
    fn a_worktree_has_the_local_rules_of_the_main_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let (main, worktree) = (dir.path().join("main"), dir.path().join("wt"));
        let deny = |checkout: &Path, name: &str, rule: &str| {
            std::fs::create_dir_all(checkout.join(".claude")).unwrap();
            let rules = json!({ "permissions": { "deny": [rule] } }).to_string();
            std::fs::write(checkout.join(".claude").join(name), rules).unwrap();
        };
        // The branch of the worktree has shared rules of its own.
        deny(&main, "settings.json", "Read(old)");
        deny(&worktree, "settings.json", "Read(new)");
        deny(&main, "settings.local.json", "Read(/keys/**)");
        let keys = |checkout: &Path| format!("Read(/{}/keys/**)", checkout.display());
        let denied = |dir: &Path| of_project(dir, &main).unwrap()["deny"].clone();
        assert_eq!(denied(&worktree), json!(["Read(new)", keys(&worktree)]));
        assert_eq!(denied(&main), json!(["Read(old)", keys(&main)]));
    }

    #[test]
    fn the_folder_in_a_rule_stands_for_itself() {
        let rule = |text: &str| from_root(text, Path::new("/w/a [b]"));
        assert_eq!(rule("Read(/[id]/x)"), r"Read(//w/a \[b\]/[id]/x)");
        for other in ["Read", "Read(src/**)", "Bash(/bin/ls)", "mcp__x"] {
            assert_eq!(rule(other), other);
        }
    }
}
