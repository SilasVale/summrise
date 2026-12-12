//! Shared fixtures for the browser tests, moved out of `browser::tests` as a pure move.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::test_support::TempDir;

use super::*;

pub(super) const FIRST_TITLE: &str = "SUMMRISE_CDP_OK";
pub(super) const SECOND_TITLE: &str = "SUMMRISE_CDP_SECOND";

pub(super) fn data_url(title: &str) -> String {
    format!("data:text/html,<title>{title}</title>")
}

/// A temp directory and a registry that will run `chrome`, or `None` after a visible skip.
pub(super) fn fixture(label: &str) -> Option<(TempDir, PathBuf, BrowserRegistry)> {
    let chrome = chrome_or_skip()?;
    let dir = TempDir::new(label);
    let data = dir.join("data");
    fs::create_dir_all(&data).expect("the data directory is creatable");
    let registry = BrowserRegistry::with_chrome(&data, chrome);
    Some((dir, data, registry))
}

/// The pids whose command line names this profile: Chrome's children inherit the flag.
pub(super) fn processes_with_profile(profile: &Path) -> Vec<u32> {
    let needle = profile.to_string_lossy().into_owned();
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return found;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == std::process::id() {
            continue;
        }
        let Ok(cmdline) = fs::read(entry.path().join("cmdline")) else {
            continue;
        };
        if String::from_utf8_lossy(&cmdline).contains(&needle) {
            found.push(pid);
        }
    }
    found
}

/// Wait for every process named by `profile` to be gone; returns what is left after the bound.
pub(super) async fn leftover_chrome(profile: &Path) -> Vec<u32> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let left = processes_with_profile(profile);
        if left.is_empty() || Instant::now() >= deadline {
            return left;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The number of `page` targets Chrome currently lists.
pub(super) async fn page_count(registry: &BrowserRegistry) -> usize {
    registry
        .list()
        .await
        .expect("the list reads")
        .iter()
        .filter(|target| target.kind == "page")
        .count()
}

/// Wait until Chrome lists `expected` pages; the target list lags a close by a moment.
pub(super) async fn pages_settle(registry: &BrowserRegistry, expected: usize) -> usize {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let pages = page_count(registry).await;
        if pages == expected || Instant::now() >= deadline {
            return pages;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

/// Serve one page whose parser blocks on a slow script, with the title after that script.
///
/// The title is deliberately after the script: at commit the parser has not reached it, so a
/// tool that returns at the commit gives the caller an empty title. This is the state the
/// Windows lane saw; the 600 ms script keeps it observable for long enough on any host.
pub(super) async fn slow_parsing_page() -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("the page server binds");
    let port = listener
        .local_addr()
        .expect("the page server is bound")
        .port();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                let read = socket.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]);
                let path = request
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/");
                let (body, content_type) = if path == "/slow.js" {
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    ("/* slow */", "application/javascript")
                } else {
                    (
                        "<script src=\"/slow.js\"></script><title>SUMMRISE_CDP_SLOW</title>",
                        "text/html",
                    )
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    port
}

/// The argument the fake-chrome probe passes; the generated script exits before its body.
pub(super) const FAKE_CHROME_PROBE: &str = "--summrise-probe";

/// An executable shell script standing in for Chrome.
pub(super) fn fake_chrome(dir: &TempDir, body: &str) -> PathBuf {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    let path = dir.join("fake-chrome");
    // The generated script exits before its body when probed, so the helper can exec it here
    // without running the scenario (writing the counter, sleeping, exiting 7, ...).
    let script =
        format!("#!/bin/sh\nif [ \"$1\" = \"{FAKE_CHROME_PROBE}\" ]; then exit 0; fi\n{body}\n");
    {
        let mut file = fs::File::create(&path).expect("the fake chrome is creatable");
        file.write_all(script.as_bytes())
            .expect("the fake chrome is written");
        file.flush().expect("the fake chrome is flushed");
        file.sync_all().expect("the fake chrome reaches the disk");
        // The handle is dropped here, before anything execs the file. A write handle still
        // open anywhere is what Linux reports as ETXTBSY at exec time.
    }
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
        .expect("the fake chrome is executable");

    // Even with the handle closed, a loaded runner can still report ETXTBSY (a forked child
    // may have inherited a write handle). Probe the program until the kernel accepts it; the
    // probe argument makes the script exit without its body. A genuinely broken fake (no
    // interpreter, no execute bit) fails here with its own error.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match Command::new(&path).arg(FAKE_CHROME_PROBE).status() {
            Ok(_) => break,
            Err(error) if executable_busy(&error) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => panic!("the fake chrome cannot be executed: {error}"),
        }
    }
    path
}

/// Whether an exec failed because the file still had a write handle (Linux ETXTBSY).
pub(super) fn executable_busy(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::ExecutableFileBusy || error.raw_os_error() == Some(26)
}
