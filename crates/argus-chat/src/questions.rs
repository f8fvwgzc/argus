//! What Codex asks before it goes on, in the words of the app. Each choice
//! holds the answer Codex gets for it; nothing here chooses.

use crate::command::{exact, joined, shell_words, visible, without_gaps, Own};
use crate::items::{now_ms, Changed, Item};
use anyhow::{anyhow, bail, ensure, Result};
use serde::Serialize;
use serde_json::{json, Map, Value};

const YES: &str = "Yes";
const YES_HERE: &str = "Yes, and for this chat";
const YES_HERE_ID: &str = "accept_session";
const NO: &str = "No, go on without it";
const STOP: &str = "No, and stop";
/// Characters of the longest rule that is offered. The label has to show all of
/// it, as it is allowed for good.
const RULE_MAX: usize = 60;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub(crate) struct Question {
    pub id: String,
    /// `command`, `edit`, `permissions`, `choice` or `mcp`.
    pub kind: &'static str,
    pub title: String,
    pub command: String,
    pub cwd: String,
    /// Why, in Codex's words.
    pub reason: String,
    pub files: Vec<Changed>,
    pub diff: String,
    pub choices: Vec<Choice>,
    pub fields: Vec<Field>,
    pub url: String,
    /// What the agent is called that asks; empty when the chat itself does.
    pub agent: String,
    /// Unix milliseconds.
    pub at: i64,
    /// The id of Codex's request.
    #[serde(skip)]
    pub asked: Value,
    /// The item it is about.
    #[serde(skip)]
    pub item: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Choice {
    pub id: &'static str,
    pub label: String,
    /// What Codex gets.
    #[serde(skip)]
    pub answer: Value,
}

/// A question with an answer in words.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Field {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<Choosable>,
    /// Other words than the options are possible.
    pub other: bool,
    /// Not to be shown while it is typed.
    pub secret: bool,
    #[serde(skip)]
    becomes: Becomes,
    #[serde(skip)]
    required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct Choosable {
    pub label: String,
    pub description: String,
    /// What it stands for in the answer.
    #[serde(skip)]
    value: Value,
}

/// What the words of a field become.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Becomes {
    /// An answer for the model.
    Words,
    /// A value of an MCP server's form.
    Text,
    Number,
    Integer,
    List,
}

impl Question {
    /// `None` for a request Argus cannot show; Codex gets an error then.
    pub(crate) fn of(method: &str, params: &Value, own: &Own) -> Option<Question> {
        let mut question = match method {
            "item/commandExecution/requestApproval" => command(params, own),
            "item/fileChange/requestApproval" => edit(params),
            "item/permissions/requestApproval" => permissions(params),
            "item/tool/requestUserInput" => user_input(params),
            "mcpServer/elicitation/request" => mcp(params)?,
            _ => return None,
        };
        question.at = now_ms();
        question.item = text(params, "itemId");
        question.show_all();
        Some(question)
    }

    /// Nothing in what the user allows with a yes is invisible. The fields are
    /// left as they came: they allow nothing, and an option goes back as it is.
    fn show_all(&mut self) {
        for text in [&mut self.title, &mut self.reason, &mut self.url] {
            *text = visible(text);
        }
        let paths = self.files.iter_mut().map(|file| &mut file.path);
        for name in paths.chain([&mut self.cwd]) {
            *name = exact(name);
        }
        // The arguments of an MCP server's tool are words more often than names.
        self.command = without_gaps(&match self.kind {
            "mcp" => visible(&self.command),
            _ => exact(&self.command),
        });
        // Lines that end as on Windows hide nothing.
        let lines: Vec<String> = self.diff.split("\r\n").map(visible).collect();
        self.diff = lines.join("\r\n");
    }

    /// Show the change that `edit` makes.
    pub(crate) fn about(&mut self, edit: Option<&Item>) {
        if let Some(edit) = edit {
            self.files = edit.files.clone();
            self.diff = edit.output.clone().unwrap_or_default();
            self.show_all();
        }
        if self.files.is_empty() {
            self.reason = format!("Codex did not say what it changes. {}", self.reason);
            self.reason.truncate(self.reason.trim_end().len());
        }
    }

    /// The question as the chat shows it that the agent called `name` works for.
    pub(crate) fn of_agent(&self, name: &str) -> Question {
        Question {
            agent: visible(name),
            ..self.clone()
        }
    }

    /// Whether this answer is a yes for the rest of the chat.
    pub(crate) fn is_for_the_chat(&self, body: &Value) -> bool {
        body["choice"] == YES_HERE_ID
    }

