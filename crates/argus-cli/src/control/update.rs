//! `argus update check|apply`: the latest release of github.com/f8fvwgzc/argus, and installing it.
//!
//! **check** asks GitHub's REST API for `releases/latest` (drafts and pre-releases are never
//! "latest"), with the ETag of the last answer, so an unchanged release costs nothing of the
//! hourly limit. The answer and its ETag are kept in `update.json` in the data folder; how
//! often to check is the desktop app's business. GitHub counts these questions by address, and
//! a whole company can have one: when they are used up, the releases page, which is not
//! counted, says which release is the newest. The method says how `apply` would update:
//!
//! - `download`: the release has `argus-cli-v<version>-<arch>-apple-darwin.tar.gz` and a
//!   SHA-256 for it (GitHub's `digest` of the asset, else a line of its `SHA256SUMS` asset);
//! - `source`: a source checkout is known: `source_dir` in `update.json`, else the folder
//!   `scripts/install-macos.sh` recorded in `source_dir` in the data folder;
//! - `none`: neither.
//!
//! **apply** (download): the archive is streamed into a folder beside the binary (same
//! volume, so the final rename is atomic) while its SHA-256 is computed, checked, unpacked;
//! the new binary becomes `argus.new`, keeps the signature it came with and must report the
//! new version; the old one is kept as `argus.prev`, and `argus.new` is renamed over `argus`
//! (a new file: macOS on Apple Silicon kills a binary written over a signed one in place). A
//! running daemon is restarted and must answer `/health` with the new version, otherwise the
//! old binary is put back and the daemon restarted again.
//!
//! **apply** (source): in the checkout, which must have no local changes, `git fetch --tags`,
//! `git checkout <tag>`, then `scripts/install-macos.sh` (it builds, installs and restarts),
//! and the installed binary must report the new version.

use super::binary::{check_runs, io_fail, lock, make_executable, reports_version, sibling, sign, swap};
use super::daemon::{Daemon, Places};
use super::host::{write_atomic, Host, System, BASH, TAR};
use super::{finish, Failure, Outcome};
use argus_providers::outbound;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::cmp::Ordering;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The GitHub API's latest release of the repository.
pub const LATEST_URL: &str = "https://api.github.com/repos/f8fvwgzc/argus/releases/latest";
/// The releases page, when no release says its own.
pub const RELEASES_PAGE: &str = "https://github.com/f8fvwgzc/argus/releases";
/// Leads to the page of the newest release.
pub const LATEST_PAGE: &str = "https://github.com/f8fvwgzc/argus/releases/latest";
/// The cache of the last answer (and the hand-set `source_dir`), in the data folder.
pub const CACHE_FILE: &str = "update.json";
/// The checkout the install script ran from, in the data folder.
pub const SOURCE_DIR_FILE: &str = "source_dir";
/// The release asset with a SHA-256 line per asset.
pub const SUMS: &str = "SHA256SUMS";
/// This build's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(clap::Args)]
pub struct UpdateArgs {
    #[command(subcommand)]
    pub cmd: UpdateCmd,
    /// Print one JSON object on stdout (for the desktop app and scripts).
    #[arg(long, global = true)]
    pub json: bool,
    /// The daemon's port (restarted by apply). Default: the port of ARGUS_DAEMON, else the
    /// installed LaunchAgent's, else that of its last start, else 8787.
    #[arg(long, global = true)]
    pub port: Option<u16>,
}

#[derive(clap::Subcommand)]
pub enum UpdateCmd {
    /// Whether a newer release exists, and how it would be installed.
    Check,
    /// Install the latest release and restart the daemon (rolled back when it does not come up).
    Apply,
}

/// A release as GitHub's API describes it (only what is used).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    #[serde(default)]
    pub tag_name: String,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    #[serde(default)]
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
    /// `sha256:<hex>`, on assets uploaded since GitHub started computing it.
    #[serde(default)]
    pub digest: Option<String>,
}

impl Release {
    /// The version the tag names (`v0.1.1` -> `0.1.1`).
    pub fn version(&self) -> &str {
        let tag = self.tag_name.trim();
        tag.strip_prefix('v').or_else(|| tag.strip_prefix('V')).unwrap_or(tag)
    }
}

