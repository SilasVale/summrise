# Archive — superseded specs and plans

These documents are kept for history only. They do **not** describe the current
product; do not use them as the spec or plan for new work. They were moved here
on 2026-11-25 during the docs cleanup (task-16) rather than deleted, so the
decisions they record stay auditable.

| Document | Why it is stale |
|---|---|
| `2026-10-27-console-page-in-rust.md` | Describes the Rust (`maud`/`htmx`) console page as the shipping UI. That rendering half was reversed by [`2026-11-02-the-console-ui-is-react.md`](../specs/2026-11-02-the-console-ui-is-react.md): the console app is React/TSX again, and the Rust page was removed after parity. |
| `2026-10-27-console-page-phase-1.md` | Phase-1 plan for the now-reverted `/next` Rust console slice. Its goal ("the React page stays at `/`") and every constraint describe a state that no longer exists. |
| `2026-10-27-console-page-phase-2.md` | Phase-2 plan for the same reverted `/next` slice; it extends a document that is already stale. |
| `2026-10-22-the-desktop-shell-decision.md` | The desktop-shell decision was superseded by the later architecture of record (`../../design/architecture-of-record-2026-11-12.md`). It is kept to show why Electron was dropped, but is no longer the governing decision. |
| `2026-10-14-saisi-mail-inbox-design.md` | An unapproved design with no corresponding code. It never left the design stage and should not be read as a committed product direction. |

Live contracts were deliberately **not** touched by this cleanup:
[`layout-contract.json`](../specs/layout-contract.json),
[`audit-buckets.json`](../specs/audit-buckets.json),
[`2026-11-12-device-wire-shapes.md`](../specs/2026-11-12-device-wire-shapes.md),
[`architecture-of-record-2026-11-12.md`](../../design/architecture-of-record-2026-11-12.md),
and [`capability-hub-2026-11-02.md`](../../design/capability-hub-2026-11-02.md).
