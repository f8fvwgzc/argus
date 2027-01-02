//! Files that the user lets Argus fetch: the server of llama.blood from its release page, and
//! models from Hugging Face. Each stands here with its length and its SHA-256, and a file that
//! turns out to be another one is deleted.

use crate::gguf::{Head, Shape};
use crate::{gigabytes, lock, TURN};
use anyhow::{anyhow, bail, Context, Result};
use argus_core::process;
use argus_providers::outbound::{self, in_turns};
use ring::digest;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Room on the disk that stays free.
const SPARE: u64 = 5_000_000_000;
/// A server that sends nothing for so long will not go on.
const SILENCE: Duration = Duration::from_secs(60);

/// A file that can be fetched.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Offer {
    pub id: &'static str,
    pub name: &'static str,
    /// Where it comes from, and its license.
    pub about: &'static str,
    pub url: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    /// Memory for each token of a conversation; 0 for the program.
    pub per_token: u64,
    /// How many heads its attention has; 0 for the program.
    pub heads: u64,
}

pub(crate) const PROGRAM: Offer = Offer {
    id: "llama-blood",
    name: "llama.blood 1.0.0",
    about: "github.com/Heman10x-NGU/llama.blood, MIT",
    url: "https://github.com/Heman10x-NGU/llama.blood/releases/download/v1.0.0/llama-blood-server-macos-arm64",
    file: crate::server::PROGRAM,
    bytes: 1_615_951,
    sha256: "415746dde7ee91fe950c04054977c08d13bf5a1b3628625d1e7394f317d6f667",
    per_token: 0,
    heads: 0,
};

/// The models that Argus knows by name. It offers those that llama.blood runs on this computer, and
/// deletes the file of each of them with its model.
pub(crate) const MODELS: [Offer; 3] = [
    Offer {
        id: "qwen3-4b",
        name: "Qwen3 4B",
        about: "huggingface.co/Qwen/Qwen3-4B-GGUF, Apache 2.0",
        url: "https://huggingface.co/Qwen/Qwen3-4B-GGUF/resolve/bc640142c66e1fdd12af0bd68f40445458f3869b/Qwen3-4B-Q4_K_M.gguf",
        file: "Qwen3-4B-Q4_K_M.gguf",
        bytes: 2_497_280_256,
        sha256: "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
        per_token: 147_456,
        heads: 32,
    },
    Offer {
        id: "qwen3-8b",
        name: "Qwen3 8B",
        about: "huggingface.co/Qwen/Qwen3-8B-GGUF, Apache 2.0",
        url: "https://huggingface.co/Qwen/Qwen3-8B-GGUF/resolve/7c41481f57cb95916b40956ab2f0b139b296d974/Qwen3-8B-Q4_K_M.gguf",
        file: "Qwen3-8B-Q4_K_M.gguf",
        bytes: 5_027_783_488,
        sha256: "d98cdcbd03e17ce47681435b5150e34c1417f50b5c0019dd560e4882c5745785",
        per_token: 147_456,
        heads: 32,
    },
    Offer {
        id: "qwen3-14b",
        name: "Qwen3 14B",
        about: "huggingface.co/Qwen/Qwen3-14B-GGUF, Apache 2.0",
        url: "https://huggingface.co/Qwen/Qwen3-14B-GGUF/resolve/530227a7d994db8eca5ab5ced2fb692b614357fd/Qwen3-14B-Q4_K_M.gguf",
        file: "Qwen3-14B-Q4_K_M.gguf",
        bytes: 9_001_752_960,
        sha256: "500a8806e85ee9c83f3ae08420295592451379b4f8cf2d0f41c15dffeb6b81f0",
        per_token: 163_840,
        heads: 40,
    },
];

