//! A request of Codex, which has the form of OpenAI's Responses API, as one for a server that
//! knows only chat completions.
//!
//! The same conversation gives the same bytes each time, with the new messages behind them: a
//! server reads only what it has not read yet.

use crate::listed::INSTRUCTIONS;
use crate::settings::Model;
use serde_json::{json, Map, Value};

/// What stands before a summary that a local model wrote. Codex keeps the whole of it as it is,
/// and sends it back with every later request of the conversation.
pub const SUMMARY: &str = "argus-local-1:";
const SUMMARY_INTRO: &str = "Summary of this conversation until here, written when it had become too long:";

/// Below this window Codex's own lists and its long rules stay out: they alone would take a tenth.
const SMALL: u32 = 24_000;
const LISTS: [&str; 4] = [
    "skills_instructions",
    "plugins_instructions",
    "apps_instructions",
    "permissions instructions",
];
/// The part of the window that tools may take.
const TOOLS_PART: usize = 4;
/// Bytes of a token, where code and English words are counted.
pub(crate) const LOOSE: f64 = 3.6;

/// Codex's, and the first ones of Argus's own agent: for work, and for a review, which has no end
/// without the last one.
const FIRST: [&str; 13] = [
    "exec_command",
    "write_stdin",
    "shell_command",
    "shell",
    "apply_patch",
    "read_file",
    "edit_file",
    "write_file",
    "run_command",
    "list_changes",
    "read_diff",
    "report_finding",
    "finish_review",
];
/// Tools that a model which reads only text, and is one alone, can do nothing with, and those
/// that few servers have anything for.
const LEFT_OUT: [&str; 5] = [
    "view_image",
    "list_agent_models",
    "list_mcp_resources",
    "list_mcp_resource_templates",
    "read_mcp_resource",
];
/// Groups of tools with which Codex's own windows are worked: other conversations, for instance.
const ITS_WINDOWS: &str = "mcp__codex_";
const ASKS_THE_USER: &str = "message_user";
/// What Codex says of a tool that gives an error in every other mode.
const PLAN_ONLY: &str = "only available in Plan mode";
/// Of the tools of other programs these come first: with them a small model finds the code it
/// needs without reading whole files.
const SEARCHES: [&str; 3] = ["search_code_context", "get_relevant_source", "get_file_outline"];
/// How the message with the rules of the user begins.
const RULES: [&str; 2] = ["# AGENTS.md instructions", "<INSTRUCTIONS>"];
/// How the instructions begin that Codex has for GPT, and for a model that it does not know.
const FOR_GPT: [&str; 2] = ["You are Codex,", "You are a coding agent running in the Codex CLI"];
/// Notes for a model that took the work over from another one: what they say of instructions
/// stands at the beginning already, and what they say of tools is not so here.
const ON_A_SWITCH: [&str; 2] = ["<model_switch>", "<tools>"];

const PATCH: &str = concat!(
    "Change files with a patch. `input` is the whole patch, as in this example:\n",
    "*** Begin Patch\n",
    "*** Update File: src/app.py\n",
    "@@ def greet(name):\n",
    "     text = \"hello \"\n",
    "-    return text\n",
    "+    return text + name\n",
    "*** Add File: notes.txt\n",
    "+a new file\n",
    "*** End Patch\n",
    "Lines that stay begin with a space and are copied exactly, those that go with -, and new ones with +. ",
    "`*** Delete File: path` removes a file.",
);

const SUM_UP: &str = "This conversation is too long to go on with, so you write a summary of it now, and work on with \
nothing else. Say what the user asked for, in their words where they matter; what was done, with the names of the \
files and commands; what was found out and decided; and what is left to do, with the next step. Write plain text, at \
most 400 words. Call no tool.";

/// A tool as the model calls it, and as Codex knows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Tool {
    pub called: String,
    pub group: Option<String>,
    pub name: String,
    /// It takes text instead of JSON.
    pub plain: bool,
}

/// A request in the other form.
#[derive(Debug, Clone)]
pub(crate) struct Asked {
    pub body: Value,
    pub tools: Vec<Tool>,
    /// The conversation in short is wanted, not an answer.
    pub summary: bool,
    /// The answer has to be JSON.
    pub json: bool,
    /// It is read while it is written.
    pub stream: bool,
    /// Codex has no entry for the model in its list: it sent the instructions of another one.
    pub unknown: bool,
    /// The most tokens that Codex is told this conversation has. It compacts by that number, and
    /// nothing in it ends when that helps little: what stays (tools, rules, the words of the user)
    /// would be too long again after the next step, without end.
    pub told_at_most: u64,
}