/// A semantic version: `MAJOR.MINOR.PATCH[-pre][+build]` (a missing minor or patch is 0).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let text = text
            .strip_prefix('v')
            .or_else(|| text.strip_prefix('V'))
            .unwrap_or(text);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let numbers: Vec<u64> = core
            .split('.')
            .map(|n| {
                (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| n.parse().ok())
                    .flatten()
            })
            .collect::<Option<_>>()?;
        if numbers.is_empty() || numbers.len() > 3 {
            return None;
        }
        let mut parts = [0; 3];
        parts[..numbers.len()].copy_from_slice(&numbers);
        let pre: Vec<String> = match pre {
            Some(pre) => pre.split('.').map(str::to_string).collect(),
            None => Vec::new(),
        };
        if pre
            .iter()
            .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        {
            return None;
        }
        Some(Version { core: parts, pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A pre-release comes before its release.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(&other.pre) {
                        let order = match (a.parse::<u64>(), b.parse::<u64>()) {
                            (Ok(x), Ok(y)) => x.cmp(&y).then_with(|| a.cmp(b)),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => a.cmp(b),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// `latest` is a newer version than `current`; false when either does not parse.
pub fn is_newer(latest: &str, current: &str) -> bool {
    matches!((Version::parse(latest), Version::parse(current)), (Some(l), Some(c)) if l > c)
}

/// The CLI's archive for a version and CPU (`aarch64`, `x86_64`).
pub fn asset_name(version: &str, arch: &str) -> String {
    format!("argus-cli-v{version}-{arch}-apple-darwin.tar.gz")
}

/// Where the SHA-256 of the archive comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checksum {
    /// GitHub's digest of the asset (lower-case hex).
    Digest(String),
    /// A line of this `SHA256SUMS` asset.
    Sums(Asset),
}

/// The archive to download and how to check it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub asset: Asset,
    pub checksum: Checksum,
}

/// The release's CLI archive for `arch`, when there is one and a SHA-256 to check it with.
pub fn select(release: &Release, arch: &str) -> Option<Download> {
    let name = asset_name(release.version(), arch);
    let asset = release.assets.iter().find(|a| a.name == name)?;
    if let Some(hex) = asset.digest.as_deref().and_then(parse_digest) {
        return Some(Download {
            asset: asset.clone(),
            checksum: Checksum::Digest(hex),
        });
    }
    let sums = release.assets.iter().find(|a| a.name == SUMS)?;
    Some(Download {
        asset: asset.clone(),
        checksum: Checksum::Sums(sums.clone()),
    })
}

/// The release whose page [`LATEST_PAGE`] leads to. That address says the version alone, so
/// its files are the ones that each release has: the archive for Apple Silicon and the sums.
fn release_at(page: &str) -> Option<Release> {
    let tag = page.strip_prefix(RELEASES_PAGE)?.strip_prefix("/tag/")?;
    let mut release = Release {
        tag_name: tag.to_string(),
        html_url: page.to_string(),
        assets: Vec::new(),
    };
    Version::parse(tag)?;
    for name in [asset_name(release.version(), "aarch64"), SUMS.to_string()] {
        let browser_download_url = format!("{RELEASES_PAGE}/download/{tag}/{name}");
        release.assets.push(Asset {
            name,
            browser_download_url,
            ..Asset::default()
        });
    }
    Some(release)
}

fn is_sha256_hex(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The hex of `sha256:<hex>`.
pub fn parse_digest(digest: &str) -> Option<String> {
    let hex = digest.trim().strip_prefix("sha256:")?;
    is_sha256_hex(hex).then(|| hex.to_ascii_lowercase())
}

/// The SHA-256 of `name` in a `SHA256SUMS` file (`<hex>  <name>`, or `<hex> *<name>`).
pub fn sum_for(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hex, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim_start().trim_start_matches('*').trim_start_matches("./");
        (file == name && is_sha256_hex(hex)).then(|| hex.to_ascii_lowercase())
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// A writer that computes the SHA-256 of what goes through it.
pub struct Hashing<W: Write> {
    inner: W,
    digest: ring::digest::Context,
    pub bytes: u64,
}

impl<W: Write> Hashing<W> {
    pub fn new(inner: W) -> Hashing<W> {
        Hashing {
            inner,
            digest: ring::digest::Context::new(&ring::digest::SHA256),
            bytes: 0,
        }
    }

    /// Flush and give the hex of the SHA-256.
    pub fn finish(mut self) -> io::Result<String> {
        self.inner.flush()?;
        Ok(hex(self.digest.finish().as_ref()))
    }
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.digest.update(&buf[..n]);
        self.bytes += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// The SHA-256 of a file.
#[cfg(test)]
pub fn sha256_file(path: &Path) -> io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hashing = Hashing::new(io::sink());
    let mut buf = vec![0; 1 << 16];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hashing.write_all(&buf[..n])?;
    }
    hashing.finish()
}

/// `got` is `expected` (hex, any case).
pub fn verify(got: &str, expected: &str) -> Result<(), String> {
    if got.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(format!(
            "the download's SHA-256 is {got}, the release says {expected}: nothing was installed"
        ))
    }
}

/// What GitHub answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fetched {
    Release {
        etag: Option<String>,
        release: Release,
    },
    /// 304: the release of the ETag sent.
    NotModified,
    /// 404: no release yet (or no such repository).
    NotFound,
}

/// The release source: GitHub, or a stand-in in tests.
pub trait Releases {
    fn latest(&self, etag: Option<&str>) -> Result<Fetched, String>;
    /// Stream the file at `url` into `to`; the number of bytes.
    fn download(&self, url: &str, to: &mut dyn Write) -> Result<u64, String>;
}

/// GitHub's REST API, with a generic user agent and redirects followed, through the
/// certificates and the proxy of every call that leaves this computer.
pub struct GitHub {
    agent: outbound::Client,
    /// The same without following redirects: where a page leads to is the answer.
    page: outbound::Client,
}

impl GitHub {
    pub fn new() -> GitHub {
        let agent = outbound::client(|c| {
            c.http_status_as_error(false)
                .user_agent(format!("argus/{VERSION}"))
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_global(Some(Duration::from_secs(30 * 60)))
        });
        let page = outbound::client(|c| {
            c.http_status_as_error(false)
                .user_agent(format!("argus/{VERSION}"))
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(15)))
        });
        GitHub { agent, page }
    }

    /// The newest release by where [`LATEST_PAGE`] leads to.
    fn by_page(&self) -> Option<Release> {
        let response = self.page.to(LATEST_PAGE).get(LATEST_PAGE).call().ok()?;
        release_at(response.headers().get("location")?.to_str().ok()?)
    }
}

impl Default for GitHub {
    fn default() -> Self {
        GitHub::new()
    }
}