    /// What Codex gets for `body`: `{"choice": id}` or `{"answers": {field: [words]}}`.
    pub(crate) fn answer(&self, body: &Value) -> Result<Value> {
        if let Some(id) = body["choice"].as_str() {
            let choice = self.choices.iter().find(|choice| choice.id == id);
            let choice = choice.ok_or_else(|| anyhow!("this question has no answer {id:?}"))?;
            return Ok(choice.answer.clone());
        }
        let answers = body["answers"].as_object();
        let (Some(answers), false) = (answers, self.fields.is_empty()) else {
            bail!("say which answer: choice, or answers for the fields");
        };
        let mut given = Map::new();
        for field in &self.fields {
            let words: Vec<&str> = match &answers.get(&field.id) {
                Some(Value::Array(words)) => words.iter().filter_map(Value::as_str).collect(),
                Some(Value::String(words)) => vec![words],
                _ => Vec::new(),
            };
            let words: Vec<&str> = words.into_iter().filter(|word| !word.trim().is_empty()).collect();
            ensure!(!words.is_empty() || !field.required, "answer {:?} first", field.header);
            if let Some(value) = field.value(&words)? {
                given.insert(field.id.clone(), value);
            }
        }
        Ok(match self.kind {
            "mcp" => json!({ "action": "accept", "content": given }),
            _ => json!({ "answers": given }),
        })
    }
}

impl Field {
    fn value(&self, words: &[&str]) -> Result<Option<Value>> {
        let chosen = |word: &str| self.options.iter().find(|option| option.label == word);
        if self.becomes == Becomes::Words {
            // As Codex's own terminal sends it: typed words are marked as a note.
            let note = |word: &str| format!("user_note: {}", word.trim());
            let mut answers = Vec::new();
            for word in words {
                match chosen(word) {
                    Some(option) => answers.push(option.label.clone()),
                    None if self.options.is_empty() => answers.push(note(word)),
                    None if self.other => answers.extend(["None of the above".to_string(), note(word)]),
                    None => bail!("{word:?} is not one of the answers to {:?}", self.header),
                }
            }
            return Ok(Some(json!({ "answers": answers })));
        }
        let value = |word: &str| -> Result<Value> {
            if let Some(option) = chosen(word) {
                return Ok(option.value.clone());
            }
            ensure!(
                self.options.is_empty(),
                "{word:?} is not one of the answers to {:?}",
                self.header
            );
            let number = |ok: Option<Value>| ok.ok_or_else(|| anyhow!("{:?} must be a number", self.header));
            match self.becomes {
                Becomes::Number => number(
                    word.trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|n| n.is_finite())
                        .map(Value::from),
                ),
                Becomes::Integer => number(word.trim().parse::<i64>().ok().map(Value::from)),
                _ => Ok(json!(word)),
            }
        };
        if self.becomes == Becomes::List {
            let values = words.iter().map(|word| value(word)).collect::<Result<Vec<_>>>()?;
            return Ok(Some(Value::Array(values)));
        }
        words.first().map(|word| value(word)).transpose()
    }
}

fn text(params: &Value, key: &str) -> String {
    params[key].as_str().unwrap_or("").to_string()
}

fn choice(id: &'static str, label: impl Into<String>, answer: Value) -> Choice {
    Choice {
        id,
        label: label.into(),
        answer,
    }
}

/// The choices for what Codex offers, and always both ways to say no: Codex
/// takes them although it does not list them.
fn decisions(offered: &[Value], own: &Own) -> Vec<Choice> {
    let decided = |decision: &Value| json!({ "decision": decision });
    let mut choices: Vec<Choice> = Vec::new();
    for decision in offered {
        let next = match decision.as_str() {
            Some("accept") => choice("accept", YES, decided(decision)),
            Some("acceptForSession") => choice(YES_HERE_ID, YES_HERE, decided(decision)),
            Some(_) => continue,
            None => match always(decision, own) {
                Some((id, label)) => choice(id, label, decided(decision)),
                None => continue,
            },
        };
        if choices.iter().all(|choice| choice.id != next.id) {
            choices.push(next);
        }
    }
    choices.push(choice("decline", NO, decided(&json!("decline"))));
    choices.push(choice("cancel", STOP, decided(&json!("cancel"))));
    choices
}

