//! The matrix itself: one row per inventory pair, every row owned.

use super::*;

/// **EVERY CONSOLE ROUTE APPEARS EXACTLY ONCE.** The matrix and the inventory are two
/// independent copies; each pair must name exactly one row, and each row must be one of the
/// inventory or the one entry-local addition - no row is invented.
#[test]
fn every_console_route_appears_once_in_the_matrix() {
    assert_eq!(INVENTORY.len(), 56, "the inventory is 56 method+path pairs");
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
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.'),
            "{id}"
        );
        match route.class {
            RouteClass::Refused => assert_eq!(route.slice, Slice::Never, "{id}"),
            RouteClass::Local => {
                assert!(matches!(route.slice, Slice::C3_1 | Slice::C3_2), "{id}")
            }
            RouteClass::Control | RouteClass::Target => assert!(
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
        RouteClass::Refused,
    ] {
        assert!(
            MATRIX.iter().any(|route| route.class == class),
            "{class:?} is unused"
        );
    }
}