impl Releases for GitHub {
    fn latest(&self, etag: Option<&str>) -> Result<Fetched, String> {
        let mut request = self
            .agent
            .to(LATEST_URL)
            .get(LATEST_URL)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let mut response = request.call().map_err(|e| format!("cannot reach GitHub: {e}"))?;
        match response.status().as_u16() {
            200 => {
                let etag = response
                    .headers()
                    .get("etag")
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let text = response
                    .body_mut()
                    .read_to_string()
                    .map_err(|e| format!("cannot read GitHub's answer: {e}"))?;
                let release =
                    serde_json::from_str(&text).map_err(|e| format!("GitHub's answer is not a release: {e}"))?;
                Ok(Fetched::Release { etag, release })
            }
            304 => Ok(Fetched::NotModified),
            404 => Ok(Fetched::NotFound),
            403 | 429 => match self.by_page() {
                Some(release) => Ok(Fetched::Release { etag: None, release }),
                None => Err("GitHub's rate limit for this address is used up; try again in an hour".into()),
            },
            status => Err(format!("GitHub answered {status}")),
        }
    }

    fn download(&self, url: &str, to: &mut dyn Write) -> Result<u64, String> {
        let mut response = self
            .agent
            .to(url)
            .get(url)
            .header("Accept", "application/octet-stream")
            .call()
            .map_err(|e| format!("cannot download {url}: {e}"))?;
        let status = response.status().as_u16();
        if status != 200 {
            return Err(format!("downloading {url}: GitHub answered {status}"));
        }
        io::copy(&mut response.body_mut().as_reader(), to).map_err(|e| format!("downloading {url}: {e}"))
    }
}

/// `argus update check`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UpdateCheck {
    pub ok: bool,
    pub current: String,
    pub latest: Option<String>,
    pub available: bool,
    /// The release page.
    pub url: String,
    /// `download`, `source` or `none`.
    pub method: String,
    pub source_dir: Option<String>,
}

/// `argus update apply`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UpdateApply {
    pub ok: bool,
    pub from: String,
    pub to: String,
    pub restarted: bool,
    pub message: String,
}

fn cache_path(places: &Places) -> PathBuf {
    places.data.join(CACHE_FILE)
}

fn read_cache(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| match v {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

fn write_cache(path: &Path, cache: &Map<String, Value>) {
    // A cache that cannot be written only costs the next check its ETag.
    if let Ok(text) = serde_json::to_string_pretty(cache) {
        let _ = write_atomic(path, &(text + "\n"), 0o644);
    }
}

/// A folder `apply` can update from: absolute, a git checkout with the install script.
fn is_checkout(dir: &Path) -> bool {
    dir.is_absolute() && dir.join(".git").exists() && dir.join("scripts/install-macos.sh").is_file()
}

/// The source checkout to update from: `source_dir` in `update.json`, else the folder the
/// install script recorded.
pub fn source_dir(places: &Places, cache: &Map<String, Value>) -> Option<PathBuf> {
    let set = cache.get("source_dir").and_then(Value::as_str).map(PathBuf::from);
    let recorded = [
        places.data.join(SOURCE_DIR_FILE),
        places.home.join(argus_core::names::HOME_DIR).join(SOURCE_DIR_FILE),
        places
            .home
            .join(argus_core::names::LEGACY_HOME_DIR)
            .join(SOURCE_DIR_FILE),
    ]
    .into_iter()
    .filter_map(|file| std::fs::read_to_string(file).ok())
    .map(|text| PathBuf::from(text.trim()));
    set.into_iter().chain(recorded).find(|dir| is_checkout(dir))
}

/// What `check` found.
pub struct Checked {
    pub report: UpdateCheck,
    pub release: Option<Release>,
    pub source_dir: Option<PathBuf>,
}

/// Ask for the latest release (with the cached ETag) and say what `apply` would do. `arch` is
/// the CPU name in release archives, `None` where no archive is built (not macOS).
pub fn check(
    releases: &dyn Releases,
    places: &Places,
    current: &str,
    arch: Option<&str>,
    now: u64,
) -> Outcome<Checked> {
    let path = cache_path(places);
    let mut cache = read_cache(&path);
    let cached: Option<Release> = cache
        .get("release")
        .and_then(|r| serde_json::from_value(r.clone()).ok());
    let etag = cache
        .get("etag")
        .and_then(Value::as_str)
        .filter(|_| cached.is_some())
        .map(str::to_string);
    let release = match releases.latest(etag.as_deref()).map_err(Failure::new)? {
        Fetched::Release { etag, release } => {
            match etag {
                Some(etag) => cache.insert("etag".into(), Value::String(etag)),
                None => cache.remove("etag"),
            };
            cache.insert("release".into(), serde_json::to_value(&release).unwrap_or(Value::Null));
            Some(release)
        }
        Fetched::NotModified => match cached {
            Some(release) => Some(release),
            None => {
                return Err(Failure::new(
                    "GitHub said the release did not change, but none is cached",
                ))
            }
        },
        Fetched::NotFound => {
            cache.remove("etag");
            cache.remove("release");
            None
        }
    };
    cache.insert("checked_at".into(), Value::from(now));
    write_cache(&path, &cache);

    let source = source_dir(places, &cache);
    let download = release.as_ref().zip(arch).and_then(|(r, arch)| select(r, arch));
    let method = if download.is_some() {
        "download"
    } else if source.is_some() {
        "source"
    } else {
        "none"
    };
    let latest = release.as_ref().map(|r| r.version().to_string());
    let report = UpdateCheck {
        ok: true,
        current: current.to_string(),
        available: latest.as_deref().is_some_and(|l| is_newer(l, current)),
        latest,
        url: release
            .as_ref()
            .map(|r| r.html_url.clone())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| RELEASES_PAGE.to_string()),
        method: method.to_string(),
        source_dir: source.as_ref().map(|d| d.to_string_lossy().to_string()),
    };
    Ok(Checked {
        report,
        release,
        source_dir: source,
    })
}

/// The `argus` binary in an unpacked archive: at its top, or in its one folder.
fn find_binary(dir: &Path) -> Option<PathBuf> {
    let is_file = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.is_file());
    let top = dir.join(argus_core::names::BIN);
    if is_file(&top) {
        return Some(top);
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path().join(argus_core::names::BIN))
        .find(|p| is_file(p))
}

