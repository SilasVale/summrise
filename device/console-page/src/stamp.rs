//! Page stamping: the build's own `<meta>` claims on the embedded React page.

use std::sync::OnceLock;

/// The React console page, embedded as one self-contained file.
///
/// `/` and `/app` both serve it. The build is committed and gated, so a stale page cannot compile
/// and ship.
const REACT_PAGE: &str = include_str!("../../console/web/dist/index.html");

/// **THE PAGE KNOWS WHICH BUILD IT IS (the hundred-and-ninety-ninth list).** A tab left open across a deploy kept calling the routes of
/// an older page — measured: `monitor.add`, `memory.list` and `monitor.status` refusals in the audit, all `caller: console`, all from a
/// bundle that had already been fixed. The page is stamped at start with this build's version, so it can compare itself with `/health`
/// and offer a Reload rather than keep asking in an older language.
///
/// The same one-time stamp carries the ops rollout mode: the page cannot read the console's
/// environment, so the flag it renders behind is injected here, and an unbuilt placeholder is
/// replaced with the empty string (off) exactly like the version.
pub(super) fn stamped_page() -> &'static str {
    static STAMPED: OnceLock<String> = OnceLock::new();
    STAMPED.get_or_init(|| {
        let version = PAGE_VERSION.get().map(String::as_str).unwrap_or("");
        // No ops mode configured is `off`: the page keeps its legacy tree.
        let ops_mode = PAGE_OPS_MODE.get().map(String::as_str).unwrap_or("");
        // A console built without a version (a test binary) serves the page with an empty
        // `<meta>`: a placeholder there is not a claim.
        stamp_page(REACT_PAGE, version, ops_mode)
    })
}

/// Stamp the page's own `<meta>` tags, and nothing else.
///
/// The page's JS also compares the meta content with the placeholder literal to tell "no claim"
/// from a real value. A replace over the whole document rewrites that guard as well, so the value
/// the console delivers looks unclaimed and the ops page refuses to mount (measured in
/// `round18/o1-witness-local-2.md`). Only the `content` attribute of the matching `<meta>` is a
/// claim; every other occurrence of the placeholder stays as it is.
pub(super) fn stamp_page(page: &str, version: &str, ops_mode: &str) -> String {
    let page = stamp_meta(page, "console-version", "__CONSOLE_VERSION__", version);
    stamp_meta(&page, "ops-stream", "__OPS_STREAM__", ops_mode)
}

/// Replace `placeholder` with `value` in the content attribute of the `<meta name="{name}">`
/// tag, if the page has one. Other tags, and the page's JS, are copied through unchanged.
///
/// The attribute is matched by its exact value, not by its spelling: `name='x'`, `name = "x"` and
/// `name=x` are the same attribute, and a `content` that merely contains the placeholder
/// (`prefix__OPS_STREAM__`) is not the placeholder. The document's quoting style is preserved.
fn stamp_meta(page: &str, name: &str, placeholder: &str, value: &str) -> String {
    let mut stamped = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(open) = rest.find("<meta") {
        let Some(len) = rest[open..].find('>') else {
            break;
        };
        let end = open + len + 1;
        let tag = &rest[open..end];
        stamped.push_str(&rest[..open]);
        stamped.push_str(&stamp_tag(tag, name, placeholder, value));
        rest = &rest[end..];
    }
    stamped.push_str(rest);
    stamped
}

/// One attribute of a start tag: its name, its exact value, and where the value sits in the tag.
struct Attribute<'a> {
    name: &'a str,
    value: &'a str,
    value_start: usize,
    value_end: usize,
}

