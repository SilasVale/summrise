//! The ops route table's assembly: every declared route registers, dispatches to its
//! handler, and the flag-off capability layer leaves legacy paths alone.

use super::*;

fn route_table_router() -> Router {
    let mut router = Router::new();
    for route in ops::OPS_ROUTES {
        let handler: &'static str = route.handler;
        for method in route.methods {
            let method_router = match *method {
                "GET" => axum::routing::get(move || async move { handler }),
                "POST" => axum::routing::post(move || async move { handler }),
                _ => unreachable!("the table only declares GET and POST"),
            };
            router = router.route(route.path, method_router);
        }
    }
    router
}

#[tokio::test]
async fn every_declared_ops_route_registers_and_dispatches() {
    let router = route_table_router();
    let mut dispatched = Vec::new();
    for route in ops::OPS_ROUTES {
        for method in route.methods {
            let request = Request::builder()
                .method(*method)
                .uri(route.path)
                .body(Body::empty())
                .expect("a test request is buildable");
            let response = router
                .clone()
                .oneshot(request)
                .await
                .expect("the route is registered");
            assert_eq!(response.status(), StatusCode::OK, "{}", route.path);
            let bytes = axum::body::to_bytes(response.into_body(), 1024)
                .await
                .expect("the dispatch body is readable");
            assert_eq!(std::str::from_utf8(&bytes).unwrap(), route.handler);
            dispatched.push((*method, route.path));
        }
    }
    assert_eq!(dispatched.len(), 9, "one method per declared ops route");
}

#[test]
fn off_flag_does_not_intercept_legacy_routes() {
    let viewer = ops::Viewer::default();
    for path in ["/events", "/audit", "/health", "/mcp", "/"] {
        assert!(
            !ops::is_ops_path(path),
            "{path} is not in the ops namespace"
        );
        assert!(
            ops::capability::authorize(&viewer, path, ops::OpsMode::Off, false).is_ok(),
            "the capability layer passes {path} through untouched"
        );
    }
    assert_eq!(
        ops::capability::authorize(&viewer, "/ops/query", ops::OpsMode::Off, false),
        Err(Refusal::Disabled)
    );
    assert!(ops::capability::authorize(&viewer, "/ops/health", ops::OpsMode::Off, false).is_ok());
}

#[test]
fn stubs_keep_route_semantics_without_frame_bytes() {
    for route in ops::OPS_ROUTES {
        if route.status.ends_with("stub") {
            assert!(
                route.path.starts_with("/ops/frames") || route.path == "/ops/replay",
                "only frame/replay doors are stubs: {}",
                route.path
            );
        }
    }
}
