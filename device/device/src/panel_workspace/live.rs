//! The Live view pane: Terminal, Browser, Files and Operations in one tabbed surface.

use maud::{html, Markup};

#[allow(dead_code)] // Kept as the tested live renderer; the final shell wraps it in one full-width view.
pub(crate) fn live_view(
    selected_terminal: Option<&str>,
    initial_view: &str,
    terminal: Markup,
    diff_trigger: Option<(&str, &str)>,
) -> Markup {
    html! {
        section class="workspace-live" aria-label="Live view" {
            header class="workspace-pane-head" {
                h2 { "Live view" }
                span class="chip ok workspace-status-chip is-idle" id="workspace-status" role="status" aria-live="polite" { "Live" }
                button id="follow-current" class="btn-toggle" type="button" aria-pressed="true" title="Follow the live operation" { "Following live" }
            }
            div id="live-tabs" role="tablist" aria-label="Live resource" {
                button id="terminal-tab" class="live-tab" type="button" role="tab"
                    aria-selected=(if initial_view == "terminal" { "true" } else { "false" }) aria-controls="terminal-pane" data-view="terminal" { "Terminal" }
                button id="browser-tab" class="live-tab" type="button" role="tab"
                    aria-selected=(if initial_view == "browser" { "true" } else { "false" }) aria-controls="browser-pane" data-view="browser" { "Browser" }
                button id="files-tab" class="live-tab" type="button" role="tab"
                    aria-selected=(if initial_view == "files" { "true" } else { "false" }) aria-controls="files-pane" data-view="files" {
                    "Files"
                }
                button id="ops-tab" class="live-tab" type="button" role="tab"
                    aria-selected=(if initial_view == "operations" { "true" } else { "false" }) aria-controls="ops-pane" data-view="operations" {
                    "Operations"
                }
            }
            section id="terminal-pane" class="workspace-view-pane" role="tabpanel"
                aria-labelledby="terminal-tab" hidden[initial_view != "terminal"] data-session=[selected_terminal] {
                (terminal)
            }
            section id="browser-pane" class="workspace-view-pane" role="tabpanel"
                aria-labelledby="browser-tab" hidden[initial_view != "browser"] {
                div class="browser-controls" {
                    label for="browser-targets" { "Browser tab" }
                    select id="browser-targets" aria-label="Browser tab" {}
                    div class="browser-address-row" {
                        label for="browser-address" { "Address" }
                        input id="browser-address" type="text" inputmode="url" autocomplete="off" spellcheck="false" placeholder="https://example.test" aria-label="Browser address" aria-describedby="browser-address-hint";
                        span id="browser-address-hint" class="browser-address-hint" aria-live="polite" {}
                        button id="browser-open" type="button" { "Open new tab" }
                    }
                    div class="browser-actions" role="group" aria-label="Browser controls" {
                        button id="browser-navigate" type="button" { "Navigate" }
                        button id="browser-close" type="button" { "Close tab" }
                        button id="browser-stop" type="button" { "Stop browser" }
                    }
                }
                p id="browser-operation" role="status" aria-live="polite" { "Browser idle" }
                div class="browser-stage" {
                    img id="browser-frame" alt="Live frame of the selected browser tab" hidden;
                    p id="browser-placeholder" class="workspace-disabled" { "Choose an open browser tab to view its live frame, or open a new tab above." }
                }
                p id="browser-status" role="status" aria-live="polite" { "No browser action yet." }
                p id="browser-frame-time" class="hint" { "No frame received." }
            }
            section id="files-pane" class="workspace-view-pane" role="tabpanel"
                aria-labelledby="files-tab" hidden[initial_view != "files"] data-path="" {
                nav id="files-breadcrumbs" class="files-breadcrumbs" aria-label="Workspace breadcrumbs" {
                    ol class="files-breadcrumb-list" {
                        li {
                            // A breadcrumb is a location, not a page: only ONE `aria-current="page"`
                            // token belongs to the document's route navigation (AI Ops UI §7.1).
                            button type="button" class="files-breadcrumb" data-path="" aria-current="location" disabled {
                                "workspace"
                            }
                        }
                    }
                }
                p id="files-status" class="files-status" role="status" aria-live="polite" data-state="loading" tabindex="-1" {
                    "Loading workspace files…"
                }
                button id="files-retry" class="files-retry" type="button" hidden { "Retry files" }
                ul id="files-list" class="files-list" aria-label="Workspace files" hidden {}
                // The preview stays hidden until a bounded answer succeeds. Its <pre> keeps file
                // content out of the semantic tree; only the controls and status are named there.
                section id="files-preview-pane" class="files-preview" hidden {
                    p id="files-preview-status" class="files-preview-status" role="status" aria-live="polite" data-state="loading" tabindex="-1" {
                        "Loading workspace preview…"
                    }
                    button id="files-preview-close" class="files-preview-close" type="button" hidden { "Close preview" }
                    pre id="files-preview-text" class="files-preview-text" tabindex="0" aria-label="Workspace preview text" {}
                }
                // The diff trigger belongs to the Files tool, not to the Work view's event row:
                // in the flat IA the two views are never open at once. The event row still carries a
                // class-delegated control; this one is the keyboard-reachable Files trigger.
                @if let Some((path, session)) = diff_trigger {
                    button id="file-diff" class="files-diff-button" type="button"
                        data-path=(path) data-session=(session) { "Show what changed" }
                }
                // One shared diff pane, closed until a bounded diff answer succeeds. Its <pre>
                // keeps diff content out of the semantic tree, exactly like the preview's, and no
                // second id is minted per write row.
                section id="file-diff-pane" class="files-diff" hidden {
                    p id="file-diff-status" class="files-diff-status" role="status" aria-live="polite" data-state="loading" tabindex="-1" {
                        "Loading file diff…"
                    }
                    button id="file-diff-close" class="files-diff-close" type="button" hidden { "Close diff" }
                    pre id="file-diff-text" class="files-diff-text" tabindex="0" aria-label="Workspace diff text" {}
                }
            }
            section id="ops-pane" class="workspace-view-pane" role="tabpanel"
                aria-labelledby="ops-tab" hidden[initial_view != "operations"] {
                p id="ops-status" class="ops-status" role="status" aria-live="polite" data-state="loading" tabindex="-1" {
                    "Loading operations…"
                }
                ul id="ops-list" class="ops-list" aria-label="Operations" hidden {}
            }
        }
    }
}
