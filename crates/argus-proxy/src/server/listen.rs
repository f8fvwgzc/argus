//! The socket the daemon listens on, and what goes on when a connection cannot be taken from it.
//!
//! `tiny_http` stops taking connections at the first one that fails, for example while too many
//! files are open. That may not be the end of the daemon: Codex and the app work through it. So a
//! new server goes on with the same socket, which stays open all the time: whoever connects in
//! between waits, and no other program can get the port.
//!
//! macOS can also take the socket itself: it marks it as closing when another program looks at
//! the open files of a child that is just being started (see `argus_core::process::spawn`).
//! From then on every wait at it fails, however often it is tried. Then a new socket takes its
//! place at the same address.

use anyhow::{anyhow, Result};
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tiny_http::{Request, Server};

/// So often within a minute is not the fault of a client. Then nothing can be taken any more,
/// and a new start of Argus is the better way.
const ENDS: usize = 20;
const MINUTE: Duration = Duration::from_secs(60);
/// Longer by this with every end of the same minute: files that are open too many get time to
/// be closed. After the first one there is no pause.
const PAUSE: Duration = Duration::from_millis(50);
/// When no request came for so long over the connections of an earlier server, nobody has one of
/// them any more.
const UNUSED: Duration = Duration::from_secs(24 * 3600);

/// A server that takes its connections from `socket`, which stays open when the server ends.
pub(super) fn server_on(socket: &TcpListener) -> Result<Server> {
    Server::from_listener(socket.try_clone()?, None).map_err(|error| anyhow!("{error}"))
}

/// Give every request to `answer`. Ends with the reason when no connection can be taken any
/// more, which can only be the case after [`ENDS`] ends within a minute, or with the first
/// request or error after `over` was set.
pub(super) fn serve(
    mut server: Server,
    mut socket: TcpListener,
    over: &AtomicBool,
    answer: impl Fn(Request) + Clone + Send + 'static,
) -> anyhow::Error {
    let mut ends: Vec<Instant> = Vec::new();
    loop {
        let error = loop {
            let next = server.recv();
            if over.load(Ordering::Acquire) {
                return anyhow!("it was ended");
            }
            match next {
                Ok(request) => answer(request),
                Err(error) => break error,
            }
        };
        // Such an end is not counted: with the new socket nothing is wrong any more.
        let taken = error.kind() == ErrorKind::ConnectionAborted;
        let renewed = taken && again(&socket).map(|new| socket = new).is_ok();
        let mut why = anyhow!(error);
        // The connections that are open already go on with the server that took them.
        let (old, its) = (server, answer.clone());
        let rest = move || {
            while let Ok(Some(request)) = old.recv_timeout(UNUSED) {
                its(request);
            }
        };
        let _ = std::thread::Builder::new().name("argus-rest".to_string()).spawn(rest);
        server = loop {
            ends.retain(|end| end.elapsed() < MINUTE);
            if !renewed {
                ends.push(Instant::now());
            }
            if ends.len() >= ENDS {
                eprintln!("argus: {ENDS} times in a minute no connection could be taken: {why}");
                return why;
            }
            eprintln!("argus: a connection could not be taken, Argus goes on: {why}");
            std::thread::sleep(PAUSE * (ends.len() as u32).saturating_sub(1));
            match server_on(&socket) {
                Ok(next) => break next,
                Err(error) => why = error,
            }
        };
    }
}

