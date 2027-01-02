//! The one client for calls that leave this computer: to OpenAI and ChatGPT
//! (the proxy's upstream), to GitHub (`argus update`) and to the AI providers.
//!
//! It trusts the certificates of the system's trust store (on a Mac, the
//! keychain, where a company puts the certificate of its TLS inspection), not
//! a list built into Argus, and goes through the proxy of
//! [`argus_core::outbound`]: a variable, else the Mac's setting. A local
//! address never goes through a proxy. Clients of the local daemon do not use
//! this: they set no proxy at all.
//!
//! An answer that arrives in pieces can be read with [`in_turns`]: a read then
//! comes back when nothing arrived for a while, and can be tried again.

use argus_core::outbound::{Outbound, Proxy};
use std::cell::Cell;
use std::io;
use std::sync::{Arc, Once};
use std::time::Duration;
use ureq::config::ConfigBuilder;
use ureq::tls::{RootCerts, TlsConfig};
use ureq::typestate::AgentScope;
use ureq::unversioned::resolver::DefaultResolver;
use ureq::unversioned::transport::{Buffers, ConnectionDetails, Connector, DefaultConnector, NextTimeout, Transport};

/// The settings of a client, before the certificates and the proxy are set.
pub type Config = ConfigBuilder<AgentScope>;

/// A client: one agent that goes direct, and one through the proxy when there
/// is one. [`Client::to`] picks the one for an address.
#[derive(Clone)]
pub struct Client {
    direct: ureq::Agent,
    proxied: Option<ureq::Agent>,
    route: Arc<Outbound>,
}

/// A client with the settings `configure` makes (timeouts, redirects, ...),
/// for this process's proxy setting.
pub fn client(configure: impl Fn(Config) -> Config) -> Client {
    Client::with(Outbound::current(), configure)
}

impl Client {
    /// A client for the proxy setting `route`. `configure` cannot change the
    /// certificates or the proxy: they are set after it.
    pub fn with(route: &Outbound, configure: impl Fn(Config) -> Config) -> Client {
        let tls = TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build();
        let agent = |proxy: Option<ureq::Proxy>| {
            let config = configure(ureq::Agent::config_builder())
                .tls_config(tls.clone())
                .proxy(proxy)
                .build();
            // What `Agent::new_with_config` makes, with one step more.
            let connector = DefaultConnector::default().chain(Turns);
            ureq::Agent::with_parts(config, connector, DefaultResolver::default())
        };
        let proxied = route.proxy.as_ref().and_then(|p| match ureq::Proxy::new(p.url()) {
            Ok(proxy) => Some(agent(Some(proxy))),
            Err(_) => {
                cannot_use(p);
                None
            }
        });
        Client {
            direct: agent(None),
            proxied,
            route: Arc::new(route.clone()),
        }
    }

    /// The agent for a call to `url`: through the proxy, or direct for a
    /// local address, an exception, or when there is no proxy.
    pub fn to(&self, url: &str) -> &ureq::Agent {
        match (&self.proxied, self.route.proxy_for(url)) {
            (Some(proxied), Some(_)) => proxied,
            _ => &self.direct,
        }
    }

    /// The proxy setting this client follows.
    pub fn outbound(&self) -> &Outbound {
        &self.route
    }
}

thread_local! {
    /// How long a read of this thread waits: see [`in_turns`].
    static TURN: Cell<Option<Duration>> = const { Cell::new(None) };
}

/// Runs `read`, which reads the body of an answer to a [`Client`]. When nothing
/// arrives for `turn`, the read fails with [`io::ErrorKind::WouldBlock`]: nothing
/// is lost, and the next one goes on where it stopped. So whoever passes an
/// answer on can look after its reader while the provider says nothing.
pub fn in_turns<T>(turn: Duration, read: impl FnOnce() -> T) -> T {
    struct Before(Option<Duration>);
    impl Drop for Before {
        fn drop(&mut self) {
            TURN.set(self.0);
        }
    }
    let _before = Before(TURN.replace(Some(turn)));
    read()
}

