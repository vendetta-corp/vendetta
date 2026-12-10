//! A loopback HTTP server for a platform's tests: each request goes to a
//! handler, which answers it with a [`Reply`]; every request is kept for the
//! test to read ([`Server::requests`]).

use serde_json::Value;
use std::{
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use vendetta_media::MAX_IMAGE_BYTES;

/// One request as the server read it.
pub struct Request {
    pub method: String,
    pub path: String,
    /// The request line and headers, as sent.
    pub headers: String,
    pub body: Vec<u8>,
}

impl Request {
    /// The body as JSON; null when it is not.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
}

/// What the server answers a request with.
pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
    pub mime: &'static str,
    /// Extra header lines, each ending in `\r\n`.
    pub headers: String,
    /// Close the connection without answering.
    pub disconnect: bool,
    /// Wait this long before answering, unless the server stops first.
    pub delay: Duration,
    /// Send the body as one chunk of a chunked reply.
    pub chunked: bool,
    /// Set as the request is answered.
    pub stop: Option<Arc<AtomicBool>>,
}

impl Reply {
    /// 200 with `value`.
    pub fn json(value: Value) -> Self {
        Self {
            status: 200,
            body: serde_json::to_vec(&value).unwrap(),
            mime: "application/json",
            headers: String::new(),
            disconnect: false,
            delay: Duration::ZERO,
            chunked: false,
            stop: None,
        }
    }

    /// 200 with `bytes` of type `mime`.
    pub fn bytes(bytes: Vec<u8>, mime: &'static str) -> Self {
        Self {
            body: bytes,
            mime,
            ..Self::json(Value::Null)
        }
    }
}

/// The server, stopped when dropped.
pub struct Server {
    pub endpoint: String,
    requests: mpsc::Receiver<Request>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Server {
    pub fn new(mut handler: impl FnMut(&Request) -> Reply + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        let (sender, requests) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stopping = stop.clone();
        let worker = vendetta_instance::spawn(move || {
            while !stopping.load(Ordering::Relaxed) {
                let (mut stream, _) = match listener.accept() {
                    Ok(connection) => connection,
                    Err(error) if error.kind() == ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(2));
                        continue;
                    }
                    Err(_) => return,
                };
                // macOS hands on the listener's nonblocking mode.
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let Some(request) = read_request(&mut stream) else {
                    continue;
                };
                let reply = handler(&request);
                let _ = sender.send(request);
                if let Some(stop) = &reply.stop {
                    stop.store(true, Ordering::Relaxed);
                }
                if reply.disconnect {
                    continue;
                }
                let until = Instant::now() + reply.delay;
                while Instant::now() < until && !stopping.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(2));
                }
                if stopping.load(Ordering::Relaxed) {
                    return;
                }
                let length = if reply.chunked {
                    String::from("Transfer-Encoding: chunked\r\n")
                } else {
                    format!("Content-Length: {}\r\n", reply.body.len())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {} Test\r\nContent-Type: {}\r\n{length}{}Connection: close\r\n\r\n",
                    reply.status, reply.mime, reply.headers
                );
                if reply.chunked {
                    let _ = write!(stream, "{:x}\r\n", reply.body.len());
                    let _ = stream.write_all(&reply.body);
                    let _ = stream.write_all(b"\r\n0\r\n\r\n");
                } else {
                    let _ = stream.write_all(&reply.body);
                }
            }
        });
        Self {
            endpoint,
            requests,
            stop,
            worker: Some(worker),
        }
    }

    /// The requests read since the last call.
    pub fn requests(&self) -> Vec<Request> {
        self.requests.try_iter().collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.worker.take().unwrap().join().unwrap();
    }
}

fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let mut bytes = Vec::new();
    while !bytes.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        stream.read_exact(&mut byte).ok()?;
        bytes.push(byte[0]);
        if bytes.len() > 16 * 1024 {
            return None;
        }
    }
    let headers = String::from_utf8(bytes).ok()?;
    let mut line = headers.lines().next()?.split_whitespace();
    let method = line.next()?.to_owned();
    let path = line.next()?.to_owned();
    let size = headers
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    if size > MAX_IMAGE_BYTES + 16 * 1024 {
        return None;
    }
    let mut body = vec![0; size];
    stream.read_exact(&mut body).ok()?;
    Some(Request {
        method,
        path,
        headers,
        body,
    })
}
