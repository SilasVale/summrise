//! The server-rendered Rust shell (S1): a script-free sign-in and sign-out surface for the
//! console, mounted only when `SUMMRISE_CONSOLE_RUST_PAGE=1`.
//!
//! The shell owns no credential machinery of its own. Sign-in is the `/auth` exchange in form
//! clothing — the same `operator_from_credentials` check, the same `new_session` mint, the same
//! cookie construction, behind the same sign-in origin predicate — and sign-out ends the cookie
//! session only when the form echoes that session's CSRF token. The page carries no script at
//! all: a browser forms-and-redirects exchange is the whole interaction.

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use maud::{html, Markup, PreEscaped};

use crate::auth::{bearer_secret, constant_time_eq, Session};
use crate::hex;
use crate::workspace::{PrincipalId, Role};

use super::{
    clear_session_cookie, cookie_session, end_session, hash_of, local_workspace, lock, new_session,
    operator_from_credentials, secure_cookie, session_cookie, sign_in_origin_refused, ApiError,
    AppState,
};

/// The shell document itself: `GET` serves the sign-in form signed out and the sign-out form
/// signed in.
pub(crate) const SHELL_PATH: &str = "/shell";

/// The form's sign-in exchange: the credential arrives in the body, exactly as `/auth` takes it.
pub(crate) const SHELL_LOGIN_PATH: &str = "/shell/auth";

/// The shell's sign-out: ends the cookie session only behind this session's CSRF token.
pub(crate) const SHELL_LOGOUT_PATH: &str = "/shell/logout";

/// What the shell is allowed to know about the caller, and nothing else.
///
/// Signed out the view carries only the build version (the same stamp source the React page's
/// meta tag reads). Signed in it carries the session's role as text and its CSRF value as hex —
/// never the session token, never an email (a cookie session has none to show).
pub(crate) enum ShellView<'a> {
    SignedOut {
        version: &'a str,
    },
    SignedIn {
        role: &'a str,
        csrf_hex: &'a str,
        version: &'a str,
    },
}

/// Render the shell document for one view. Pure: every interpolated value is maud-escaped, and
/// the only unescaped injections are the ui crate's own two constant blocks (`TOKENS` and
/// `COMPONENTS`) — no request-derived value ever reaches a style.
pub(crate) fn render_shell(view: ShellView<'_>) -> String {
    let (version, body) = match view {
        ShellView::SignedOut { version } => (
            version,
            html! {
                form method="post" action=(SHELL_LOGIN_PATH) {
                    label {
                        "Operator token"
                        input type="password" name="token" autocomplete="current-password";
                    }
                    button type="submit" { "Sign in" }
                }
                p {
                    "The token is the 64 hex characters in the file named by "
                    code { "--operator-token-file" }
                    "."
                }
            },
        ),
        ShellView::SignedIn {
            role,
            csrf_hex,
            version,
        } => (
            version,
            html! {
                p { "Signed in as " (role) "." }
                form method="post" action=(SHELL_LOGOUT_PATH) {
                    input type="hidden" name="csrf" value=(csrf_hex);
                    button type="submit" { "Sign out" }
                }
                p { a href="/" { "Open the React console" } }
            },
        ),
    };
    let document: Markup = html! {
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                meta name="console-version" content=(version);
                title { "Summrise console" }
                style {
                    (PreEscaped(summrise_ui::TOKENS))
                    (PreEscaped(summrise_ui::COMPONENTS))
                }
            }
            body {
                main class="card" style="max-width:28rem;margin:3rem auto;" {
                    div class="card-body" {
                        h1 { "Summrise console" }
                        (body)
                    }
                }
            }
        }
    };
    format!("<!doctype html>\n{}", document.into_string())
}

/// Whether `presented_hex` is this session's CSRF value: the presented hex decodes to the
/// session's bytes under a constant-time compare, and anything else — absent, short, odd-length,
/// non-hex, or simply another session's value — is refusal ground. Pure.
pub(crate) fn csrf_matches(session: &Session, presented_hex: Option<&str>) -> bool {
    let Some(presented) = presented_hex else {
        return false;
    };
    let Some(decoded) = hex::decode_32(presented) else {
        return false;
    };
    constant_time_eq(&decoded, &session.csrf)
}

