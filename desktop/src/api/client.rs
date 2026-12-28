//! Blocking HTTP client for the local daemon. Call it only from the background executor.
//!
//! - Plain HTTP to a loopback address only (`ureq` without TLS); any other host is refused.
//! - The API prefix is negotiated with `GET /health`: its `api` field (v0.1+), else `/lge/api`
//!   (v0.0.20). Never guessed: an old daemon forwards unknown paths to OpenAI.
//! - `.proxy(None)`: an `HTTP_PROXY` in the environment must not catch loopback calls.
//! - No `Origin` header, and `content-type: application/json` on every POST (the daemon's
//!   cross-site checks, `.notes/map_api.md` section 3).

use std::fmt;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::models::{ErrorBody, Health, coerce};

/// Address of the daemon when nothing overrides it.
pub const DEFAULT_DAEMON: &str = "http://127.0.0.1:8787";
/// API prefix of daemons that predate `/health`'s `api` field (lge v0.0.20).
pub const LEGACY_API: &str = "/lge/api";
/// Largest answer read (status is a few hundred KB; review diffs can be larger).
const MAX_BODY: u64 = 64 * 1024 * 1024;
/// For answers that wait for a program. The longest is the start of work on an issue: the daemon
/// waits 15 s for the code to be read and up to 5 minutes for git to make the worktree.
const SLOW: Duration = Duration::from_secs(15 + 300 + 45);

/// The running engine lacks something this app needs. A restart alone changes nothing: "Set Up
/// Argus…" installs the engine that came with the app.
pub const OLDER_ENGINE: &str =
    "The Argus engine is older than this app. Choose Set Up Argus… in the Argus menu to update it.";

/// What went wrong talking to the daemon. `{error}` is for the user; `{error:?}`, with the status
/// code, is for the log.
#[derive(Debug, Clone, PartialEq)]
pub enum ApiError {
    /// The configured address is not `http://` on a loopback host.
    BadAddress(String),
    /// Connection refused, timed out or cut: the daemon is not running (or hung).
    Unreachable(String),
    /// The daemon answered with a non-2xx status; `message` is its `error` field or the body.
    Status { status: u16, message: String },
    /// The user has to say first that a folder can be trusted; the daemon's words for why.
    Untrusted(String),
    /// The answer was not the JSON we expected.
    Decode(String),
}

impl ApiError {
    /// True when the daemon could not be reached at all.
    pub fn is_unreachable(&self) -> bool {
        matches!(self, Self::Unreachable(_))
    }

    /// True when the daemon is up but does not know this endpoint (an older version).
    pub fn is_missing_endpoint(&self) -> bool {
        matches!(self, Self::Status { status: 400 | 404, message } if message == "no such endpoint")
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            _ if self.is_missing_endpoint() => f.write_str(OLDER_ENGINE),
            Self::BadAddress(why) | Self::Unreachable(why) | Self::Untrusted(why) => f.write_str(why),
            Self::Status { message, .. } => f.write_str(message),
            Self::Decode(why) => write!(f, "unexpected answer from the daemon: {why}"),
        }
    }
}

impl std::error::Error for ApiError {}

/// A daemon at a loopback address. Cheap to share behind an `Arc`; all methods block.
pub struct Client {
    /// Another one when the engine turns out to run on another port: all who share this client go there.
    base: Mutex<String>,
    agent: ureq::Agent,
    slow_agent: ureq::Agent,
    prefix: Mutex<Option<String>>,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client")
            .field("base", &self.base())
            .field("prefix", &self.prefix())
            .finish()
    }
}

impl Client {
    /// `base` is the daemon's address, such as `http://127.0.0.1:8787`.
    pub fn new(base: &str) -> Result<Self, ApiError> {
        let base = normalize_base(base)?;
        Ok(Self {
            base: Mutex::new(base),
            agent: agent(Duration::from_secs(15)),
            slow_agent: agent(SLOW),
            prefix: Mutex::new(None),
        })
    }

