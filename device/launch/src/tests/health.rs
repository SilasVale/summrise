use super::*;

#[test]
fn health_json_proves_the_expected_build() {
    let response = health_response("2.0.4", 4321);
    let document = parse_health_response(response.as_bytes(), "2.0.4", 4321).expect("healthy");
    assert_eq!(document.status, "ok");
    assert_eq!(document.version, "2.0.4");
    assert_eq!(document.pid, 4321);
}

#[test]
fn health_json_with_the_wrong_version_is_not_proof() {
    let response = health_response("2.0.3", 4321);
    match parse_health_response(response.as_bytes(), "2.0.4", 4321) {
        Err(HealthError::WrongVersion { expected, got }) => {
            assert_eq!(expected, "2.0.4");
            assert_eq!(got, "2.0.3");
        }
        other => panic!("expected WrongVersion, got {other:?}"),
    }
}

#[test]
fn health_json_with_the_wrong_pid_is_not_proof() {
    let response = health_response("2.0.4", 1111);
    match parse_health_response(response.as_bytes(), "2.0.4", 4321) {
        Err(HealthError::WrongPid { expected, got }) => {
            assert_eq!(expected, 4321);
            assert_eq!(got, 1111);
        }
        other => panic!("expected WrongPid, got {other:?}"),
    }
}

#[test]
fn health_json_with_a_non_ok_status_is_not_proof() {
    let body = r#"{"status":"degraded","version":"2.0.4","pid":1}"#;
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert!(matches!(
        parse_health_response(response.as_bytes(), "2.0.4", 1),
        Err(HealthError::NotOk(status)) if status == "degraded"
    ));
}

#[test]
fn a_non_200_health_answer_is_not_proof() {
    let body = r#"{"status":"ok","version":"2.0.4","pid":1}"#;
    let response = format!(
        "HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert!(matches!(
        parse_health_response(response.as_bytes(), "2.0.4", 1),
        Err(HealthError::Status(503))
    ));
}

#[test]
fn a_non_json_health_body_is_not_proof() {
    let body = "OK";
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    assert!(matches!(
        parse_health_response(response.as_bytes(), "2.0.4", 1),
        Err(HealthError::Malformed(_))
    ));
}

fn serve_health(responses: Vec<String>) -> (u16, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        for response in responses {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(_) => break,
            };
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (port, server)
}

#[test]
fn two_matching_health_answers_prove_the_build() {
    let (port, server) = serve_health(vec![
        health_response("2.0.4", 4321),
        health_response("2.0.4", 4321),
    ]);
    assert!(wait_healthy(
        port,
        "2.0.4",
        4321,
        Duration::from_secs(2),
        || false
    ));
    server.join().unwrap();
}

#[test]
fn one_health_answer_is_not_two_consecutive_probes() {
    let (port, server) = serve_health(vec![health_response("2.0.4", 4321)]);
    assert!(
        !wait_healthy(port, "2.0.4", 4321, Duration::from_millis(700), || false),
        "a single 200 must not satisfy the two-probe requirement"
    );
    server.join().unwrap();
}

#[test]
fn a_stop_interrupts_the_health_wait() {
    // Port 1 never answers; the stop must end the wait without spending its ten seconds.
    let started = Instant::now();
    assert!(!wait_healthy(
        1,
        "2.0.4",
        4321,
        Duration::from_secs(10),
        || true
    ));
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the stop returned in {:?}",
        started.elapsed()
    );
}

#[test]
fn health_answers_from_the_wrong_build_never_pass() {
    let (port, server) = serve_health(vec![
        health_response("2.0.3", 4321),
        health_response("2.0.3", 4321),
    ]);
    assert!(!wait_healthy(
        port,
        "2.0.4",
        4321,
        Duration::from_millis(700),
        || false
    ));
    server.join().unwrap();
}

#[test]
fn the_install_token_is_64_hex_characters_and_a_newline() {
    let zeroes = token_text(&[0u8; TOKEN_BYTES]);
    assert_eq!(
        zeroes.len(),
        65,
        "32 bytes become 64 hex characters plus a newline"
    );
    assert_eq!(zeroes, format!("{}\n", "0".repeat(64)));
    assert_eq!(zeroes.as_bytes()[64], b'\n');
    assert!(zeroes.as_bytes()[..64]
        .iter()
        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));

    let mut bytes = [0u8; TOKEN_BYTES];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(7).wrapping_add(1);
    }
    let text = token_text(&bytes);
    assert_eq!(text.len(), 65);
    assert!(
        text[..64].bytes().all(|byte| byte.is_ascii_hexdigit()),
        "the token is lower-hex: {text:?}"
    );
    assert!(text.ends_with('\n'));
}

#[test]
fn the_install_token_is_minted_only_when_absent() {
    assert_eq!(token_action(false), TokenAction::Create);
    assert_eq!(
        token_action(true),
        TokenAction::Keep,
        "an existing token must not be rewritten (the installer is idempotent)"
    );
}
