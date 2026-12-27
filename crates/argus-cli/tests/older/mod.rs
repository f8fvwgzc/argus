//! A stand-in for a daemon from before a question.

use std::io::{BufRead, Read, Write};

/// The head of a request, after its body is read too: a connection that is
/// closed with something unread is reset, and the answer is lost with it.
fn whole_request(stream: &std::net::TcpStream) -> String {
    let mut from = std::io::BufReader::new(stream);
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") && from.read_line(&mut head).unwrap() > 0 {}
    let length = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse().unwrap())
    });
    from.read_exact(&mut vec![0; length.unwrap_or(0)]).unwrap();
    head
}

/// A daemon that names itself and answers every other question with `refusal`.
pub fn older_daemon(refusal: (&'static str, &'static str)) -> String {
    daemon_that_says(vec![refusal])
}

/// A daemon that names itself and answers the questions with `answers`, in this order, and those
/// after them with the last one.
pub fn daemon_that_says(answers: Vec<(&'static str, &'static str)>) -> String {
    program_that_says(r#"{"name":"argus","api":"/api"}"#, answers)
}

/// The same of any program, which answers with `health` when it is asked who it is.
pub fn program_that_says(health: &'static str, answers: Vec<(&'static str, &'static str)>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    // Ends with the test's process.
    std::thread::spawn(move || {
        let mut answers = answers.into_iter();
        let mut next = answers.next().unwrap();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let request = whole_request(&stream);
            let (status, body) = if request.starts_with("GET /health ") {
                ("200 OK", health)
            } else {
                let answer = next;
                next = answers.next().unwrap_or(answer);
                answer
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}