/// The choice that makes a rule of it, when the user can read all of the rule.
fn always(decision: &Value, own: &Own) -> Option<(&'static str, String)> {
    let readable = |rule: &str| {
        let plain = exact(rule) == rule && !rule.contains(['\n', '\t', '`']);
        plain && (1..=RULE_MAX).contains(&rule.chars().count())
    };
    if let Some(words) = decision["acceptWithExecpolicyAmendment"]["execpolicy_amendment"].as_array() {
        let words: Vec<&str> = words.iter().map(Value::as_str).collect::<Option<_>>()?;
        let rule = own.line(&joined(&words));
        return readable(&rule).then(|| ("accept_always", format!("Yes, and always for `{rule}`")));
    }
    let rule = &decision["applyNetworkPolicyAmendment"]["network_policy_amendment"];
    let host = rule["host"].as_str().filter(|host| readable(host))?;
    Some(match rule["action"].as_str()? {
        "allow" => ("accept_always", format!("Yes, and always for `{host}`")),
        _ => ("decline_always", format!("No, and never for `{host}`")),
    })
}

fn command(params: &Value, own: &Own) -> Question {
    let offered = match params["availableDecisions"].as_array() {
        Some(offered) if !offered.is_empty() => offered.clone(),
        _ => vec![json!("accept"), json!("acceptForSession")],
    };
    let line = text(params, "command");
    // `write_stdin --session-id 7 <what is typed>`
    let typed = (params["kind"] == "writeStdin")
        .then(|| shell_words(&line).unwrap_or_default())
        .and_then(|words| words.into_iter().nth(3));
    let host = params["networkApprovalContext"]["host"].as_str();
    let title = match (host, &typed) {
        (Some(host), _) => format!("Let this command reach {host}?"),
        (None, Some(_)) => "Type this into the running command?".to_string(),
        (None, None) if line.trim().is_empty() => "Run a command that Codex did not name?".to_string(),
        (None, None) => "Run this command?".to_string(),
    };
    let more = wanted(&params["additionalPermissions"]).join(", ");
    let reason = match more.is_empty() {
        true => text(params, "reason"),
        false => format!("With a yes it may also: {more}. {}", text(params, "reason")),
    };
    Question {
        kind: "command",
        title,
        command: typed.unwrap_or_else(|| own.line(&line)),
        cwd: text(params, "cwd"),
        reason: reason.trim_end().to_string(),
        choices: decisions(&offered, own),
        ..Question::default()
    }
}

fn edit(params: &Value) -> Question {
    let title = match params["grantRoot"].as_str() {
        Some(root) => format!("Let Codex change files in {}?", exact(root)),
        None => "Make this change?".to_string(),
    };
    Question {
        kind: "edit",
        title,
        reason: text(params, "reason"),
        choices: decisions(&[json!("accept"), json!("acceptForSession")], &Own::default()),
        ..Question::default()
    }
}

fn permissions(params: &Value) -> Question {
    let asked = &params["permissions"];
    let granted = |scope: &str| json!({ "permissions": asked, "scope": scope });
    Question {
        kind: "permissions",
        title: "Give Codex this access?".to_string(),
        command: wanted(asked).join("\n"),
        cwd: text(params, "cwd"),
        reason: text(params, "reason"),
        choices: vec![
            choice("accept", YES, granted("turn")),
            choice(YES_HERE_ID, YES_HERE, granted("session")),
            choice("decline", NO, json!({ "permissions": {}, "scope": "turn" })),
        ],
        ..Question::default()
    }
}

/// Each access that is asked for, one a line. All of it would be given, so what
/// is not known here is listed as it came.
fn wanted(permissions: &Value) -> Vec<String> {
    let mut wanted = Vec::new();
    if permissions["network"]["enabled"] == true {
        wanted.push("use the network".to_string());
    }
    let files = &permissions["fileSystem"];
    for (part, known) in [
        (permissions, &["network", "fileSystem"][..]),
        (&permissions["network"], &["enabled"]),
        (files, &["entries", "read", "write"]),
    ] {
        let part = part.as_object().into_iter().flatten();
        let unknown = part.filter(|(key, value)| !value.is_null() && !known.contains(&key.as_str()));
        wanted.extend(unknown.map(|(key, value)| format!("{key}: {value}")));
    }
    let entries = files["entries"].as_array().into_iter().flatten();
    // Its path is an object with a kind: what is not a plain path shows as it is.
    let entries = entries.map(|entry| {
        let path = entry["path"]["path"].as_str().or(entry["path"].as_str());
        let path = path.map_or_else(|| entry["path"].to_string(), String::from);
        format!("{} {path}", entry["access"].as_str().unwrap_or("?"))
    });
    wanted.extend(entries);
    for access in ["read", "write"] {
        let paths = files[access].as_array().into_iter().flatten();
        for path in paths.filter_map(Value::as_str) {
            let line = format!("{access} {path}");
            if !wanted.contains(&line) {
                wanted.push(line);
            }
        }
    }
    wanted.iter().map(|line| exact(line)).collect()
}