/// One field of a urlencoded form body, percent-decoded. The shell's fields are hex tokens, so
/// this stays a strict little reader rather than a general form parser: an undecodable escape
/// keeps its literal byte and lets the credential check refuse it.
fn form_field(body: &[u8], name: &str) -> Option<String> {
    let text = String::from_utf8_lossy(body);
    for pair in text.split('&') {
        let (key, value) = pair.split_once('=')?;
        if key == name {
            return Some(percent_decode(value));
        }
    }
    None
}

fn percent_decode(value: &str) -> String {
    fn nibble(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                match (nibble(bytes[index + 1]), nibble(bytes[index + 2])) {
                    (Some(high), Some(low)) => {
                        out.push((high << 4) | low);
                        index += 3;
                    }
                    _ => {
                        out.push(bytes[index]);
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `GET /shell`: the public document. The caller a cookie session names sees the sign-out form
/// with that session's CSRF token; everyone else sees the sign-in form and nothing else. Framing
/// refusal is the router-wide `no_store` layer's, like every other console answer.
pub(crate) async fn shell_page(State(app): State<AppState>, headers: HeaderMap) -> Response {
    let view = match cookie_session(&app, &headers) {
        Some(session) => {
            let csrf_hex = hex::encode(&session.csrf);
            render_shell(ShellView::SignedIn {
                role: session.role.as_str(),
                csrf_hex: &csrf_hex,
                version: &app.version,
            })
        }
        None => render_shell(ShellView::SignedOut {
            version: &app.version,
        }),
    };
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        view,
    )
        .into_response()
}

/// `POST /shell/auth`: the form's sign-in. The origin predicate runs first, at the top of the
/// handler and before the credential is read — this endpoint has no ambient cookie for the
/// origin gate to judge, so this check is its only login-CSRF defence, and it is the very
/// predicate `/auth` runs. Past it, the exchange is `/auth`'s own: the same credential check,
/// the same session mint (owner, `token` via), the same cookie construction.
pub(crate) async fn shell_login(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    if sign_in_origin_refused(&headers, app.allowed_origins.as_deref()) {
        return Err(app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_origin_refused"),
                "sign_in_cross_origin",
            )
            .await);
    }
    let token = form_field(&body, "token");
    operator_from_credentials(&app, None, token.as_deref()).await?;
    let Ok(workspace) = local_workspace(&app) else {
        return Err(ApiError::internal());
    };
    let (_session, token) = new_session(
        &app,
        "token",
        &workspace.id,
        Role::Admin,
        PrincipalId::OWNER,
    )
    .await;
    let mut response = Redirect::to(SHELL_PATH).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        session_cookie(&token, secure_cookie(&app, &headers)),
    );
    Ok(response)
}

/// The session a shell sign-out may act on: the cookie session when the browser presents one,
/// else the session a bearer token names (the api-shaped caller the auth matrix probes with).
/// Expiry is the cookie reader's own rule, applied the same way here.
fn presented_session(app: &AppState, headers: &HeaderMap) -> Option<Session> {
    if let Some(session) = cookie_session(app, headers) {
        return Some(session);
    }
    let presented = bearer_secret(headers)?;
    let token_hash = hash_of(&presented);
    let now = (app.now)();
    lock(&app.sessions)
        .iter()
        .find(|session| {
            constant_time_eq(&session.token_hash, &token_hash) && now < session.expires_at_ms
        })
        .cloned()
}

/// `POST /shell/logout`: the origin gate has already judged a cookie-ambient request's Origin
/// (a refusal there is `csrf_origin_refused`); this handler's first act is the token gate — the
/// form's `csrf` must be this session's own value, or the request is refused with the token
/// code and the session stands. Only a matching token ends the session and clears the cookie,
/// and the clear is the shared construction's, `Secure` bit included. Entry-dispatch callers
/// meet the same token gate: an entry principal passes the origin gate by construction, but no
/// session means no token can match, so the gate below never short-circuits for them.
pub(crate) async fn shell_logout(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let Some(session) = presented_session(&app, &headers) else {
        return Err(app
            .refuse_as(None, ApiError::unauthorized(), "shell_logout_anonymous")
            .await);
    };
    let presented = form_field(&body, "csrf");
    if !csrf_matches(&session, presented.as_deref()) {
        return Err(app
            .refuse_as(
                None,
                ApiError::forbidden("csrf_token_refused"),
                "shell_csrf_refused",
            )
            .await);
    }
    if let Err(error) = end_session(&app, &session.token_hash) {
        eprintln!("summrise-console: the sessions could not be persisted: {error}");
        return Err(ApiError::internal());
    }
    let mut response = Redirect::to(SHELL_PATH).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        clear_session_cookie(secure_cookie(&app, &headers)),
    );
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session_with(csrf: [u8; 32]) -> Session {
        Session {
            token_hash: [0x11; 32],
            expires_at_ms: 2_000,
            csrf,
            workspace: crate::workspace::WorkspaceId::mint(),
            role: Role::Admin,
            principal: PrincipalId::OWNER,
        }
    }

    #[test]
    fn shell_html_is_a_full_document_with_the_design_tokens() {
        let html = render_shell(ShellView::SignedOut { version: "1.2.3" });
        assert!(html.contains("<!doctype html>"), "a full document: {html}");
        assert!(html.contains("<title>Summrise console</title>"));
        assert!(html.contains(":root"), "the token block rides along");
        assert!(html.contains("--s5-bg"), "the S5 palette is declared");
        assert!(
            !html.contains("<script"),
            "the shell carries no script: {html}"
        );
        assert!(
            !html.contains("<link"),
            "no asset link beyond what every page already has: {html}"
        );
    }

    #[test]
    fn shell_signed_out_shows_a_login_form_and_no_csrf_field() {
        let html = render_shell(ShellView::SignedOut { version: "1.2.3" });
        assert!(
            html.contains("action=\"/shell/auth\""),
            "the form posts to the sign-in: {html}"
        );
        assert!(
            html.contains("name=\"token\""),
            "the credential field is present"
        );
        assert!(
            !html.contains("name=\"csrf\""),
            "no csrf field exists before a session does"
        );
        assert!(
            !html.contains("admin"),
            "no role text leaks into the signed-out view"
        );
    }

    #[test]
    fn shell_signed_in_shows_the_csrf_hidden_field_and_no_session_token() {
        let session = session_with([0xab; 32]);
        let csrf_hex = hex::encode(&session.csrf);
        let token_hex = hex::encode(&session.token_hash);
        let html = render_shell(ShellView::SignedIn {
            role: "admin",
            csrf_hex: &csrf_hex,
            version: "1.2.3",
        });
        assert!(
            html.contains(&format!("name=\"csrf\" value=\"{csrf_hex}\"")),
            "the hidden field carries exactly this session's csrf: {html}"
        );
        assert!(
            !html.contains(&token_hex),
            "the session token itself never renders"
        );
        assert!(html.contains("admin"), "the signed-in view names the role");
        assert!(html.contains("action=\"/shell/logout\""));
        assert!(
            html.contains("href=\"/\""),
            "the React console stays one link away"
        );
    }

    #[test]
    fn shell_escapes_every_interpolated_value() {
        let injection = "\"><script>alert(1)</script>";
        let html = render_shell(ShellView::SignedIn {
            role: injection,
            csrf_hex: injection,
            version: injection,
        });
        assert!(
            !html.contains(injection),
            "the raw injection never reaches the output: {html}"
        );
        assert!(
            !html.contains("<script>alert"),
            "no live script tag hides in the escaped text"
        );
    }

    #[test]
    fn csrf_matches_only_the_owning_sessions_value() {
        let session = session_with([0x22; 32]);
        let own = hex::encode(&session.csrf);
        assert!(csrf_matches(&session, Some(&own)), "the own value matches");
        let other = session_with([0x23; 32]);
        assert!(
            !csrf_matches(&session, Some(&hex::encode(&other.csrf))),
            "another session's value does not"
        );
        let mut flipped = session.csrf;
        flipped[0] ^= 0x01;
        assert!(
            !csrf_matches(&session, Some(&hex::encode(&flipped))),
            "one flipped bit does not"
        );
        assert!(!csrf_matches(&session, Some("")), "empty does not");
        assert!(!csrf_matches(&session, None), "absent does not");
        assert!(
            !csrf_matches(&session, Some("abc")),
            "odd-length hex does not"
        );
        assert!(
            !csrf_matches(&session, Some(&"g".repeat(64))),
            "non-hex does not"
        );
        assert!(
            !csrf_matches(&session, Some(&own[..63])),
            "a truncated value does not"
        );
    }
}
