//! A small release server: the lane fetches over real HTTP, so the test serves over real HTTP.

use super::*;

/// One path and its bytes. The content type is part of the response because a document and a binary
/// are different things; the downloader itself does not read it.
pub(crate) struct ReleaseRoute {
    pub(crate) path: &'static str,
    pub(crate) content_type: &'static str,
    pub(crate) body: Vec<u8>,
}

/// A loopback HTTP/1.1 server for one test phase.
///
/// It binds `127.0.0.1:0`, so parallel tests never collide, and the base URL is handed to `routes`
/// before the thread starts: a release document names its artifact as an absolute URL on this same
/// origin, which is exactly the shape a device fetches from a CDN. One request per connection
/// (`Connection: close`) is all `reqwest` needs here, and the thread is joined in `Drop` — a panic
/// above still stops it.
pub(crate) struct ReleaseServer {
    pub(crate) port: u16,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) thread: Option<std::thread::JoinHandle<()>>,
}

impl ReleaseServer {
    pub(crate) fn start<F>(routes: F) -> ReleaseServer
    where
        F: FnOnce(&str) -> Vec<ReleaseRoute>,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .expect("bind the release server to a loopback port");
        listener
            .set_nonblocking(true)
            .expect("poll the release server's listener");
        let port = listener
            .local_addr()
            .expect("the release server's port is known")
            .port();
        let routes = routes(&format!("http://127.0.0.1:{port}"));
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !server_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => serve_release_request(stream, &routes),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        ReleaseServer {
            port,
            stop,
            thread: Some(thread),
        }
    }

    pub(crate) fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }
}

impl Drop for ReleaseServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Read one request head, answer it, and close. A write that fails is a client that already went
/// away; that is not the server's failure to report.
pub(crate) fn serve_release_request(mut stream: TcpStream, routes: &[ReleaseRoute]) {
    // `reqwest` connects with a blocking socket assumption; make sure a nonblocking listener did
    // not hand one down on a platform where the mode is inherited.
    let _ = stream.set_nonblocking(false);
    if stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .is_err()
        || stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .is_err()
    {
        return;
    }

    let mut request = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            break;
        }
        if request.len() > 16 * 1024 {
            return;
        }
        match stream.read(&mut buffer) {
            Ok(0) => return,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }

    let text = String::from_utf8_lossy(&request);
    let target = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("");
    let path = target.split('?').next().unwrap_or(target);
    let (status, content_type, body) = match routes.iter().find(|route| route.path == path) {
        Some(route) => ("200 OK", route.content_type, route.body.as_slice()),
        None => ("404 Not Found", "text/plain", b"not found".as_slice()),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}