/// The attributes of one `<meta ...>` tag, in document order.
///
/// This is the small part of HTML's start-tag grammar the stamp needs: a name, an optional `=`,
/// and a value that is double-quoted, single-quoted or bare. Attribute names are case-insensitive;
/// values are not.
fn attributes(tag: &str) -> Vec<Attribute<'_>> {
    let bytes = tag.as_bytes();
    let mut attributes = Vec::new();
    let mut at = "<meta".len().min(bytes.len());
    while at < bytes.len() {
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if at >= bytes.len() || bytes[at] == b'>' || bytes[at] == b'/' {
            break;
        }
        let name_start = at;
        while at < bytes.len()
            && !bytes[at].is_ascii_whitespace()
            && bytes[at] != b'='
            && bytes[at] != b'>'
            && bytes[at] != b'/'
        {
            at += 1;
        }
        let name = &tag[name_start..at];
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        if at >= bytes.len() || bytes[at] != b'=' {
            // A bare attribute (`<meta disabled>`): no value to match.
            attributes.push(Attribute {
                name,
                value: "",
                value_start: at,
                value_end: at,
            });
            continue;
        }
        at += 1;
        while at < bytes.len() && bytes[at].is_ascii_whitespace() {
            at += 1;
        }
        let (value_start, value_end) = match bytes.get(at) {
            Some(&quote @ (b'"' | b'\'')) => {
                at += 1;
                let value_start = at;
                while at < bytes.len() && bytes[at] != quote {
                    at += 1;
                }
                let value_end = at;
                if at < bytes.len() {
                    at += 1;
                }
                (value_start, value_end)
            }
            _ => {
                let value_start = at;
                while at < bytes.len() && !bytes[at].is_ascii_whitespace() && bytes[at] != b'>' {
                    at += 1;
                }
                (value_start, at)
            }
        };
        attributes.push(Attribute {
            name,
            value: &tag[value_start..value_end],
            value_start,
            value_end,
        });
    }
    attributes
}

/// [`stamp_meta`] for one tag: replace only the value of the `content` attribute of the meta whose
/// `name` attribute is exactly `name` and whose value is exactly `placeholder`.
fn stamp_tag(tag: &str, name: &str, placeholder: &str, value: &str) -> String {
    let attributes = attributes(tag);
    let named = attributes
        .iter()
        .any(|attribute| attribute.name.eq_ignore_ascii_case("name") && attribute.value == name);
    if !named {
        return tag.to_owned();
    }
    let Some(content) = attributes.iter().find(|attribute| {
        attribute.name.eq_ignore_ascii_case("content") && attribute.value == placeholder
    }) else {
        return tag.to_owned();
    };
    let mut stamped = String::with_capacity(tag.len() - content.value.len() + value.len());
    stamped.push_str(&tag[..content.value_start]);
    stamped.push_str(value);
    stamped.push_str(&tag[content.value_end..]);
    stamped
}

/// The build this process serves; set once, when the page is constructed.
pub(super) static PAGE_VERSION: OnceLock<String> = OnceLock::new();

/// The ops rollout mode this process serves; set once with the version.
pub(super) static PAGE_OPS_MODE: OnceLock<String> = OnceLock::new();

/// Stamp the page with the build the console is serving.
///
/// Called at load: the page's copy of the version is fixed before the first request, and a later
/// call is a no-op rather than a second claim.
pub(super) fn stamp_version(version: &str) {
    let _ = PAGE_VERSION.set(version.to_owned());
}

