//! The embedded static page role: the built page and its brand assets.
//!
//! The page is one self-contained HTML file committed as `web/dist/index.html` (built by Vite from
//! `web/`, gated by `scripts/build-web.sh --check`) and embedded here with `include_str!`; the brand
//! mark and its 16/32 px faces are embedded with `include_bytes!`. The device entry
//! (`summrise-device`) mounts [`static_router`] at the hub's public origin and at local entries:
//! `/` and `/app` serve the page, `/favicon.ico` and `/assets/icon*.png` the assets, and a `?code`
//! query on `/` is forwarded to `/next` (the entry's login-code route, C5c-2).
//!
//! This crate is a static role only. It holds no page directory, no manifest or trust anchor, no
//! `/events` stream and no secret to hold: the entry owns `/events` and the auth around it, and the
//! page holds no way to mint or check a credential. [`tests::the_page_holds_nothing_secret`] makes
//! that boundary executable.

#![forbid(unsafe_code)]

mod compression;
mod stamp;
mod static_page;

pub use static_page::{route_paths, static_router, StaticPage};

#[cfg(test)]
mod tests {
    /// **THE PAGE HOLDS NONE.** The static role is a code boundary, so this reads its own source
    /// and proves the names of the control role's state never enter it: no signing key, no operator
    /// credential, no session list, no permanent-token store, no device channel and no proxy trust.
    /// The needles are assembled from fragments so this test does not itself mention them.
    #[test]
    fn the_page_holds_nothing_secret() {
        // Every file the page role is built from: a module is not exempt from the boundary.
        let source = [
            include_str!("lib.rs"),
            include_str!("compression.rs"),
            include_str!("stamp.rs"),
            include_str!("static_page.rs"),
        ]
        .concat();
        let forbidden = [
            ["grant", "_key"].concat(),
            ["operator", "_", "token"].concat(),
            ["ses", "sions"].concat(),
            ["to", "kens"].concat(),
            ["chan", "nels"].concat(),
            ["trusted", "_proxy"].concat(),
        ];
        for needle in forbidden {
            assert!(
                !source.contains(&needle),
                "the page role names `{needle}`: the static page must hold none of the control role's state"
            );
        }
    }

    /// No page directory, manifest or trust anchor is part of this crate any more: the page is
    /// the embedded build and the only source file the role compiles. The static router's route
    /// table is pinned by `route_paths` and `static_router_serves_only_the_public_page_paths`.
    #[test]
    fn the_role_is_the_embedded_page_and_its_assets_only() {
        let router_source = include_str!("static_page.rs");
        assert!(!router_source.contains("page_dir"), "no page directory");
        assert!(
            !std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/events.rs")).exists(),
            "the /events stream is the entry's, not this crate's"
        );
        assert!(
            !std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/manifest.rs")).exists(),
            "the signed page-directory manifest chain is deleted"
        );
    }
}
