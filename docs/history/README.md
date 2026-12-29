# History archive

**Historical records — not current instructions.** On 2026-12-27, during the C1 current-truth
convergence of the hardening plan (`docs/design/2026-12-27-hardening-plan.md`), the per-release
"Prior state" stacks and older prior records were moved out of the living documents into dated
archives here; the 2.2.14 current blocks followed at the v2.2.15 closeout; the 2.2.17 patch current blocks followed at the v2.2.18 closeout; the 2.2.18 page-fix current blocks followed at the v2.2.19 closeout; the 2.2.19 page-fix current blocks followed at the v2.2.20 closeout. The facts are kept as written; only relative links were adjusted for this directory
and stale headings were demoted.

Current truth lives in the living documents:

- [docs/RELEASE.md](../RELEASE.md) — current release (2.2.20) and acceptance boundary.
- [docs/PRODUCT.md](../PRODUCT.md) — the canonical product statement.
- [docs/ARCHITECTURE.md](../ARCHITECTURE.md) — the engineering map.
- [docs/OPERATIONS.md](../OPERATIONS.md) — build, test, install, update, release.
- [AGENTS.md](../../AGENTS.md) and [README.md](../../README.md) — repository rules and front page.
- [docs/design/2026-12-17-local-first-status.md](../design/2026-12-17-local-first-status.md) — the
  living handoff (current 2.2.20 block; its own older prior blocks remain in that file).
- [docs/README.md](../README.md) — the document index.

## Archives

| Archive | Moved from | Contents |
|---|---|---|
| [2026-12-29-v2.2.19-release.md](2026-12-29-v2.2.19-release.md) | `docs/RELEASE.md`, `AGENTS.md`, `README.md`, `docs/PRODUCT.md`, `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md`, `docs/design/2026-12-17-local-first-status.md`, `docs/PILOT.md` | The 2.2.19 page-fix release current blocks (quiet task thread, browser-following language, `清除测试任务 (N)` + clear-tests route, release-cleanup ended-test clearing, 2.2.19 reruns/rollback/cleanup). |
| [2026-12-29-v2.2.18-release.md](2026-12-29-v2.2.18-release.md) | `docs/RELEASE.md`, `AGENTS.md`, `README.md`, `docs/PRODUCT.md`, `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md`, `docs/design/2026-12-17-local-first-status.md`, `docs/PILOT.md` | The 2.2.18 page-fix release current blocks (in-task `操作显示` live card, Chinese `本机工具` drawer, same-version rollback state, refreshed page markers, 2.2.18 reruns/rollback/cleanup). |
| [2026-12-28-v2.2.17-release.md](2026-12-28-v2.2.17-release.md) | `docs/RELEASE.md`, `AGENTS.md`, `README.md`, `docs/PRODUCT.md`, `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md`, `docs/design/2026-12-17-local-first-status.md`, `docs/PILOT.md`, `docs/design/2026-12-27-e2a-internal-signing.md` | The 2.2.17 patch release current blocks (four fixes, Phase 3 start, R-3 rerun, device rollback drill). |
| [2026-12-27-v2.2.16-release.md](2026-12-27-v2.2.16-release.md) | `docs/RELEASE.md`, `AGENTS.md`, `README.md`, `docs/PRODUCT.md`, `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md`, `docs/design/2026-12-17-local-first-status.md`, `docs/PILOT.md`, `docs/design/2026-12-27-e2a-internal-signing.md` | The 2.2.16 single-release current blocks (attribution/trust, one-task page, device rollback known defect) |
| [2026-12-27-v2.2.15-release.md](2026-12-27-v2.2.15-release.md) | `docs/RELEASE.md`, `AGENTS.md`, `README.md`, `docs/PRODUCT.md`, `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md`, `docs/design/2026-12-17-local-first-status.md` | The 2.2.15 hardening-release block and the superseded 2.2.15 current-state summaries moved from the living documents when 2.2.16 closed out. |
| [2026-12-26-v2.2.14-release.md](2026-12-26-v2.2.14-release.md) | `docs/RELEASE.md`, `AGENTS.md`, `README.md`, `docs/PRODUCT.md`, `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md` | The 2.2.14 read-only desktop workbench release block, and the superseded 2.2.14 current-state summaries moved from the living documents when 2.2.15 closed out. |
| [2026-12-26-release-history.md](2026-12-26-release-history.md) | `docs/RELEASE.md` | 2.2.13–2.2.0 prior release blocks, the old "Where the release stands" table, the 2.2.7–2.2.0 canary records, the 2.2.1 hostless candidate record, the old release-tooling state and the 2.2.0 canary checklist. |
| [2026-12-26-prior-state.md](2026-12-26-prior-state.md) | `AGENTS.md`, `docs/PRODUCT.md`, `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md` | 2.2.13–2.2.1 prior-state blocks, the 2026-12-20/2026-12-19 status updates, the old 2026-12-19 "Cutting a release" text, the 2.2.0 canary runtime notes and the old 2.2.1 page-shape description. |

## Using the archive

- Treat everything in `docs/history/` as a dated record. When it disagrees with a living document,
  the living document wins; the current release is 2.2.20 in `docs/RELEASE.md` and the page
  shape is the 2.2.20 one-task page with the quiet task thread, in-task `操作显示` live card and `本机工具` drawer in `docs/PRODUCT.md`.
- Do not add new current truth here. When a new release closes out, move the superseded current
  block from the living document into a new dated archive (or append it under a new dated heading)
  and keep a one-line link in the living document.
