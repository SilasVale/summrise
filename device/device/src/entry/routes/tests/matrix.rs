//! The matrix itself: one row per inventory pair, every row owned.

use super::*;

/// **EVERY CONSOLE ROUTE APPEARS EXACTLY ONCE.** The matrix and the inventory are two
/// independent copies; each pair must name exactly one row, and each row must be one of the
/// inventory or the one entry-local addition - no row is invented.
#[test]
fn every_console_route_appears_once_in_the_matrix() {
    assert_eq!(
        INVENTORY.len(),
        57,
        "the inventory is 44 console pairs plus 13 control rows"
    );
    for (method, path) in INVENTORY {
        let rows: Vec<&Route> = MATRIX
            .iter()
            .filter(|route| route.method.as_str() == *method && route.path == *path)
            .collect();
        assert_eq!(
            rows.len(),
            1,
            "{method} {path} appears {} times",
            rows.len()
        );
    }
    let known = |route: &Route| {
        INVENTORY
            .iter()
            .any(|(method, path)| route.method.as_str() == *method && route.path == *path)
            || (route.method.as_str() == ENTRY_LOCAL_ADDITION.0
                && route.path == ENTRY_LOCAL_ADDITION.1)
    };
    for route in MATRIX {
        assert!(
            known(route),
            "{} {} is not in the inventory",
            route.method.as_str(),
            route.path
        );
    }
    assert_eq!(MATRIX.len(), INVENTORY.len() + 1);
}

/// **EVERY ROW HAS A CLASS AND A SLICE - NO PLACEHOLDER.** Ids are unique and well formed, the
/// plan column agrees with the class (a refused row is carried by no slice; a local row is
/// C3-1 or C3-2), and every slice is actually used.
#[test]
fn every_matrix_route_has_a_class_and_a_slice() {
    let mut ids = std::collections::BTreeSet::new();
    let mut pairs = std::collections::BTreeSet::new();
    for route in MATRIX {
        assert!(
            ids.insert(route.id.as_str()),
            "duplicate id {}",
            route.id.as_str()
        );
        assert!(
            pairs.insert((route.method.as_str(), route.path)),
            "duplicate pair {} {}",
            route.method.as_str(),
            route.path
        );
        assert!(route.path.starts_with('/'), "{}", route.path);
        let id = route.id.as_str();
        assert!(
            id.starts_with(|c: char| c.is_ascii_lowercase())
                && id
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '_'),
            "{id}"
        );
        match route.class {
            RouteClass::Refused => assert_eq!(route.slice, Slice::Never, "{id}"),
            RouteClass::Local => {
                assert!(matches!(route.slice, Slice::C3_1 | Slice::C3_2), "{id}")
            }
            RouteClass::Control | RouteClass::Target | RouteClass::Enroll => assert!(
                !matches!(route.slice, Slice::Never | Slice::C3_1 | Slice::C3_2),
                "{id}"
            ),
        }
    }
    for slice in [
        Slice::C3_1,
        Slice::C3_2,
        Slice::C3_3,
        Slice::C3_4,
        Slice::C3_5,
        Slice::C3_6,
        Slice::Never,
    ] {
        assert!(
            MATRIX.iter().any(|route| route.slice == slice),
            "{slice:?} is unused"
        );
    }
    for class in [
        RouteClass::Local,
        RouteClass::Control,
        RouteClass::Target,
        RouteClass::Enroll,
        RouteClass::Refused,
    ] {
        assert!(
            MATRIX.iter().any(|route| route.class == class),
            "{class:?} is unused"
        );
    }
}

/// **EVERY CONTROL ROW IN `summrise_control::serve`/`preauth` HAS ITS MATRIX ROW.** The entry's
/// table is the one route surface; the control crate's route tables are the one handler map. A
/// row added to either without the other fails here rather than silently falling to the closed
/// dispatcher.
#[test]
fn every_control_table_row_is_in_the_matrix() {
    use summrise_control::serve::{ControlAuth, CONTROL_ROUTES};

    for control in CONTROL_ROUTES {
        let rows: Vec<&Route> = MATRIX
            .iter()
            .filter(|route| route.id.as_str() == control.id)
            .collect();
        assert_eq!(rows.len(), 1, "{} appears {} times", control.id, rows.len());
        let row = rows[0];
        assert_eq!(row.method.as_str(), control.method, "{}", control.id);
        assert_eq!(row.path, control.path, "{}", control.id);
        assert_eq!(row.class, RouteClass::Control, "{}", control.id);
        assert_ne!(control.auth, ControlAuth::Enroll, "{}", control.id);
    }
    for preauth in summrise_control::preauth::PREAUTH_ROUTES {
        let rows: Vec<&Route> = MATRIX
            .iter()
            .filter(|route| route.id.as_str() == preauth.id)
            .collect();
        assert_eq!(rows.len(), 1, "{} appears {} times", preauth.id, rows.len());
        let row = rows[0];
        assert_eq!(row.method.as_str(), preauth.method, "{}", preauth.id);
        assert_eq!(row.path, preauth.path, "{}", preauth.id);
        assert_eq!(row.class, RouteClass::Enroll, "{}", preauth.id);
        assert_eq!(preauth.auth, ControlAuth::Enroll, "{}", preauth.id);
    }
}
