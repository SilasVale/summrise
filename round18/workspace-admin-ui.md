# Workspace admin UI (R37, UI lane)

Access page wiring for the workspace policy routes from PR #193 (`GET /workspace`,
`POST /workspace/policy`, `POST /workspace/grants`), on `origin/main` `d4caa990`.

- Worktree: `.superpowers/worktrees/r37-workspace-admin`, branch `feat/r37-workspace-admin`
  (rebased onto `main` `53c76652` after #196/#197 moved it; force-pushed with lease).
- PR: #202 (https://github.com/SilasVale/summrise/pull/202) · merge sha: (filled after CI)

## What changed

| File | Change |
| --- | --- |
| `device/console/web/src/api.ts` | `WorkspaceView` type; `api.workspace()`, `api.setWorkspacePolicy(policy)`, `api.grantWorkspaceDevice(device_id)`. The two writes POST JSON `{policy}` / `{device_id}` and every route answers the whole view. |
| `device/console/web/src/WorkspaceAdmin.tsx` | New Access-page section: policy in force, principal count, workspace name, granted device list (fleet name when the id is known), Open/Strict switch with a confirmation step, bounded grant form (64 hex chars, maxlength 64, canonicalised to lowercase). |
| `device/console/web/src/App.tsx` | Access page renders `<WorkspaceAdmin devices={devices} />` above the connect sheet. |
| `device/console/web/src/app.css` | The section's layout only; every atom (`panel`, `seg`, `field`, `notice`, `hint`, `chip`, `error`) is reused. |
| `device/console/web/src/WorkspaceAdmin.test.tsx` | Render, loading, empty grants, refused read + retry, confirmed switch, cancelled switch, refused switch, grant, refused grant, bounded input. |
| `device/console/web/src/api.test.ts` | The three routes' path, method and exact JSON body. |
| `device/console/web/src/App.test.tsx` | The api mock gains the three methods (Access now mounts the section). |
| `device/console/web/src/a11y-guards.test.ts` | The new error-drawing component joins the assertive-live-region guard. |
| `device/console/web/src/App.legacy.test.ts` | The flag-off legacy subtree hash is rebaselined: the Access page gained a section (a deliberate product change, caught by CI's full suite). |
| `device/console/web/dist/index.html` | Rebuilt bundle. |

## Honest states

- **Loading:** `Reading the workspace policy…` until `GET /workspace` answers.
- **Refused:** the server's stable code is printed verbatim (`workspace_policy_denied`, …) beside a
  sentence, with a Retry for the read. A refused write keeps the old view and prints its code.
- **No devices:** an empty grant list is a sentence (`No devices granted…`), never a blank list.
- **Unknown id:** a granted id the fleet read does not know is drawn by its short id, not hidden.

The switch asks once before writing (the confirm sentence says what Open/Strict does to reach);
the grant input is bounded by the id's own length and the submit stays disabled until 64 hex chars
are present.

## Acceptance

Commands run in `device/console/web` on this worktree:

```
npx vitest run src/WorkspaceAdmin.test.tsx   -> 10 passed
npx vitest run src/api.test.ts               -> 40 passed
npx vitest run src/App.test.tsx              -> 121 passed
npx vitest run src/a11y-guards.test.ts src/layoutContract.test.ts -> 41 passed
npx tsc --noEmit                            -> rc 0
```

From the repository root, after committing the rebuilt page:

```
./scripts/build-web.sh --check              -> rc 0
```

The machine was under load average ~19 from other lanes, so the first vitest runs hit the 60 s
worker-start timeout; the same commands passed once load dropped. No test was skipped or retried
with a different filter to hide a failure.
