//! The panel's standalone answer pages: form-action results and the confirmation forms.

use maud::{html, Markup, PreEscaped, DOCTYPE};

use super::{style_sheet, BRAND_MARK};

/// A standalone answer page for a panel form action.
///
/// A form action is a browser navigation, so its answer is a page, not a JSON body: what
/// happened, the facts that matter, an optional next step and the way back to the panel. It
/// reuses the panel's document shell and style sheet so it reads as the same application.
pub(crate) fn action_page(
    title: &str,
    heading: &str,
    message: &str,
    next: Option<&str>,
    facts: &[(&str, String)],
    form: Option<Markup>,
    back_links: &[(&str, &str)],
) -> Markup {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                style { (PreEscaped(style_sheet())) }
            }
            body class="app local-workspace" {
                header class="topbar" {
                    a class="brand" href="/console-app" {
                        (PreEscaped(BRAND_MARK))
                        span class="brand-name" { "Summrise" }
                    }
                }
                main id="content" tabindex="-1" class="action-page" {
                    section class="card" {
                        div class="card-body" {
                            p class="eyebrow" { "This machine" }
                            h1 { (heading) }
                            p class="lede" { (message) }
                            @if let Some(next) = next {
                                p class="hint" { (next) }
                            }
                            @if !facts.is_empty() {
                                dl class="action-facts" {
                                    @for (name, value) in facts {
                                        dt { (name) }
                                        dd { (value) }
                                    }
                                }
                            }
                            @if let Some(form) = form {
                                (form)
                            }
                            nav class="action-back" aria-label="Back to this machine" {
                                @for (href, label) in back_links {
                                    a class="button" href=(href) { (label) }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The confirmation form: the same abort endpoint with the explicit yes, so the first press can
/// only ask and the second press is the one that ends the record.
pub(crate) fn abort_confirm_form(id: &str, panel_token: &str) -> Markup {
    html! {
        form class="action-form" method="post" action=(format!("/api/panel/txns/{id}/abort")) {
            input type="hidden" name="panel_token" value=(panel_token);
            input type="hidden" name="confirm" value="yes";
            button type="submit" class="button danger" { "Abort transaction" }
        }
    }
}

/// The answer page of a failed "Check for updates now": the reason, what the operator can do next,
/// and the way back to the Updates card.
pub(crate) fn update_error_page(reason: &str) -> Markup {
    action_page(
        "Summrise — update check",
        "The update check did not start",
        reason,
        Some("The scheduled checks still run. Retry from Updates, or check the update source in Machine details."),
        &[],
        None,
        &[("/console-app#updates", "Back to Updates"), ("/console-app", "Open the device page")],
    )
}

// Legacy Activity ledger fixtures: kept only for the gated renderer tests.
/// The shared Owner recovery form for the Activity ledger. A transaction is a
/// record, not an atomic operation: the button ends the record; it does not roll work back.
///
/// The form is one native POST and works without JavaScript: the endpoint answers a confirmation
/// page first, and only its explicit yes ends the record. Its destructive weight is carried by the
/// surface's `.txn-abort` styling, and the consequence sentence is bound to the button so a screen
/// reader announces what the action ends before it is pressed.
#[cfg(test)]
pub(crate) fn txn_abort_form(id: &str, panel_token: &str) -> Markup {
    let hint_id = format!("txn-abort-hint-{id}");
    html! {
        form method="post" action=(format!("/api/panel/txns/{id}/abort")) class="txn-abort" {
            input type="hidden" name="panel_token" value=(panel_token);
            p class="hint" id=(hint_id.clone()) { "Ends this working transaction record. It does not undo work already done." }
            button type="submit" aria-describedby=(hint_id) { "Abort transaction" }
        }
    }
}
