//! The socket the daemon listens on, and what goes on when a connection cannot be taken from it.
//!
//! `tiny_http` stops taking connections at the first one that fails, for example while too many
//! files are open. That may not be the end of the daemon: Codex and the app work through it. So a
//! new server goes on with the same socket, which stays open all the time: whoever connects in
//! between waits, and no other program can get the port.

use anyhow::{anyhow, Result};
use std::net::TcpListener;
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
/// more, which can only be the case after [`ENDS`] ends within a minute.
pub(super) fn serve(
    mut server: Server,
    socket: &TcpListener,
    answer: impl Fn(Request) + Clone + Send + 'static,
) -> anyhow::Error {
    let mut ends: Vec<Instant> = Vec::new();
    loop {
        let mut why = loop {
            match server.recv() {
                Ok(request) => answer(request),
                Err(error) => break anyhow!(error),
            }
        };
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
            ends.push(Instant::now());
            if ends.len() >= ENDS {
                eprintln!("argus: {ENDS} times in a minute no connection could be taken: {why}");
                return why;
            }
            eprintln!("argus: a connection could not be taken, Argus goes on: {why}");
            std::thread::sleep(PAUSE * (ends.len() as u32 - 1));
            match server_on(socket) {
                Ok(next) => break next,
                Err(error) => why = error,
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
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
            let why = serve(server_on(&its).unwrap(), &its, answer);
            let _ = ended.send(why.to_string());
        });
        (socket, address, end)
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
