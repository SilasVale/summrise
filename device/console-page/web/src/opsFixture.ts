/** Test-only fixture: one running, one failed and one ok per required card family. */
import { OPS_UI_CARDS, type OpsEventView, type OpsUiCard } from "./opsTypes";

export function makeOpsEvent(card: OpsUiCard, overrides: Partial<OpsEventView> = {}): OpsEventView {
  const index = OPS_UI_CARDS.indexOf(card);
  const base: OpsEventView = {
    id: `e-${card}`,
    run: "run-4c1e",
    txn: "txn-91",
    call: `call-${index}`,
    session: "session-7f3a",
    step: index + 1,
    seq: index + 1,
    ui_card: card,
    lifecycle: "recorded",
    status: index === 0 ? "running" : index === 1 ? "failed" : "ok",
    at_ms: 1_735_000_000_000 + index * 2000,
    time: `14:02:${String(11 - index).padStart(2, "0")}`,
    duration_ms: index === 0 ? undefined : 12 + index,
    error_kind: index === 1 ? "txn_unknown" : undefined,
    actor: "client",
    args_summary: `redacted ${card} arguments`,
    result_summary: `redacted ${card} result`,
    frame: { kind: "viewport", id: `frame${index}`, seq: index, ts_ms: 1_735_000_000_000 },
    links: { evidence: `/audit/${card}` },
    step_label: card === "agent_step" ? "repair CI" : undefined,
    goal_ref: "goal-1",
    plan_ref: "plan item 3",
    url: "https://example.invalid/installer",
    frame_id: `frame${index}`,
    viewport_w: 1280,
    viewport_h: 800,
    shot_id: `shot-${index}`,
    captured_at_ms: 1_735_000_000_000,
    size: "144 KB",
    session_id: "session-7f3a",
    command: "***",
    output_summary: "***",
    path: "src/a.rs",
    added: 3,
    removed: 1,
    hunks: 1,
    target: "src/a.rs",
    verb: "write",
    scope: "DESKTOP-9VH92BJ · writes ./dist",
    pipeline: "installer",
    run_id: "ci-812",
    stage: "build",
    conclusion: "success",
    request_id: `req-${index}`,
    action: "terminal.ask",
    rationale: "reported by host · re-run installer",
    decision: "allow"
  };
  return { ...base, ...overrides };
}

/** Exactly one of every `ui_card`, in canonical order. */
export const TEN_CARDS: OpsEventView[] = OPS_UI_CARDS.map((card) => makeOpsEvent(card));