    /// The daemon's address without a trailing slash.
    pub fn base(&self) -> String {
        self.base.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Goes on at another address of this Mac. True when it is another one than before.
    pub fn move_to(&self, base: &str) -> bool {
        let Ok(new) = normalize_base(base) else { return false };
        let old = std::mem::replace(
            &mut *self.base.lock().unwrap_or_else(PoisonError::into_inner),
            new.clone(),
        );
        self.forget_prefix();
        old != new
    }

    /// The negotiated API prefix, if negotiation happened.
    pub fn prefix(&self) -> Option<String> {
        self.prefix.lock().map(|p| p.clone()).unwrap_or(None)
    }

    /// Drops the negotiated prefix so the next call asks `/health` again (after a restart the
    /// daemon may be a newer version).
    pub fn forget_prefix(&self) {
        if let Ok(mut prefix) = self.prefix.lock() {
            *prefix = None;
        }
    }

    /// `GET /health`, which also (re)negotiates the API prefix.
    pub fn health(&self) -> Result<Health, ApiError> {
        let bytes = self.request(&self.agent, "GET", &format!("{}/health", self.base()), None)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))?;
        let health: Health = coerce(&value);
        if !health.ok {
            return Err(ApiError::Decode("/health did not answer ok".into()));
        }
        let prefix = health
            .api
            .as_deref()
            .and_then(sanitize_prefix)
            .unwrap_or_else(|| LEGACY_API.to_string());
        if let Ok(mut slot) = self.prefix.lock() {
            *slot = Some(prefix);
        }
        Ok(health)
    }

    /// Full URL of an API path such as `status` or `sessions/<id>/requests`.
    pub fn api_url(&self, path: &str) -> Result<String, ApiError> {
        let prefix = match self.prefix() {
            Some(prefix) => prefix,
            None => {
                self.health()?;
                self.prefix().unwrap_or_else(|| LEGACY_API.to_string())
            }
        };
        Ok(format!("{}{}/{}", self.base(), prefix, path.trim_start_matches('/')))
    }

    /// Raw body of `GET <prefix>/<path>`.
    pub fn get_bytes(&self, path: &str) -> Result<Vec<u8>, ApiError> {
        let url = self.api_url(path)?;
        self.request(&self.agent, "GET", &url, None)
    }

    /// Raw body of `GET <prefix>/<path>` with a long timeout: for an answer that waits for a
    /// program, such as the look for a pull request with the user's `gh`.
    pub fn get_bytes_slow(&self, path: &str) -> Result<Vec<u8>, ApiError> {
        let url = self.api_url(path)?;
        self.request(&self.slow_agent, "GET", &url, None)
    }

    /// `GET` parsed as JSON, keys in the daemon's order.
    pub fn get_value(&self, path: &str) -> Result<Value, ApiError> {
        decode_value(&self.get_bytes(path)?)
    }

    /// `GET` parsed leniently into `T`.
    pub fn get<T: DeserializeOwned + Default>(&self, path: &str) -> Result<T, ApiError> {
        Ok(coerce(&self.get_value(path)?))
    }

    /// `GET` with a long timeout, for `compact-whatif` and `trim-whatif` (they read 30 days of
    /// rollouts and can take many seconds).
    pub fn get_slow<T: DeserializeOwned + Default>(&self, path: &str) -> Result<T, ApiError> {
        let url = self.api_url(path)?;
        Ok(coerce(&decode_value(&self.request(
            &self.slow_agent,
            "GET",
            &url,
            None,
        )?)?))
    }

    /// `POST` with a JSON body (send `{}` when there is nothing to say).
    pub fn post<T: DeserializeOwned + Default>(&self, path: &str, body: &impl Serialize) -> Result<T, ApiError> {
        Ok(coerce(&decode_value(&self.post_bytes(path, body)?)?))
    }

    /// The raw answer of [`Client::post`], for a question whose answer is compared with the last one.
    pub fn post_bytes(&self, path: &str, body: &impl Serialize) -> Result<Vec<u8>, ApiError> {
        let url = self.api_url(path)?;
        let body = serde_json::to_vec(body).map_err(|e| ApiError::Decode(e.to_string()))?;
        self.request(&self.agent, "POST", &url, Some(&body))
    }

    /// `POST` with a long timeout, for `discover` and `import-history`.
    pub fn post_slow<T: DeserializeOwned + Default>(&self, path: &str, body: &impl Serialize) -> Result<T, ApiError> {
        let url = self.api_url(path)?;
        let body = serde_json::to_vec(body).map_err(|e| ApiError::Decode(e.to_string()))?;
        Ok(coerce(&decode_value(&self.request(
            &self.slow_agent,
            "POST",
            &url,
            Some(&body),
        )?)?))
    }

    /// `DELETE`; arguments go in the query string (`repos?path=…`, `graphs?dir=…`).
    pub fn delete<T: DeserializeOwned + Default>(&self, path: &str) -> Result<T, ApiError> {
        let url = self.api_url(path)?;
        Ok(coerce(&decode_value(&self.request(
            &self.agent,
            "DELETE",
            &url,
            None,
        )?)?))
    }

    fn request(&self, agent: &ureq::Agent, method: &str, url: &str, body: Option<&[u8]>) -> Result<Vec<u8>, ApiError> {
        let sent = match (method, body) {
            ("POST", Some(body)) => agent.post(url).header("content-type", "application/json").send(body),
            ("POST", None) => agent
                .post(url)
                .header("content-type", "application/json")
                .send(&b"{}"[..]),
            ("DELETE", _) => agent.delete(url).call(),
            _ => agent.get(url).call(),
        };
        let mut response = match sent {
            Ok(response) => response,
            Err(error) => {
                self.forget_prefix();
                return Err(ApiError::Unreachable(no_answer(&self.base(), &error)));
            }
        };
        let status = response.status().as_u16();
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_vec()
            .map_err(|e| ApiError::Unreachable(format!("the answer from {} was cut: {e}", self.base())))?;
        if (200..300).contains(&status) {
            return Ok(bytes);
        }
        Err(refused(status, &bytes))
    }
}

