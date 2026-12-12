//! CDP tool tests, moved out of `browser::tests` as a pure move.

use std::time::{Duration, Instant};

use serde_json::json;

use super::fixtures::*;
use super::*;

#[tokio::test]
async fn open_eval_navigate_screenshot_and_close_round_trip() {
    let _gate = launch_gate().await;
    let Some((_dir, data, registry)) = fixture("browser-round-trip") else {
        return;
    };

    let target = registry
        .open(&data_url(FIRST_TITLE))
        .await
        .expect("a data URL opens");
    assert!(
        registry
            .list()
            .await
            .expect("the list reads")
            .iter()
            .any(|entry| entry.id == target && entry.kind == "page"),
        "the opened tab is a listed page"
    );

    let title = registry
        .eval(&target, "document.title")
        .await
        .expect("the title evaluates");
    assert_eq!(title.kind, "string");
    assert_eq!(
        title.value,
        Some(json!(FIRST_TITLE)),
        "open waited for the load"
    );

    registry
        .navigate(&target, &data_url(SECOND_TITLE))
        .await
        .expect("the tab navigates");
    let title = registry
        .eval(&target, "document.title")
        .await
        .expect("the new title evaluates");
    assert_eq!(
        title.value,
        Some(json!(SECOND_TITLE)),
        "navigate waited for the second document"
    );

    let shot = registry
        .screenshot(&target)
        .await
        .expect("the tab is captured");
    assert!(
        shot.data.starts_with("iVBORw0KGgo"),
        "a base64 PNG starts with the PNG magic: {:?}",
        &shot.data[..shot.data.len().min(16)]
    );
    assert!(
        shot.bytes > 100,
        "a real screenshot is more than 100 bytes: {}",
        shot.bytes
    );

    let error = registry
        .eval(&target, "a_function_that_does_not_exist()")
        .await
        .expect_err("a thrown expression is a refusal");
    assert!(matches!(error, BrowserError::Eval { .. }), "{error:?}");

    let pages = page_count(&registry).await;
    let error = registry
        .open("http://[")
        .await
        .expect_err("Chrome refuses an invalid URL");
    assert!(matches!(error, BrowserError::Protocol { .. }), "{error:?}");
    assert_eq!(
        pages_settle(&registry, pages).await,
        pages,
        "an open whose load failed leaves no tab behind"
    );

    registry.close(&target).await.expect("the tab closes");
    assert_eq!(
        pages_settle(&registry, pages - 1).await,
        pages - 1,
        "a closed tab is not listed"
    );

    let error = registry
        .eval(&target, "document.title")
        .await
        .expect_err("a closed target is gone");
    assert!(matches!(error, BrowserError::UnknownTarget), "{error:?}");

    let error = registry
        .close("not-a-target")
        .await
        .expect_err("an unknown target cannot be closed");
    assert!(matches!(error, BrowserError::UnknownTarget), "{error:?}");

    assert!(registry.shutdown().await, "the browser was running");
    assert_eq!(
        leftover_chrome(&data.join("chrome-profile")).await,
        Vec::<u32>::new(),
        "shutdown leaves no chrome child behind"
    );
}

#[tokio::test]
async fn the_ninth_tab_is_refused() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-tabs-cap") else {
        return;
    };

    let mut pages = registry
        .list()
        .await
        .expect("the browser starts and lists")
        .iter()
        .filter(|target| target.kind == "page")
        .count();
    while pages < MAX_TABS {
        registry
            .open(&data_url(&format!("SUMMRISE_TAB_{pages}")))
            .await
            .unwrap_or_else(|error| panic!("tab {pages}: {error}"));
        pages += 1;
    }

    let error = registry
        .open(&data_url("SUMMRISE_TAB_ONE_TOO_MANY"))
        .await
        .expect_err("one tab over the cap is refused");
    assert!(
        matches!(error, BrowserError::TooManyTabs { max: MAX_TABS }),
        "{error:?}"
    );
    let pages = registry
        .list()
        .await
        .expect("the list reads")
        .iter()
        .filter(|target| target.kind == "page")
        .count();
    assert_eq!(pages, MAX_TABS, "a refused open creates no tab");

    registry.shutdown().await;
}

#[tokio::test]
async fn fragment_navigations_return_without_waiting_for_a_load_event() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-fragment") else {
        return;
    };
    let base = data_url("SUMMRISE_FRAGMENT");
    let target = registry.open(&base).await.expect("the document opens");

    for hash in ["#one", "#two"] {
        let started = Instant::now();
        registry
            .navigate(&target, &format!("{base}{hash}"))
            .await
            .unwrap_or_else(|error| panic!("fragment navigation {hash}: {error}"));
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(5),
            "a same-document navigation must not wait for a load event: {hash} took {elapsed:?}"
        );
    }

    let hash = registry
        .eval(&target, "location.hash")
        .await
        .expect("the current hash evaluates");
    assert_eq!(hash.value, Some(json!("#two")));

    registry.shutdown().await;
}