/// The last step of every connection, behind the proxy and the encryption: it
/// passes everything on, and ends a read that waits longer than its turn.
#[derive(Debug)]
struct Turns;

impl<In: Transport> Connector<In> for Turns {
    type Out = InTurns<In>;

    fn connect(&self, _: &ConnectionDetails, chained: Option<In>) -> Result<Option<Self::Out>, ureq::Error> {
        Ok(chained.map(InTurns))
    }
}

#[derive(Debug)]
struct InTurns<T>(T);

impl<T: Transport> Transport for InTurns<T> {
    fn buffers(&mut self) -> &mut dyn Buffers {
        self.0.buffers()
    }

    fn transmit_output(&mut self, amount: usize, timeout: NextTimeout) -> Result<(), ureq::Error> {
        self.0.transmit_output(amount, timeout)
    }

    fn await_input(&mut self, timeout: NextTimeout) -> Result<bool, ureq::Error> {
        let turn = TURN.get().map(|turn| NextTimeout {
            after: turn.into(),
            ..timeout
        });
        // A limit of the client that is nearer than the turn stays one.
        let Some(turn) = turn.filter(|turn| turn.after < timeout.after) else {
            return self.0.await_input(timeout);
        };
        match self.0.await_input(turn) {
            Err(ureq::Error::Timeout(why)) if why == turn.reason => {
                Err(ureq::Error::Io(io::ErrorKind::WouldBlock.into()))
            }
            read => read,
        }
    }

    fn is_open(&mut self) -> bool {
        self.0.is_open()
    }

    fn is_tls(&self) -> bool {
        self.0.is_tls()
    }
}