/// What an answer with this status says.
fn refused(status: u16, bytes: &[u8]) -> ApiError {
    let said = serde_json::from_slice::<Value>(bytes).ok();
    let said = said.map(|v| coerce::<ErrorBody>(&v)).unwrap_or_default();
    let message = Some(said.error).filter(|e| !e.is_empty()).unwrap_or_else(|| {
        let text: String = String::from_utf8_lossy(bytes).chars().take(200).collect();
        if text.trim().is_empty() {
            format!("Argus answered with HTTP {status}")
        } else {
            text
        }
    });
    match said.needs.as_str() {
        "trust" => ApiError::Untrusted(message),
        _ => ApiError::Status { status, message },
    }
}

/// Why no answer came, for the user.
fn no_answer(base: &str, error: &ureq::Error) -> String {
    use std::io::ErrorKind::{ConnectionRefused, ConnectionReset, UnexpectedEof};
    match error {
        ureq::Error::Io(e) if e.kind() == ConnectionRefused => "Argus is not running.".into(),
        ureq::Error::Io(e) if matches!(e.kind(), ConnectionReset | UnexpectedEof) => {
            "Argus stopped before it answered.".into()
        }
        ureq::Error::Timeout(_) => "Argus does not answer.".into(),
        _ => format!("Argus cannot be reached at {base}: {error}"),
    }
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            // The daemon is local: an HTTP_PROXY in the environment must not catch it.
            .proxy(None)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(2)))
            .timeout_global(Some(timeout))
            .user_agent(concat!("argus-desktop/", env!("CARGO_PKG_VERSION")))
            .build(),
    )
}

fn decode_value(bytes: &[u8]) -> Result<Value, ApiError> {
    serde_json::from_slice(bytes).map_err(|e| ApiError::Decode(e.to_string()))
}

/// Checks `base` is `http://` + a loopback host (+ port), and trims trailing slashes.
pub fn normalize_base(base: &str) -> Result<String, ApiError> {
    let base = base.trim().trim_end_matches('/');
    let refuse = || {
        ApiError::BadAddress(format!(
            "`{base}` is not a local address: Argus talks only to http://127.0.0.1, http://localhost or http://[::1]"
        ))
    };
    let rest = base.strip_prefix("http://").ok_or_else(refuse)?;
    if rest.contains(['/', '?', '#', '@']) {
        return Err(refuse());
    }
    let (host, port) = if let Some(v6) = rest.strip_prefix('[') {
        let (host, after) = v6.split_once(']').ok_or_else(refuse)?;
        match after {
            "" => (host, None),
            after => (host, Some(after.strip_prefix(':').ok_or_else(refuse)?)),
        }
    } else {
        match rest.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (rest, None),
        }
    };
    if let Some(port) = port
        && (port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(refuse());
    }
    match host.to_ascii_lowercase().as_str() {
        "127.0.0.1" | "localhost" | "::1" => Ok(base.to_string()),
        _ => Err(refuse()),
    }
}

/// Accepts an `api` value from `/health` only if it is a plain absolute path.
fn sanitize_prefix(api: &str) -> Option<String> {
    let api = api.trim().trim_end_matches('/');
    let plain = api.starts_with('/')
        && !api.contains("//")
        && !api.contains("..")
        && api
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.'));
    plain.then(|| api.to_string())
}

