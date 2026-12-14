use super::*;

pub(super) fn loopback() -> SocketAddr {
    "127.0.0.1:0".parse().expect("a loopback address")
}

/// Start a real broker on an ephemeral loopback port.
pub(super) async fn start_broker() -> String {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        axum::serve(listener, Broker::new().router())
            .await
            .expect("the test broker serves");
    });
    format!("http://{address}")
}

/// A broker that answers `POST /register` (so a session can join) and
/// never answers anything else. It holds the connection open, so a lookup
/// times out at its transport bound instead of being refused.
pub(super) async fn start_stalling_broker() -> String {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0u8; 4096];
                let header_end = loop {
                    let read = match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => read,
                    };
                    request.extend_from_slice(&buffer[..read]);
                    if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                        break end + 4;
                    }
                };
                let head = String::from_utf8_lossy(&request[..header_end]).to_ascii_lowercase();
                let content_length = head
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("content-length:")
                            .and_then(|value| value.trim().parse::<usize>().ok())
                    })
                    .unwrap_or(0);
                while request.len() < header_end + content_length {
                    let read = match stream.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => read,
                    };
                    request.extend_from_slice(&buffer[..read]);
                }
                if request.starts_with(b"POST /register ") {
                    let _ = stream
                        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                        .await;
                } else {
                    // Never answer. Holding the stream open is what makes
                    // the client's own bound the only way out.
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            });
        }
    });
    format!("http://{address}")
}

/// Start a real relay on an ephemeral loopback port.
pub(super) async fn start_relay() -> SocketAddr {
    let server = RelayServer::bind(loopback(), Duration::from_secs(5))
        .await
        .expect("a relay");
    let address = server.local_addr();
    tokio::spawn(async move { server.run().await });
    address
}

/// An address that refuses connections: bound once, then closed.
pub(super) async fn start_dead_relay() -> SocketAddr {
    let listener = TcpListener::bind(loopback())
        .await
        .expect("a loopback listener");
    let address = listener.local_addr().expect("the bound address");
    drop(listener);
    address
}
