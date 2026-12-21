//! What can be picked at each provider: models with their reasoning levels.

use crate::{cli, Api, Cli, Model, ProviderId, Secret};
use anthropic::types::models::{ModelInfo, ModelListParams};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;

/// Claude Code takes these names for the newest model of each line.
const CLAUDE: [(&str, &str); 4] = [
    ("opus", "Opus"),
    ("sonnet", "Sonnet"),
    ("haiku", "Haiku"),
    ("fable", "Fable"),
];
const CLAUDE_LEVELS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
/// The API does not say which levels a model has.
pub(crate) const OPENAI_LEVELS: [&str; 4] = ["low", "medium", "high", "xhigh"];
/// The level a model starts with when its provider names none.
const LEVEL: &str = "medium";
/// Words in the names of OpenAI's models for pictures, sound and search.
const NOT_FOR_TEXT: [&str; 14] = [
    "audio",
    "babbage",
    "dall-e",
    "davinci",
    "embedding",
    "image",
    "instruct",
    "moderation",
    "realtime",
    "search",
    "sora",
    "transcribe",
    "tts",
    "whisper",
];
const LIMIT: Duration = Duration::from_secs(30);
/// The largest list and error body read.
const MAX_LIST: u64 = 16 * 1024 * 1024;
const MAX_ERROR_BODY: u64 = 64 * 1024;

/// The name of one of Claude Code's own names for a model.
pub(crate) fn claude_name(id: &str) -> Option<&'static str> {
    CLAUDE.iter().find(|(alias, _)| *alias == id).map(|(_, name)| *name)
}

fn model(id: &str, name: &str, levels: &[&str]) -> Model {
    Model {
        id: id.to_string(),
        name: name.to_string(),
        effort: levels.iter().find(|l| **l == LEVEL).copied().unwrap_or_default().into(),
        efforts: levels.iter().map(|l| l.to_string()).collect(),
    }
}

/// The models Codex shows in its own menu.
pub(crate) fn codex(cli: &Cli) -> Result<Vec<Model>> {
    let out = cli::ask(ProviderId::Codex, cli, &["debug", "models"])?;
    let said: Value = serde_json::from_str(&out.stdout).unwrap_or_default();
    let models = said.get("models").and_then(Value::as_array).filter(|_| out.ok);
    let models = models.ok_or_else(|| anyhow!("Codex gave no list of models. Update it, or type a model's name."))?;
    let text = |m: &Value, name: &str| m.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
    Ok(models
        .iter()
        .filter(|m| m.get("visibility").and_then(Value::as_str) == Some("list"))
        .map(|m| Model {
            id: text(m, "slug"),
            name: text(m, "display_name"),
            effort: text(m, "default_reasoning_level"),
            efforts: m
                .get("supported_reasoning_levels")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|level| text(level, "effort"))
                .collect(),
        })
        .collect())
}

/// Claude Code has no list of its own: its names for the newest models, and
/// what the API has when there is a key for it.
pub(crate) fn claude(api: Option<&Api>) -> Vec<Model> {
    let names = CLAUDE.iter().map(|(id, name)| model(id, name, &CLAUDE_LEVELS));
    let listed = api.and_then(|api| anthropic(api).ok()).unwrap_or_default();
    names.chain(listed).collect()
}

/// The models of the Responses API that write text, newest names first.
pub(crate) fn openai(api: &Api) -> Result<Vec<Model>> {
    let client = crate::outbound::client(|c| {
        c.http_status_as_error(false)
            // The key must not follow a redirect to another address.
            .max_redirects(0)
            .timeout_global(Some(LIMIT))
    });
    let url = format!("{}/models", api.base_url);
    let request = client
        .to(&url)
        .get(&url)
        .header("Authorization", api.key.bearer())
        .header("Accept-Encoding", "identity");
    let mut response = request.call().map_err(|e| anyhow!("{}", unreachable(&api.key, &e)))?;
    let status = response.status().as_u16();
    if status != 200 {
        let body = read_text(response.body_mut().as_reader(), MAX_ERROR_BODY);
        bail!("{}", api.key.redact(&http_error(status, &body)));
    }
    let body = read_text(response.body_mut().as_reader(), MAX_LIST);
    let list: Value = serde_json::from_str(&body).unwrap_or_default();
    let Some(models) = list.get("data").and_then(Value::as_array) else {
        bail!("the provider gave no list of models");
    };
    let mut ids: Vec<&str> = models
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str))
        .filter(|id| !NOT_FOR_TEXT.iter().any(|word| id.contains(word)))
        .collect();
    ids.sort_by(|a, b| b.cmp(a));
    ids.dedup();
    Ok(ids.into_iter().map(|id| model(id, id, &OPENAI_LEVELS)).collect())
}