/// Says once that a client cannot use `proxy` and goes direct: its address
/// and where it was found, never the URL (it can hold a password). The proxy
/// URLs of [`argus_core::outbound`] are read so that this does not happen.
pub(crate) fn cannot_use(proxy: &Proxy) {
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        eprintln!(
            "argus: the proxy {} from {} cannot be used; calls go direct",
            proxy.address(),
            proxy.source().name()
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc;
    use std::time::Instant;

    fn with_proxy() -> Outbound {
        let env = |name: &str| (name == "HTTPS_PROXY").then(|| "http://dev:pw@proxy.example.com:8080".to_string());
        Outbound::choose(env, || None)
    }

    #[test]
    fn every_agent_trusts_the_system_store() {
        for route in [Outbound::default(), with_proxy()] {
            let client = Client::with(&route, |c| c.max_redirects(0));
            for url in ["https://api.example.com/v1", "http://127.0.0.1:9/v1"] {
                let config = client.to(url).config();
                assert!(
                    matches!(config.tls_config().root_certs(), RootCerts::PlatformVerifier),
                    "{url}"
                );
                assert_eq!(config.max_redirects(), 0);
            }
        }
    }

    #[test]
    fn the_proxy_is_used_for_the_internet_and_never_for_this_computer() {
        let client = Client::with(&with_proxy(), |c| c.timeout_connect(Some(Duration::from_secs(1))));
        let proxy = client
            .to("https://api.example.com/v1")
            .config()
            .proxy()
            .expect("proxied");
        assert_eq!((proxy.host(), proxy.port()), ("proxy.example.com", 8080));
        assert_eq!(proxy.username(), Some("dev"));
        for local in ["http://127.0.0.1:8787/v1", "https://localhost/", "https://[::1]:9/"] {
            assert!(client.to(local).config().proxy().is_none(), "{local}");
        }
        // No proxy: direct, and the setting cannot slip in from the environment.
        let client = Client::with(&Outbound::default(), |c| c);
        assert!(client.to("https://api.example.com/v1").config().proxy().is_none());
    }

    /// Proxy URLs a variable may hold: what Argus takes must work in every
    /// client, the rest goes direct. The user `zuser` and a password with `qpw`
    /// must never be shown.
    const VALUES: [&str; 22] = [
        "http://proxy.example.com:8080",
        "proxy.example.com:3128",
        "HTTPS://Proxy.Example.com/",
        "socks://proxy.example.com:1080",
        "socks4://proxy.example.com:1080",
        "socks4a://proxy.example.com:1080",
        "socks5://zuser:qpw@proxy.example.com:1080",
        "socks5h://proxy.example.com:1080",
        "http://[fd00::1]:8080",
        "http://10.0.0.1:65535",
        "http://proxy_1.example.com:8080",
        "http://zuser:qpw%2F1@proxy.example.com:8080",
        "http://zuser:qpw:1@proxy.example.com:8080",
        "http://z.u-s_e~r:qpw!$&'()*+,;=@proxy.example.com:8080",
        "http://zuser:qpw1/qpw2@proxy.example.com:8080",
        "http://zuser:qpw1#qpw2@proxy.example.com:8080",
        "http://zuser:12/qpw2@proxy.example.com:8080",
        "http://zuser:qpw%FF@proxy.example.com:8080",
        "http://proxy.example.com:99999",
        "http://proxy.example.com:8080/path",
        "http://10.0.0.256:8080",
        "ftp://proxy.example.com",
    ];

    fn api() -> crate::Api {
        crate::Api {
            window: None,
            base_url: "https://api.example.com".to_string(),
            key: crate::Secret::parse("sk-test-000000000000").unwrap(),
        }
    }

    #[test]
    fn a_proxy_argus_takes_works_in_every_client_and_the_rest_goes_direct() {
        let mut taken = 0;
        for value in VALUES {
            let env = |name: &str| (name == "HTTPS_PROXY").then(|| value.to_string());
            let route = Outbound::choose(env, || None);
            let client = Client::with(&route, |c| c);
            let ureq_proxy = client.to("https://api.example.com/v1").config().proxy();
            match route.proxy_for("https://api.example.com/v1") {
                Some(proxy) => {
                    taken += 1;
                    assert!(ureq_proxy.is_some(), "ureq cannot use {value}");
                    let (_, proxied) = crate::catalog::anthropic_through(&api(), Some(proxy.url())).unwrap();
                    assert!(proxied, "the Anthropic client cannot use {value}");
                }
                None => {
                    assert!(ureq_proxy.is_none(), "{value}");
                    assert_eq!(route.unusable, ["HTTPS_PROXY"], "{value}");
                }
            }
            let shown = format!("{} {:?}", route.describe(), route.summary());
            assert!(!shown.contains("zuser") && !shown.contains("qpw"), "{value}: {shown}");
        }
        assert_eq!(taken, 14);
    }

    #[test]
    fn the_anthropic_client_goes_direct_when_it_cannot_use_the_proxy() {
        let (_, proxied) = crate::catalog::anthropic_through(&api(), Some("http://proxy.example.com:8080")).unwrap();
        assert!(proxied);
        // Before, such a value made the client fail: no call to the provider at all.
        for bad in [
            "http://zuser:qpw1/qpw2@proxy.example.com:8080",
            "socks://proxy.example.com:1080",
        ] {
            let (_, proxied) = crate::catalog::anthropic_through(&api(), Some(bad)).unwrap();
            assert!(!proxied, "{bad}");
        }
        let (_, proxied) = crate::catalog::anthropic_through(&api(), None).unwrap();
        assert!(!proxied);
    }

    #[test]
    fn a_socks_proxy_fails_a_call_and_does_not_panic() {
        // A port of this computer where nothing listens: the call fails at once.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let env = |name: &str| (name == "ALL_PROXY").then(|| format!("socks5://127.0.0.1:{port}"));
        let client = Client::with(&Outbound::choose(env, || None), |c| {
            c.timeout_global(Some(Duration::from_secs(5)))
        });
        // An address of the documentation range: no name to look up, and the
        // proxy is asked first.
        let url = "https://192.0.2.1/v1";
        assert!(client.to(url).config().proxy().is_some());
        assert!(client.to(url).get(url).call().is_err());
    }

    /// A provider that answers in chunks, each when `next` says so.
    fn speaks_in_pieces() -> (String, mpsc::Sender<&'static str>, std::thread::JoinHandle<usize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let (say, next) = mpsc::channel::<&str>();
        let served = std::thread::spawn(move || {
            let (mut to, _) = listener.accept().unwrap();
            let mut calls = 0;
            // One connection for all of them: an answer read to its end leaves it whole.
            while to.read(&mut [0; 4096]).is_ok_and(|n| n > 0) {
                calls += 1;
                to.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                    .unwrap();
                while let Ok(piece) = next.recv() {
                    write!(to, "{:x}\r\n{piece}\r\n", piece.len()).unwrap();
                    if piece.is_empty() {
                        break;
                    }
                }
            }
            calls
        });
        (url, say, served)
    }

    #[test]
    fn a_read_in_turns_comes_back_and_loses_nothing() {
        let (url, say, served) = speaks_in_pieces();
        let client = Client::with(&Outbound::default(), |c| {
            c.timeout_global(Some(Duration::from_secs(20)))
        });
        let turn = Duration::from_millis(60);
        for _ in 0..2 {
            let mut body = client.to(&url).get(&url).call().unwrap().into_body().into_reader();
            let (mut text, mut waits, mut buf) = (String::new(), 0, [0u8; 64]);
            say.send("one ").unwrap();
            loop {
                match in_turns(turn, || body.read(&mut buf)) {
                    Ok(0) => break,
                    Ok(n) => text.push_str(std::str::from_utf8(&buf[..n]).unwrap()),
                    Err(e) => {
                        assert_eq!(e.kind(), io::ErrorKind::WouldBlock, "{e}");
                        waits += 1;
                        if waits == 2 {
                            say.send("two").unwrap();
                        } else if waits == 4 {
                            say.send("").unwrap();
                        }
                    }
                }
            }
            assert_eq!((text.as_str(), waits), ("one two", 4));
        }
        // Outside of it a read waits as long as it takes.
        let mut body = client.to(&url).get(&url).call().unwrap().into_body().into_reader();
        let late = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            ["late", ""].iter().for_each(|piece| say.send(piece).unwrap());
        });
        let mut text = String::new();
        body.read_to_string(&mut text).unwrap();
        assert_eq!(text, "late");
        late.join().unwrap();
        drop((body, client));
        assert_eq!(served.join().unwrap(), 3, "all on one connection");
    }

    #[test]
    fn a_limit_of_the_client_that_is_nearer_than_the_turn_is_no_turn() {
        let (url, say, served) = speaks_in_pieces();
        let client = Client::with(&Outbound::default(), |c| {
            c.timeout_global(Some(Duration::from_millis(200)))
        });
        let mut body = client.to(&url).get(&url).call().unwrap().into_body().into_reader();
        let started = Instant::now();
        let e = in_turns(Duration::from_secs(5), || body.read(&mut [0; 8])).unwrap_err();
        assert_ne!(e.kind(), io::ErrorKind::WouldBlock, "{e}");
        assert!(started.elapsed() < Duration::from_secs(3));
        drop((body, client, say));
        served.join().unwrap();
    }

    #[test]
    fn configure_cannot_change_the_certificates_or_the_proxy() {
        let webpki = TlsConfig::builder().root_certs(RootCerts::WebPki).build();
        let sneaky = ureq::Proxy::new("http://other.example.com:1").unwrap();
        let client = Client::with(&Outbound::default(), |c| {
            c.tls_config(webpki.clone()).proxy(Some(sneaky.clone()))
        });
        let config = client.to("https://api.example.com/").config();
        assert!(matches!(config.tls_config().root_certs(), RootCerts::PlatformVerifier));
        assert!(config.proxy().is_none());
    }
}
