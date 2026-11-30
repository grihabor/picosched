//! Minimal synchronous HTTP/1.1 server over a Unix domain socket.
//!
//! The accept loop and socket handling are hand-rolled; request parsing
//! is delegated to the `httparse` crate. One thread per connection.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::thread;

/// A parsed HTTP request we care about.
pub struct Request {
    pub method: String,
    pub path: String,
    pub body: Vec<u8>,
}

/// A response to write back.
pub struct Response {
    pub status: u16,
    pub reason: &'static str,
    pub content_type: &'static str,
    pub body: Vec<u8>,
}

impl Response {
    /// A JSON response. A trailing newline is appended for terminal-friendliness.
    pub fn json(status: u16, reason: &'static str, body: String) -> Self {
        let mut body = body.into_bytes();
        body.push(b'\n');
        Response {
            status,
            reason,
            content_type: "application/json",
            body,
        }
    }

    /// A raw text/plain response. The body is sent verbatim (binary-safe).
    pub fn text(status: u16, reason: &'static str, body: Vec<u8>) -> Self {
        Response {
            status,
            reason,
            content_type: "text/plain; charset=utf-8",
            body,
        }
    }
}

/// A streaming body: a closure handed the raw connection writer, free to keep
/// writing (and flushing) for as long as it likes before returning.
pub type StreamBody = Box<dyn FnOnce(&mut dyn Write) -> std::io::Result<()> + Send>;

/// What a handler produces: either a fully-buffered response or a stream that
/// is written incrementally until the handler decides to stop.
pub enum Reply {
    Buffered(Response),
    Stream(StreamBody),
}

impl From<Response> for Reply {
    fn from(r: Response) -> Self {
        Reply::Buffered(r)
    }
}

/// Start the accept loop. `handler` is invoked for every request and must
/// be `Send + Sync` so it can be shared across connection threads.
pub fn serve<H>(listener: UnixListener, handler: H) -> !
where
    H: Fn(&Request) -> Reply + Send + Sync + 'static,
{
    let handler = std::sync::Arc::new(handler);
    loop {
        match listener.accept() {
            Ok((stream, _addr)) => {
                let handler = handler.clone();
                thread::spawn(move || {
                    if let Err(e) = handle_connection(stream, &*handler) {
                        eprintln!("picosched: connection error: {e}");
                    }
                });
            }
            Err(e) => eprintln!("picosched: accept error: {e}"),
        }
    }
}

fn handle_connection<H>(mut stream: UnixStream, handler: &H) -> std::io::Result<()>
where
    H: Fn(&Request) -> Reply,
{
    let request = match read_request(&mut stream)? {
        Some(req) => req,
        None => {
            // Malformed request: send 400 and close.
            write_response(
                &mut stream,
                &Response::json(400, "Bad Request", "{\"error\":\"bad request\"}".into()),
            )?;
            return Ok(());
        }
    };

    match handler(&request) {
        Reply::Buffered(response) => write_response(&mut stream, &response),
        Reply::Stream(body) => write_stream(&mut stream, body),
    }
}

/// Stream a response with no Content-Length: send the head, then let the body
/// closure write bytes until it finishes, and close the connection (HTTP/1.0
/// style framing, which `curl --no-buffer` consumes incrementally).
fn write_stream(stream: &mut UnixStream, body: StreamBody) -> std::io::Result<()> {
    let head = "HTTP/1.1 200 OK\r\n\
                Content-Type: text/plain; charset=utf-8\r\n\
                Connection: close\r\n\r\n";
    stream.write_all(head.as_bytes())?;
    stream.flush()?;
    body(stream)
}

/// Read headers until CRLFCRLF, then read the body based on Content-Length.
fn read_request(stream: &mut UnixStream) -> std::io::Result<Option<Request>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];

    // Read until we have the full header block.
    let header_end = loop {
        if let Some(pos) = find_header_end(&buf) {
            break pos;
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            // Connection closed before full headers.
            return Ok(None);
        }
        buf.extend_from_slice(&chunk[..n]);
        // Guard against unbounded header growth.
        if buf.len() > 64 * 1024 {
            return Ok(None);
        }
    };

    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut req = httparse::Request::new(&mut headers);
    let parsed = match req.parse(&buf) {
        Ok(httparse::Status::Complete(n)) => n,
        _ => return Ok(None),
    };

    let method = match req.method {
        Some(m) => m.to_string(),
        None => return Ok(None),
    };
    let path = match req.path {
        Some(p) => p.to_string(),
        None => return Ok(None),
    };

    let content_length = req
        .headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-length"))
        .and_then(|h| std::str::from_utf8(h.value).ok())
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);

    // `parsed` == `header_end`; body is whatever follows.
    debug_assert_eq!(parsed, header_end);
    let mut body = buf[parsed..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    Ok(Some(Request { method, path, body }))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn write_response(stream: &mut UnixStream, resp: &Response) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        resp.reason,
        resp.content_type,
        resp.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&resp.body)?;
    stream.flush()
}