impl Offer {
    /// The file `id`, when this computer can use it: the program runs on Macs with a chip of
    /// Apple, and a model runs everywhere.
    pub(crate) fn named(id: &str) -> Result<&'static Offer> {
        match id == PROGRAM.id {
            true if cfg!(all(target_os = "macos", target_arch = "aarch64")) => Ok(&PROGRAM),
            true => bail!("llama.blood has a ready program only for Macs with a chip of Apple"),
            false => MODELS
                .iter()
                .find(|offer| offer.id == id && offer.runs())
                .ok_or_else(|| anyhow!("there is no file {id} to fetch")),
        }
    }

    pub(crate) fn is_program(&self) -> bool {
        self.per_token == 0
    }

    /// llama.blood runs the model on this computer.
    pub(crate) fn runs(&self) -> bool {
        crate::api::not_for_blood(&self.head()).is_none()
    }

    /// What the head of the model file will say.
    pub(crate) fn head(&self) -> Head {
        Head {
            family: "qwen3".into(),
            name: Some(self.name.into()),
            trained: Some(40_960),
            per_token: self.per_token,
            experts: false,
            thinks: true,
            quality: Some(15),
            bytes: self.bytes,
            full: false,
            shape: Shape::of(self.heads, 8, 128),
            splits: Some("qwen2".into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum State {
    Loading,
    /// It is here, and its SHA-256 is counted.
    Checking,
    Done,
    Failed(String),
}

/// A file on its way.
pub(crate) struct Getting {
    id: String,
    pub name: String,
    bytes: u64,
    pub have: AtomicU64,
    pub state: Mutex<State>,
    pub stop: AtomicBool,
}

impl Getting {
    pub(crate) fn of(offer: &Offer) -> Getting {
        Getting::new(offer.id.into(), offer.name.into(), offer.bytes)
    }

    pub(crate) fn new(id: String, name: String, bytes: u64) -> Getting {
        Getting {
            id,
            name,
            bytes,
            have: AtomicU64::new(0),
            state: Mutex::new(State::Loading),
            stop: AtomicBool::new(false),
        }
    }

    /// The file `id` is being fetched now.
    pub(crate) fn fetches(&self, id: &str) -> bool {
        self.id == id && self.goes_on()
    }

    pub(crate) fn goes_on(&self) -> bool {
        matches!(*lock(&self.state), State::Loading | State::Checking)
    }

    /// For the settings: how far it is.
    pub(crate) fn json(&self) -> Value {
        let (have, all) = (self.have.load(Ordering::Relaxed), self.bytes.max(1));
        let (state, text) = match &*lock(&self.state) {
            State::Loading => ("loading", format!("{} of {}", size(have), size(all))),
            State::Checking => ("checking", "Comparing its SHA-256".to_string()),
            State::Done => ("done", String::new()),
            State::Failed(why) => ("failed", why.clone()),
        };
        json!({
            "id": self.id,
            "name": self.name,
            "state": state,
            "percent": have.min(all) * 100 / all,
            "text": text,
        })
    }

    pub(crate) fn has(&self, bytes: u64) -> io::Result<()> {
        self.have.store(bytes, Ordering::Relaxed);
        match self.stop.load(Ordering::Relaxed) {
            true => Err(io::Error::other(
                "it was stopped. What came already is kept for the next time",
            )),
            false => Ok(()),
        }
    }
}

/// A length for the user.
pub(crate) fn size(bytes: u64) -> String {
    match bytes < 100_000_000 {
        true => format!("{}.{} MB", bytes / 1_000_000, bytes / 100_000 % 10),
        false => format!("{} GB", gigabytes(bytes)),
    }
}

/// Where the file `path` is while it is being fetched.
pub(crate) fn part(path: &Path) -> PathBuf {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    part.into()
}

/// Fetches the file into `folder`, where it goes on with a part that is there already, and gives
/// its path.
pub(crate) fn fetch(http: &outbound::Client, offer: &Offer, folder: &Path, getting: &Getting) -> Result<PathBuf> {
    process::private_dir(folder)?;
    let path = folder.join(offer.file);
    let length = |path: &Path| fs::metadata(path).map_or(0, |about| about.len());
    if length(&path) == offer.bytes && is_it(&path, offer, getting)? {
        return Ok(path);
    }
    let part = part(&path);
    if length(&part) > offer.bytes {
        fs::remove_file(&part)?;
    }
    let missing = offer.bytes - length(&part);
    has_room(folder, missing)?;
    if missing > 0 {
        load(http, offer, &part, getting)?;
    }
    *lock(&getting.state) = State::Checking;
    if length(&part) != offer.bytes || !is_it(&part, offer, getting)? {
        let _ = fs::remove_file(&part);
        bail!("the file that came is another one than Argus knows (its SHA-256 differs), so it was deleted");
    }
    if offer.is_program() {
        #[cfg(unix)]
        fs::set_permissions(&part, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    }
    fs::rename(&part, &path)?;
    Ok(path)
}

fn load(http: &outbound::Client, offer: &Offer, part: &Path, getting: &Getting) -> Result<()> {
    let mut have = fs::metadata(part).map_or(0, |about| about.len());
    let site = offer.about.split('/').next().unwrap_or_default();
    let request = http.to(offer.url).get(offer.url).header("Accept-Encoding", "identity");
    let request = match have {
        0 => request,
        _ => request.header("Range", format!("bytes={have}-")),
    };
    let answer = request
        .call()
        .map_err(|error| anyhow!("{site} cannot be reached ({error})"))?;
    match answer.status().as_u16() {
        206 if have > 0 => {}
        // It sends the whole file again.
        200 => have = 0,
        status => bail!("{site} did not give the file (HTTP {status})"),
    }
    let mut file = File::options().create(true).append(true).open(part)?;
    file.set_len(have)?;
    let mut from = answer.into_body().into_reader();
    let (mut bytes, mut heard) = (vec![0; 256 * 1024], Instant::now());
    while have < offer.bytes {
        getting.has(have)?;
        match in_turns(TURN, || from.read(&mut bytes)) {
            Ok(0) => bail!("{site} broke off. Start it again: it goes on where it was"),
            Ok(count) => {
                file.write_all(&bytes[..count]).context("the disk took no more")?;
                have += count as u64;
                heard = Instant::now();
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock && heard.elapsed() < SILENCE => {}
            Err(error) => bail!("{site} broke off ({error}). Start it again: it goes on where it was"),
        }
    }
    file.sync_all()?;
    getting.has(have)?;
    Ok(())
}

/// Whether the file at `path` is the one that `offer` names.
fn is_it(path: &Path, offer: &Offer, getting: &Getting) -> Result<bool> {
    *lock(&getting.state) = State::Checking;
    let (mut file, mut bytes) = (File::open(path)?, vec![0; 1024 * 1024]);
    let mut sum = digest::Context::new(&digest::SHA256);
    loop {
        match file.read(&mut bytes)? {
            0 => break,
            count => sum.update(&bytes[..count]),
        }
        if getting.stop.load(Ordering::Relaxed) {
            bail!("it was stopped. What came already is kept for the next time");
        }
    }
    let sum: String = sum.finish().as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(sum == offer.sha256)
}

/// Says what is missing when `bytes` more do not fit where `folder` is.
pub(crate) fn has_room(folder: &Path, bytes: u64) -> Result<()> {
    match free(folder).filter(|free| *free < bytes + SPARE) {
        None => Ok(()),
        Some(free) => bail!(
            "{} GB are free on the disk, and {} more are needed. Make room first",
            gigabytes(free),
            gigabytes(bytes + SPARE - free)
        ),
    }
}

/// Bytes that are free where `folder` is.
#[cfg(unix)]
fn free(folder: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let at = std::ffi::CString::new(folder.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` is plain data for which all zeroes is a value, and the call writes only
    // to it; `at` ends with a zero and lives until the call is over.
    let about = unsafe {
        let mut about: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(at.as_ptr(), &mut about) == 0).then_some(about)?
    };
    #[allow(clippy::unnecessary_cast)] // Linux has other types here than macOS.
    Some(about.f_bavail as u64 * about.f_frsize as u64)
}

#[cfg(not(unix))]
fn free(_folder: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    const TEXT: &[u8] = b"a program, for once";

    fn offer(port: u16) -> &'static Offer {
        let sum = digest::digest(&digest::SHA256, TEXT);
        let sum: String = sum.as_ref().iter().map(|byte| format!("{byte:02x}")).collect();
        Box::leak(Box::new(Offer {
            url: format!("http://127.0.0.1:{port}/file").leak(),
            sha256: sum.leak(),
            bytes: TEXT.len() as u64,
            ..PROGRAM
        }))
    }

    /// A server that gives `text`, from where it is asked to begin.
    fn stand(text: &'static [u8]) -> (u16, Arc<Mutex<Vec<String>>>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        std::thread::spawn(move || {
            for request in server.incoming_requests() {
                let range = request.headers().iter().find(|header| header.field.equiv("Range"));
                let range = range.map(|header| header.value.to_string()).unwrap_or_default();
                let from = range.trim_matches(|c: char| !c.is_ascii_digit()).parse().unwrap_or(0);
                lock(&seen).push(range);
                let answer = tiny_http::Response::from_data(&text[from..]);
                let _ = request.respond(answer.with_status_code(if from > 0 { 206 } else { 200 }));
            }
        });
        (port, asked)
    }

    fn get(offer: &'static Offer, folder: &Path) -> Result<PathBuf> {
        let http = outbound::client(|config| config.http_status_as_error(false));
        fetch(&http, offer, folder, &Getting::of(offer))
    }

    #[test]
    fn a_file_is_fetched_checked_and_gone_on_with() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("tools");
        let (port, asked) = stand(TEXT);
        let offer = offer(port);
        process::private_dir(&folder).unwrap();
        fs::write(folder.join("llama-blood-server.part"), &TEXT[..7]).unwrap();
        let path = get(offer, &folder).unwrap();
        assert_eq!(fs::read(&path).unwrap(), TEXT);
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(*lock(&asked), ["bytes=7-"]);
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "no part is left");
        // It is here already: nobody is asked.
        assert_eq!(get(offer, &folder).unwrap(), path);
        assert_eq!(lock(&asked).len(), 1);
    }

    #[test]
    fn another_file_is_deleted_and_a_stop_keeps_the_part() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("tools");
        let (port, _) = stand(b"another one in here");
        let why = get(offer(port), &folder).unwrap_err().to_string();
        assert!(why.contains("its SHA-256 differs"), "{why}");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);

        let (port, _) = stand(TEXT);
        let (offer, http) = (offer(port), outbound::client(|config| config));
        let getting = Getting::of(offer);
        getting.stop.store(true, Ordering::Relaxed);
        let why = fetch(&http, offer, &folder, &getting).unwrap_err().to_string();
        assert!(why.contains("stopped"), "{why}");
        // Nobody is there.
        let nobody = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let why = get(self::offer(nobody), &dir.path().join("new"))
            .unwrap_err()
            .to_string();
        assert!(why.starts_with("github.com cannot be reached"), "{why}");
    }

    #[test]
    fn what_is_offered_can_be_named_and_comes_from_its_makers() {
        for offer in MODELS.iter().chain([&PROGRAM]) {
            let (site, _) = offer.about.split_once(',').unwrap();
            assert!(offer.url.starts_with(&format!("https://{site}/")), "{}", offer.url);
            assert!(offer.sha256.len() == 64 && offer.bytes > 1_000_000);
            assert!(offer.is_program() || offer.url.ends_with(offer.file));
        }
        assert_eq!(Offer::named("qwen3-4b").unwrap().name, "Qwen3 4B");
        assert!(Offer::named("../x").is_err());
    }
}
