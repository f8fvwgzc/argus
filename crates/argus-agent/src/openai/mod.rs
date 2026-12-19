//! The Responses API of OpenAI: how a conversation is written for it, and how
//! an answer is read from it. The request and event names are those of
//! Codex's own client (`codex-api/src/{common.rs,sse/responses.rs}`).

pub(crate) mod input;
pub(crate) mod stream;
