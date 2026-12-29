//! A local HTTP server with canned replies, for tests.
//!
//! Tests that need real HTTP (redirects, timeouts, headers) run against this
//! server on the loopback interface, so none of them reaches the network. No
//! mock-HTTP crate is a dependency.
//!
//! [`serve`] and [`serve_times`] start a server with a function from the head of
//! a request to a [`Reply`]. Requests are answered one at a time, and their
//! heads can be read back from the returned channel.
//!
//! Unlike [`crate::test_utils`], this is also compiled for the unit tests that
//! run without the `test-utils` feature, those of [`crate::http`].

use std::{
    fmt::Write as _,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};

/// A canned response. `Content-Length` and `Connection: close` are added to its
/// headers.
#[derive(Debug)]
pub struct Reply {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: String,
    delay: Duration,
    sends_body: bool,
}

impl Reply {
    /// A response with a status such as `200 OK`, and no header.
    pub fn new(status: &'static str, body: impl Into<String>) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: body.into(),
            delay: Duration::ZERO,
            sends_body: true,
        }
    }

    /// Add a header.
    #[must_use]
    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    /// Wait before sending the response.
    #[must_use]
    pub fn delayed(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Announce the body in `Content-Length`, but close the connection without
    /// sending it.
    #[must_use]
    pub fn without_body(mut self) -> Self {
        self.sends_body = false;
        self
    }

    /// Send the response. Errors are ignored: a client that gave up is a part
    /// of some tests.
    fn send(&self, mut stream: TcpStream) {
        thread::sleep(self.delay);
        let mut response = format!(
            "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
            self.status,
            self.body.len()
        );
        for (name, value) in &self.headers {
            // Writing to a `String` does not fail.
            let _ = write!(response, "{name}: {value}\r\n");
        }
        response.push_str("\r\n");
        if self.sends_body {
            response.push_str(&self.body);
        }
        let _ = stream.write_all(response.as_bytes());
    }
}

/// Start a server that answers every request with `respond(head)`, until the
/// test process ends.
///
/// The head is the request line and the headers, with the names of the headers
/// in lower case and nothing else changed. Returns the base URL of the server
/// (`http://127.0.0.1:<port>`) and the heads it received, each sent before its
/// reply.
///
/// # Panics
///
/// If no local port can be opened, which fails the test.
pub fn serve<F>(respond: F) -> (String, Receiver<String>)
where
    F: Fn(&str) -> Reply + Send + 'static,
{
    serve_times(usize::MAX, respond)
}

/// [`serve`] for a number of requests. The server then stops, and refuses any
/// other one.
///
/// # Panics
///
/// See [`serve`].
pub fn serve_times<F>(requests: usize, respond: F) -> (String, Receiver<String>)
where
    F: Fn(&str) -> Reply + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        for stream in listener.incoming().take(requests) {
            let Ok(stream) = stream else { return };
            let head = read_head(&stream);
            let reply = respond(&head);
            // The test may not be interested in the requests.
            let _ = sender.send(head);
            reply.send(stream);
        }
    });
    (base, receiver)
}

/// The path, with its query, in the head of a request.
#[must_use]
pub fn request_path(head: &str) -> &str {
    head.split(' ').nth(1).unwrap_or_default()
}

/// Read a request up to the blank line that ends its head.
fn read_head(stream: &TcpStream) -> String {
    let mut reader = BufReader::new(stream);
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            return head;
        }
        match line.split_once(':') {
            // The first line is not a header, and its URL can hold a colon.
            Some((name, value)) if !head.is_empty() => {
                head.push_str(&name.to_ascii_lowercase());
                head.push(':');
                head.push_str(value);
            }
            _ => head.push_str(&line),
        }
    }
}