/// `encodeURIComponent`: percent-encodes everything except `A-Z a-z 0-9 - _ . ! ~ * ' ( )`.
pub fn encode_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')')
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_loopback_http_addresses_are_accepted() {
        assert_eq!(
            normalize_base("http://127.0.0.1:8787/").unwrap(),
            "http://127.0.0.1:8787"
        );
        assert!(normalize_base("http://localhost:8890").is_ok());
        assert!(normalize_base("http://[::1]:8787").is_ok());
        assert!(normalize_base("http://LOCALHOST").is_ok());
        for bad in [
            "https://127.0.0.1:8787",
            "http://example.com:8787",
            "http://127.0.0.1.evil.com",
            "http://user@127.0.0.1",
            "http://127.0.0.1:87x",
            "http://127.0.0.1:8787/lge",
            "127.0.0.1:8787",
        ] {
            assert!(normalize_base(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn a_daemon_that_ends_before_its_answer_is_told_in_plain_words() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        // Takes the request and closes, as a daemon that is stopped does.
        let daemon = std::thread::spawn(move || {
            use std::io::BufRead as _;
            let (stream, _) = listener.accept().unwrap();
            let request = std::io::BufReader::new(stream).lines().map_while(Result::ok);
            assert!(request.take_while(|line| !line.is_empty()).count() > 0);
        });
        let error = agent(Duration::from_secs(5)).get(&base).call().unwrap_err();
        daemon.join().unwrap();
        assert_eq!(no_answer(&base, &error), "Argus stopped before it answered.");
    }

    #[test]
    fn a_refusal_says_why_and_what_it_waits_for() {
        let status = |message: &str| ApiError::Status {
            status: 400,
            message: message.into(),
        };
        assert_eq!(refused(400, br#"{"error":"No such chat."}"#), status("No such chat."));
        let waits = br#"{"error":"This folder has settings.","needs":"trust"}"#;
        assert_eq!(
            refused(400, waits),
            ApiError::Untrusted("This folder has settings.".into())
        );
        assert_eq!(refused(400, waits).to_string(), "This folder has settings.");
        // A word this app does not know is no question it could ask.
        assert_eq!(refused(400, br#"{"error":"Wait.","needs":"time"}"#), status("Wait."));
        assert_eq!(refused(400, b"plain words"), status("plain words"));
        assert_eq!(refused(400, b" "), status("Argus answered with HTTP 400"));
    }

    #[test]
    fn the_start_of_work_is_waited_for() {
        // `INDEX_WAIT` and `CHECKOUT` of argus-board. Giving up earlier says that Argus does not
        // answer, while the model begins.
        assert!(SLOW > Duration::from_secs(15) + Duration::from_secs(300));
    }

    #[test]
    fn prefixes_from_health_must_be_plain_paths() {
        assert_eq!(sanitize_prefix("/argus/api/").as_deref(), Some("/argus/api"));
        assert_eq!(sanitize_prefix("http://evil/api"), None);
        assert_eq!(sanitize_prefix("/a/../b"), None);
        assert_eq!(sanitize_prefix("argus/api"), None);
    }

    #[test]
    fn encodes_like_encode_uri_component() {
        assert_eq!(encode_component("a b/c?d=é"), "a%20b%2Fc%3Fd%3D%C3%A9");
        assert_eq!(encode_component("01a2-x_y.z!~*'()"), "01a2-x_y.z!~*'()");
    }

    #[test]
    fn missing_endpoint_is_told_apart_from_other_errors() {
        let missing = ApiError::Status {
            status: 400,
            message: "no such endpoint".into(),
        };
        assert!(missing.is_missing_endpoint());
        let text = missing.to_string();
        assert!(text.contains("Set Up Argus…") && !text.contains("restart"), "{text}");
        assert!(
            !ApiError::Status {
                status: 400,
                message: "`path` is required".into()
            }
            .is_missing_endpoint()
        );
        assert!(ApiError::Unreachable("refused".into()).is_unreachable());
    }

    #[test]
    fn the_user_reads_the_message_and_the_log_has_the_status() {
        let refused = ApiError::Status {
            status: 400,
            message: "4 runs are active already, stop one or wait until one ends".into(),
        };
        assert_eq!(
            refused.to_string(),
            "4 runs are active already, stop one or wait until one ends"
        );
        assert!(format!("{refused:?}").contains("400"));
    }

    #[test]
    fn an_unreachable_daemon_is_reported_as_such() {
        // Port 9 (discard) on loopback is closed on a normal Mac; nothing is listening there.
        let client = Client::new("http://127.0.0.1:9").unwrap();
        let error = client.get_bytes("status").unwrap_err();
        assert!(error.is_unreachable(), "{error:?}");
        assert_eq!(error.to_string(), "Argus is not running.");
        assert_eq!(client.prefix(), None);
    }
}
