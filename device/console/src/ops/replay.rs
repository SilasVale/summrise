//! `GET /ops/replay` — registered in M0, implemented by M2 (virtual-clock event/frame replay).
//!
//! The M0-T3 substrate already provides the bounded buffer and gap semantics this handler will
//! replay; this stage only owns the route and its capability gate.

use axum::response::Response;

pub(crate) async fn handle() -> Response {
    super::not_implemented("/ops/replay")
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn registered_route_is_explicitly_not_implemented() {
        let response = super::handle().await;
        assert_eq!(response.status(), axum::http::StatusCode::NOT_IMPLEMENTED);
    }
}
