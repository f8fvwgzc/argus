//! Requests for the models of this computer ([`argus_local`]): they are answered here, and
//! nothing of them goes to the provider.

use super::*;
use argus_local::Client;
use std::io;

/// Where the answer goes: to Codex, in pieces.
struct Reader {
    writer: Box<dyn Write + Send>,
    /// Writing failed once: nobody reads any more.
    left: bool,
}

impl Reader {
    fn write(&mut self, write: impl FnOnce(&mut Box<dyn Write + Send>) -> io::Result<()>) -> io::Result<()> {
        let wrote = write(&mut self.writer);
        self.left |= wrote.is_err();
        wrote
    }
}

impl Client for Reader {
    fn begin(&mut self, status: u16, kind: &str, renew: bool) -> io::Result<()> {
        let reason = if status == 200 { "OK" } else { "Bad Request" };
        // Codex asks for its list of models at once when an answer names another one than it has.
        let list = if renew { "x-models-etag: argus-local\r\n" } else { "" };
        self.write(|to| {
            write!(
                to,
                "HTTP/1.1 {status} {reason}\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\n{list}\
                 Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n"
            )?;
            to.flush()
        })
    }

    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write(|to| write_chunk(to, bytes))
    }
}

/// The models of this computer for Argus's own agent, which asks them at this daemon.
pub(super) struct Near(pub Weak<Daemon>);

impl argus_providers::Nearby for Near {
    fn models(&self) -> Vec<argus_providers::Near> {
        self.0
            .upgrade()
            .map(|daemon| daemon.local_models.near())
            .unwrap_or_default()
    }

    fn address(&self) -> Option<String> {
        self.0.upgrade()?.address()
    }

    fn spent(&self, id: &str) -> Option<argus_providers::Spent> {
        self.0.upgrade()?.local_models.spent(id)
    }
}

impl Daemon {
    /// Answers `request`, whose body is `plain`, with the model `slug` of this computer.
    pub(super) fn answer_here(self: &Arc<Self>, request: Request, slug: &str, plain: &[u8], thread: Option<&str>) {
        let url = request.url().to_string();
        let (path, _) = split_url(&url);
        let refuse = |request: Request, status: u16, why: &str| {
            let error = json!({ "message": format!("Argus: {why}"), "type": "invalid_request_error", "code": "invalid_prompt" });
            respond_json(request, status, &json!({ "error": error }))
        };
        // A provider asks who it is. Here nobody does, so nobody else may ask.
        if !request.remote_addr().is_some_and(|from| from.ip().is_loopback()) {
            return refuse(
                request,
                403,
                "a model of this computer answers only programs of this computer",
            );
        }
        if let Some(why) = self.foreign(&request, false) {
            return refuse(request, 403, why);
        }
        if !path.trim_end_matches('/').ends_with("/responses") {
            return refuse(request, 400, "a model of this computer cannot do this");
        }
        // Argus's own agent has the tools and the skills of its turn already.
        let is_own = request
            .headers()
            .iter()
            .any(|header| header.field.equiv("X-Argus-Agent"));
        if !is_own {
            self.expect_graph_calls(plain, thread);
        }
        let named = (!is_own).then(|| self.with_skills(plain, thread)).flatten();
        let plain = named.as_deref().unwrap_or(plain);
        let mut reader = Reader {
            writer: request.into_writer(),
            left: false,
        };
        let told = self.local_models.answer(slug, plain, &mut reader);
        // See the end of `proxy`: what is no chunk fails at once, and nobody waits for the rest.
        let end: &[u8] = if reader.left { b"!\r\n" } else { b"0\r\n\r\n" };
        let _ = reader.write(|to| to.write_all(end).and_then(|()| to.flush()));
        // Numbers only: no word of the request or the answer.
        eprintln!("argus: POST {path} {slug} {}B | {told}", plain.len());
    }

    /// The request with the skills that fit behind what the person typed, as for a model of a
    /// provider. `None`: it goes as it is.
    fn with_skills(&self, plain: &[u8], thread: Option<&str>) -> Option<Vec<u8>> {
        let registry = self.skills.as_ref().filter(|_| self.cfg.enhance_prompts)?;
        let mut request: Value = serde_json::from_slice(plain).ok()?;
        let cwd = inspect(&request).cwd.filter(|cwd| !cwd.is_empty());
        let before = request.clone();
        crate::responses::name_skills(&mut request, registry, cwd.as_deref(), thread.unwrap_or_default());
        (request != before).then(|| serde_json::to_vec(&request).ok()).flatten()
    }

    /// The graph tools answer this conversation too, for the folder it works in.
    fn expect_graph_calls(self: &Arc<Self>, plain: &[u8], thread: Option<&str>) {
        let Ok(request) = serde_json::from_slice::<Value>(plain) else {
            return;
        };
        let (Some(thread), Some(cwd)) = (thread, inspect(&request).cwd.filter(|cwd| !cwd.is_empty())) else {
            return;
        };
        let (daemon, thread) = (self.clone(), thread.to_string());
        // Its first index can take a while, and the model does not wait for it.
        std::thread::spawn(move || {
            if let Some(repo) = daemon.repo_for(Path::new(&cwd), true, true) {
                daemon.asks_about(&thread, &repo.root);
            }
        });
    }
}
