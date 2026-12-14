//! Classify one method+path pair against the matrix: the strict path rule, then the row.
//!
//! A child of [`super`]: the matrix is the one table (`routes/matrix.rs`); this module is the one
//! lookup over it, and it returns a row's class, never a decision about the call.

use axum::http::Method;

use super::{Route, RouteClass, RouteId, Slice, MATRIX};

/// A row that matched a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Classified {
    /// The stable name of the matched row.
    pub(crate) id: RouteId,
    /// Its closed disposition.
    pub(crate) class: RouteClass,
    /// The v1 slice that makes the row work, read off the same matrix row (never a second table).
    pub(crate) slice: Slice,
}

/// Why a request produced no row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RouteError {
    /// The path breaks the strict path rule; it is refused before any matching.
    PathInvalid,
    /// The path is well-formed but no matrix row names it (with this method).
    Unknown,
}

/// The strict path rule, applied before classification.
///
/// It is deliberately stricter than any upstream router: any percent-encoding at all, a doubled
/// slash, a `.` or `..` segment, a trailing slash (except the root), a backslash, NUL or a
/// non-ASCII byte is refused. The entry never needs an encoded path (ids are hex, the page paths
/// are literals), and refusing every encoding means no parser differential can exist between the
/// entry's classifier and the eventual handler.
pub(crate) fn validate_path(path: &str) -> Result<(), RouteError> {
    if !path.starts_with('/') || !path.is_ascii() {
        return Err(RouteError::PathInvalid);
    }
    if path.contains('\0') || path.contains('\\') || path.contains('%') || path.contains("//") {
        return Err(RouteError::PathInvalid);
    }
    if path.len() > 1 && path.ends_with('/') {
        return Err(RouteError::PathInvalid);
    }
    if path[1..]
        .split('/')
        .any(|segment| segment == "." || segment == "..")
    {
        return Err(RouteError::PathInvalid);
    }
    Ok(())
}

/// Classify one method+path pair against the matrix.
///
/// Path validity comes first (400), then the row lookup (404). A row is returned with its class,
/// never with a decision: the entry does not decide whether the eventual handler allows the call.
///
/// The most specific row wins: a literal segment beats a `:name` one, so `/mcp/all` is the
/// aggregate route even beside `/mcp/:id`. Two rows with equal specificity would be an ambiguous
/// matrix; that is answered as unknown rather than guessed.
pub(crate) fn classify(method: &Method, path: &str) -> Result<Classified, RouteError> {
    validate_path(path)?;
    let request_segments = segments(path);
    let mut best: Option<(&Route, usize)> = None;
    for route in MATRIX {
        if route.method.as_str() != method.as_str() {
            continue;
        }
        let pattern = segments(route.path);
        if pattern.len() != request_segments.len() {
            continue;
        }
        let mut params = 0usize;
        let mut matches = true;
        for (expected, actual) in pattern.iter().zip(request_segments.iter()) {
            if expected.starts_with(':') {
                params += 1;
            } else if expected != actual {
                matches = false;
                break;
            }
        }
        if !matches {
            continue;
        }
        if let Some((best_route, best_params)) = best {
            if params > best_params {
                continue;
            }
            if params == best_params && best_route.id != route.id {
                return Err(RouteError::Unknown);
            }
        }
        best = Some((route, params));
    }
    best.map(|(route, _)| Classified {
        id: route.id,
        class: route.class,
        slice: route.slice,
    })
    .ok_or(RouteError::Unknown)
}

/// The segments of a path: `/fleet/x` is `["fleet", "x"]`, `/` is empty.
fn segments(path: &str) -> Vec<&str> {
    if path == "/" {
        Vec::new()
    } else {
        path[1..].split('/').collect()
    }
}