fn user_input(params: &Value) -> Question {
    let asked = params["questions"].as_array().into_iter().flatten();
    let fields: Vec<Field> = asked
        .map(|asked| {
            let options = asked["options"].as_array().into_iter().flatten();
            Field {
                id: text(asked, "id"),
                header: text(asked, "header"),
                question: text(asked, "question"),
                options: options
                    .map(|option| Choosable {
                        label: text(option, "label"),
                        description: text(option, "description"),
                        value: Value::Null,
                    })
                    .collect(),
                other: asked["isOther"] == true,
                secret: asked["isSecret"] == true,
                becomes: Becomes::Words,
                required: false,
            }
        })
        .collect();
    let title = match fields.len() {
        0 | 1 => "Codex has a question".to_string(),
        n => format!("Codex has {n} questions"),
    };
    Question {
        kind: "choice",
        title,
        fields,
        choices: vec![choice("decline", "Go on without an answer", json!({ "answers": {} }))],
        ..Question::default()
    }
}

/// A question of an MCP server: whether a tool may run, a form, or a page to open.
fn mcp(params: &Value) -> Option<Question> {
    let accepted = |persist: Option<&str>| match persist {
        Some(scope) => json!({ "action": "accept", "content": null, "_meta": { "persist": scope } }),
        None => json!({ "action": "accept", "content": null }),
    };
    let meta = &params["_meta"];
    let mut question = Question {
        kind: "mcp",
        title: text(params, "message"),
        reason: format!("Asked by the MCP server {}.", text(params, "serverName")),
        ..Question::default()
    };
    match params["mode"].as_str()? {
        "url" => {
            question.url = text(params, "url");
            question.choices.push(choice("accept", "I opened it", accepted(None)));
        }
        "form" | "openai/form" | "openaiForm" => {
            let schema = &params["requestedSchema"];
            let asked = schema["properties"].as_object().into_iter().flatten();
            let required = schema["required"].as_array().into_iter().flatten();
            let required: Vec<&str> = required.filter_map(Value::as_str).collect();
            question.fields = asked.map(|(id, asked)| field(id, asked, &required)).collect();
            if question.fields.is_empty() {
                question.choices.push(choice("accept", YES, accepted(None)));
                let persist = |scope: &str| match &meta["persist"] {
                    Value::Array(scopes) => scopes.iter().any(|s| s == scope),
                    persist => persist == scope,
                };
                if persist("session") {
                    let here = choice(YES_HERE_ID, YES_HERE, accepted(Some("session")));
                    question.choices.push(here);
                }
                if persist("always") {
                    let always = choice(
                        "accept_always",
                        "Yes, and always for this tool",
                        accepted(Some("always")),
                    );
                    question.choices.push(always);
                }
                // The arguments of the tool, whole: they are what is allowed.
                let args = Some(&meta["tool_params"]).filter(|args| !args.is_null());
                question.command = args.map(Value::to_string).unwrap_or_default();
            }
        }
        _ => return None,
    }
    question
        .choices
        .push(choice("decline", NO, json!({ "action": "decline", "content": null })));
    question
        .choices
        .push(choice("cancel", STOP, json!({ "action": "cancel", "content": null })));
    Some(question)
}

/// A field of an MCP server's form, from its JSON schema.
fn field(id: &str, asked: &Value, required: &[&str]) -> Field {
    let kind = asked["type"].as_str().unwrap_or("string");
    let choosable = |label: String, value: Value| Choosable {
        label,
        description: String::new(),
        value,
    };
    let from = if kind == "array" { &asked["items"] } else { asked };
    let named = from["oneOf"].as_array().or(from["anyOf"].as_array());
    let options: Vec<Choosable> = match (named, from["enum"].as_array()) {
        (Some(named), _) => named
            .iter()
            .map(|option| {
                let value = option["const"].clone();
                let label = option["title"].as_str().map(String::from);
                choosable(label.unwrap_or_else(|| shown(&value)), value)
            })
            .collect(),
        (None, Some(values)) => {
            let names = &from["enumNames"];
            let label = |i: usize, value: &Value| names[i].as_str().map_or_else(|| shown(value), String::from);
            let options = values.iter().enumerate();
            options
                .map(|(i, value)| choosable(label(i, value), value.clone()))
                .collect()
        }
        (None, None) if kind == "boolean" => {
            vec![
                choosable("Yes".into(), json!(true)),
                choosable("No".into(), json!(false)),
            ]
        }
        (None, None) => Vec::new(),
    };
    Field {
        id: id.to_string(),
        header: asked["title"].as_str().unwrap_or(id).to_string(),
        question: text(asked, "description"),
        other: options.is_empty(),
        options,
        secret: false,
        becomes: match kind {
            "number" => Becomes::Number,
            "integer" => Becomes::Integer,
            "array" => Becomes::List,
            _ => Becomes::Text,
        },
        required: required.contains(&id),
    }
}

