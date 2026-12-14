//! The product install service: token minting, protected ACLs, and the supervised app.

use super::*;

/// A loopback console that answers `POST /devices` with the id the device just signed with.
///
/// C1's Windows half needs a real enrollment: that mode is what mints `<data>/identity.key` and
/// `<data>/console-token.json`, and the test asserts the DACL of both against the shipped writer. The
/// token is fixture text, not a secret; the endpoint stops in `Drop` even when an assertion panics.
struct EnrollmentConsole {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl EnrollmentConsole {
    fn start() -> EnrollmentConsole {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .expect("bind the enrollment console to a loopback port");
        listener
            .set_nonblocking(true)
            .expect("poll the enrollment console's listener");
        let port = listener
            .local_addr()
            .expect("the enrollment console's port is known")
            .port();
        let stop = Arc::new(AtomicBool::new(false));
        let server_stop = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            while !server_stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => serve_enrollment(stream),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        EnrollmentConsole {
            port,
            stop,
            thread: Some(thread),
        }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }
}

impl Drop for EnrollmentConsole {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Read one registration request and answer with its own id and a 64-hex fixture token.
fn serve_enrollment(mut stream: TcpStream) {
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
        if request.len() > 64 * 1024 {
            return;
        }
        match stream.read(&mut buffer) {
            Ok(0) => return,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }

    let head_end = request
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("the header terminator was just found")
        + 4;
    let head = String::from_utf8_lossy(&request[..head_end]).into_owned();
    let content_length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    while request.len() < head_end + content_length {
        match stream.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => request.extend_from_slice(&buffer[..read]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return,
        }
    }
    let body = &request[head_end..request.len().min(head_end + content_length)];
    let id = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|body| body["id"].as_str().map(str::to_owned));
    let (status, response) = match id {
        Some(id) => (
            "200 OK",
            json!({"id": id, "token": "1".repeat(64)}).to_string(),
        ),
        None => (
            "400 Bad Request",
            json!({"error": "invalid_id"}).to_string(),
        ),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n",
        response.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

/// The `icacls` reading of a protected path: SYSTEM and BUILTIN\Administrators have full control and
/// BUILTIN\Users is absent. A directory's inheritable ACEs print as `(OI)(CI)(F)`, so `(F)` is the
/// assertion rather than the exact text between the colon and the rights.
fn assert_protected_acl(path: &Path) {
    let output = Command::new("icacls")
        .arg(path)
        .output()
        .expect("icacls is an OS program");
    assert!(
        output.status.success(),
        "icacls {} failed: {}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        !text.to_ascii_lowercase().contains("builtin\\users"),
        "{} grants BUILTIN\\Users:\n{text}",
        path.display()
    );
    for principal in ["SYSTEM:", "BUILTIN\\Administrators:"] {
        let line = text
            .lines()
            .find(|line| line.contains(principal))
            .unwrap_or_else(|| panic!("{} has no {principal} entry:\n{text}", path.display()));
        assert!(
            line.contains("(F)"),
            "{}'s {principal} entry is not full control: {line}",
            path.display()
        );
    }
}

/// The product installer mints `<data>/token` once (review I9) and configures the SCM failure
/// actions (I4).
///
/// C1 is asserted on the same tree: enrollment writes `identity.key` and `console-token.json`, the
/// installer writes `token` and hardens `<data>`, and all four descriptors are read back — both by
/// `summrise_winsec` and by `icacls`, the operator-facing reader.
///
/// This owns the real `SummriseLaunch` service for a moment — the same elevation the SCM test
/// needs. `#[ignore]` and an explicit CI step, because a workspace run must not count a skipped
/// product installer as a pass (I8).
#[test]
#[ignore = "owns the real SummriseLaunch service; run elevated by exact name with --ignored"]
fn the_install_service_mints_the_install_token_once() {
    let dir = TempDir::new("install-token");
    let install = dir.join("install");
    let data = dir.join("data");
    fs::create_dir_all(&install).expect("create the install directory");
    fs::create_dir_all(&data).expect("create the data directory");

    // A current generation so a successfully started supervisor has an app to supervise. The
    // token, not the app, is the fact under test.
    let device = device_exe();
    fs::create_dir_all(baseline_exe(&install).parent().expect("baseline parent"))
        .expect("create the current generation directory");
    fs::copy(&device, baseline_exe(&install)).expect("copy the baseline");
    let sha = sha256_file(&baseline_exe(&install)).expect("hash the baseline");
    save_sidecar(
        &baseline_sidecar(&install),
        &signed_sidecar(BASELINE_VERSION, "stable", &sha),
    )
    .expect("write the signed baseline sidecar");
    fs::copy(&device, app_exe(&install)).expect("install the app binary");

    // C1: a real enrollment creates the identity and the console token, with the directory protected
    // before either is written. The installer below then mints the third credential in the same tree.
    let console = EnrollmentConsole::start();
    let enrolled = Command::new(device_exe())
        .arg("--enroll")
        .arg(console.url())
        .arg("a".repeat(64))
        .arg("--data")
        .arg(&data)
        .stdin(Stdio::null())
        .output()
        .expect("run the device's enrollment mode");
    assert!(
        enrolled.status.success(),
        "--enroll failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&enrolled.stdout),
        String::from_utf8_lossy(&enrolled.stderr)
    );
    let identity = data.join("identity.key");
    let console_token = data.join("console-token.json");
    assert!(
        identity.is_file(),
        "enrollment mints {}",
        identity.display()
    );
    assert!(
        console_token.is_file(),
        "enrollment writes {}",
        console_token.display()
    );

    let port = free_port();
    let _service = ProductService;
    // C3: the supervised app is armed through `<data>/console.json`; the service argv carries no
    // console fact because the SCM gives the installer no way to set its environment.
    let first = install_product_service(
        &install,
        &data,
        port,
        None,
        Some(("https://console.example.test", &console_token)),
    );
    assert!(
        first.status.success(),
        "--install-service failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&first.stdout),
        String::from_utf8_lossy(&first.stderr)
    );

    // I4/I8: the product installer, not `sc.exe`, configured the restart policy. `sc qfailure` is
    // the SCM's own reading of it; three restarts five seconds apart (and the one-hour reset).
    assert_failure_actions(SERVICE_NAME_FOR_PRODUCT, 3, 5000, 3600);

    // C3: the link lands beside the token, names the URL and token file the operator passed, and
    // the service argv names the same data directory the app will read it from.
    let link_path = data.join("console.json");
    let link: Value = serde_json::from_slice(&fs::read(&link_path).unwrap_or_else(|error| {
        panic!(
            "the installer did not write {}: {error}",
            link_path.display()
        )
    }))
    .expect("the console link is JSON");
    assert_eq!(link["url"], "https://console.example.test");
    assert_eq!(
        Path::new(link["token_file"].as_str().expect("token_file is a string")),
        console_token.as_path(),
        "the persisted token path is the absolute file the operator named"
    );
    let link_before = fs::read(&link_path).expect("read the console link");
    let command_line = service_command_line(SERVICE_NAME_FOR_PRODUCT);
    assert!(
        command_line.contains("--data") && command_line.contains(&data.display().to_string()),
        "the service argv must name the data directory the console link lives in: {command_line}"
    );
    assert!(
        command_line.contains(&format!("--port {port}")),
        "the service argv names the port the installer was given: {command_line}"
    );

    let token_path = install_token(&data);
    let first_bytes = fs::read(&token_path).unwrap_or_else(|error| {
        panic!(
            "the installer did not create {}: {error}",
            token_path.display()
        )
    });
    assert_eq!(
        first_bytes.len(),
        65,
        "the token is 32 bytes as 64 hex characters plus a newline: {:?}",
        String::from_utf8_lossy(&first_bytes)
    );
    assert!(
        first_bytes[..64]
            .iter()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()),
        "the token is lower-hex: {:?}",
        String::from_utf8_lossy(&first_bytes)
    );
    assert_eq!(first_bytes[64], b'\n', "the token ends with one newline");

    // C1: the directory and all three credentials are readable by SYSTEM and Administrators only.
    // The safe API's read-back and `icacls` (what an operator sees) are both asserted.
    for path in [&data, &identity, &token_path, &console_token] {
        summrise_winsec::verify(path)
            .unwrap_or_else(|error| panic!("{} is not protected: {error}", path.display()));
        assert_protected_acl(path);
    }

    // The read-back refuses a copy that was written without protection — the restored-backup or
    // hand-copied case the guard exists for. The copy is a fresh file under the test root, so it
    // inherits that directory's DACL rather than the protected file's.
    let unprotected = dir.join("console-token.unprotected.json");
    fs::write(
        &unprotected,
        fs::read(&console_token).expect("the protected token is readable"),
    )
    .expect("the unprotected copy is written");
    let refusal = summrise_winsec::verify(&unprotected)
        .expect_err("a copy without the protected DACL is refused");
    assert!(
        refusal.contains(&unprotected.display().to_string()),
        "the refusal names the path: {refusal}"
    );

    // Idempotence: the bytes must be the same after a second install. The second run deliberately
    // omits the console flags: re-running the installer must not disarm a working link.
    let second = install_product_service(&install, &data, port, None, None);
    assert!(
        second.status.success(),
        "the second --install-service failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&second.stdout),
        String::from_utf8_lossy(&second.stderr)
    );
    assert_eq!(
        fs::read(&token_path).expect("read the token after the second install"),
        first_bytes,
        "an existing install token must be left byte-for-byte alone"
    );
    assert_eq!(
        fs::read(&link_path).expect("read the console link after the second install"),
        link_before,
        "a re-run without the console flags leaves an existing link in place"
    );
}
