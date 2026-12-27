//! What the settings of a project say about the names in its imports: the `paths` of
//! a `tsconfig.json` or `jsconfig.json`, what a `package.json` offers under its name,
//! and which folders are packages of one workspace. Which file an import stands for
//! is found by the resolver, because it takes all of them together.

use super::strings::plain_string;
use super::{children_of_kind, lines, unwrap};
use crate::facts::{fact_about, fact_site};
use argus_core::{fact, modules, FactSite};
use tree_sitter::{Node, Parser};

/// Settings are small. A JSON file of this size holds data.
const MAX_BYTES: usize = 512 * 1024;

/// How deep the conditions of `exports` are followed (`node`, `import`, `types`).
const CONDITIONS: usize = 6;

/// The facts of one settings file. `module` is the symbol of the file.
struct Said<'a> {
    path: &'a str,
    module: &'a str,
    src: &'a [u8],
    facts: Vec<FactSite>,
}

impl Said<'_> {
    /// `places` in the order in which they are tried.
    fn add(&mut self, key: &str, detail: &str, places: &[String], at: Node) {
        let said = fact_site(self.path, self.module, fact::MODULES, key, detail, lines(at), true);
        self.facts.push(fact_about(&places.join("\n"), said));
    }

    /// The value behind a key of an object: `"paths": { ... }`.
    fn value<'t>(&self, object: Node<'t>, name: &str) -> Option<Node<'t>> {
        let mut pairs = children_of_kind(object, "pair").into_iter();
        pairs.find_map(|pair| (self.key(pair)? == name).then(|| pair.child_by_field_name("value"))?)
    }

    fn key(&self, pair: Node) -> Option<String> {
        plain_string(pair.child_by_field_name("key")?, self.src)
    }

    fn text(&self, object: Node, name: &str) -> Option<String> {
        plain_string(self.value(object, name)?, self.src).filter(|text| !text.is_empty())
    }

    /// Every string in a value: one alone, those of a list, and those behind the
    /// conditions of an object, in the order in which they are written.
    fn texts(&self, value: Node) -> Vec<String> {
        let mut found = Vec::new();
        let mut open = vec![(value, 0)];
        while let Some((node, depth)) = open.pop() {
            let inner = match node.kind() {
                "array" => {
                    let mut c = node.walk();
                    node.named_children(&mut c).collect()
                }
                "object" => {
                    let pairs = children_of_kind(node, "pair").into_iter();
                    pairs.filter_map(|pair| pair.child_by_field_name("value")).collect()
                }
                _ => {
                    let text = plain_string(node, self.src).filter(|text| !text.is_empty());
                    found.extend(text.filter(|text| !found.contains(text)));
                    Vec::new()
                }
            };
            if depth < CONDITIONS {
                let inner: Vec<Node> = inner;
                open.extend(inner.into_iter().rev().map(|node| (node, depth + 1)));
            }
        }
        found
    }

    /// `tsconfig.json`, and every file that one can extend.
    fn compiler(&mut self, object: Node) {
        if let Some(options) = self.value(object, "compilerOptions") {
            if let Some(base) = self.text(options, "baseUrl") {
                self.add(modules::BASE, "", &[base], options);
            }
            if let Some(paths) = self.value(options, "paths").filter(|v| v.kind() == "object") {
                let pairs = children_of_kind(paths, "pair");
                if pairs.is_empty() {
                    // None at all, also none of the file that this one extends.
                    self.add(modules::PATH, "", &[], paths);
                }
                for pair in pairs {
                    let value = pair.child_by_field_name("value");
                    if let (Some(pattern), Some(value)) = (self.key(pair), value) {
                        self.add(modules::PATH, &pattern, &self.texts(value), pair);
                    }
                }
            }
            if let Some(built) = self.text(options, "outDir") {
                let sources = self.text(options, "rootDir").unwrap_or_default();
                self.add(modules::BUILT, &sources, &[built], options);
            }
        }
        if let Some(extended) = self.value(object, "extends") {
            self.add(modules::EXTENDS, "", &self.texts(extended), extended);
        }
        if let Some(parts) = self.value(object, "references") {
            let parts_of = children_of_kind(parts, "object").into_iter();
            let paths: Vec<String> = parts_of.filter_map(|part| self.text(part, "path")).collect();
            if !paths.is_empty() {
                self.add(modules::PARTS, "", &paths, parts);
            }
        }
    }

    fn package(&mut self, object: Node) {
        if let Some(name) = self.text(object, "name") {
            self.add(modules::PACKAGE, "", &[name], object);
        }
        if let Some(offers) = self.value(object, "exports") {
            let pairs = children_of_kind(offers, "pair").into_iter();
            let under: Vec<(String, Node)> = pairs
                .filter_map(|pair| Some((self.key(pair)?, pair.child_by_field_name("value")?)))
                .filter(|(key, _)| offers.kind() == "object" && key.starts_with('.'))
                .collect();
            if under.is_empty() {
                self.add(modules::EXPORT, ".", &self.texts(offers), offers);
            }
            for (key, value) in under {
                self.add(modules::EXPORT, &key, &self.texts(value), value);
            }
        } else {
            let names = ["source", "types", "typings", "module", "main"];
            let mut files: Vec<String> = names.iter().filter_map(|name| self.text(object, name)).collect();
            files.dedup();
            if !files.is_empty() {
                self.add(modules::MAIN, "", &files, object);
            }
        }
        for pair in self
            .value(object, "imports")
            .map_or(Vec::new(), |own| children_of_kind(own, "pair"))
        {
            let value = pair.child_by_field_name("value");
            if let (Some(name), Some(value)) = (self.key(pair).filter(|k| k.starts_with('#')), value) {
                self.add(modules::OWN, &name, &self.texts(value), pair);
            }
        }
        let mut uses: Vec<String> = Vec::new();
        for list in [
            "dependencies",
            "devDependencies",
            "peerDependencies",
            "optionalDependencies",
        ] {
            let Some(list) = self.value(object, list) else { continue };
            for pair in children_of_kind(list, "pair") {
                let Some(name) = self.key(pair).filter(|name| !uses.contains(name)) else {
                    continue;
                };
                let version = pair.child_by_field_name("value");
                let version = version.and_then(|v| plain_string(v, self.src)).unwrap_or_default();
                match version.split_once(':') {
                    Some(("workspace", _)) => self.add(modules::LINKED, &name, &[], pair),
                    Some(("file" | "link" | "portal", folder)) => {
                        self.add(modules::LINKED, &name, &[folder.to_string()], pair);
                    }
                    _ => {}
                }
                uses.push(name);
            }
        }
        if !uses.is_empty() {
            self.add(modules::USES, "", &uses, object);
        }
        if let Some(folders) = self.value(object, "workspaces") {
            // `{ "packages": [...], "nohoist": [...] }`
            let folders = match folders.kind() {
                "object" => self.value(folders, "packages"),
                _ => Some(folders),
            };
            let folders = folders.map_or(Vec::new(), |list| self.texts(list));
            if !folders.is_empty() {
                self.add(modules::WORKSPACE, "", &folders, object);
            }
        }
    }
}