fn shown(value: &Value) -> String {
    value.as_str().map_or_else(|| value.to_string(), String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(method: &str, params: Value) -> Question {
        Question::of(method, &params, &Own::default()).unwrap()
    }

    fn labels(question: &Question) -> Vec<(&str, &str)> {
        question.choices.iter().map(|c| (c.id, c.label.as_str())).collect()
    }

    fn choose(question: &Question, id: &str) -> Value {
        question.answer(&json!({ "choice": id })).unwrap()
    }

    #[test]
    fn a_command_can_be_allowed_as_far_as_codex_offers() {
        let rule = json!({ "acceptWithExecpolicyAmendment": { "execpolicy_amendment": ["npm", "test"] } });
        let question = of(
            "item/commandExecution/requestApproval",
            json!({ "kind": "command", "itemId": "c1", "command": "/bin/zsh -lc 'npm test'", "cwd": "/w",
                    "reason": "May I?", "availableDecisions": ["accept", rule, "cancel"] }),
        );
        assert_eq!((question.command.as_str(), question.cwd.as_str()), ("npm test", "/w"));
        assert_eq!((question.reason.as_str(), question.item.as_str()), ("May I?", "c1"));
        assert_eq!(
            labels(&question),
            [
                ("accept", "Yes"),
                ("accept_always", "Yes, and always for `npm test`"),
                ("decline", "No, go on without it"),
                ("cancel", "No, and stop"),
            ]
        );
        assert_eq!(choose(&question, "accept"), json!({ "decision": "accept" }));
        assert_eq!(choose(&question, "accept_always"), json!({ "decision": rule }));
        assert_eq!(choose(&question, "decline"), json!({ "decision": "decline" }));
        for nothing in [
            json!({ "choice": "accept_session" }),
            json!({ "choice": "" }),
            json!({ "choice": true }),
            json!({ "answers": { "a": ["Yes"] } }),
            json!({}),
            Value::Null,
        ] {
            assert!(question.answer(&nothing).is_err(), "{nothing} is no yes");
        }
        let old = of("item/commandExecution/requestApproval", json!({ "command": "ls" }));
        assert_eq!(labels(&old)[1], ("accept_session", "Yes, and for this chat"));
    }

    #[test]
    fn a_rule_is_only_offered_when_all_of_it_can_be_read() {
        let own = Own::new(Some("/b/argus".into()), None);
        let offered = |words: Value| {
            let rule = json!({ "acceptWithExecpolicyAmendment": { "execpolicy_amendment": words } });
            let params = json!({ "command": "ls", "availableDecisions": ["accept", rule] });
            let question = Question::of("item/commandExecution/requestApproval", &params, &own).unwrap();
            let rule = question.choices.iter().find(|choice| choice.id == "accept_always");
            rule.map(|choice| choice.label.clone())
        };
        let label = |rule: &str| Some(format!("Yes, and always for `{rule}`"));
        assert_eq!(offered(json!(["/b/argus", "wrap", "npm", "test"])), label("npm test"));
        assert_eq!(offered(json!(["/w/argus", "wrap", "ls"])), label("/w/argus wrap ls"));
        assert_eq!(offered(json!(["sh", "-c", "a b"])), label("sh -c 'a b'"));
        assert_eq!(offered(json!(["/bin/zsh", "-lc", "a b"])), label("a b"));
        assert_eq!(offered(json!(["x".repeat(RULE_MAX)])), label(&"x".repeat(RULE_MAX)));
        for hidden in [
            json!(["cat", "x".repeat(RULE_MAX)]),
            json!(["sh", "-c", "ls\nrm -rf /w"]),
            json!(["ls", "a\u{202e}b"]),
            json!(["./build\u{a0}clean"]),
            json!(["echo", "`rm`"]),
            json!(["ls", 5]),
            json!([]),
        ] {
            assert_eq!(offered(hidden.clone()), None, "{hidden}");
        }
        let rule = json!({ "applyNetworkPolicyAmendment":
            { "network_policy_amendment": { "host": "a".repeat(RULE_MAX + 1), "action": "allow" } } });
        assert_eq!(always(&rule, &own), None);
    }

    #[test]
    fn what_is_not_known_is_said() {
        let own = Own::default();
        let params = json!({ "itemId": "e1", "reason": "Outside of the folder" });
        let mut question = Question::of("item/fileChange/requestApproval", &params, &own).unwrap();
        question.about(None);
        assert_eq!(
            question.reason,
            "Codex did not say what it changes. Outside of the folder"
        );
        let item = json!({ "type": "fileChange", "id": "e1", "changes": [{ "path": "/w/a", "kind": { "type": "add" }, "diff": "x\n" }] });
        let row = crate::items::row(&item, "/w".as_ref(), &own);
        let mut question = of("item/fileChange/requestApproval", json!({ "itemId": "e1" }));
        question.about(row.as_ref());
        assert_eq!((question.files.len(), question.reason.as_str()), (1, ""));
        let command = of("item/commandExecution/requestApproval", json!({ "command": null }));
        assert_eq!(command.title, "Run a command that Codex did not name?");
        let hidden = of(
            "item/commandExecution/requestApproval",
            json!({ "command": "ls \u{202e}x" }),
        );
        assert_eq!(hidden.command, r"ls \u{202e}x");
        // A blank that is no space makes another name of it, but words may have it.
        let blank = "/a\u{a0}b";
        let more = json!({ "fileSystem": { "write": [blank] } });
        let params = json!({ "command": blank, "cwd": blank, "reason": "10\u{a0}MB", "additionalPermissions": more });
        let named = of("item/commandExecution/requestApproval", params);
        assert_eq!([&named.command, &named.cwd], [r"/a\u{a0}b"; 2]);
        assert_eq!(named.reason, "With a yes it may also: write /a\\u{a0}b. 10\u{a0}MB");
        let root = of("item/fileChange/requestApproval", json!({ "grantRoot": blank }));
        assert_eq!(root.title, r"Let Codex change files in /a\u{a0}b?");
        // Nor anywhere else.
        let bad = "a\u{202e}b";
        for question in [
            of(
                "item/fileChange/requestApproval",
                json!({ "grantRoot": bad, "reason": bad }),
            ),
            of(
                "item/permissions/requestApproval",
                json!({ "cwd": bad, "permissions": { bad: true } }),
            ),
            of(
                "item/commandExecution/requestApproval",
                json!({ "networkApprovalContext": { "host": bad } }),
            ),
            of(
                "mcpServer/elicitation/request",
                json!({ "mode": "url", "message": bad, "url": bad, "serverName": bad }),
            ),
            of(
                "mcpServer/elicitation/request",
                json!({ "mode": "form", "message": bad, "_meta": { "tool_params": { "x": bad } } }),
            ),
        ] {
            let shown = serde_json::to_string(&question).unwrap();
            assert!(!shown.contains('\u{202e}') && shown.contains("202e"), "{shown}");
        }
        let diff = format!("@@ -1 +1 @@\r\n-a\r\n+{bad}\r\n");
        let item = json!({ "type": "fileChange", "id": "e", "changes": [{ "path": bad, "kind": { "type": "update" }, "diff": diff }] });
        let mut edit = of("item/fileChange/requestApproval", json!({ "itemId": "e" }));
        edit.about(crate::items::row(&item, "/w".as_ref(), &own).as_ref());
        assert_eq!(edit.files[0].path, r"a\u{202e}b");
        assert!(edit.diff.ends_with("\r\n-a\r\n+a\\u{202e}b"), "{:?}", edit.diff);
        let more = json!({ "network": { "enabled": true }, "fileSystem": { "write": ["/x"] } });
        let params = json!({ "command": "ls", "reason": "To look", "additionalPermissions": more });
        assert_eq!(
            of("item/commandExecution/requestApproval", params).reason,
            "With a yes it may also: use the network, write /x. To look"
        );
    }

    #[test]
    fn a_question_about_the_network_or_a_running_command_says_so() {
        let rule = |action: &str| {
            json!({ "applyNetworkPolicyAmendment":
                    { "network_policy_amendment": { "host": "npmjs.org", "action": action } } })
        };
        let host = of(
            "item/commandExecution/requestApproval",
            json!({ "networkApprovalContext": { "host": "npmjs.org", "protocol": "https" }, "command": null,
                    "availableDecisions": ["accept", "acceptForSession", rule("allow"), rule("deny")] }),
        );
        assert_eq!(host.title, "Let this command reach npmjs.org?");
        assert_eq!(labels(&host)[2], ("accept_always", "Yes, and always for `npmjs.org`"));
        assert_eq!(labels(&host)[3], ("decline_always", "No, and never for `npmjs.org`"));
        let typed = of(
            "item/commandExecution/requestApproval",
            json!({ "kind": "writeStdin", "command": "write_stdin --session-id 7 'rm -rf build\n'" }),
        );
        assert_eq!(typed.title, "Type this into the running command?");
        assert_eq!(typed.command, "rm -rf build\n");
    }

    #[test]
    fn more_access_is_named_before_it_is_given() {
        let asked = json!({ "network": { "enabled": true },
                            "fileSystem": { "read": ["/etc"], "write": ["/out"] } });
        let question = of(
            "item/permissions/requestApproval",
            json!({ "permissions": asked, "cwd": "/w" }),
        );
        assert_eq!(question.command, "use the network\nread /etc\nwrite /out");
        assert_eq!(
            choose(&question, "accept"),
            json!({ "permissions": asked, "scope": "turn" })
        );
        assert_eq!(choose(&question, "accept_session")["scope"], "session");
        let no = json!({ "permissions": {}, "scope": "turn" });
        assert_eq!(choose(&question, "decline"), no);
        let entries = json!([{ "path": { "type": "path", "path": "/out" }, "access": "write" },
                             { "path": { "type": "special", "value": "root" }, "access": "read" }]);
        let asked = json!({ "network": null, "fileSystem": { "write": ["/out"], "entries": entries } });
        assert_eq!(
            wanted(&asked),
            ["write /out", r#"read {"type":"special","value":"root"}"#]
        );
        let asked = json!({ "network": { "enabled": true, "hosts": ["a"] }, "microphone": true,
                            "fileSystem": { "globScanMaxDepth": 3, "read": null } });
        let listed = [
            "use the network",
            "microphone: true",
            r#"hosts: ["a"]"#,
            "globScanMaxDepth: 3",
        ];
        assert_eq!(wanted(&asked), listed);
        let edit = of("item/fileChange/requestApproval", json!({ "grantRoot": "/x" }));
        assert_eq!(edit.title, "Let Codex change files in /x?");
        assert_eq!(
            choose(&edit, "accept_session"),
            json!({ "decision": "acceptForSession" })
        );
    }

    #[test]
    fn the_models_questions_get_words() {
        // An emoji of several, with a character between them that nobody sees.
        let joined = "SQLite \u{1f469}\u{200d}\u{1f4bb}";
        let options = json!([{ "label": "Postgres", "description": "As now" }, { "label": joined, "description": "" }]);
        let asked = json!({ "questions": [
            { "id": "db", "header": "Database", "question": "Which?", "isOther": true, "isSecret": false, "options": options },
            { "id": "key", "header": "Key", "question": "Which key?", "isOther": false, "isSecret": true, "options": null },
            { "id": "one", "header": "One", "question": "?", "options": options },
        ] });
        let question = of("item/tool/requestUserInput", asked);
        assert_eq!(question.title, "Codex has 3 questions");
        assert_eq!((question.fields[0].other, question.fields[1].secret), (true, true));
        assert_eq!(question.fields[0].options[0].description, "As now");
        let given = question.answer(&json!({ "answers": { "db": ["Postgres"], "key": [" k "], "one": [joined] } }));
        let answers = json!({ "db": { "answers": ["Postgres"] }, "key": { "answers": ["user_note: k"] },
                              "one": { "answers": [joined] } });
        assert_eq!(given.unwrap(), json!({ "answers": answers }));
        let other = question.answer(&json!({ "answers": { "db": ["DuckDB"] } })).unwrap();
        let note = json!(["None of the above", "user_note: DuckDB"]);
        assert_eq!(other["answers"]["db"]["answers"], note);
        assert!(question.answer(&json!({ "answers": { "one": ["x"] } })).is_err());
        assert_eq!(choose(&question, "decline"), json!({ "answers": {} }));
    }

    #[test]
    fn a_tool_of_an_mcp_server_is_allowed_with_a_click() {
        let form = json!({ "type": "object", "properties": {} });
        let meta = json!({ "codex_approval_kind": "mcp_tool_call", "persist": ["session", "always"],
                           "tool_params": { "title": "10\u{202f}MB" } });
        let question = of(
            "mcpServer/elicitation/request",
            json!({ "serverName": "github", "mode": "form", "message": "Allow it?", "requestedSchema": form, "_meta": meta }),
        );
        assert_eq!(
            (question.title.as_str(), question.command.as_str()),
            ("Allow it?", "{\"title\":\"10\u{202f}MB\"}")
        );
        assert_eq!(question.reason, "Asked by the MCP server github.");
        let ids: Vec<&str> = labels(&question).into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, ["accept", "accept_session", "accept_always", "decline", "cancel"]);
        assert_eq!(
            choose(&question, "accept"),
            json!({ "action": "accept", "content": null })
        );
        assert_eq!(
            choose(&question, "accept_always")["_meta"],
            json!({ "persist": "always" })
        );
        let once = json!({ "mode": "form", "requestedSchema": form, "_meta": { "persist": "session" } });
        assert_eq!(of("mcpServer/elicitation/request", once).choices.len(), 4);
    }

    #[test]
    fn an_mcp_servers_form_gets_values_of_its_kinds() {
        let form = json!({ "properties": {
            "name": { "type": "string", "title": "Name", "description": "Whose?" },
            "size": { "type": "integer" },
            "ratio": { "type": "number" },
            "fast": { "type": "boolean" },
            "color": { "type": "string", "enum": ["r", "g"], "enumNames": ["Red", "Green"] },
            "tags": { "type": "array", "items": { "anyOf": [{ "const": 1, "title": "One" }, { "const": 2, "title": "Two" }] } },
        }, "required": ["name"] });
        let question = of(
            "mcpServer/elicitation/request",
            json!({ "mode": "form", "message": "Fill in", "requestedSchema": form }),
        );
        assert_eq!(labels(&question).len(), 2, "only the ways to say no");
        let field = &question.fields[0];
        assert_eq!((field.header.as_str(), field.question.as_str()), ("Name", "Whose?"));
        let words = json!({ "name": ["Ada"], "size": ["3"], "ratio": ["0.5"], "fast": ["No"], "color": ["Green"], "tags": ["One", "Two"] });
        let content = json!({ "name": "Ada", "size": 3, "ratio": 0.5, "fast": false, "color": "g", "tags": [1, 2] });
        let given = question.answer(&json!({ "answers": words })).unwrap();
        assert_eq!(given, json!({ "action": "accept", "content": content }));
        let least = question.answer(&json!({ "answers": { "name": "Ada" } })).unwrap();
        assert_eq!(least["content"], json!({ "name": "Ada", "tags": [] }));
        let why = |answers: Value| {
            let refused = question.answer(&json!({ "answers": answers }));
            refused.unwrap_err().to_string()
        };
        assert_eq!(why(json!({ "size": ["3"] })), "answer \"Name\" first");
        assert_eq!(
            why(json!({ "name": ["A"], "size": ["much"] })),
            "\"size\" must be a number"
        );
        assert!(why(json!({ "name": ["A"], "color": ["Blue"] })).contains("not one of the answers"));
    }

    #[test]
    fn a_page_is_only_named_and_the_unknown_is_not_shown() {
        let page = json!({ "mode": "url", "message": "Sign in", "url": "https://a.b/c", "serverName": "x" });
        let question = of("mcpServer/elicitation/request", page);
        assert_eq!(question.url, "https://a.b/c");
        assert_eq!(labels(&question)[0], ("accept", "I opened it"));
        for (method, params) in [
            (
                "mcpServer/elicitation/request",
                json!({ "mode": "openai/userVerification" }),
            ),
            ("mcpServer/elicitation/request", Value::Null),
            ("item/tool/call", json!({ "tool": "x" })),
            ("execCommandApproval", json!({ "command": ["ls"] })),
            ("something/new", Value::Null),
        ] {
            assert_eq!(Question::of(method, &params, &Own::default()), None, "{method}");
        }
    }

    #[test]
    fn a_question_in_json_has_no_answers_in_it() {
        let question = of(
            "item/commandExecution/requestApproval",
            json!({ "command": "ls", "availableDecisions": ["accept"] }),
        );
        let question = Question {
            at: 5,
            id: "q1".into(),
            ..question
        };
        let json = r#"{"id":"q1","kind":"command","title":"Run this command?","command":"ls","cwd":"","reason":"","files":[],"diff":"","choices":[{"id":"accept","label":"Yes"},{"id":"decline","label":"No, go on without it"},{"id":"cancel","label":"No, and stop"}],"fields":[],"url":"","agent":"","at":5}"#;
        assert_eq!(serde_json::to_string(&question).unwrap(), json);
    }
}