/// Removes a folder when dropped.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Installs a release.
pub struct Updater<'a> {
    pub host: &'a dyn Host,
    pub releases: &'a dyn Releases,
    pub daemon: &'a Daemon<'a>,
    pub arch: Option<&'a str>,
    pub current: String,
}

impl Updater<'_> {
    fn places(&self) -> &Places {
        &self.daemon.places
    }

    /// A failure with the shape of a report: `from`, `to`, `restarted` and the error as `message`.
    fn failed(failure: Failure, from: &str, to: &str) -> Failure {
        if failure.state.is_some() {
            return failure;
        }
        let state = UpdateApply {
            ok: false,
            from: from.into(),
            to: to.into(),
            restarted: false,
            message: failure.error.clone(),
        };
        failure.with_state(&state)
    }

    pub fn apply(&self, now: u64) -> Outcome<UpdateApply> {
        let from = self.current.clone();
        let checked = check(self.releases, self.places(), &self.current, self.arch, now)
            .map_err(|f| Self::failed(f, &from, &from))?;
        let (Some(release), true) = (checked.release, checked.report.available) else {
            return Ok(UpdateApply {
                ok: true,
                to: from.clone(),
                message: format!("Argus {from} is the latest version"),
                from,
                restarted: false,
            });
        };
        let to = release.version().to_string();
        let result = match checked.report.method.as_str() {
            "download" => self.apply_download(&release, &from, &to),
            "source" => match &checked.source_dir {
                Some(dir) => self.apply_source(&release, dir, &from, &to),
                None => Err(Failure::new("no source checkout is known")),
            },
            _ => Err(Failure::new(format!(
                "Argus {to} is out, but this machine has no way to install it: the release has no {} and no \
                 source checkout is known (run scripts/install-macos.sh from one once); see {}",
                asset_name(&to, self.arch.unwrap_or(std::env::consts::ARCH)),
                checked.report.url
            ))),
        };
        result.map_err(|f| Self::failed(f, &from, &to))
    }

    fn apply_download(&self, release: &Release, from: &str, to: &str) -> Outcome<UpdateApply> {
        let arch = self.arch.ok_or("no release archive is built for this system")?;
        let download = select(release, arch).ok_or("the release has no archive for this system")?;
        let bin = self.places().binary.clone();
        let dir = bin.parent().ok_or("the argus binary has no folder")?.to_path_buf();
        let _lock = lock(&dir)?;
        let staging = dir.join(format!(".argus-update-{to}"));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging).map_err(|e| io_fail(format!("cannot create {}", staging.display()), e))?;
        let _cleanup = Staging(staging.clone());

        let archive = staging.join(&download.asset.name);
        let got = {
            let file = std::fs::File::create(&archive)
                .map_err(|e| io_fail(format!("cannot create {}", archive.display()), e))?;
            let mut hashing = Hashing::new(io::BufWriter::new(file));
            self.releases
                .download(&download.asset.browser_download_url, &mut hashing)
                .map_err(Failure::new)?;
            hashing.finish().map_err(|e| io_fail("cannot write the download", e))?
        };
        let expected = match &download.checksum {
            Checksum::Digest(hex) => hex.clone(),
            Checksum::Sums(sums) => {
                let mut text = Vec::new();
                self.releases
                    .download(&sums.browser_download_url, &mut text)
                    .map_err(Failure::new)?;
                sum_for(&String::from_utf8_lossy(&text), &download.asset.name)
                    .ok_or_else(|| format!("{SUMS} of {} has no line for {}", release.tag_name, download.asset.name))?
            }
        };
        verify(&got, &expected)?;

        let unpacked = staging.join("unpacked");
        std::fs::create_dir_all(&unpacked).map_err(|e| io_fail("cannot unpack", e))?;
        let words = |w: &[&Path]| -> Vec<String> { w.iter().map(|p| p.to_string_lossy().to_string()).collect() };
        let mut args = vec!["-xzf".to_string()];
        args.extend(words(&[&archive]));
        args.push("-C".into());
        args.extend(words(&[&unpacked]));
        let out = self.host.run(TAR, &args, None);
        if !out.ok() {
            return Err(Failure::new(format!(
                "cannot unpack {}: {}",
                download.asset.name,
                out.why()
            )));
        }
        let found = find_binary(&unpacked).ok_or("the archive holds no `argus` binary")?;

        // A new file beside the old one, signed, and run once before anything is replaced.
        let new = sibling(&bin, "new");
        let _ = std::fs::remove_file(&new);
        std::fs::rename(&found, &new)
            .or_else(|_| std::fs::copy(&found, &new).map(|_| ()))
            .map_err(|e| io_fail(format!("cannot write {}", new.display()), e))?;
        make_executable(&new)?;
        if cfg!(target_os = "macos") {
            sign(self.host, &new);
        }
        check_runs(self.host, &new, to)?;
        let prev = swap(&new, &bin)?;

        if !self.daemon.status().running {
            return Ok(UpdateApply {
                ok: true,
                from: from.into(),
                to: to.into(),
                restarted: false,
                message: format!(
                    "installed Argus {to} at {} (the old one is {}); the daemon was not running: argus daemon start",
                    bin.display(),
                    prev.display()
                ),
            });
        }
        let why = match self.daemon.restart(&[]) {
            Ok(status) if status.version.as_deref() == Some(to) => {
                return Ok(UpdateApply {
                    ok: true,
                    from: from.into(),
                    to: to.into(),
                    restarted: true,
                    message: format!("updated Argus from {from} to {to} and restarted the daemon"),
                })
            }
            Ok(status) => format!(
                "the restarted daemon reports version {}",
                status.version.as_deref().unwrap_or("none")
            ),
            Err(failure) => failure.error,
        };
        // Put the old binary back and start it again.
        let back = std::fs::rename(&prev, &bin);
        let again = back.is_ok() && self.daemon.restart(&[]).is_ok();
        let error = match (back, again) {
            (Ok(()), true) => format!("Argus {to} did not come up ({why}); rolled back to {from}, which runs again"),
            (Ok(()), false) => format!(
                "Argus {to} did not come up ({why}); rolled back to {from}, but the daemon did not start again: \
                 argus daemon start"
            ),
            (Err(e), _) => format!(
                "Argus {to} did not come up ({why}), and the old binary could not be put back ({e}): move {} to {}",
                prev.display(),
                bin.display()
            ),
        };
        Err(Self::failed(Failure::new(error), from, to))
    }

    fn apply_source(&self, release: &Release, dir: &Path, from: &str, to: &str) -> Outcome<UpdateApply> {
        let dir_text = dir.to_string_lossy().to_string();
        // Where the install script puts the binary.
        let installed = self.places().home.join(".local/bin").join(argus_core::names::BIN);
        let _lock = lock(&installed.with_file_name(""))?;
        let git = |args: &[&str]| {
            let mut words = vec!["-C".to_string(), dir_text.clone()];
            words.extend(args.iter().map(|a| a.to_string()));
            self.host.run("git", &words, None)
        };
        let status = git(&["status", "--porcelain", "--untracked-files=no"]);
        if !status.ok() {
            return Err(Failure::new(format!(
                "git status failed in {dir_text}: {}",
                status.why()
            )));
        }
        if !status.stdout.trim().is_empty() {
            return Err(Failure::new(format!(
                "{dir_text} has local changes; commit or stash them, or update it by hand (git checkout {})",
                release.tag_name
            )));
        }
        for args in [
            vec!["fetch", "--tags", "--quiet"],
            vec!["checkout", "--quiet", &release.tag_name],
        ] {
            let out = git(&args);
            if !out.ok() {
                return Err(Failure::new(format!(
                    "git {} failed in {dir_text}: {}",
                    args.join(" "),
                    out.why()
                )));
            }
        }
        let script = dir.join("scripts/install-macos.sh").to_string_lossy().to_string();
        let mut args = vec![script, "--port".into(), self.daemon.target.port.to_string()];
        // The script stops the daemon before it starts the new one: keep its folders.
        for folder in self.daemon.current_workspaces() {
            args.push("--workspace".into());
            args.push(folder);
        }
        let code = self
            .host
            .run_to_stderr(BASH, &args, Some(dir))
            .map_err(|e| Failure::new(format!("cannot run the install script: {e}")))?;
        if code != Some(0) {
            return Err(Failure::new(format!(
                "scripts/install-macos.sh failed ({}); {dir_text} is at {}; see the output above",
                code.map_or("killed".to_string(), |c| format!("exit code {c}")),
                release.tag_name
            )));
        }
        let runs = self.host.run(&installed.to_string_lossy(), &["--version".into()], None);
        if !reports_version(&runs.stdout, to) {
            return Err(Failure::new(format!(
                "the install script ran, but {} reports {}",
                installed.display(),
                if runs.ok() {
                    runs.stdout.trim().to_string()
                } else {
                    runs.why()
                }
            )));
        }
        let status = self.daemon.status();
        let restarted = status.running && status.version.as_deref() == Some(to);
        Ok(UpdateApply {
            ok: true,
            from: from.into(),
            to: to.into(),
            restarted,
            message: format!(
                "built and installed Argus {to} from {dir_text} ({}){}",
                release.tag_name,
                if restarted {
                    "; the daemon runs it"
                } else {
                    "; the daemon does not run it yet: argus daemon restart"
                }
            ),
        })
    }
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// For a person.
pub fn render_check(c: &UpdateCheck) -> String {
    let how = match c.method.as_str() {
        "download" => "argus update apply downloads it".to_string(),
        "source" => format!(
            "argus update apply builds it in {}",
            c.source_dir.as_deref().unwrap_or("the checkout")
        ),
        _ => "no way to install it here: no release archive for this system and no source checkout".to_string(),
    };
    match (&c.latest, c.available) {
        (Some(latest), true) => format!("Argus {latest} is out (this is {}): {how}\n{}\n", c.current, c.url),
        (Some(latest), false) => format!("Argus {} is up to date (latest release: {latest})\n", c.current),
        (None, _) => format!("No release published yet ({})\n", c.url),
    }
}

