//! `GET /ops/frames` — registered in M0, implemented by M1-T1 (live frame relay + capability).
//!
//! Returning an explicit `not_implemented` is deliberate: a client must be able to tell "route
//! exists, feature not shipped" from "no such route". The capability middleware still gates this
//! path, so the grant semantics are live before the frame bytes are.

use axum::response::Response;

pub(crate) async fn handle() -> Response {
    super::not_implemented("/ops/frames")
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn registered_route_is_explicitly_not_implemented() {
        let response = super::handle().await;
        assert_eq!(response.status(), axum::http::StatusCode::NOT_IMPLEMENTED);
    }
}