/// What a JSON file says when it is one of these settings.
pub(crate) fn module_names(path: &str, module: &str, json: &str) -> Vec<FactSite> {
    let file = path.rsplit('/').next().unwrap_or(path);
    let is_package = file == "package.json";
    // A file that others extend can have any name.
    let is_compiler =
        file.starts_with("tsconfig") || file.starts_with("jsconfig") || json.contains("\"compilerOptions\"");
    if json.len() > MAX_BYTES || !(is_package || is_compiler) {
        return Vec::new();
    }
    // JSON is an expression of JavaScript, and so are the comments and the last commas
    // that these files can have.
    let whole = format!("({}\n)", json.trim_start_matches('\u{feff}'));
    let mut parser = Parser::new();
    let tree = match parser.set_language(&super::grammar("package.js")) {
        Ok(()) => crate::within::parse(&mut parser, whole.as_bytes()),
        Err(_) => None,
    };
    let Some(tree) = tree else { return Vec::new() };
    let mut c = tree.root_node().walk();
    let statement = tree.root_node().named_children(&mut c).find(|n| n.kind() != "comment");
    let mut said = Said {
        path,
        module,
        src: whole.as_bytes(),
        facts: Vec::new(),
    };
    let object = statement.and_then(|s| s.named_child(0)).map(unwrap);
    match object.filter(|o| o.kind() == "object") {
        Some(object) if is_package => said.package(object),
        Some(object) => said.compiler(object),
        None => {}
    }
    said.facts
}

/// The folders of a `pnpm-workspace.yaml`.
pub(crate) fn workspace_folders(path: &str, module: &str, yaml: &str) -> Vec<FactSite> {
    let mut folders: Vec<String> = Vec::new();
    let mut first = 0;
    for (n, line) in yaml.lines().enumerate() {
        let written = line.trim();
        if let Some(rest) = line.strip_prefix("packages:") {
            first = n as i64 + 1;
            // `packages: ["apps/*", "packages/*"]`
            let list = rest.trim().trim_start_matches('[').trim_end_matches(']');
            folders.extend(list.split(',').filter_map(folder));
        } else if first > 0 && written.starts_with('-') {
            folders.extend(folder(&written[1..]));
        } else if first > 0 && !written.is_empty() && !written.starts_with('#') {
            break;
        }
    }
    if folders.is_empty() {
        return Vec::new();
    }
    let said = fact_site(
        path,
        module,
        fact::MODULES,
        modules::WORKSPACE,
        "",
        (first, first),
        true,
    );
    vec![fact_about(&folders.join("\n"), said)]
}