/// `argus update ...`.
pub fn run(args: &UpdateArgs) -> anyhow::Result<()> {
    let places = match Places::detect() {
        Ok(places) => places,
        Err(failure) => return finish::<UpdateCheck>(args.json, Err(failure), render_check),
    };
    let arch = cfg!(target_os = "macos").then_some(std::env::consts::ARCH);
    let github = GitHub::new();
    match args.cmd {
        UpdateCmd::Check => finish(
            args.json,
            check(&github, &places, VERSION, arch, now()).map(|c| c.report),
            render_check,
        ),
        UpdateCmd::Apply => {
            let env = std::env::var("ARGUS_DAEMON").ok();
            let daemon = Daemon::new(&System, places, args.port, env.as_deref());
            let updater = Updater {
                host: &System,
                releases: &github,
                daemon: &daemon,
                arch,
                current: VERSION.to_string(),
            };
            finish(args.json, updater.apply(now()), |a| a.message.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;

    /// A release as GitHub's API returns it (fields cut down), for 0.1.1.
    const RELEASE: &str = r#"{
      "url": "https://api.github.com/repos/f8fvwgzc/argus/releases/1",
      "html_url": "https://github.com/f8fvwgzc/argus/releases/tag/v0.1.1",
      "tag_name": "v0.1.1", "name": "v0.1.1", "draft": false, "prerelease": false,
      "assets": [
        {"name": "argus-cli-v0.1.1-aarch64-apple-darwin.tar.gz", "size": 41000000,
         "digest": "sha256:BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD",
         "browser_download_url": "https://github.com/f8fvwgzc/argus/releases/download/v0.1.1/argus-cli-v0.1.1-aarch64-apple-darwin.tar.gz"},
        {"name": "argus-cli-v0.1.1-x86_64-apple-darwin.tar.gz", "size": 43000000, "digest": null,
         "browser_download_url": "https://github.com/f8fvwgzc/argus/releases/download/v0.1.1/argus-cli-v0.1.1-x86_64-apple-darwin.tar.gz"},
        {"name": "Argus-v0.1.1-aarch64-apple-darwin.zip", "size": 9000000,
         "browser_download_url": "https://github.com/f8fvwgzc/argus/releases/download/v0.1.1/Argus-v0.1.1-aarch64-apple-darwin.zip"},
        {"name": "SHA256SUMS", "size": 300,
         "browser_download_url": "https://github.com/f8fvwgzc/argus/releases/download/v0.1.1/SHA256SUMS"}
      ]
    }"#;

    const ABC_SHA256: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    fn release() -> Release {
        serde_json::from_str(RELEASE).unwrap()
    }

    #[test]
    fn the_address_of_a_release_says_what_to_download() {
        let page = "https://github.com/f8fvwgzc/argus/releases/tag/v0.1.1";
        let release = release_at(page).unwrap();
        assert_eq!((release.version(), release.html_url.as_str()), ("0.1.1", page));
        let download = select(&release, "aarch64").unwrap();
        assert_eq!(
            download.asset.browser_download_url,
            "https://github.com/f8fvwgzc/argus/releases/download/v0.1.1/argus-cli-v0.1.1-aarch64-apple-darwin.tar.gz"
        );
        let Checksum::Sums(sums) = download.checksum else {
            panic!("a file whose sum nobody says is not installed");
        };
        assert_eq!(
            sums.browser_download_url,
            "https://github.com/f8fvwgzc/argus/releases/download/v0.1.1/SHA256SUMS"
        );
        // No archive is made for the others.
        assert_eq!(select(&release, "x86_64"), None);
        // A page for signing in, another repository, no release, no version.
        for page in [
            "https://github.com/login",
            "https://github.com/dev/argus/releases/tag/v0.1.1",
            "https://github.com/f8fvwgzc/argus/releases",
            "https://github.com/f8fvwgzc/argus/releases/tag/nightly",
            "https://github.com/f8fvwgzc/argus/releases/tag/v0.1.1/../../x",
        ] {
            assert_eq!(release_at(page), None, "{page}");
        }
    }

    #[test]
    fn versions_compare_as_semver() {
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("1.0.0", "0.99.99"));
        assert!(is_newer("0.2", "0.1.9"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("v0.1.0+build.7", "0.1.0"));
        assert!(!is_newer("0.0.20", "0.1.0"));
        // Pre-releases come before their release, and order among themselves.
        assert!(!is_newer("0.1.0-rc.1", "0.1.0"));
        assert!(is_newer("0.1.0", "0.1.0-rc.1"));
        assert!(is_newer("0.1.0-rc.10", "0.1.0-rc.9"));
        assert!(is_newer("0.1.0-beta", "0.1.0-alpha.9"));
        assert!(is_newer("0.1.0-alpha.1", "0.1.0-alpha"));
        assert!(is_newer("0.1.0-alpha.beta", "0.1.0-alpha.1"));
        // Anything that is not a version is never newer.
        for bad in ["", "latest", "v", "1.2.3.4", "1..2", "1.2.x", "1.2.3-", "1.2.3-a..b"] {
            assert!(!is_newer(bad, "0.0.1"), "{bad}");
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
        assert_eq!(release().version(), "0.1.1");
    }

    #[test]
    fn the_archive_is_chosen_by_version_and_cpu_with_its_checksum() {
        let r = release();
        let arm = select(&r, "aarch64").unwrap();
        assert_eq!(arm.asset.name, "argus-cli-v0.1.1-aarch64-apple-darwin.tar.gz");
        assert_eq!(arm.checksum, Checksum::Digest(ABC_SHA256.into()));
        // No digest on the asset: the SHA256SUMS asset gives it.
        let intel = select(&r, "x86_64").unwrap();
        assert_eq!(intel.asset.name, "argus-cli-v0.1.1-x86_64-apple-darwin.tar.gz");
        assert!(matches!(intel.checksum, Checksum::Sums(ref a) if a.name == SUMS));
        // Neither: not chosen.
        let mut bare = r.clone();
        bare.assets.retain(|a| a.name != SUMS);
        assert!(select(&bare, "x86_64").is_none());
        assert!(select(&bare, "aarch64").is_some());
        // An asset of another version, or none for the CPU.
        let mut other = r.clone();
        other.tag_name = "v0.1.2".into();
        assert!(select(&other, "aarch64").is_none());
        assert!(select(&r, "riscv64").is_none());
        assert_eq!(parse_digest("sha512:abc"), None);
        assert_eq!(parse_digest("sha256:abc"), None);
    }

    #[test]
    fn checksums_are_computed_and_compared() {
        assert_eq!(sha256_hex(b"abc"), ABC_SHA256);
        let mut hashing = Hashing::new(Vec::new());
        hashing.write_all(b"a").unwrap();
        hashing.write_all(b"bc").unwrap();
        assert_eq!(hashing.bytes, 3);
        assert_eq!(hashing.finish().unwrap(), ABC_SHA256);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("x.tar.gz");
        std::fs::write(&file, b"abc").unwrap();
        assert_eq!(sha256_file(&file).unwrap(), ABC_SHA256);
        assert!(verify(ABC_SHA256, &ABC_SHA256.to_ascii_uppercase()).is_ok());
        let wrong = verify(ABC_SHA256, &"0".repeat(64)).unwrap_err();
        assert!(wrong.contains("nothing was installed"), "{wrong}");

        let sums = format!(
            "{}  Argus-v0.1.1-aarch64-apple-darwin.zip\n{} *argus-cli-v0.1.1-x86_64-apple-darwin.tar.gz\nnot a line\n",
            "1".repeat(64),
            ABC_SHA256.to_ascii_uppercase()
        );
        assert_eq!(
            sum_for(&sums, "argus-cli-v0.1.1-x86_64-apple-darwin.tar.gz").as_deref(),
            Some(ABC_SHA256)
        );
        assert_eq!(
            sum_for(&sums, "Argus-v0.1.1-aarch64-apple-darwin.zip"),
            Some("1".repeat(64))
        );
        assert_eq!(sum_for(&sums, "argus-cli-v0.1.1-aarch64-apple-darwin.tar.gz"), None);
        assert_eq!(sum_for("abc  x\n", "x"), None, "not a SHA-256");
    }

    struct FakeReleases {
        answers: RefCell<VecDeque<Result<Fetched, String>>>,
        etags: RefCell<Vec<Option<String>>>,
        /// What a download of a URL gives.
        files: Vec<(String, Vec<u8>)>,
    }

    impl FakeReleases {
        fn new(answers: Vec<Result<Fetched, String>>) -> FakeReleases {
            FakeReleases {
                answers: RefCell::new(answers.into()),
                etags: RefCell::new(Vec::new()),
                files: Vec::new(),
            }
        }
    }

    impl Releases for FakeReleases {
        fn latest(&self, etag: Option<&str>) -> Result<Fetched, String> {
            self.etags.borrow_mut().push(etag.map(str::to_string));
            self.answers.borrow_mut().pop_front().expect("an answer")
        }

        fn download(&self, url: &str, to: &mut dyn Write) -> Result<u64, String> {
            let (_, bytes) = self.files.iter().find(|(u, _)| u == url).ok_or("no network in tests")?;
            to.write_all(bytes).map_err(|e| e.to_string())?;
            Ok(bytes.len() as u64)
        }
    }

    fn places(home: &Path) -> Places {
        Places::new(home, &home.join(".local/bin/argus"))
    }

    #[test]
    fn check_caches_the_release_with_its_etag() {
        let home = tempfile::tempdir().unwrap();
        let p = places(home.path());
        let fake = FakeReleases::new(vec![
            Ok(Fetched::Release {
                etag: Some("W/\"abc\"".into()),
                release: release(),
            }),
            Ok(Fetched::NotModified),
            Ok(Fetched::NotFound),
        ]);
        let first = check(&fake, &p, "0.1.0", Some("aarch64"), 100).unwrap().report;
        assert_eq!(
            first,
            UpdateCheck {
                ok: true,
                current: "0.1.0".into(),
                latest: Some("0.1.1".into()),
                available: true,
                url: "https://github.com/f8fvwgzc/argus/releases/tag/v0.1.1".into(),
                method: "download".into(),
                source_dir: None,
            }
        );
        // The second asks with the ETag and answers from the cache.
        let second = check(&fake, &p, "0.1.0", Some("aarch64"), 200).unwrap().report;
        assert_eq!(second, first);
        assert_eq!(*fake.etags.borrow(), [None, Some("W/\"abc\"".to_string())]);
        let cache = read_cache(&p.data.join(CACHE_FILE));
        assert_eq!(cache["checked_at"], 200);
        // Without an archive for this system there is no download.
        assert_eq!(
            check(
                &FakeReleases::new(vec![Ok(Fetched::NotModified)]),
                &p,
                "0.1.0",
                None,
                300
            )
            .unwrap()
            .report
            .method,
            "none"
        );
        // No release any more: nothing available, the releases page, the cache emptied.
        let gone = check(&fake, &p, "0.1.0", Some("aarch64"), 400).unwrap().report;
        assert_eq!(
            (gone.latest, gone.available, gone.method.as_str()),
            (None, false, "none")
        );
        assert_eq!(gone.url, RELEASES_PAGE);
        assert!(!read_cache(&p.data.join(CACHE_FILE)).contains_key("release"));
        // A newer CLI than the release: nothing to do.
        let fake = FakeReleases::new(vec![Ok(Fetched::Release {
            etag: None,
            release: release(),
        })]);
        assert!(
            !check(&fake, &p, "0.2.0", Some("aarch64"), 500)
                .unwrap()
                .report
                .available
        );
        // GitHub's errors are the command's.
        let fake = FakeReleases::new(vec![Err("GitHub answered 500".into())]);
        assert!(check(&fake, &p, "0.1.0", None, 600).is_err());
    }

    #[test]
    fn the_source_checkout_comes_from_the_cache_then_the_recorded_file() {
        let home = tempfile::tempdir().unwrap();
        let p = places(home.path());
        let checkout = home.path().join("src/argus");
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
        std::fs::create_dir_all(checkout.join("scripts")).unwrap();
        std::fs::write(checkout.join("scripts/install-macos.sh"), "#!/bin/bash\n").unwrap();
        let empty = Map::new();
        assert_eq!(source_dir(&p, &empty), None);
        std::fs::create_dir_all(&p.data).unwrap();
        std::fs::write(p.data.join(SOURCE_DIR_FILE), format!("{}\n", checkout.display())).unwrap();
        assert_eq!(source_dir(&p, &empty), Some(checkout.clone()));
        // A folder that is not a checkout is ignored; one set in update.json wins.
        let mut cache = Map::new();
        cache.insert("source_dir".into(), Value::String("/nowhere".into()));
        assert_eq!(source_dir(&p, &cache), Some(checkout.clone()));
        let other = home.path().join("other");
        std::fs::create_dir_all(other.join(".git")).unwrap();
        std::fs::create_dir_all(other.join("scripts")).unwrap();
        std::fs::write(other.join("scripts/install-macos.sh"), "").unwrap();
        cache.insert("source_dir".into(), Value::String(other.to_string_lossy().to_string()));
        assert_eq!(source_dir(&p, &cache), Some(other));

        // With no archive for this system, check names the source method and the folder.
        let fake = FakeReleases::new(vec![Ok(Fetched::Release {
            etag: None,
            release: release(),
        })]);
        let report = check(&fake, &p, "0.1.0", None, 1).unwrap().report;
        assert_eq!(report.method, "source");
        assert_eq!(report.source_dir, Some(checkout.to_string_lossy().to_string()));
    }

    #[test]
    fn a_download_with_another_checksum_installs_nothing() {
        use super::super::host::fake::FakeHost;
        let home = tempfile::tempdir().unwrap();
        let p = places(home.path());
        std::fs::create_dir_all(p.binary.parent().unwrap()).unwrap();
        std::fs::write(&p.binary, "the old argus").unwrap();
        let r = release();
        let url = r.assets[0].browser_download_url.clone();
        let mut fake = FakeReleases::new(vec![Ok(Fetched::Release { etag: None, release: r })]);
        // The release's digest is the SHA-256 of "abc".
        fake.files.push((url, b"not abc".to_vec()));
        let host = FakeHost::new();
        let daemon = Daemon::new(&host, p.clone(), Some(8890), None);
        let updater = Updater {
            host: &host,
            releases: &fake,
            daemon: &daemon,
            arch: Some("aarch64"),
            current: "0.1.0".into(),
        };
        let failure = updater.apply(1).unwrap_err();
        assert!(failure.error.contains("nothing was installed"), "{}", failure.error);
        let json = failure.to_json();
        assert_eq!(
            (&json["ok"], &json["from"], &json["to"], &json["restarted"]),
            (
                &Value::Bool(false),
                &Value::from("0.1.0"),
                &Value::from("0.1.1"),
                &Value::Bool(false)
            )
        );
        assert_eq!(json["message"], json["error"]);
        assert_eq!(std::fs::read_to_string(&p.binary).unwrap(), "the old argus");
        let left: Vec<String> = std::fs::read_dir(p.binary.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(left, ["argus"], "no staging folder, argus.new or argus.prev is left");
        assert!(host.calls().is_empty(), "{:?}", host.calls());

        // Nothing newer: nothing to do.
        let fake = FakeReleases::new(vec![Ok(Fetched::NotModified)]);
        let updater = Updater {
            current: "0.1.1".into(),
            releases: &fake,
            ..updater
        };
        let done = updater.apply(2).unwrap();
        assert!(done.ok && !done.restarted && done.from == done.to);
    }

    #[test]
    fn a_download_keeps_the_signature_it_came_with() {
        use super::super::host::{fake::FakeHost, Output};
        // The answer to `codesign --verify`, and the calls of codesign that follow from it.
        for (holds, calls) in [
            (0, vec!["--verify --strict"]),
            (1, vec!["--verify --strict", "--force --sign -"]),
        ] {
            let home = tempfile::tempdir().unwrap();
            let p = places(home.path());
            std::fs::create_dir_all(p.binary.parent().unwrap()).unwrap();
            std::fs::write(&p.binary, "the old argus").unwrap();
            let r = release();
            let url = r.assets[0].browser_download_url.clone();
            let mut fake = FakeReleases::new(vec![Ok(Fetched::Release { etag: None, release: r })]);
            fake.files.push((url, b"abc".to_vec()));
            let mut host = FakeHost::new();
            host.effect = Some(|name, args| {
                if name == "tar" {
                    std::fs::write(Path::new(args.last().unwrap()).join("argus"), "the new argus").unwrap();
                }
            });
            host.answer("codesign --verify", vec![Output::new(holds, "", "")]);
            host.answer("argus.new --version", vec![Output::new(0, "argus 0.1.1\n", "")]);
            let daemon = Daemon::new(&host, p.clone(), Some(8890), None);
            let updater = Updater {
                host: &host,
                releases: &fake,
                daemon: &daemon,
                arch: Some("aarch64"),
                current: "0.1.0".into(),
            };
            let done = updater.apply(1).unwrap_or_else(|f| panic!("{}", f.error));
            assert!(done.ok && !done.restarted, "{}", done.message);
            assert_eq!(std::fs::read_to_string(&p.binary).unwrap(), "the new argus");
            let new = p.binary.with_file_name("argus.new");
            let calls = calls.iter().map(|c| format!("codesign {c} {}", new.display()));
            let expected: Vec<String> = calls.filter(|_| cfg!(target_os = "macos")).collect();
            assert_eq!(host.calls_to("codesign"), expected);
        }
    }

    #[test]
    fn the_binary_is_found_at_the_top_or_in_one_folder_of_the_archive() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(find_binary(dir.path()), None);
        let inner = dir.path().join("argus-cli-v0.1.1-aarch64-apple-darwin");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("argus"), "bin").unwrap();
        assert_eq!(find_binary(dir.path()), Some(inner.join("argus")));
        std::fs::write(dir.path().join("argus"), "bin").unwrap();
        assert_eq!(find_binary(dir.path()), Some(dir.path().join("argus")));
    }
}