/// Stamp the page with the ops rollout mode the console is running.
///
/// Same rule as the version: fixed before the first request, and a later call is a no-op.
pub(super) fn stamp_ops_mode(mode: &str) {
    let _ = PAGE_OPS_MODE.set(mode.to_owned());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The document the page build produces: the two meta tags carry the placeholders, and the
    /// page's own JS compares the meta content with the same placeholder literals.
    const DOCUMENT_WITH_GUARDS: &str = concat!(
        "<meta name=\"console-version\" content=\"__CONSOLE_VERSION__\" />",
        "<meta name=\"ops-stream\" content=\"__OPS_STREAM__\" />",
        "<script>const v = content === \"__CONSOLE_VERSION__\";",
        "const o = content === \"__OPS_STREAM__\";</script>",
    );

    /// **THE STAMP IS NOT A REWRITE.** The page's JS treats the placeholder literal as "no
    /// claim"; a document-wide replace rewrites that guard too, so the delivered value looks
    /// unclaimed and the ops page refuses to mount.
    #[test]
    fn stamping_fills_the_meta_and_leaves_the_pages_own_guard_literals() {
        let stamped = stamp_page(DOCUMENT_WITH_GUARDS, "2.0.49", "local");
        assert!(
            stamped.contains("<meta name=\"console-version\" content=\"2.0.49\" />"),
            "{stamped}"
        );
        assert!(
            stamped.contains("<meta name=\"ops-stream\" content=\"local\" />"),
            "{stamped}"
        );
        assert!(
            stamped.contains("content === \"__CONSOLE_VERSION__\""),
            "the version guard literal is not a stamp target: {stamped}"
        );
        assert!(
            stamped.contains("content === \"__OPS_STREAM__\""),
            "the ops guard literal is not a stamp target: {stamped}"
        );
    }

    /// The same proof against the committed page the console actually serves, not a fixture.
    #[test]
    fn the_embedded_page_stamps_its_meta_and_keeps_its_guards() {
        let stamped = stamp_page(REACT_PAGE, "2.0.49", "local");
        assert!(
            stamped.contains("<meta name=\"console-version\" content=\"2.0.49\" />"),
            "the version meta is stamped"
        );
        assert!(
            stamped.contains("<meta name=\"ops-stream\" content=\"local\" />"),
            "the ops meta is stamped"
        );
        assert!(
            stamped.contains("===\"__CONSOLE_VERSION__\""),
            "the version guard literal survives"
        );
        assert!(
            stamped.contains("===\"__OPS_STREAM__\""),
            "the ops guard literal survives"
        );
    }

    #[test]
    fn an_unconfigured_stamp_empties_the_meta_and_still_leaves_the_guards() {
        let stamped = stamp_page(DOCUMENT_WITH_GUARDS, "", "");
        assert!(
            stamped.contains("<meta name=\"console-version\" content=\"\" />"),
            "{stamped}"
        );
        assert!(
            stamped.contains("<meta name=\"ops-stream\" content=\"\" />"),
            "{stamped}"
        );
        assert!(
            stamped.contains("content === \"__CONSOLE_VERSION__\""),
            "{stamped}"
        );
        assert!(
            stamped.contains("content === \"__OPS_STREAM__\""),
            "{stamped}"
        );
    }

    /// The stamp is a match on the attribute's value, not on one spelling of the markup: a page
    /// built with single quotes, spaces around `=` or attributes in another order is the same page.
    #[test]
    fn stamping_matches_the_attribute_whatever_its_quoting() {
        let page = concat!(
            "<meta content='__CONSOLE_VERSION__' name = 'console-version' />",
            "<meta name='ops-stream' content = '__OPS_STREAM__'>",
        );
        let stamped = stamp_page(page, "2.0.49", "local");
        assert!(
            stamped.contains("<meta content='2.0.49' name = 'console-version' />"),
            "the single-quoted version meta is stamped: {stamped}"
        );
        assert!(
            stamped.contains("<meta name='ops-stream' content = 'local'>"),
            "the single-quoted ops meta is stamped: {stamped}"
        );
    }

    /// Only the exact placeholder in the content of the named meta is a stamp target: another
    /// meta, and a content that merely contains the placeholder, keep their bytes.
    #[test]
    fn stamping_leaves_other_metas_and_partial_placeholders() {
        let page = concat!(
            "<meta name=\"other\" content=\"__OPS_STREAM__\">",
            "<meta name=\"ops-stream\" content=\"prefix-__OPS_STREAM__\">",
        );
        assert_eq!(stamp_page(page, "", "local"), page);
    }
}