/// The models of the Messages API, newest first.
pub(crate) fn anthropic(api: &Api) -> Result<Vec<Model>> {
    // The official client is asynchronous; here one thread waits for it.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("the request could not be prepared")?;
    let models: Vec<ModelInfo> = runtime.block_on(async {
        let client = anthropic_client(api)?;
        let list = client.models().list(ModelListParams::new().limit(1000));
        let all = tokio::time::timeout(LIMIT, list.auto_pager().try_collect()).await;
        match all {
            Ok(all) => all.map_err(|e| anyhow!("{}", anthropic_error(&api.key, &e))),
            Err(_) => bail!("the provider took longer than {} s", LIMIT.as_secs()),
        }
    })?;
    let levels = |m: &ModelInfo| -> Vec<&str> {
        let Some(effort) = m.capabilities.as_ref().map(|c| &c.effort) else {
            return CLAUDE_LEVELS.to_vec();
        };
        let has = [
            effort.low.supported,
            effort.medium.supported,
            effort.high.supported,
            effort.xhigh.as_ref().is_some_and(|l| l.supported),
            effort.max.supported,
        ];
        let levels = CLAUDE_LEVELS.into_iter().zip(has);
        levels.filter(|(_, has)| *has).map(|(level, _)| level).collect()
    };
    Ok(models
        .iter()
        .map(|m| model(&m.id, &m.display_name, &levels(m)))
        .collect())
}

/// The official client for an API of Anthropic's kind. It reads none of the
/// SDK's variables, and the key does not follow a redirect. It trusts the
/// system's certificates (reqwest does so already) and goes through the proxy
/// of the other calls (see [`crate::outbound`]): none for a local address.
pub fn anthropic_client(api: &Api) -> Result<anthropic::Client> {
    let proxy = argus_core::outbound::Outbound::current().proxy_for(&api.base_url);
    let (client, proxied) = anthropic_through(api, proxy.map(|p| p.url()))?;
    if let (Some(proxy), false) = (proxy, proxied) {
        crate::outbound::cannot_use(proxy);
    }
    Ok(client)
}

/// That client through the proxy at `proxy`, or direct; and whether it goes
/// through the proxy. A proxy the SDK cannot use means direct, as for the
/// other clients: never no client at all.
pub(crate) fn anthropic_through(api: &Api, proxy: Option<&str>) -> Result<(anthropic::Client, bool)> {
    let builder = || {
        anthropic::Client::builder()
            .api_key(api.key.expose())
            .base_url(&api.base_url)
            .max_redirects(0)
    };
    let direct = || builder().no_proxy().build();
    let built = match proxy {
        Some(url) => match builder().proxy(url).build() {
            Ok(client) => Ok((client, true)),
            Err(e) => direct().map(|c| (c, false)).map_err(|_| e),
        },
        None => direct().map(|c| (c, false)),
    };
    built.map_err(|e| anyhow!("{}", api.key.redact(&e.to_string())))
}

/// A failed call of that client as a sentence, without the key.
pub fn anthropic_error(key: &Secret, error: &anthropic::CallError) -> String {
    match error {
        anthropic::CallError::Api(e) => key.redact(&http_error(e.status().as_u16(), e.raw_body())),
        anthropic::CallError::Timeout(_) | anthropic::CallError::Connection(_) => unreachable(key, error),
        other => format!("the request to the provider failed: {}", key.redact(&other.to_string())),
    }
}

