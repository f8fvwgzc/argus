//! The conversation as a provider gets it: a list of items that only grows.
//!
//! Its prompt cache serves a request as far as its bytes are those of an
//! earlier one. So what never changes comes first in the body, the items come
//! last, and what the provider answered is sent back exactly as it came.
//!
//! The list is written in the [`Form`] of the API that answers: items of the
//! Responses API (`crate::openai`) or messages of the Messages API
//! (`crate::claude`). It is stored like that; the review says which provider
//! it is for.

use crate::{claude, openai};
use argus_providers::{ProviderId, Use};
use serde_json::Value;

/// What a call gets that was open when the daemon went away: a provider
/// refuses a conversation with a call that has no answer.
pub(crate) const UNANSWERED: &str = "Error: it was stopped before this call ended.";

/// The two APIs: how a conversation is written, and who sends it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Form {
    /// The Responses API of OpenAI, and of the gateways that speak it.
    Responses,
    /// The Messages API of Anthropic.
    Messages,
}

/// What a request is made of beside the conversation.
#[derive(Debug, Clone)]
pub(crate) struct Head {
    pub model: String,
    /// Empty for a model without reasoning: nothing is said about it.
    pub effort: String,
    /// Ask for summaries of the reasoning, to show them.
    pub summary: bool,
    pub cache_key: String,
    pub instructions: String,
    /// As `crate::tools::definitions` has them.
    pub tools: Vec<Value>,
}

impl Head {
    pub(crate) fn offers(&self, tool: &str) -> bool {
        self.tools.iter().any(|t| t["name"] == tool)
    }
}

/// A request, ready to send.
#[derive(Debug, Clone)]
pub(crate) struct Body {
    pub form: Form,
    pub model: String,
    pub json: String,
    /// What the request uses of the API that is still in beta.
    pub betas: Vec<&'static str>,
}

/// A call the model made.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ToolCall {
    pub id: String,
    pub name: String,
    /// The arguments, or why they cannot be read.
    pub args: Result<Value, String>,
}

/// What a call gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Output {
    /// Of the call.
    pub id: String,
    pub text: String,
    pub ok: bool,
}

/// A call and what it gave, as the conversation has them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Exchange {
    pub tool: String,
    pub args: Value,
    pub output: String,
}

impl From<ProviderId> for Form {
    fn from(provider: ProviderId) -> Form {
        match provider {
            ProviderId::Codex | ProviderId::Openai => Form::Responses,
            ProviderId::Claude | ProviderId::Anthropic => Form::Messages,
        }
    }
}

impl Form {
    /// The form in which the model of `pick` is asked.
    pub(crate) fn of(pick: &Use) -> Form {
        Form::from(pick.by())
    }

    pub(crate) fn user_message(self, text: &str) -> Value {
        match self {
            Form::Responses => openai::input::user_message(text),
            Form::Messages => claude::input::user_message(text),
        }
    }

    /// A question with the whole talk before it. The next one starts with the
    /// same text, so it is written such that the provider has that in its cache.
    pub(crate) fn question(self, text: &str) -> Value {
        match self {
            Form::Responses => openai::input::user_message(text),
            Form::Messages => claude::input::question(text),
        }
    }

    /// Fingerprint of what comes before the conversation, where the
    /// conversation is bound to it; else "".
    pub(crate) fn start_of(self, head: &Head) -> String {
        match self {
            Form::Responses => String::new(),
            Form::Messages => claude::input::start_of(head),
        }
    }

    /// The outputs of one turn, in the order of its calls.
    pub(crate) fn outputs(self, outputs: &[Output]) -> Vec<Value> {
        match self {
            Form::Responses => outputs.iter().map(openai::input::output).collect(),
            Form::Messages => vec![claude::input::outputs(outputs)],
        }
    }

    /// Answers for the calls that never got one.
    pub(crate) fn repairs(self, input: &[Value]) -> Vec<Value> {
        let open: Vec<Output> = match self {
            Form::Responses => openai::input::open_calls(input),
            Form::Messages => claude::input::open_calls(input),
        }
        .into_iter()
        .map(|id| Output {
            id,
            text: UNANSWERED.to_string(),
            ok: false,
        })
        .collect();
        match open.as_slice() {
            [] => Vec::new(),
            open => self.outputs(open),
        }
    }

    /// The calls of the conversation that were answered, in the order of the answers.
    pub(crate) fn exchanges(self, input: &[Value]) -> Vec<Exchange> {
        match self {
            Form::Responses => openai::input::exchanges(input),
            Form::Messages => claude::input::exchanges(input),
        }
    }

    /// The place of the last answer with a call: what comes after it, no
    /// model has read yet.
    pub(crate) fn last_calls(self, input: &[Value]) -> usize {
        let calls = |item: &Value| match self {
            Form::Responses => item["type"] == "function_call",
            Form::Messages => item["role"] == "assistant",
        };
        input.iter().rposition(calls).unwrap_or(0)
    }

    /// `input` in this form. Until a model has answered, the user may choose
    /// another provider; so far there are only messages of the user, whose
    /// text is in the same place in both forms.
    pub(crate) fn adopt(self, input: Vec<Value>) -> Vec<Value> {
        let text = |item: &Value| match item["role"] == "user" {
            true => Some(self.user_message(item.pointer("/content/0/text")?.as_str()?)),
            false => None,
        };
        input.iter().map(text).collect::<Option<_>>().unwrap_or(input)
    }

    /// The request for the next answer. The provider leaves the `cleared`
    /// oldest outputs out (see `crate::claude::input`; the other form has
    /// them cut in `input` itself), and with `retold` the thinking that was
    /// made after other instructions.
    pub(crate) fn body(self, head: &Head, input: &[Value], cleared: usize, retold: bool) -> serde_json::Result<Body> {
        let (json, betas) = match self {
            Form::Responses => (openai::input::body(head, input)?, Vec::new()),
            Form::Messages => claude::input::body(head, input, cleared, retold)?,
        };
        Ok(Body {
            form: self,
            model: head.model.clone(),
            json,
            betas,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_conversation_without_an_answer_moves_to_the_other_form() {
        for (from, to) in [(Form::Responses, Form::Messages), (Form::Messages, Form::Responses)] {
            let asked = vec![from.user_message("one"), from.user_message("two")];
            let moved = to.adopt(asked.clone());
            assert_eq!(moved, [to.user_message("one"), to.user_message("two")]);
            assert_eq!(from.adopt(asked.clone()), asked);
        }
        let answered = vec![
            Form::Responses.user_message("one"),
            json!({ "type": "function_call", "call_id": "a" }),
        ];
        assert_eq!(Form::Messages.adopt(answered.clone()), answered);
    }
}
