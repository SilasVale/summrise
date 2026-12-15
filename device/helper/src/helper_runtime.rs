//! Registration ownership for the native helper: one token/listener pair, replaced on token rotation.
use std::io;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, MutexGuard,
};
use std::time::Duration;

/// Take the registration lock, recovering from a poison instead of panicking.
///
/// The guarded value is only the current `(token, listener)` pair: a panic elsewhere cannot leave
/// it in a state that is unsafe to read or replace, and refusing to register forever because some
/// other thread panicked would hide the helper from the device. The one invariant is that the
/// listener in the slot is the one being registered, and taking or clearing the slot preserves it.
fn lock_current(
    current: &Mutex<Option<(String, crate::helper::Server)>>,
) -> MutexGuard<'_, Option<(String, crate::helper::Server)>> {
    current
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub struct RegistrationConfig {
    pub token_file: PathBuf,
    pub device_addr: String,
    pub interval: Duration,
}
impl RegistrationConfig {
    pub fn production() -> Self {
        Self {
            token_file: crate::helper::token_path(),
            device_addr: crate::helper::device().to_owned(),
            interval: Duration::from_secs(30),
        }
    }
}
pub struct Registration {
    stopping: Arc<AtomicBool>,
    current: Arc<Mutex<Option<(String, crate::helper::Server)>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Registration {
    pub fn start(config: RegistrationConfig) -> io::Result<Self> {
        let stopping = Arc::new(AtomicBool::new(false));
        let current = Arc::new(Mutex::new(None::<(String, crate::helper::Server)>));
        let stop = stopping.clone();
        let state = current.clone();
        let worker = std::thread::Builder::new()
            .name("helper-registration".into())
            .spawn(move || {
                let mut last_error: Option<String> = None;
                while !stop.load(Ordering::SeqCst) {
                    // Read exactly this context's token. A temporary read failure retains the old listener.
                    if let Some(token) = std::fs::read_to_string(&config.token_file)
                        .ok()
                        .map(|t| t.trim().to_owned())
                        .filter(|t| !t.is_empty())
                    {
                        let endpoint = {
                            let mut current = lock_current(&state);
                            if stop.load(Ordering::SeqCst) {
                                break;
                            }
                            if !current.as_ref().is_some_and(|(known, _)| known == &token) {
                                *current = crate::helper::Server::start(token.clone())
                                    .ok()
                                    .map(|s| (token.clone(), s));
                            }
                            current
                                .as_ref()
                                .map(|(token, server)| (token.clone(), server.port()))
                        };
                        if let Some((token, port)) = endpoint {
                            // Pending network I/O never holds listener ownership or the stop lock.
                            let failure = crate::helper::register(
                                &config.device_addr,
                                &token,
                                port,
                                std::process::id(),
                            )
                            .err()
                            .map(|e| e.to_string());
                            if failure != last_error {
                                match &failure {
                                    Some(reason) => crate::note(&format!(
                                        "helper registration: unavailable ({reason})"
                                    )),
                                    None => crate::note("helper registration: accepted"),
                                }
                                last_error = failure;
                            }
                        }
                    }
                    if !stop.load(Ordering::SeqCst) {
                        std::thread::park_timeout(config.interval);
                    }
                }
            })?;
        Ok(Self {
            stopping,
            current,
            thread: Some(worker),
        })
    }
    // `Drop` releases the registration; a caller that wants the release to be explicit calls `stop`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn stop(self) {
        drop(self);
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::SeqCst);
        lock_current(&self.current).take();
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn private_root(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("summrise-runtime-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }
    fn registrar(listener: TcpListener) -> mpsc::Receiver<(String, u16, u32)> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                stream
                    .set_read_timeout(Some(Duration::from_secs(2)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buf = [0; 2048];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    if n == 0 {
                        return;
                    }
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        if serde_json::from_slice::<serde_json::Value>(&bytes[end + 4..]).is_ok() {
                            break;
                        }
                    }
                }
                let text = String::from_utf8(bytes).unwrap();
                assert!(text.starts_with("POST /helper HTTP/1.1\r\n"));
                let token = text
                    .lines()
                    .find_map(|l| l.strip_prefix("Authorization: Bearer "))
                    .unwrap()
                    .to_string();
                let body: serde_json::Value =
                    serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap()).unwrap();
                let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
                if tx
                    .send((
                        token,
                        body["port"].as_u64().unwrap() as u16,
                        body["pid"].as_u64().unwrap() as u32,
                    ))
                    .is_err()
                {
                    return;
                }
            }
        });
        rx
    }
    fn auth(port: u16, token: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        write!(stream, "POST /launch HTTP/1.1\r\nAuthorization: Bearer {token}\r\nContent-Length: 1\r\nConnection: close\r\n\r\n!").unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).unwrap();
        text
    }
    fn closed(port: u16) {
        let end = Instant::now() + Duration::from_secs(6);
        while TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(
                Instant::now() < end,
                "retired listener {port} is still open"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    #[test]
    fn late_runtime_and_rotated_token_replace_listener() {
        let root = private_root("rotate");
        let token_file = root.join("token.fixture");
        std::fs::write(&token_file, "fixture-A").unwrap();
        let reserved = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = reserved.local_addr().unwrap();
        drop(reserved);
        let registration = Registration::start(RegistrationConfig {
            token_file: token_file.clone(),
            device_addr: addr.to_string(),
            interval: Duration::from_millis(40),
        })
        .unwrap();
        std::thread::sleep(Duration::from_millis(150));
        let rx = registrar(TcpListener::bind(addr).unwrap());
        let (a, old, pid) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(a, "fixture-A");
        assert_eq!(pid, std::process::id());
        assert!(auth(old, "fixture-A").starts_with("HTTP/1.1 400"));
        std::fs::write(&token_file, "fixture-B").unwrap();
        let (new, new_pid) = loop {
            let (token, port, pid) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
            if token == "fixture-B" {
                break (port, pid);
            }
        };
        assert_eq!(new_pid, pid);
        assert_ne!(new, old);
        assert!(auth(new, "fixture-A").starts_with("HTTP/1.1 401"));
        assert!(auth(new, "fixture-B").starts_with("HTTP/1.1 400"));
        closed(old);
        registration.stop();
        closed(new);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn stop_and_missing_token_preserve_contract() {
        let root = private_root("missing");
        let token_file = root.join("token.fixture");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let rx = registrar(listener);
        let registration = Registration::start(RegistrationConfig {
            token_file: token_file.clone(),
            device_addr: addr,
            interval: Duration::from_millis(40),
        })
        .unwrap();
        assert!(
            rx.recv_timeout(Duration::from_millis(150)).is_err(),
            "missing private token must not read production credentials"
        );
        std::fs::write(&token_file, "private-only").unwrap();
        let (_, port, _) = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        std::fs::remove_file(token_file).unwrap();
        std::thread::sleep(Duration::from_millis(150));
        assert!(auth(port, "private-only").starts_with("HTTP/1.1 400"));
        registration.stop();
        closed(port);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn poisoned_registration_lock_is_recovered_by_worker_and_drop() {
        let root = private_root("poison");
        let token_file = root.join("token.fixture");
        std::fs::write(&token_file, "fixture-poison").unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let _rx = registrar(listener);
        let registration = Registration::start(RegistrationConfig {
            token_file,
            device_addr: addr,
            interval: Duration::from_millis(40),
        })
        .unwrap();
        // Let the worker take the lock at least once, then poison it from another thread.
        std::thread::sleep(Duration::from_millis(150));
        let current = registration.current.clone();
        assert!(std::thread::spawn(move || {
            let _guard = current.lock().unwrap();
            panic!("poison the registration mutex on purpose");
        })
        .join()
        .is_err());
        std::thread::sleep(Duration::from_millis(200));
        // The worker must recover and keep running instead of panicking on the next lock.
        assert!(
            !registration.thread.as_ref().unwrap().is_finished(),
            "the registration worker must recover from a poisoned mutex"
        );
        // Drop takes the same lock; it must recover too rather than panic.
        drop(registration);
        std::fs::remove_dir_all(root).unwrap();
    }
}
