//! `GET /ops/frames/pack` — registered in M0, implemented by M2 (indexed frame pack).
//!
//! No router file is reopened by a later stage: only this module is replaced.

use axum::response::Response;

pub(crate) async fn handle() -> Response {
    super::not_implemented("/ops/frames/pack")
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn registered_route_is_explicitly_not_implemented() {
        let response = super::handle().await;
        assert_eq!(response.status(), axum::http::StatusCode::NOT_IMPLEMENTED);
    }
}