#[tokio::test]
async fn open_returns_after_the_first_load() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-open-loaded") else {
        return;
    };

    let started = Instant::now();
    let target = registry
        .open(&data_url(FIRST_TITLE))
        .await
        .expect("a data URL opens");
    let elapsed = started.elapsed();
    let title = registry
        .eval(&target, "document.title")
        .await
        .expect("the title evaluates immediately after open");
    assert_eq!(
        title.value,
        Some(json!(FIRST_TITLE)),
        "open returns only after the new document's title is available"
    );
    let state = registry
        .eval(&target, "document.readyState")
        .await
        .expect("readyState evaluates immediately after open");
    assert!(
        matches!(
            state.value.as_ref().and_then(Value::as_str),
            Some("interactive" | "complete")
        ),
        "open waits for the document to finish parsing: {state:?}"
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "open must stay well under the command timeout: {elapsed:?}"
    );

    let started = Instant::now();
    let blank = registry
        .open("about:blank")
        .await
        .expect("about:blank opens");
    let href = registry
        .eval(&blank, "location.href")
        .await
        .expect("the href evaluates immediately after open");
    assert_eq!(href.value, Some(json!("about:blank")));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "open of about:blank must stay well under the command timeout"
    );

    registry.shutdown().await;
}

#[tokio::test]
async fn a_url_that_does_not_load_is_a_typed_refusal_and_leaves_no_tab() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-open-failed") else {
        return;
    };
    registry.list().await.expect("the browser starts");
    let pages = page_count(&registry).await;
    // Chrome aborts FTP navigation deterministically. An unreachable HTTP port can spend several
    // seconds in Chrome's network stack before producing the same typed error, which would make
    // the latency assertion measure Chrome's retry policy rather than this client.
    let url = "ftp://127.0.0.1:1/";

    for attempt in 0..2 {
        let started = Instant::now();
        let error = registry
            .open(url)
            .await
            .expect_err("a URL that cannot load is refused");
        assert!(
            matches!(error, BrowserError::Navigation { .. }),
            "attempt {attempt}: {error:?}"
        );
        assert!(
            error.to_string().contains(url),
            "attempt {attempt}: the refusal names the URL: {error}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "attempt {attempt}: a refused load is reported within the bound: {:?}",
            started.elapsed()
        );
        assert_eq!(
            pages_settle(&registry, pages).await,
            pages,
            "attempt {attempt}: a failed open closes its tab, so the count does not grow"
        );
    }

    registry.shutdown().await;
}

#[tokio::test]
async fn open_waits_for_a_document_that_is_still_parsing() {
    let _gate = launch_gate().await;
    let Some((_dir, _data, registry)) = fixture("browser-open-parsing") else {
        return;
    };
    let port = slow_parsing_page().await;

    let started = Instant::now();
    let target = registry
        .open(&format!("http://127.0.0.1:{port}/page"))
        .await
        .expect("the page opens");
    let elapsed = started.elapsed();
    let title = registry
        .eval(&target, "document.title")
        .await
        .expect("the title evaluates immediately after open");
    assert_eq!(
        title.value,
        Some(json!("SUMMRISE_CDP_SLOW")),
        "open returns only after the parser has reached the title"
    );
    let state = registry
        .eval(&target, "document.readyState")
        .await
        .expect("readyState evaluates immediately after open");
    assert!(
        matches!(
            state.value.as_ref().and_then(Value::as_str),
            Some("interactive" | "complete")
        ),
        "open waits for the document to finish parsing: {state:?}"
    );
    assert!(
        elapsed >= Duration::from_millis(500),
        "open actually waited for the slow script: {elapsed:?}"
    );

    registry.shutdown().await;
}

#[test]
fn certificate_bypass_is_private_only() {
    for url in [
        "https://localhost/",
        "https://127.0.0.1:8443/",
        "https://192.168.1.1/",
        "https://10.2.3.4/",
        "https://172.16.0.1/",
        "https://169.254.10.1/",
        "https://router.local/",
        "https://[::1]/",
        "http://192.168.0.1/",
    ] {
        assert!(Browser::cert_bypass_allowed(url), "{url} is private");
    }
    for url in [
        "https://example.com/",
        "https://192.168.1.1.evil.com/",
        "https://172.15.0.1/",
        "https://172.32.0.1/",
        "https://8.8.8.8/",
        "ftp://192.168.1.1/",
        "file:///etc/passwd",
        "https://",
    ] {
        assert!(!Browser::cert_bypass_allowed(url), "{url} must validate");
    }
}
