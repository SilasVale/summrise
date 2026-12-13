// THE ORACLE FOR THE RUN LINK MIGRATION (AND THE OPS SHORT ID CLOSING).
//
// `run-link.ts`'s fragment grammar now comes from wasm (`run_*` in device/console-logic),
// and `opsMerge.ts`'s `shortId` export delegates to the same Rust cut its grouping labels
// use. This file keeps both pre-migration TypeScript implementations verbatim as oracles
// and asserts the migrated functions answer exactly the same over a matrix. The encoding
// spellings themselves stay the seam's (`encodeURIComponent` on both sides).
import { describe, expect, it } from "vitest";
import { shortId } from "./opsMerge";
import { parseRunLink, runLink } from "./run-link";

// ── The pre-migration TypeScript, as the oracles ─────────────────────────────────────────────

function oracleRunLink(deviceId: string, runId: string): string {
  return "#run/" + encodeURIComponent(deviceId) + "/" + encodeURIComponent(runId);
}

function oracleParseRunLink(hash: string): { deviceId: string; runId: string } | null {
  const match = /^#run\/([^/]+)\/([^/]+)$/.exec(hash);
  if (!match) return null;
  try {
    return { deviceId: decodeURIComponent(match[1]), runId: decodeURIComponent(match[2]) };
  } catch {
    return null;
  }
}

function oracleOpsShortId(id: string): string {
  return id.length <= 12 ? id : `${id.slice(0, 8)}…`;
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const linkPairs: [string, string][] = [
  ["device-1", "run-1"],
  ["dev/ice", "run 1"],
  ["100%", "a+b"],
  ["tööls", "😀run"],
  ["", "run-1"],
  ["device-1", ""]
];

const hashes: string[] = [
  "",
  "#run",
  "#run/",
  "#run/d1",
  "#run/d1/",
  "#run//r1",
  "#run/d1/r1",
  "#run/d1/r1/extra",
  "#run/dev%2Fice/run%201",
  "#run/%E2%9C%93/%E2%9C%93",
  "#run/%E0%A4%A/r1",
  "#run/d1/%ZZ",
  "#run/d1/%2",
  "#run/d1/%C0%80",
  "#run/d1/%41%42",
  "#run/a\nb/c",
  "#other/d1/r1",
  "#run/d1/r1 "
];

const shortIds: string[] = [
  "",
  "short",
  "0123456789ab",
  "0123456789abc",
  "session-0123456789abcdef0123456789abcdef",
  "😀".repeat(7),
  "01234567😀xy",
  "01234567😀xyz"
];

describe("the wasm run links and ops short id match the pre-migration TypeScript", () => {
  it.each(linkPairs.map(([deviceId, runId], index) => [index, deviceId, runId] as const))(
    "runLink case %s",
    (_index, deviceId, runId) => {
      expect(runLink(deviceId, runId)).toBe(oracleRunLink(deviceId, runId));
    }
  );

  it.each(hashes.map((hash, index) => [index, hash] as const))("parseRunLink case %s", (_index, hash) => {
    expect(parseRunLink(hash)).toEqual(oracleParseRunLink(hash));
  });

  it.each(linkPairs.map(([deviceId, runId], index) => [index, deviceId, runId] as const))(
    "round-trip case %s",
    (_index, deviceId, runId) => {
      expect(parseRunLink(runLink(deviceId, runId))).toEqual(oracleParseRunLink(oracleRunLink(deviceId, runId)));
    }
  );

  it.each(shortIds.map((id, index) => [index, id] as const))("ops shortId case %s", (_index, id) => {
    expect(shortId(id)).toBe(oracleOpsShortId(id));
  });
});