/// How errors of the clients say why there was no connection, in lower case,
/// and what it means.
const NO_CONNECTION: [(&[&str], &str); 8] = [
    (
        &["connect proxy failed", "proxy server"],
        "the proxy did not let the call through. Check the proxy in System Settings → Network, or \
         HTTPS_PROXY",
    ),
    (
        &["certificate"],
        "its certificate is not trusted. Check the address and the clock of this computer; a VPN or a company \
         proxy can be the cause too",
    ),
    (
        &[
            "host not found",
            "dns error",
            "failed to lookup",
            "name or service not known",
        ],
        "its name was not found. Check the internet connection and the address",
    ),
    (
        &["connection refused"],
        "nothing answers at its address. Check the address, or try again later",
    ),
    (
        &["unreachable", "no route to host", "network is down", "host is down"],
        "there is no way to it on the network. Check the internet connection and the address",
    ),
    (
        &["timeout", "timed out"],
        "it did not answer in time. Check the internet connection, or try again later",
    ),
    (
        &["disconnected", "reset by peer", "connection closed", "unexpected eof"],
        "the connection was lost. Try again",
    ),
    (
        &["corrupt message", "handshake", "tls", "ssl"],
        "it does not answer over https as it should. Check the address",
    ),
];

/// Why a provider gave no answer at all, in plain words. Only what is not
/// known here is shown as the client says it.
pub fn unreachable(key: &Secret, error: &dyn std::error::Error) -> String {
    let causes = std::iter::successors(error.source(), |cause| cause.source());
    let said: Vec<String> = std::iter::once(error.to_string())
        .chain(causes.map(ToString::to_string))
        .collect();
    let lower = said.join(" ").to_lowercase();
    let known = NO_CONNECTION
        .iter()
        .find(|(signs, _)| signs.iter().any(|sign| lower.contains(sign)));
    match known {
        Some((_, why)) => format!("the provider cannot be reached: {why}"),
        None => format!(
            "the provider cannot be reached. Check the internet connection and the address ({})",
            argus_projects::one_line(&key.redact(&said[said.len() - 1]), 200)
        ),
    }
}

/// At most `max` bytes of a body, as text.
pub fn read_text(reader: impl Read, max: u64) -> String {
    let mut bytes = Vec::new();
    let _ = reader.take(max).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}

/// What the provider says in the body of an error: its message, else the body.
fn provider_message(body: &str) -> String {
    let parsed: Option<Value> = serde_json::from_str(body).ok();
    let message = parsed
        .as_ref()
        .and_then(|v| v.pointer("/error/message").or_else(|| v.get("message")))
        .and_then(Value::as_str);
    argus_projects::one_line(message.unwrap_or(body), 500)
}

/// An answer that is an error as a sentence. The key may still be in it.
pub fn http_error(status: u16, body: &str) -> String {
    let message = provider_message(body);
    match status {
        300..=399 => format!("the provider answered with a redirect ({status}); set the address of the API itself"),
        401 | 403 => format!("the provider refused the API key ({status}): {message}"),
        _ if message.is_empty() => format!("the provider answered {status}"),
        _ => format!("the provider answered {status}: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An error that says `0` and names a cause.
    #[derive(Debug)]
    struct Caused(&'static str, std::io::Error);

    impl std::fmt::Display for Caused {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }

    impl std::error::Error for Caused {
        fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
            Some(&self.1)
        }
    }

    #[test]
    fn why_there_was_no_connection_is_said_in_plain_words() {
        let key = Secret::parse("sk-test-0123456789").unwrap();
        for (error, says) in [
            ("Connection refused (os error 61)", "nothing answers at its address"),
            (
                "failed to lookup address information: nodename nor servname provided, or not known",
                "its name was not found",
            ),
            ("Network is unreachable (os error 51)", "no way to it on the network"),
            ("operation timed out", "did not answer in time"),
            (
                "invalid peer certificate: UnknownIssuer",
                "its certificate is not trusted",
            ),
            (
                "received corrupt message of type InvalidContentType",
                "does not answer over https",
            ),
            ("Peer disconnected", "the connection was lost"),
            (
                "CONNECT proxy failed: proxy server responded 407/407",
                "the proxy did not let the call through",
            ),
        ] {
            let one = unreachable(&key, &ureq::Error::Io(std::io::Error::other(error)));
            let chain = unreachable(&key, &Caused("connection error", std::io::Error::other(error)));
            assert_eq!(one, chain);
            assert!(
                one.starts_with("the provider cannot be reached: ") && one.contains(says),
                "{error}: {one}"
            );
            assert!(!one.contains("os error"), "{one}");
        }
        assert!(unreachable(&key, &ureq::Error::HostNotFound).contains("its name was not found"));
        let odd = std::io::Error::other("odd sk-test-0123456789");
        assert_eq!(
            unreachable(&key, &Caused("connection error", odd)),
            "the provider cannot be reached. Check the internet connection and the address (odd ***)"
        );
    }
}