/// Serves in a thread of this program until it is dropped.
pub struct Serving {
    /// Where it listens.
    pub address: SocketAddr,
    over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Serving {
    pub(super) fn start(
        server: Server,
        socket: TcpListener,
        answer: impl Fn(Request) + Clone + Send + 'static,
    ) -> Result<Serving> {
        let address = socket.local_addr()?;
        let over = Arc::new(AtomicBool::new(false));
        let its = over.clone();
        let thread = std::thread::Builder::new()
            .name("argus-serves".to_string())
            .spawn(move || {
                serve(server, socket, &its, answer);
            })?;
        Ok(Serving {
            address,
            over,
            thread: Some(thread),
        })
    }

    /// Stop listening. A second call does nothing.
    pub fn end(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        self.over.store(true, Ordering::Release);
        while !thread.is_finished() {
            // It waits for a request, so it gets one. One can be lost with the socket.
            if let Ok(mut one) = TcpStream::connect(self.address) {
                let _ = one.write_all(b"GET / HTTP/1.0\r\n\r\n");
                let _ = one.set_read_timeout(Some(PAUSE * 10));
                let _ = one.read(&mut [0u8; 1]);
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let _ = thread.join();
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.end();
    }
}

/// A new socket at the address of `old`, which listens before the old one ends: there is no
/// moment in which another program could get the port.
#[cfg(unix)]
fn again(old: &TcpListener) -> std::io::Result<TcpListener> {
    let address = old.local_addr()?;
    // Two sockets can have one address only when both allow it.
    socket2::SockRef::from(old).set_reuse_port(true)?;
    let new = socket2::Socket::new(socket2::Domain::for_address(address), socket2::Type::STREAM, None)?;
    new.set_reuse_address(true)?;
    new.set_reuse_port(true)?;
    new.bind(&address.into())?;
    new.listen(128)?;
    // From here on nobody else can.
    new.set_reuse_port(false)?;
    Ok(new.into())
}

#[cfg(not(unix))]
fn again(_old: &TcpListener) -> std::io::Result<TcpListener> {
    Err(ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn ask(connection: &mut TcpStream) -> String {
        connection.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        connection.write_all(b"GET / HTTP/1.1\r\nHost: argus\r\n\r\n").unwrap();
        let (mut said, mut some) = (Vec::new(), [0u8; 1024]);
        while !said.ends_with(b"here") {
            match connection.read(&mut some) {
                Ok(0) | Err(_) => break,
                Ok(len) => said.extend_from_slice(&some[..len]),
            }
        }
        String::from_utf8_lossy(&said).into_owned()
    }

    /// The server, and what says why it ended.
    fn serving() -> (TcpListener, SocketAddr, mpsc::Receiver<String>) {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let (ended, end) = mpsc::channel();
        let its = socket.try_clone().unwrap();
        std::thread::spawn(move || {
            let answer = |request: Request| {
                let _ = request.respond(tiny_http::Response::from_string("here"));
            };
            let why = serve(server_on(&its).unwrap(), its, &AtomicBool::new(false), answer);
            let _ = ended.send(why.to_string());
        });
        (socket, address, end)
    }

    #[test]
    fn it_serves_until_it_is_dropped_also_with_a_second_socket() {
        let socket = TcpListener::bind("127.0.0.1:0").unwrap();
        let (address, failing) = (socket.local_addr().unwrap(), socket.try_clone().unwrap());
        let answer = |request: Request| {
            let _ = request.respond(tiny_http::Response::from_string("here"));
        };
        let serving = Serving::start(server_on(&socket).unwrap(), socket, answer).unwrap();
        assert_eq!(serving.address, address);
        let mut before = TcpStream::connect(address).unwrap();
        assert!(ask(&mut before).ends_with("here"));
        failing.set_nonblocking(true).unwrap();
        drop(TcpStream::connect(address).unwrap());
        std::thread::sleep(Duration::from_millis(120));
        failing.set_nonblocking(false).unwrap();
        assert!(ask(&mut TcpStream::connect(address).unwrap()).ends_with("here"));
        drop(serving);
        assert_eq!(
            ask(&mut TcpStream::connect(address).unwrap()),
            "",
            "nobody answers any more"
        );
    }

    #[test]
    fn a_connection_that_cannot_be_taken_does_not_end_the_daemon() {
        let (socket, address, end) = serving();
        let mut before = TcpStream::connect(address).unwrap();
        assert!(ask(&mut before).ends_with("here"));
        // A socket that does not wait: to take the next connection fails at once, when this one
        // was taken.
        socket.set_nonblocking(true).unwrap();
        drop(TcpStream::connect(address).unwrap());
        std::thread::sleep(Duration::from_millis(120));
        socket.set_nonblocking(false).unwrap();
        // Who comes now is heard, and who was there before as well.
        assert!(ask(&mut TcpStream::connect(address).unwrap()).ends_with("here"));
        assert!(ask(&mut before).ends_with("here"));
        assert!(end.try_recv().is_err(), "it goes on");
    }

    #[cfg(unix)]
    #[test]
    fn a_new_socket_takes_the_place_of_one_that_the_system_took() {
        let old = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = old.local_addr().unwrap();
        let new = again(&old).unwrap();
        assert_eq!(new.local_addr().unwrap(), address);
        let taken = |why: &str| assert!(TcpListener::bind(address).is_err(), "{why}");
        taken("both listen");
        drop(old);
        taken("the new one listens");
        let port = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None).unwrap();
        port.set_reuse_port(true).unwrap();
        assert!(port.bind(&address.into()).is_err(), "nobody else comes in beside it");
        let mut client = TcpStream::connect(address).unwrap();
        client.write_all(b"x").unwrap();
        let (mut taken, mut said) = (new.accept().unwrap().0, [0u8; 1]);
        taken.read_exact(&mut said).unwrap();
        assert_eq!(&said, b"x");
    }

    #[test]
    fn a_socket_that_gives_no_connection_any_more_ends_it() {
        let (socket, address, end) = serving();
        socket.set_nonblocking(true).unwrap();
        drop(TcpStream::connect(address).unwrap());
        let started = Instant::now();
        let why = end.recv_timeout(Duration::from_secs(40)).expect("it gives up");
        assert!(!why.is_empty());
        assert!(started.elapsed() > PAUSE * 100, "it left time for a cure");
    }
}