/// `request`, for `model`. `tokens` are in bytes: what does not fit into the window then is cut.
pub(crate) fn asked(request: &Value, model: &Model, token: f64) -> Asked {
    let list = |of: &Value, key: &str| of[key].as_array().cloned().unwrap_or_default();
    let input = match &request["input"] {
        Value::String(text) => vec![json!({ "role": "user", "content": text })],
        _ => list(request, "input"),
    };
    let of_kind = |kind: &'static str| input.iter().filter(move |item| item["type"] == kind);
    let summary = of_kind("compaction_trigger").next().is_some();
    let window = f64::from(model.prompt()) * token;
    let steady = (f64::from(model.prompt()) * steady(token)) as usize;
    let mut offered = list(request, "tools");
    of_kind("additional_tools").for_each(|item| offered.extend(list(item, "tools")));
    let mode = input.iter().rev().map(|item| text_of(&item["content"]));
    let plans = mode
        .into_iter()
        .find(|text| text.starts_with("<collaboration_mode>"))
        .is_some_and(|mode| mode.contains("# Plan Mode"));
    let (offered, tools) = tools(&offered, steady / TOOLS_PART, plans);

    let mut talk = Talk::default();
    talk.told(request["instructions"].as_str().unwrap_or_default());
    for item in &input {
        talk.item(item, model.prompt() < SMALL, &tools);
    }
    talk.close();
    if talk.ours || talk.for_gpt {
        let own = std::mem::take(&mut talk.system);
        talk.system = INSTRUCTIONS.to_string();
        join(&mut talk.system, &own);
    }
    let schema = request["text"]["format"]["schema"].as_object().filter(|_| !summary);
    if summary {
        talk.user(Kind::Order, SUM_UP);
    } else if let Some(schema) = schema {
        let wish = format!(
            "Answer with one JSON value only, without any words around it. It has to fit this schema: {}",
            Value::Object(schema.clone())
        );
        talk.user(Kind::Order, &wish);
    }
    let taken = offered.iter().map(length).sum::<usize>() + talk.system.len();
    talk.fit_what_stays(steady.saturating_sub(taken));
    talk.fit((window as usize).saturating_sub(taken));
    let (limit, prompt) = (compact_at(model), u64::from(model.prompt()));
    let won = (talk.size_of(&[Kind::Model, Kind::Output]) as f64 / token) as u64;
    let told_at_most = if won < prompt / 4 { limit / 2 } else { u64::MAX };

    let mut messages = Vec::with_capacity(talk.messages.len() + 1);
    if !talk.system.is_empty() {
        messages.push(json!({ "role": "system", "content": talk.system }));
    }
    messages.append(&mut talk.in_turns());
    let most = request["max_output_tokens"].as_u64().unwrap_or(u64::MAX);
    let mut body = json!({
        "model": model.at_server(),
        "messages": messages,
        "max_tokens": most.min(model.reply.into()),
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if !model.file.is_empty() {
        // What the makers of Qwen3 and Llama 3 advise. The server itself would take more chances,
        // and a call of a tool has to be exact. A server that the user set up has its own values.
        body["temperature"] = json!(0.6);
        body["top_p"] = json!(0.9);
    }
    if !offered.is_empty() {
        body["tools"] = json!(offered);
        // Without its tools the conversation begins in another way, and all of it is read again.
        // So a summary is asked for with them, and only once more without.
        if schema.is_some() || request["tool_choice"] == "none" {
            body["tool_choice"] = json!("none");
        }
    }
    if model.thinks {
        let effort = request["reasoning"]["effort"].as_str().unwrap_or("medium");
        let thinks = !summary && !matches!(effort, "none" | "minimal" | "low");
        body["chat_template_kwargs"] = json!({ "enable_thinking": thinks });
    }
    Asked {
        body,
        tools,
        summary,
        json: schema.is_some(),
        stream: request["stream"] != false,
        unknown: talk.for_gpt && !talk.ours,
        told_at_most,
    }
}

/// Bytes of a token for what a conversation begins with (tools, rules). The texts behind it have
/// more or fewer, and the measured value goes with them; with each new size of the beginning the
/// server would read everything again.
fn steady(token: f64) -> f64 {
    [3.0, 2.0].into_iter().find(|step| token >= *step).unwrap_or(token)
}

/// The tokens at which Codex asks for a summary.
pub(crate) fn compact_at(model: &Model) -> u64 {
    u64::from(model.prompt()) * 4 / 5
}

/// What a message is. That decides what goes first when not all of them fit.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// Words of the user.
    Typed,
    /// Those that Codex kept beside a summary.
    Kept,
    /// What the user wrote down for every conversation (`AGENTS.md`).
    Rules,
    Summary,
    /// What Codex says in between.
    Told,
    /// What Argus asks for at the end.
    Order,
    /// Words and calls of the model.
    Model,
    /// What a tool gave.
    Output,
}

/// The messages in the order and the roles that every server takes: one head, then the user and
/// the model in turns, and behind each call of a tool what it gave.
#[derive(Default)]
struct Talk {
    system: String,
    /// The instructions for a local model were there, or those for GPT.
    ours: bool,
    for_gpt: bool,
    /// Several of the user can stand behind each other here ([`Talk::in_turns`] joins them).
    messages: Vec<Value>,
    /// What each of `messages` is.
    kinds: Vec<Kind>,
    /// Calls that nothing came back of yet.
    open: Vec<String>,
}

/// `text` without the [`LISTS`], each of which stands between its tags. What the user wrote for
/// Codex can stand beside them.
fn without_lists(text: &str) -> String {
    let mut rest = text.to_string();
    for tag in LISTS {
        let (begin, end) = (format!("<{tag}>"), format!("</{tag}>"));
        while let Some(from) = rest.find(&begin) {
            let to = rest[from..].find(&end).map_or(rest.len(), |at| from + at + end.len());
            rest.replace_range(from..to, "");
        }
    }
    rest
}

impl Talk {
    fn push(&mut self, kind: Kind, message: Value) {
        self.messages.push(message);
        self.kinds.push(kind);
    }

    fn item(&mut self, item: &Value, small: bool, tools: &[Tool]) {
        let words = |key: &str| item[key].as_str().unwrap_or_default();
        match item["type"].as_str().unwrap_or("message") {
            "message" => {
                let text = text_of(&item["content"]);
                match words("role") {
                    "assistant" => self.assistant(&text),
                    "user" if RULES.iter().any(|begin| text.trim_start().starts_with(begin)) => {
                        self.user(Kind::Rules, &text);
                    }
                    "user" => self.user(Kind::Typed, &text),
                    _ if small => match without_lists(&text) {
                        text if text.trim().is_empty() => {}
                        text => self.told(&text),
                    },
                    _ => self.told(&text),
                }
            }
            "agent_message" => self.user(Kind::Typed, &text_of(&item["content"])),
            kind @ ("function_call" | "custom_tool_call") => {
                let (group, name) = (item["namespace"].as_str(), words("name"));
                let known = tools.iter().find(|t| t.name == name && t.group.as_deref() == group);
                let called = known.map_or_else(|| called(group, name), |tool| tool.called.clone());
                let arguments = match kind {
                    "function_call" => as_json(words("arguments")),
                    _ => json!({ "input": words("input") }).to_string(),
                };
                self.call(words("call_id"), &called, &arguments);
            }
            "function_call_output" | "custom_tool_call_output" => {
                self.output(words("call_id"), &text_of(&item["output"]));
            }
            "compaction" | "context_compaction" => {
                let typed = self.kinds.iter_mut().filter(|kind| **kind == Kind::Typed);
                typed.for_each(|kind| *kind = Kind::Kept);
                match words("encrypted_content").strip_prefix(SUMMARY) {
                    Some(summary) => self.user(Kind::Summary, &format!("{SUMMARY_INTRO}\n{summary}")),
                    None => self.user(
                        Kind::Summary,
                        "[An earlier part of this conversation was shortened by another model, in a form that only \
                         that model reads.]",
                    ),
                }
            }
            _ => {}
        }
    }

    /// What Codex or its user say to every model. Instructions for GPT are long, and no small
    /// model follows them: it gets its own instead. Those that the user wrote stay.
    fn told(&mut self, text: &str) {
        let text = text.trim();
        if let Some(switch) = ON_A_SWITCH.iter().find(|tag| text.starts_with(**tag)) {
            // Only the last one is for the model that reads it.
            self.ours |= *switch == ON_A_SWITCH[0] && text.contains(INSTRUCTIONS);
        } else if text == INSTRUCTIONS {
            self.ours = true;
        } else if FOR_GPT.iter().any(|begin| text.starts_with(begin)) {
            self.for_gpt = true;
        } else if self.messages.is_empty() {
            join(&mut self.system, text);
        } else {
            self.user(Kind::Told, text);
        }
    }

    fn user(&mut self, kind: Kind, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.close();
        self.push(kind, json!({ "role": "user", "content": text.trim() }));
    }

    fn assistant(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        self.close();
        match self.messages.last_mut() {
            Some(last) if last["role"] == "assistant" => add_to(last, text.trim()),
            _ => self.push(Kind::Model, json!({ "role": "assistant", "content": text.trim() })),
        }
    }

    fn call(&mut self, id: &str, called: &str, arguments: &str) {
        let call = json!({ "id": id, "type": "function", "function": { "name": called, "arguments": arguments } });
        if self.messages.last().is_none_or(|last| last["role"] != "assistant") {
            self.push(Kind::Model, json!({ "role": "assistant", "content": "" }));
        }
        let last = self.messages.last_mut().and_then(Value::as_object_mut);
        let calls = last.map(|last| last.entry("tool_calls").or_insert_with(|| json!([])));
        if let Some(calls) = calls.and_then(Value::as_array_mut) {
            calls.push(call);
        }
        self.open.push(id.to_string());
    }

    fn output(&mut self, id: &str, text: &str) {
        let text = if text.trim().is_empty() { "(no output)" } else { text };
        let Some(at) = self.open.iter().position(|open| open == id) else {
            // The call itself is no longer a part of the conversation.
            return self.user(Kind::Output, &format!("What a tool gave:\n{text}"));
        };
        self.open.remove(at);
        self.push(
            Kind::Output,
            json!({ "role": "tool", "tool_call_id": id, "content": text }),
        );
    }

    /// Calls without an end get one: a server takes no conversation that leaves one open.
    fn close(&mut self) {
        for id in std::mem::take(&mut self.open) {
            self.push(
                Kind::Output,
                json!({ "role": "tool", "tool_call_id": id, "content": "(stopped before it gave anything)" }),
            );
        }
    }

    /// The places of the messages of these kinds.
    fn places(&self, kinds: &[Kind]) -> Vec<usize> {
        (0..self.kinds.len())
            .filter(|at| kinds.contains(&self.kinds[*at]))
            .collect()
    }

    /// The bytes of the messages of these kinds.
    fn size_of(&self, kinds: &[Kind]) -> usize {
        self.places(kinds).iter().map(|at| length(&self.messages[*at])).sum()
    }

    /// The words of the user that the model answers now: the last ones, and what stands directly
    /// before them.
    fn newest(&self) -> std::ops::Range<usize> {
        let Some(last) = self.kinds.iter().rposition(|kind| *kind == Kind::Typed) else {
            return 0..0;
        };
        let before = |kind: &Kind| matches!(kind, Kind::Model | Kind::Output | Kind::Summary);
        let begin = self.kinds[..last].iter().rposition(before);
        begin.map_or(0, |at| at + 1)..last + 1
    }

    /// Cut the messages until they take at most `room` bytes, each by what is missing and no more:
    /// what tools gave first, the oldest before the newer ones, then old texts, then the newest
    /// words of the user when they alone take more than half, and a summary last. A quarter of the
    /// room goes at once, so that the next requests are cut at the same places, and the server
    /// knows their beginning.
    fn fit(&mut self, room: usize) {
        let mut taken: usize = self.messages.iter().map(length).sum();
        let step = room / 4 + 1;
        let room = taken.saturating_sub(taken.saturating_sub(room).div_ceil(step) * step);
        let newest = self.newest();
        let outputs = self.places(&[Kind::Output]);
        let (old, new) = outputs.split_at(outputs.len().saturating_sub(2));
        let mut texts = self.places(&[Kind::Typed, Kind::Kept, Kind::Told, Kind::Model]);
        texts.retain(|at| !(newest.contains(at) && self.kinds[*at] == Kind::Typed));
        let rules = self.places(&[Kind::Rules]);
        let newest: Vec<usize> = newest.collect();
        let last = [self.places(&[Kind::Summary]), newest.clone()].concat();
        let steps = [
            (old, 400),
            (new, 4_000),
            (&texts[..], 2_000),
            (&outputs[..], 800),
            (&texts[..], 500),
            (&newest[..], room / 2),
            (&rules[..], 2_000),
            (&last[..], 500),
        ];
        for (which, least) in steps {
            for at in which {
                if taken <= room {
                    return;
                }
                let message = &mut self.messages[*at];
                let before = length(message);
                shorten(message, least, taken - room);
                taken = taken + length(message) - before;
            }
        }
    }

    /// What no summary takes away gets a fixed part of the room, whatever else there is: the rules
    /// of the user a third, and the words that Codex kept a quarter, the newest of them first. So
    /// there is room to work, and a conversation begins with the same bytes each time.
    fn fit_what_stays(&mut self, room: usize) {
        for at in self.places(&[Kind::Rules]) {
            let over = length(&self.messages[at]).saturating_sub(room / 3);
            if over > 0 {
                shorten(&mut self.messages[at], 2_000, over);
            }
        }
        let (mut left, mut gone) = (room / 4, 0);
        let kept = self.places(&[Kind::Kept]);
        for at in kept.iter().rev() {
            let message = &mut self.messages[*at];
            let over = length(message).saturating_sub(left);
            if over > 0 && left > 1_000 {
                shorten(message, 500, over);
            } else if over > 0 {
                message["content"] = json!("");
                gone += 1;
            }
            left = left.saturating_sub(length(message));
        }
        if let Some(first) = kept.first().filter(|_| gone > 0) {
            let note = format!("[{gone} earlier messages of the user, left out by Argus to fit this model's window]");
            self.messages[*first]["content"] = json!(note);
        }
    }

    /// The messages with what the user and others say behind each other as one.
    fn in_turns(&mut self) -> Vec<Value> {
        let (mut all, mut said) = (Vec::with_capacity(self.messages.len()), String::new());
        let user = |said: &mut String| json!({ "role": "user", "content": std::mem::take(said) });
        for message in std::mem::take(&mut self.messages) {
            match message["content"].as_str().filter(|_| message["role"] == "user") {
                Some(text) => join(&mut said, text),
                None => {
                    if !said.is_empty() {
                        all.push(user(&mut said));
                    }
                    all.push(message);
                }
            }
        }
        if !said.is_empty() {
            all.push(user(&mut said));
        }
        all
    }
}

fn join(text: &mut String, more: &str) {
    if !text.is_empty() && !more.is_empty() {
        text.push_str("\n\n");
    }
    text.push_str(more);
}

fn add_to(message: &mut Value, more: &str) {
    let mut text = message["content"].as_str().unwrap_or_default().to_string();
    join(&mut text, more);
    message["content"] = json!(text);
}

/// The words of a message or of what a tool gave.
fn text_of(content: &Value) -> String {
    let part = |part: &Value| -> Option<String> {
        let gone = |what: &str| Some(format!("[{what} was here. This model reads only text.]"));
        match part["type"].as_str()? {
            "input_text" | "output_text" | "text" | "summary_text" => part["text"].as_str().map(String::from),
            "refusal" => part["refusal"].as_str().map(String::from),
            "input_image" | "image" => gone("An image"),
            "input_file" => gone("A file"),
            "input_audio" => gone("A recording"),
            _ => None,
        }
    };
    match content {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().filter_map(part).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

/// The arguments of an earlier call. A server reads them as JSON, and a model can have written
/// something else.
fn as_json(arguments: &str) -> String {
    match serde_json::from_str::<Map<String, Value>>(arguments) {
        Ok(_) => arguments.to_string(),
        Err(_) => json!({ "text": arguments }).to_string(),
    }
}

/// One name for a tool of a group, with the signs and the length that servers take.
pub(crate) fn called(group: Option<&str>, name: &str) -> String {
    const MOST: usize = 64;
    let whole = match group {
        Some(group) => format!("{}__{name}", group.trim_end_matches('_')),
        None => name.to_string(),
    };
    let plain: String = whole
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    if plain.len() <= MOST && plain == whole {
        return whole;
    }
    // FNV-1a: two long names with the same beginning stay two.
    let hash = whole.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    format!("{}_{hash:08x}", &plain[..plain.len().min(MOST - 9)])
}

fn length(value: &Value) -> usize {
    value.to_string().len()
}

/// The tools for the model, at most `room` bytes of them, the ones for files and commands first.
fn tools(offered: &[Value], room: usize, plans: bool) -> (Vec<Value>, Vec<Tool>) {
    let mut found: Vec<(u8, Value, Tool)> = Vec::new();
    let mut add = |rank: u8, group: Option<&str>, tool: &Value| {
        let (Some(name), plain) = (tool["name"].as_str(), tool["type"] == "custom") else {
            return;
        };
        let about = tool["description"].as_str().unwrap_or_default();
        let same = |other: &Tool| other.name == name && other.group.as_deref() == group;
        if LEFT_OUT.contains(&name)
            || !matches!(tool["type"].as_str(), Some("function" | "custom"))
            || !plans && about.contains(PLAN_ONLY)
            || found.iter().any(|(_, _, other)| same(other))
        {
            return;
        }
        let mut called = called(group, name);
        while found.iter().any(|(_, _, other)| other.called == called) {
            called.push('_');
        }
        let (about, takes) = match plain {
            true if name == "apply_patch" => (PATCH.to_string(), "The whole patch"),
            true => (about.to_string(), "Plain text"),
            false => (about.to_string(), ""),
        };
        let parameters = match (&tool["parameters"], plain) {
            (_, true) => json!({
                "type": "object",
                "properties": { "input": { "type": "string", "description": takes } },
                "required": ["input"],
            }),
            (Value::Object(own), false) => Value::Object(own.clone()),
            _ => json!({ "type": "object", "properties": {} }),
        };
        let function = json!({ "name": called, "description": about, "parameters": parameters });
        let tool = Tool {
            called,
            group: group.map(String::from),
            name: name.to_string(),
            plain,
        };
        found.push((rank, json!({ "type": "function", "function": function }), tool));
    };
    for tool in offered {
        let name = tool["name"].as_str().unwrap_or_default();
        match tool["type"].as_str() {
            Some("namespace") => {
                let rank = match name {
                    ASKS_THE_USER => 1,
                    _ if name.starts_with(ITS_WINDOWS) => continue,
                    _ if name.starts_with("mcp__") => 3,
                    // Other agents, goals, clocks: more than a small model keeps in order.
                    _ => continue,
                };
                let own = tool["tools"].as_array().into_iter().flatten();
                own.for_each(|one| {
                    let searches = one["name"].as_str().is_some_and(|name| SEARCHES.contains(&name));
                    add(if searches { 2 } else { rank }, Some(name), one);
                });
            }
            _ if FIRST.contains(&name) => add(0, None, tool),
            _ => add(if name.starts_with("mcp__") { 3 } else { 1 }, None, tool),
        }
    }
    found.sort_by_key(|(rank, ..)| *rank);
    let mut taken = 0;
    found.retain(|(rank, tool, _)| {
        let size = length(tool);
        let fits = *rank == 0 || taken + size <= room;
        taken += if fits { size } else { 0 };
        fits
    });
    found.into_iter().map(|(_, tool, name)| (tool, name)).unzip()
}

/// Take `over` bytes out of a message, but leave it `least` bytes.
fn shorten(message: &mut Value, least: usize, over: usize) {
    // The note in their place has a length as well.
    let most = |text: &str| least.max(text.len().saturating_sub(over + 100));
    if let Some(short) = message["content"].as_str().and_then(|text| cut(text, most(text))) {
        message["content"] = json!(short);
    }
    // `message["tool_calls"]` would put one there.
    let calls = message.get_mut("tool_calls").and_then(Value::as_array_mut);
    for call in calls.into_iter().flatten() {
        let arguments = call["function"]["arguments"].as_str().unwrap_or_default().len();
        if arguments > least {
            let note = json!({ "cut": format!("{arguments} characters, left out by Argus") });
            call["function"]["arguments"] = json!(note.to_string());
        }
    }
}

/// The beginning and the end of `text`, at most `most` bytes of it; `None` when it is not longer.
/// It is cut at the ends of lines where one is near: half a rule can say the opposite of it.
fn cut(text: &str, most: usize) -> Option<String> {
    if text.len() <= most + 80 {
        return None;
    }
    let (mut head, mut tail) = (most * 2 / 3, text.len() - most / 3);
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    let near = |bytes: &usize| *bytes < most / 6;
    if let Some(end) = text[..head].rfind('\n').filter(|end| near(&(head - end))) {
        head = end;
    }
    let begins = text[tail..].find('\n').filter(near).map(|end| tail + end + 1);
    if let Some(begins) = begins.filter(|begins| *begins < text.len()) {
        tail = begins;
    }
    let between = tail - head;
    Some(format!(
        "{}\n[... {between} characters left out by Argus to fit this model's window ...]\n{}",
        &text[..head],
        &text[tail..]
    ))
}

/// A request for OpenAI, without what only a local model can have written into its conversation;
/// `None` when nothing of it is there. OpenAI refuses a summary that it did not make itself, so
/// it goes out as a message.
pub fn for_others(request: &[u8]) -> Option<Vec<u8>> {
    let mark = SUMMARY.as_bytes();
    request.windows(mark.len()).position(|bytes| bytes == mark)?;
    let mut request: Value = serde_json::from_slice(request).ok()?;
    let mut changed = false;
    for item in request["input"].as_array_mut()? {
        let of_kind = matches!(item["type"].as_str(), Some("compaction" | "context_compaction"));
        let summary = item["encrypted_content"]
            .as_str()
            .and_then(|text| text.strip_prefix(SUMMARY));
        if let Some(summary) = summary.filter(|_| of_kind) {
            let text = format!("{SUMMARY_INTRO}\n{summary}");
            *item = json!({ "type": "message", "role": "user", "content": [{ "type": "input_text", "text": text }] });
            changed = true;
        }
    }
    changed.then(|| request.to_string().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(window: u32) -> Model {
        Model {
            id: "small".into(),
            name: "Small".into(),
            file: "/m/small.gguf".into(),
            window,
            reply: 1_024,
            thinks: true,
            ..Model::default()
        }
    }

    fn message(role: &str, text: &str) -> Value {
        json!({ "type": "message", "id": "msg_1", "role": role, "content": [{ "type": "input_text", "text": text }] })
    }

    fn call(id: &str, command: &str) -> Value {
        let arguments = json!({ "cmd": command }).to_string();
        json!({ "type": "function_call", "id": "fc_1", "name": "exec_command", "arguments": arguments, "call_id": id })
    }

    fn output(id: &str, text: &str) -> Value {
        json!({ "type": "function_call_output", "id": "fco_1", "call_id": id, "output": text })
    }

    /// As Codex 0.180.0 sends one.
    fn request(input: Value) -> Value {
        let function = |name: &str| {
            json!({ "type": "function", "name": name, "description": format!("About {name}"), "strict": false,
                "parameters": { "type": "object", "properties": { "a": { "type": "string" } } } })
        };
        let group = |name: &str, tools: &[&str]| {
            let tools: Vec<Value> = tools.iter().map(|name| function(name)).collect();
            json!({ "type": "namespace", "name": name, "description": "A group", "tools": tools })
        };
        json!({
            "model": "local/small",
            "stream": true,
            "input": input,
            "tools": [
                group("mcp__local_graph", &["search", "context"]),
                function("exec_command"),
                function("write_stdin"),
                group("message_user", &["request_user_input"]),
                json!({ "type": "custom", "name": "apply_patch", "description": "Use the `apply_patch` tool …",
                    "format": { "type": "grammar", "syntax": "lark", "definition": "start: begin_patch" } }),
                function("view_image"),
                function("list_agent_models"),
                group("multi_agent_v1", &["spawn_agent", "wait_agent"]),
                group("goals", &["create_goal"]),
                group("mcp__codex_tui", &["fork_thread"]),
                json!({ "type": "web_search", "external_web_access": true }),
            ],
            "tool_choice": "auto",
            "parallel_tool_calls": true,
            "reasoning": { "effort": "medium" },
            "store": false,
            "include": ["reasoning.encrypted_content"],
            "prompt_cache_key": "k",
        })
    }

    fn start() -> Vec<Value> {
        vec![
            message("developer", "You are a coding agent."),
            message("developer", "<skills_instructions>\n## Skills\nMany of them"),
            message(
                "user",
                "<environment_context>\n  <cwd>/work</cwd>\n</environment_context>",
            ),
            message("user", "fix the login"),
        ]
    }

    fn of(input: Vec<Value>, window: u32) -> Asked {
        asked(&request(json!(input)), &model(window), LOOSE)
    }

    fn roles(asked: &Asked) -> Vec<&str> {
        let messages = asked.body["messages"].as_array().unwrap();
        messages.iter().filter_map(|message| message["role"].as_str()).collect()
    }

    #[test]
    fn a_request_of_codex_gets_the_form_of_a_chat() {
        let mut input = start();
        input.push(json!({ "type": "reasoning", "summary": [], "encrypted_content": "x" }));
        input.push(message("assistant", "I look at it."));
        input.push(call("c1", "cat app.py"));
        input.push(call("c2", "ls"));
        input.push(output("c1", "def login(name):"));
        input.push(output("c2", ""));
        input.push(json!({ "type": "custom_tool_call", "name": "apply_patch", "input": "*** Begin Patch\n*** End Patch", "call_id": "c3" }));
        input.push(json!({ "type": "custom_tool_call_output", "call_id": "c3", "output": [{ "type": "input_text", "text": "Done" }] }));
        let asked = of(input, 32_768);
        assert_eq!(
            roles(&asked),
            ["system", "user", "assistant", "tool", "tool", "assistant", "tool"]
        );
        let messages = &asked.body["messages"];
        assert_eq!(
            messages[0]["content"],
            "You are a coding agent.\n\n<skills_instructions>\n## Skills\nMany of them"
        );
        assert!(messages[1]["content"]
            .as_str()
            .unwrap()
            .ends_with("</environment_context>\n\nfix the login"));
        assert_eq!(messages[2]["content"], "I look at it.");
        assert_eq!(
            messages[2]["tool_calls"][0],
            json!({ "id": "c1", "type": "function", "function": { "name": "exec_command", "arguments": "{\"cmd\":\"cat app.py\"}" } })
        );
        assert_eq!(
            messages[4],
            json!({ "role": "tool", "tool_call_id": "c2", "content": "(no output)" })
        );
        let patch = messages[5]["tool_calls"][0]["function"]["arguments"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(patch).unwrap()["input"],
            "*** Begin Patch\n*** End Patch"
        );
        assert_eq!(messages[6]["content"], "Done");
        assert_eq!(
            (&asked.body["model"], &asked.body["max_tokens"]),
            (&json!("small"), &json!(1_024))
        );
        assert_eq!(asked.body["chat_template_kwargs"], json!({ "enable_thinking": true }));
        assert!(asked.stream && !asked.summary && !asked.json);
    }

    #[test]
    fn a_small_model_gets_the_tools_it_can_use() {
        let asked = of(start(), 32_768);
        let names: Vec<&str> = asked.body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["function"]["name"].as_str().unwrap())
            .collect();
        let all = [
            "exec_command",
            "write_stdin",
            "apply_patch",
            "message_user__request_user_input",
            "mcp__local_graph__search",
            "mcp__local_graph__context",
        ];
        assert_eq!(names, all);
        assert_eq!(asked.tools[4].group.as_deref(), Some("mcp__local_graph"));
        assert_eq!(asked.tools[4].name, "search");
        assert!(asked.tools[2].plain);
        // Less room: the first ones stay, and a part of the others.
        let (offered, tools) = tools(request(json!([]))["tools"].as_array().unwrap(), 300, false);
        assert_eq!((offered.len(), tools.len()), (3, 3));
        // Of those the search in the code comes first.
        let own = |name: &str| json!({ "type": "function", "name": name, "parameters": {} });
        let group = json!([{ "type": "namespace", "name": "mcp__local_graph", "tools":
            [own("analyze_change_impact"), own("find_dependencies"), own("search_code_context")] }]);
        let (_, tools) = super::tools(group.as_array().unwrap(), 250, false);
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(names, ["search_code_context", "analyze_change_impact"]);
        // The lists of skills need more than a small window has.
        let small = of(start(), 16_384);
        assert!(!small.body["messages"][0].to_string().contains("skills_instructions"));
        let all = "<permissions instructions>long</permissions instructions>\nMy rule: be kind.\n\
                   <skills_instructions>\nMany</skills_instructions>";
        assert_eq!(without_lists(all).trim(), "My rule: be kind.");
    }

    #[test]
    fn a_review_keeps_the_tools_that_end_it() {
        let tool =
            |name: &str| json!({ "type": "function", "name": name, "description": "x".repeat(900), "parameters": {} });
        let offered = [
            "list_changes",
            "read_diff",
            "read_file",
            "search_code",
            "history",
            "pr_info",
            "ci_checks",
            "deployments",
            "report_finding",
            "update_finding",
            "finish_review",
        ];
        let (_, kept) = tools(&offered.map(tool), 3_000, false);
        let names: Vec<&str> = kept.iter().map(|tool| tool.name.as_str()).collect();
        for name in [
            "list_changes",
            "read_diff",
            "read_file",
            "report_finding",
            "finish_review",
        ] {
            assert!(names.contains(&name), "{name} is not in {names:?}");
        }
        assert!(names.len() < offered.len());
    }

    #[test]
    fn instructions_for_gpt_give_way_to_short_ones() {
        let gpt = "You are Codex, an agent based on GPT-6. ".to_string() + &"Many words. ".repeat(2_000);
        let unknown = "You are a coding agent running in the Codex CLI, a terminal-based coding assistant.";
        let system = |asked: &Asked| asked.body["messages"][0]["content"].as_str().unwrap().to_string();
        let with = |instructions: &str, input: Vec<Value>| {
            let mut request = request(json!(input));
            request["instructions"] = json!(instructions);
            asked(&request, &model(32_768), LOOSE)
        };
        let own = vec![message("developer", "Answer in Japanese."), message("user", "go on")];
        // Codex does not know the model yet.
        let asked = with(unknown, own.clone());
        assert_eq!(system(&asked), format!("{INSTRUCTIONS}\n\nAnswer in Japanese."));
        assert!(asked.unknown);
        // It knows it, and sends what its list says.
        let asked = with(INSTRUCTIONS, own.clone());
        assert_eq!(system(&asked), format!("{INSTRUCTIONS}\n\nAnswer in Japanese."));
        assert!(!asked.unknown);
        // The work began with GPT: what it was told, and the notes on the switch, are not for this one.
        let switch = format!("<model_switch>\nThe user was using another model.\n\n{INSTRUCTIONS}\n</model_switch>");
        let asked = with(
            &gpt,
            vec![
                message("developer", "Answer in Japanese."),
                message("user", "fix the login"),
                message("assistant", "Done."),
                message("developer", &switch),
                message("developer", "<tools>\nDeferred tool namespaces: many\n</tools>"),
                message("user", "go on"),
            ],
        );
        assert_eq!(system(&asked), format!("{INSTRUCTIONS}\n\nAnswer in Japanese."));
        assert_eq!(roles(&asked), ["system", "user", "assistant", "user"]);
        assert_eq!(asked.body["messages"][3]["content"], "go on");
        assert!(!asked.unknown);
        // Instructions of the user stay, and nothing is put before them.
        assert_eq!(
            system(&with("You are a pirate.", own)),
            "You are a pirate.\n\nAnswer in Japanese."
        );
    }

    #[test]
    fn a_tool_is_offered_once_and_where_it_works() {
        let ask = json!({ "type": "function", "name": "request_user_input", "parameters": { "type": "object" },
            "description": "Ask the user. This tool is only available in Plan mode." });
        let list = json!({ "type": "function", "name": "list_mcp_resources", "parameters": { "type": "object" } });
        let names = |mode: &str| -> Vec<String> {
            let mode = message("developer", &format!("<collaboration_mode>{mode}</collaboration_mode>"));
            let more = json!({ "type": "additional_tools", "tools": [ask, list, request(json!([]))["tools"][1]] });
            let asked = of(vec![mode, message("user", "a"), more], 32_768);
            asked.tools.into_iter().map(|tool| tool.called).collect()
        };
        let usual = names("# Collaboration Mode: Default");
        assert!(!usual.contains(&"request_user_input".into()) && !usual.contains(&"list_mcp_resources".into()));
        assert_eq!(usual.iter().filter(|name| *name == "exec_command").count(), 1);
        assert!(names("# Plan Mode (Conversational)").contains(&"request_user_input".into()));
    }

    #[test]
    fn names_of_tools_fit_and_stay_apart() {
        assert_eq!(called(Some("mcp__github__"), "list"), "mcp__github__list");
        let long = |end: &str| {
            called(
                Some("mcp__a_server_with_a_long_name"),
                &format!("{}{end}", "x".repeat(60)),
            )
        };
        assert!(long("a").len() == 64 && long("b").len() == 64 && long("a") != long("b"));
        assert_eq!(long("a"), long("a"));
        assert!(called(None, "a.b c")
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_'));
    }

    #[test]
    fn a_longer_conversation_begins_with_the_same_bytes() {
        let mut input = start();
        input.push(call("c1", "ls"));
        input.push(output("c1", "app.py"));
        let first = of(input.clone(), 32_768).body;
        input.push(message("assistant", "Found it."));
        input.push(message("user", "go on"));
        let second = of(input, 32_768).body;
        let before = serde_json::to_string(&first["messages"]).unwrap();
        let after = serde_json::to_string(&second["messages"]).unwrap();
        assert!(after.starts_with(before.trim_end_matches(']')));
        assert_eq!(first["tools"].to_string(), second["tools"].to_string());
    }

    #[test]
    fn a_conversation_that_was_stopped_is_one_that_a_server_takes() {
        // A call without an end, one that is not JSON, an output without its call.
        let mut input = start();
        input.push(json!({ "type": "function_call", "name": "exec_command", "arguments": "ls -la", "call_id": "c1" }));
        input.push(message("user", "<turn_aborted>"));
        input.push(output("gone", "something"));
        input.push(
            json!({ "type": "message", "role": "user", "content": [{ "type": "input_image", "image_url": "data:…" }] }),
        );
        let asked = of(input, 32_768);
        assert_eq!(roles(&asked), ["system", "user", "assistant", "tool", "user"]);
        let messages = &asked.body["messages"];
        assert_eq!(
            messages[2]["tool_calls"][0]["function"]["arguments"],
            r#"{"text":"ls -la"}"#
        );
        assert!(messages[3]["content"].as_str().unwrap().contains("stopped before"));
        let last = messages[4]["content"].as_str().unwrap();
        assert!(last.starts_with("<turn_aborted>") && last.contains("something") && last.contains("An image was here"));
        // A call behind the words of the user needs a message of the model.
        let asked = of(vec![message("user", "a"), call("c1", "ls")], 32_768);
        assert_eq!(roles(&asked), ["user", "assistant", "tool"]);
        assert_eq!(of(vec![], 32_768).body["messages"], json!([]));
    }

    #[test]
    fn what_does_not_fit_is_cut_from_the_oldest_outputs() {
        let mut input = start();
        for n in 0..12 {
            input.push(call(&format!("c{n}"), "cat big.py"));
            input.push(output(
                &format!("c{n}"),
                &format!("begin {n}\n{}\nend {n}", "é line\n".repeat(1_500)),
            ));
        }
        let whole = of(input.clone(), 200_000).body.to_string().len();
        let asked = of(input.clone(), 16_384);
        let size = asked.body.to_string().len();
        let room = (16_384.0 * LOOSE) as usize;
        assert!(whole > 130_000 && size < room && size > room / 2, "{whole} {size}");
        let text = |asked: &Asked, n: usize| {
            let text = &asked.body["messages"][3 + 2 * n]["content"];
            text.as_str().unwrap().to_string()
        };
        assert!(!asked.body.to_string().contains("null"));
        let first = text(&asked, 0);
        assert!(first.len() < 600 && first.starts_with("begin 0") && first.ends_with("end 0"));
        assert!(first.contains("characters left out by Argus"));
        assert!(text(&asked, 11).len() > 9_000, "the newest stays whole");
        // The next requests are cut at the same places: the server knows their beginning.
        let cuts = |asked: &Asked| (0..10).filter(|n| text(asked, *n).len() < 600).count();
        let mut counts = vec![cuts(&asked)];
        for n in 12..18 {
            input.push(call(&format!("c{n}"), "ls"));
            input.push(output(&format!("c{n}"), &"a line\n".repeat(200)));
            counts.push(cuts(&of(input.clone(), 16_384)));
        }
        counts.dedup();
        assert!(counts.len() <= 2, "{counts:?}");
        // Less for each token that the server counts.
        assert!(asked_size(&input, 2.0) < asked_size(&input, LOOSE));
    }

    /// The bytes that the messages of a request can take in `window`.
    fn room(window: u32) -> usize {
        let tools = of(start(), window).body["tools"].to_string().len();
        (f64::from(model(window).prompt()) * LOOSE) as usize - tools
    }

    #[test]
    fn a_long_question_keeps_what_fits_and_its_rules() {
        let words = |text: &str, n: usize| format!("{text} begins\n{}{text} ends", "a line of words\n".repeat(n));
        let rules = format!(
            "# AGENTS.md instructions for /work\n\n<INSTRUCTIONS>\n{}\n</INSTRUCTIONS>",
            words("rules", 2_000)
        );
        let input = vec![message("user", &rules), message("user", &words("the question", 3_000))];
        let asked = of(input.clone(), 16_384);
        assert_eq!(roles(&asked), ["user"]);
        let text = asked.body["messages"][0]["content"].as_str().unwrap();
        for there in ["rules begins", "rules ends", "the question begins", "the question ends"] {
            assert!(text.contains(there), "{there}");
        }
        // The rules have a third of the room, and the question what is left: nothing stays empty
        // but the quarter that goes at once.
        let room = room(16_384);
        let (rules_end, question) = (text.find("</INSTRUCTIONS>").unwrap(), text.len());
        assert!(rules_end < room / 3 && rules_end > room / 5, "{rules_end} of {room}");
        assert!(question < room && question > room / 2, "{question} of {room}");
        // Alone the question gets more, and a short one changes nothing.
        let alone = of(input[1..].to_vec(), 16_384).body.to_string().len();
        assert!(alone > room * 3 / 5 && alone < (16_384.0 * LOOSE) as usize, "{alone}");
        // Only whole lines are left.
        assert!(text.contains("a line of words\n[... ") && text.contains("window ...]\na line of words\n"));
        // Another measure of the tokens does not change what the server has read.
        let begins = |token: f64| {
            let asked = super::asked(&request(json!(input)), &model(16_384), token);
            let text = asked.body["messages"][0]["content"].as_str().unwrap().to_string();
            (
                asked.body["tools"].to_string(),
                text[..text.find("</INSTRUCTIONS>").unwrap()].to_string(),
            )
        };
        assert_eq!(begins(LOOSE), begins(4.4));
        assert_eq!(begins(LOOSE), begins(3.1));
        assert!(begins(2.1).1.len() < begins(3.1).1.len());
        let short = of(vec![message("user", "a"), message("user", "b")], 16_384);
        assert_eq!(short.body["messages"][0]["content"], "a\n\nb");
    }

    #[test]
    fn a_compaction_leaves_room_to_work() {
        // Codex keeps far more of the user's words than a small window has.
        let old = |n: usize| message("user", &format!("wish {n} {}", "and more of it ".repeat(120)));
        let mut input: Vec<Value> = (0..100).map(old).collect();
        let summary = format!("{SUMMARY}The login is fixed. {}", "A fact. ".repeat(300));
        input.push(json!({ "type": "compaction", "encrypted_content": summary }));
        input.push(message("user", "now the logout"));
        let asked = of(input.clone(), 16_384);
        let text = asked.body["messages"][0]["content"].as_str().unwrap();
        let room = room(16_384);
        assert!(text.len() < room / 2, "{} of {room}", text.len());
        assert!(text.contains("wish 99") && !text.contains("wish 2 ") && text.ends_with("now the logout"));
        assert!(text.contains("The login is fixed."));
        assert!(text.starts_with("[9") && text.contains("earlier messages of the user, left out by Argus"));
        // A compaction would win nothing now: Codex is told a number that starts none.
        let limit = compact_at(&model(16_384));
        assert_eq!(asked.told_at_most, limit / 2);
        // The next requests begin with the same bytes, and count as they are once there is work.
        for n in 0..9 {
            input.push(call(&format!("c{n}"), "cat a.py"));
            input.push(output(&format!("c{n}"), &"a line\n".repeat(300)));
        }
        let later = of(input, 16_384);
        assert_eq!(later.body["messages"][0]["content"], text);
        assert_eq!(later.told_at_most, u64::MAX);
    }

    fn asked_size(input: &[Value], token: f64) -> usize {
        asked(&request(json!(input)), &model(16_384), token)
            .body
            .to_string()
            .len()
    }

    #[test]
    fn a_summary_is_written_and_read_again() {
        let mut input = start();
        input.push(json!({ "type": "compaction_trigger" }));
        let asked = of(input, 32_768);
        assert!(asked.summary);
        let before = of(start(), 32_768);
        assert_eq!(asked.body["tools"], before.body["tools"], "its beginning is known");
        assert_eq!(asked.body.get("tool_choice"), None);
        assert_eq!(asked.body["chat_template_kwargs"], json!({ "enable_thinking": false }));
        assert!(asked.body["messages"][1]["content"]
            .as_str()
            .unwrap()
            .ends_with("Call no tool."));
        let kept = json!({ "type": "compaction", "encrypted_content": format!("{SUMMARY}The login is fixed.") });
        let asked = of(
            vec![message("user", "fix the login"), kept.clone(), message("user", "go on")],
            32_768,
        );
        let text = asked.body["messages"][0]["content"].as_str().unwrap();
        assert!(text.contains("fix the login") && text.contains("The login is fixed.") && text.ends_with("go on"));
        assert!(!text.contains(SUMMARY));
        // One of OpenAI's has no words that anybody else can read.
        let theirs = of(
            vec![
                json!({ "type": "compaction", "encrypted_content": "gAAAA" }),
                message("user", "go on"),
            ],
            32_768,
        );
        let text = theirs.body["messages"][0]["content"].as_str().unwrap();
        assert!(!text.contains("gAAAA") && text.contains("only that model reads"));

        // For OpenAI it is a message, with the same bytes each time; nothing else changes.
        let body = |items: Vec<Value>| request(json!(items)).to_string().into_bytes();
        let out = for_others(&body(vec![message("user", "a"), kept.clone()])).unwrap();
        let read: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(read["input"][0], message("user", "a"));
        assert_eq!(read["input"][1]["type"], "message");
        assert!(read["input"][1]["content"][0]["text"]
            .as_str()
            .unwrap()
            .ends_with("The login is fixed."));
        assert_eq!(out, for_others(&body(vec![message("user", "a"), kept])).unwrap());
        assert_eq!(for_others(&body(vec![message("user", SUMMARY)])), None);
        assert_eq!(for_others(b"not JSON argus-local-1:"), None);
        assert_eq!(for_others(&body(start())), None);
    }

    #[test]
    fn a_schema_and_no_thinking_are_passed_on() {
        let mut asked_for = request(json!(start()));
        asked_for["text"] =
            json!({ "format": { "type": "json_schema", "schema": { "type": "object", "required": ["ok"] } } });
        asked_for["reasoning"] = json!({ "effort": "low" });
        asked_for["max_output_tokens"] = json!(50);
        let asked = asked(&asked_for, &model(32_768), LOOSE);
        assert!(asked.json);
        assert_eq!(asked.body["tool_choice"], "none");
        assert!(asked.body["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains(r#""required":["ok"]"#));
        assert_eq!(asked.body["chat_template_kwargs"], json!({ "enable_thinking": false }));
        assert_eq!(asked.body["max_tokens"], 50);
    }
}