/// `"packages/*"  # the libraries`
fn folder(written: &str) -> Option<String> {
    let written = written.split(" #").next().unwrap_or(written);
    let written = written.trim().trim_matches(['"', '\'']);
    (!written.is_empty() && !written.starts_with('#')).then(|| written.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `key detail = places` of each fact.
    fn said(path: &str, text: &str) -> Vec<String> {
        let found = match path.ends_with(".yaml") {
            true => workspace_folders(path, "m", text),
            false => module_names(path, "m", text),
        };
        let line = |f: &FactSite| {
            assert_eq!((f.kind.as_str(), f.symbol_id.as_str()), (fact::MODULES, "m"));
            let key = format!("{} {}", f.key, f.detail);
            let line = format!("{} = {}", key.trim_end(), f.target.replace('\n', " | "));
            line.trim_end().to_string()
        };
        found.iter().map(line).collect()
    }

    #[test]
    fn a_tsconfig_says_what_its_paths_stand_for() {
        let text = r#"// made by hand
{
  "extends": ["../base.json", "@shop/config/next.json"],
  "compilerOptions": {
    "baseUrl": ".", /* here */
    "paths": {
      "@/*": ["./src/*", "./generated/*"], // two places
      "config": ["./src/config.ts"],
    },
    "rootDir": "src", "outDir": "dist",
  },
  "references": [{ "path": "./tsconfig.app.json" }, { "path": "../core" }],
}
"#;
        assert_eq!(
            said("web/tsconfig.json", text),
            [
                "base = .",
                "path @/* = ./src/* | ./generated/*",
                "path config = ./src/config.ts",
                "built src = dist",
                "extends = ../base.json | @shop/config/next.json",
                "parts = ./tsconfig.app.json | ../core",
            ]
        );
        assert_eq!(
            said("tsconfig.json", "{ \"compilerOptions\": { \"paths\": {} } }"),
            ["path ="]
        );
        assert_eq!(said("config/next.json", "{\"extends\": \"./base\"}"), [] as [&str; 0]);
        assert_eq!(
            said(
                "config/next.json",
                "\u{feff}{\"compilerOptions\": {\"baseUrl\": \"..\"}}"
            ),
            ["base = .."]
        );
        for broken in ["", "[]", "{", "\"text\"", "{ \"compilerOptions\": 3 }"] {
            assert_eq!(said("tsconfig.json", broken), [] as [&str; 0], "{broken}");
        }
    }

    #[test]
    fn a_package_says_what_it_offers_under_its_name() {
        let text = r##"{
  "name": "@shop/ui",
  "exports": {
    ".": { "types": "./dist/index.d.ts", "import": { "node": "./dist/node.mjs", "default": "./dist/index.mjs" } },
    "./button": "./src/button.tsx",
    "./icons/*": ["./src/icons/*.tsx", null],
    "./private/*": null
  },
  "main": "./dist/index.js",
  "imports": { "#lib/*": "./src/lib/*.ts", "wrong": "./x.ts" },
  "dependencies": { "react": "^19.0.0", "@shop/tokens": "workspace:*", "@shop/old": "file:../old" },
  "devDependencies": { "react": "^19.0.0", "vitest": "3.0.0" },
  "workspaces": { "packages": ["packages/*"], "nohoist": ["**/x"] }
}"##;
        assert_eq!(
            said("ui/package.json", text),
            [
                "package = @shop/ui",
                "export . = ./dist/index.d.ts | ./dist/node.mjs | ./dist/index.mjs",
                "export ./button = ./src/button.tsx",
                "export ./icons/* = ./src/icons/*.tsx",
                "export ./private/* =",
                "own #lib/* = ./src/lib/*.ts",
                "linked @shop/tokens =",
                "linked @shop/old = ../old",
                "uses = react | @shop/tokens | @shop/old | vitest",
                "workspace = packages/*",
            ]
        );
        let old = r#"{ "name": "x", "main": "./lib/x.js", "types": "./lib/x.d.ts", "workspaces": ["a/*", "b"] }"#;
        assert_eq!(
            said("package.json", old),
            ["package = x", "main = ./lib/x.d.ts | ./lib/x.js", "workspace = a/* | b"]
        );
        // Conditions without a name in front are those of the package itself.
        let one = r#"{ "exports": { "import": "./index.mjs", "require": "./index.cjs" } }"#;
        assert_eq!(said("package.json", one), ["export . = ./index.mjs | ./index.cjs"]);
        assert_eq!(
            said("package.json", r#"{ "exports": "./index.js" }"#),
            ["export . = ./index.js"]
        );
        assert_eq!(said("data/orders.json", r#"{ "name": "x" }"#), [] as [&str; 0]);
    }

    #[test]
    fn a_workspace_file_names_the_folders_of_its_packages() {
        let text = "# the parts\npackages:\n  # what runs\n  - \"apps/*\"\n\n  - 'packages/**'  # libraries\n  - '!**/test/**'\ncatalog:\n  - no\n";
        assert_eq!(
            said("pnpm-workspace.yaml", text),
            ["workspace = apps/* | packages/** | !**/test/**"]
        );
        assert_eq!(
            said("pnpm-workspace.yaml", "packages: [\"apps/*\", tools]\n"),
            ["workspace = apps/* | tools"]
        );
        assert_eq!(
            said("pnpm-workspace.yaml", "packages:\n- a\n- b\nx: 1\n"),
            ["workspace = a | b"]
        );
        assert_eq!(said("pnpm-workspace.yaml", "catalog:\n  react: 19\n"), [] as [&str; 0]);
    }
}
