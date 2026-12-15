// GENERATED FILE - DO NOT EDIT.
// Source: device/console-logic/src/payload.rs
// Regenerate: cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- payload-contract
// Check:      cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- payload-contract --check

import { check, decode, type ShapeOf } from "./decode";

/** A server refusal or a transport failure, with the code a user can act on. */
export interface FrameStreamError {
  code: string;
  required?: string;
}
export const FrameStreamErrorShape: ShapeOf<FrameStreamError> = {
  kind: "object",
  fields: {
    code: { shape: { kind: "string" } },
    required: { shape: { kind: "string" }, optional: true },
  },
};
export function decodeFrameStreamError(text: string): FrameStreamError | null {
  return decode<FrameStreamError>(FrameStreamErrorShape, text, "FrameStreamError");
}

/** One selectable target: a redacted viewer gets the id only. */
export interface FrameTarget {
  id: string;
  title?: string;
  url?: string;
}
export const FrameTargetShape: ShapeOf<FrameTarget> = {
  kind: "object",
  fields: {
    id: { shape: { kind: "string" } },
    title: { shape: { kind: "string" }, optional: true },
    url: { shape: { kind: "string" }, optional: true },
  },
};
export function decodeFrameTarget(text: string): FrameTarget | null {
  return decode<FrameTarget>(FrameTargetShape, text, "FrameTarget");
}

/** A target list; `error` names a failed device list fetch, never an empty success. */
export interface FrameTargets {
  available: FrameTarget[];
  current?: string;
  error?: string;
}
export const FrameTargetsShape: ShapeOf<FrameTargets> = {
  kind: "object",
  fields: {
    available: { shape: { kind: "array", of: FrameTargetShape } },
    current: { shape: { kind: "string" }, optional: true },
    error: { shape: { kind: "string" }, optional: true },
  },
};
export function decodeFrameTargets(text: string): FrameTargets | null {
  return decode<FrameTargets>(FrameTargetsShape, text, "FrameTargets");
}

/** The answer to an in-band `{target}` bind/switch. */
export interface FrameTargetControl {
  applied: boolean;
  target?: string;
  gen?: number;
  reason?: string;
}
export const FrameTargetControlShape: ShapeOf<FrameTargetControl> = {
  kind: "object",
  fields: {
    applied: { shape: { kind: "boolean" } },
    target: { shape: { kind: "string" }, optional: true },
    gen: { shape: { kind: "number" }, optional: true },
    reason: { shape: { kind: "string" }, optional: true },
  },
};
export function decodeFrameTargetControl(text: string): FrameTargetControl | null {
  return decode<FrameTargetControl>(FrameTargetControlShape, text, "FrameTargetControl");
}

/** The footer's counts, from the machine read and how many of its rows the merge kept. */
export interface MachineCounts {
  contributed: number;
  state?: string;
  unknown: boolean;
  journal: boolean;
  error?: string | null;
  more: boolean;
  paged: boolean;
  readingOlder: boolean;
  olderError: string | null;
}
export const MachineCountsShape: ShapeOf<MachineCounts> = {
  kind: "object",
  fields: {
    contributed: { shape: { kind: "number" } },
    state: { shape: { kind: "string" }, optional: true },
    unknown: { shape: { kind: "boolean" } },
    journal: { shape: { kind: "boolean" } },
    error: { shape: { kind: "nullable", of: { kind: "string" } }, optional: true },
    more: { shape: { kind: "boolean" } },
    paged: { shape: { kind: "boolean" } },
    readingOlder: { shape: { kind: "boolean" } },
    olderError: { shape: { kind: "nullable", of: { kind: "string" } } },
  },
};
export function decodeMachineCounts(text: string): MachineCounts | null {
  return decode<MachineCounts>(MachineCountsShape, text, "MachineCounts");
}

/** One update-card row: a fact's key, its label, and the text or the moment the card shows. */
export interface UpdateRow {
  key: string;
  label: string;
  text?: string;
  exact?: string;
  absent?: boolean;
  atMs?: number;
}
export const UpdateRowShape: ShapeOf<UpdateRow> = {
  kind: "object",
  fields: {
    key: { shape: { kind: "string" } },
    label: { shape: { kind: "string" } },
    text: { shape: { kind: "string" }, optional: true },
    exact: { shape: { kind: "string" }, optional: true },
    absent: { shape: { kind: "boolean" }, optional: true },
    atMs: { shape: { kind: "number" }, optional: true },
  },
};
export function decodeUpdateRow(text: string): UpdateRow | null {
  return decode<UpdateRow>(UpdateRowShape, text, "UpdateRow");
}

/** The mounted window's bounds; the shell slices its own rows with them. */
export interface OpsVirtualWindow {
  start: number;
  end: number;
  total: number;
  topPx?: number;
  bottomPx?: number;
}
export const OpsVirtualWindowShape: ShapeOf<OpsVirtualWindow> = {
  kind: "object",
  fields: {
    start: { shape: { kind: "number" } },
    end: { shape: { kind: "number" } },
    total: { shape: { kind: "number" } },
    topPx: { shape: { kind: "number" }, optional: true },
    bottomPx: { shape: { kind: "number" }, optional: true },
  },
};
export function decodeOpsVirtualWindow(text: string): OpsVirtualWindow | null {
  return decode<OpsVirtualWindow>(OpsVirtualWindowShape, text, "OpsVirtualWindow");
}

/** What the terminal did with a tool answer. */
export type TerminalDelivery = "not_sent" | "outcome_unknown" | "answered";
export const TerminalDeliveryShape: ShapeOf<TerminalDelivery> = {
  kind: "literals",
  values: ["not_sent", "outcome_unknown", "answered"],
};
export function isTerminalDelivery(value: unknown): value is TerminalDelivery {
  return check(TerminalDeliveryShape, value, "TerminalDelivery");
}
export function decodeTerminalDelivery(text: string): TerminalDelivery | null {
  return decode<TerminalDelivery>(TerminalDeliveryShape, text, "TerminalDelivery");
}
