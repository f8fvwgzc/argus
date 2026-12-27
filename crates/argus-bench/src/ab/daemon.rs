//! The part of the daemon's page API the A/B runner uses.

use anyhow::{bail, Context, Result};
use argus_core::names;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use url::{Position, Url};

/// What the runner needs from `argus serve`. [`HttpDaemon`] talks to a real one;
/// tests use a stand-in. Paths are under the API prefix the daemon names in
/// `/health` (`/argus/api/`, or `/lge/api/` for a daemon from before the rename).
pub trait DaemonApi {
    /// `GET <api>/status`: settings, workspaces, repositories, sessions.
    fn status(&self) -> Result<Value>;
    /// `POST <api>/settings` with the whole settings object.
    fn set_settings(&self, settings: &Value) -> Result<()>;
    /// `POST <api>/repos`: register a folder and index it in the
    /// background. Returns the root the daemon lists it under.
    fn add_repo(&self, path: &Path) -> Result<String>;
    /// `DELETE <api>/repos`: drop a folder from the daemon's list.
    fn remove_repo(&self, root: &str) -> Result<()>;
    /// `GET <api>/sessions/<thread>/requests`: the daemon's in-memory
    /// trace of one conversation, one record per model request. A daemon
    /// that keeps no traces answers with an error.
    fn requests(&self, thread: &str) -> Result<Value> {
        bail!("this daemon keeps no request traces (asked for {thread})")
    }
}

/// The daemon at a local `http://` address.
pub struct HttpDaemon {
    base: String,
    agent: ureq::Agent,
    /// The API prefix, asked of `/health` once (see [`HttpDaemon::api_prefix`]).
    api: OnceLock<String>,
}

/// The API prefix a `/health` answer names: its `api` field with a final `/`,
/// or `/lge/api/` when there is none (a daemon from before the rename, whose
/// `/health` says only `{"ok":true}`). An `/argus/api/` path sent to such a
/// daemon would be relayed to the provider, so it is never guessed.
pub fn api_prefix_of(health: Option<&Value>) -> String {
    let named = health
        .and_then(|h| h.get("api"))
        .and_then(Value::as_str)
        .filter(|a| a.starts_with('/') && a.len() > 1 && a.bytes().all(|b| b.is_ascii_graphic() && b != b'?'));
    match named {
        Some(api) => format!("{}/", api.trim_end_matches('/')),
        None => names::LEGACY_API_PREFIX.to_string(),
    }
}

/// The address of a daemon as somebody wrote it, without a `/` at the end. With `/v1` behind the port, as
/// Codex has it, the daemon would send each question on to the provider; on a port or a host that is
/// none, the HTTP client panics.
pub fn daemon_address(text: &str) -> Result<String> {
    let base = text.trim().trim_end_matches('/');
    let fits = |url: Url| url.username().is_empty() && &url[Position::AfterPort..] == "/";
    if !base.starts_with("http://") || !Url::parse(base).is_ok_and(fits) {
        bail!("the address of the daemon must be http://host:port, with nothing behind it (got `{base}`)");
    }
    Ok(base.to_string())
}

impl HttpDaemon {
    /// `base` is the page's address, such as `http://127.0.0.1:8787`.
    pub fn new(base: &str) -> Result<HttpDaemon> {
        let base = daemon_address(base)?;
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                // The daemon is local: an HTTP_PROXY in the environment must not catch it.
                .proxy(None)
                .timeout_global(Some(Duration::from_secs(60)))
                .build(),
        );
        Ok(HttpDaemon {
            base,
            agent,
            api: OnceLock::new(),
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// The daemon's `/health` answer, `None` when it gives none that parses.
    pub fn health(&self) -> Option<Value> {
        self.call("GET", "/health", None).ok()
    }

    /// The API prefix of this daemon, from its `/health` (see [`api_prefix_of`]).
    /// Asked once; a daemon that cannot be reached gets the old prefix, which
    /// every version answers.
    pub fn api_prefix(&self) -> &str {
        self.api.get_or_init(|| api_prefix_of(self.health().as_ref()))
    }

    /// The full path of `endpoint` (`status`, `compact-whatif`, ...) under the API prefix.
    pub fn api_path(&self, endpoint: &str) -> String {
        format!("{}{}", self.api_prefix(), endpoint.trim_start_matches('/'))
    }

    /// `GET` of an endpoint of the page API, such as `compact-whatif`
    /// (`argus report`). An answer other than 200 is an error.
    pub fn get(&self, endpoint: &str) -> Result<Value> {
        self.call("GET", &self.api_path(endpoint), None)
    }

    fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let uri = format!("{}{path}", self.base);
        let builder = ureq::http::Request::builder().method(method).uri(&uri);
        let sent = match body {
            Some(body) => builder
                .header("content-type", "application/json")
                .body(body.to_string().into_bytes())
                .map(|r| self.agent.run(r)),
            None => builder.body(()).map(|r| self.agent.run(r)),
        }
        .with_context(|| format!("bad request {method} {uri}"))?;
        let response = sent.with_context(|| {
            format!(
                "cannot reach the Argus daemon at {}; is `argus serve` running?",
                self.base
            )
        })?;
        let status = response.status().as_u16();
        let bytes = response
            .into_body()
            .read_to_vec()
            .with_context(|| format!("{method} {path}: the answer could not be read"))?;
        let value: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        if status != 200 {
            let why = value["error"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| String::from_utf8_lossy(&bytes).chars().take(200).collect());
            bail!("{method} {path}: the daemon answered {status}: {why}");
        }
        Ok(value)
    }
}

impl DaemonApi for HttpDaemon {
    fn status(&self) -> Result<Value> {
        self.call("GET", &self.api_path("status"), None)
    }

    fn set_settings(&self, settings: &Value) -> Result<()> {
        self.call("POST", &self.api_path("settings"), Some(settings))
            .map(|_| ())
    }

    fn add_repo(&self, path: &Path) -> Result<String> {
        let answer = self.call(
            "POST",
            &self.api_path("repos"),
            Some(&json!({ "path": path.to_string_lossy() })),
        )?;
        Ok(answer["root"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| path.to_string_lossy().to_string()))
    }

    fn remove_repo(&self, root: &str) -> Result<()> {
        // The path goes in the body: nothing to escape in a query string.
        self.call("DELETE", &self.api_path("repos"), Some(&json!({ "path": root })))
            .map(|_| ())
    }

    fn requests(&self, thread: &str) -> Result<Value> {
        if !super::trace::safe_thread_id(thread) {
            bail!("the thread id `{thread}` cannot go in a URL as it is");
        }
        self.call("GET", &self.api_path(&format!("sessions/{thread}/requests")), None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_api_prefix_comes_from_health_and_falls_back_to_the_old_one() {
        let new = json!({ "ok": true, "name": "argus", "version": "0.1.0", "api": "/argus/api" });
        assert_eq!(api_prefix_of(Some(&new)), "/argus/api/");
        assert_eq!(api_prefix_of(Some(&json!({ "ok": true }))), "/lge/api/");
        assert_eq!(api_prefix_of(None), "/lge/api/");
        for odd in ["", "/", "argus/api", "/a b", "/x?y"] {
            assert_eq!(api_prefix_of(Some(&json!({ "api": odd }))), "/lge/api/", "{odd:?}");
        }
    }
}
