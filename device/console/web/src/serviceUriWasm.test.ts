// THE ORACLE FOR THE SERVICE URI MIGRATION.
//
// `service-uri.ts`'s parsing, door check, formatting and refusal sentences now come from wasm
// (`service_uri_*` in device/console-logic). This file keeps the pre-migration TypeScript
// verbatim as the oracle and asserts the migrated functions answer exactly the same over a
// matrix. The one boundary neither side can close is a bounded scheme cut through the middle
// of a surrogate pair: JS keeps the lone surrogate, a Rust string cannot hold it, so the
// matrix cuts only on pair boundaries (as `short_id`'s Rust tests already document).
import { describe, expect, it } from "vitest";
import {
  doorRefusal,
  formatServiceUri,
  parseServiceUri,
  serviceNameOf,
  serviceUriSentence,
  type ServiceDoor,
  type ServiceUri,
  type ServiceUriError,
  type ServiceUriRead,
} from "./service-uri";

// ── The pre-migration TypeScript, as the oracle ──────────────────────────────────────────────

const RESERVED = "/?#@%:";
const NAME_MAX = 64;
const SCHEME_SHOWN = 16;

function oracleNameByteLength(name: string): number {
  return new TextEncoder().encode(name).length;
}

function oracleNameError(name: string): ServiceUriError | null {
  if (oracleNameByteLength(name) > NAME_MAX) {
    return { kind: "authority", reason: `a service name is at most ${NAME_MAX} bytes` };
  }
  if (!/^[a-z0-9.-]+$/.test(name)) {
    return { kind: "authority", reason: "a service name is a-z, 0-9, '.' and '-' only" };
  }
  if (name.startsWith(".") || name.endsWith(".") || name.includes("..")) {
    return { kind: "authority", reason: "a service name has no empty dot segment" };
  }
  return null;
}

function oracleParse(value: string): ServiceUriRead | null {
  const marker = value.indexOf("://");
  if (marker < 0) return null;
  const schemeText = value.slice(0, marker);
  const scheme = schemeText.toLowerCase();
  if (scheme !== "mcp" && scheme !== "panel") {
    return { kind: "unknown_scheme", scheme: schemeText };
  }
  const authority = value.slice(marker + "://".length);
  if (authority === "") return { kind: "missing_authority" };
  for (const part of authority) {
    if (RESERVED.includes(part)) return { kind: "reserved_part", part };
  }
  return oracleNameError(authority) ?? ({ scheme, name: authority } as ServiceUri);
}

function oracleIsUri(read: ServiceUriRead): read is ServiceUri {
  return "scheme" in read && "name" in read;
}

function oracleDoorRefusal(uri: ServiceUri, door: ServiceDoor): ServiceUriError | null {
  const expected = door === "device" ? "mcp" : "panel";
  return uri.scheme === expected ? null : { kind: "wrong_door", scheme: uri.scheme };
}

function oracleFormat(uri: ServiceUri): string {
  return `${uri.scheme}://${uri.name}`;
}

function oracleNameOf(value: string): string | null {
  const read = oracleParse(value);
  if (read === null) return value;
  return oracleIsUri(read) ? read.name : null;
}

function oracleBoundedScheme(scheme: string): string {
  return scheme.length <= SCHEME_SHOWN ? scheme : `${scheme.slice(0, SCHEME_SHOWN)}…`;
}

function oracleSentence(error: ServiceUriError, door: ServiceDoor): string {
  switch (error.kind) {
    case "wrong_door":
      return error.scheme === "panel"
        ? "panel:// addresses the device panel; pass mcp:// or a device id/name"
        : "mcp:// addresses an MCP service; pass panel:// or a device id";
    case "unknown_scheme":
      return `${oracleBoundedScheme(error.scheme)}:// is not a service address; pass ${
        door === "device" ? "mcp://<service> or a device id/name" : "panel://<device id> or a device id"
      }`;
    case "missing_authority":
      return `The service address names nothing after ://; pass ${
        door === "device" ? "mcp://<service> or a device id/name" : "panel://<device id> or a device id"
      }`;
    case "reserved_part":
      return `The service address carries "${error.part}" after its name; only <scheme>://<name> is read in v1`;
    case "authority":
      return `The service name is not valid: ${error.reason}; pass ${
        door === "device" ? "mcp://<service> or a device id/name" : "panel://<device id> or a device id"
      }`;
  }
}

// ── The matrix ───────────────────────────────────────────────────────────────────────────────

const PANEL_ID = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

const values: string[] = [
  // The golden v1 addresses, and scheme case that normalizes (authority never does).
  "mcp://terminal",
  "mcp://gpu-0.node-1",
  `panel://${PANEL_ID}`,
  "MCP://terminal",
  "Panel://terminal",
  "MCP://Files",
  "mcp://-a-",
  // No marker: the legacy bare-name path, byte for byte.
  "files",
  "ALPHA",
  "a".repeat(64),
  "gpu-0.node-1",
  "",
  "mcp:terminal",
  "mcp:/terminal",
  // Unknown schemes are refused with their spelling kept, never re-read as names.
  "http://terminal",
  "HTTP://terminal",
  "file:///etc",
  "://terminal",
  "://",
  "a://b",
  "mäp://terminal",
  "ＭＣＰ://terminal",
  `${"x".repeat(500)}://terminal`,
  `${"😀".repeat(9)}://terminal`,
  `${"x".repeat(16)}://terminal`,
  `${"x".repeat(17)}://terminal`,
  // Missing authority, in either scheme's case.
  "mcp://",
  "panel://",
  "MCP://",
  // Reserved parts: each character, the first one wins, and the scan precedes the name rule.
  "mcp://x/y",
  "mcp://x?y",
  "mcp://x#y",
  "mcp://x@y",
  "mcp://x%2e",
  "mcp://x:1",
  "mcp://x?y/z",
  "panel://x/y",
  "mcp://ä/x",
  // The name rule: byte bound (bytes, not characters), charset, dot segments.
  `mcp://${"a".repeat(64)}`,
  `mcp://${"a".repeat(65)}`,
  `mcp://${"ä".repeat(32)}`,
  `mcp://${"ä".repeat(33)}`,
  "mcp://A",
  "mcp://a..b",
  "mcp://.a",
  "mcp://a.",
  "mcp://a_b",
  "mcp://ä",
  "mcp://a b",
];

const doors: ServiceDoor[] = ["device", "panel"];

/** Every refusal the matrix can produce, plus one hand-built error of each kind. */
function oracleErrors(): ServiceUriError[] {
  const seen = new Set<string>();
  const errors: ServiceUriError[] = [];
  const add = (error: ServiceUriError) => {
    const key = JSON.stringify(error);
    if (!seen.has(key)) {
      seen.add(key);
      errors.push(error);
    }
  };
  for (const value of values) {
    const read = oracleParse(value);
    if (read !== null && !oracleIsUri(read)) add(read);
    if (read !== null && oracleIsUri(read)) {
      for (const door of doors) {
        const refusal = oracleDoorRefusal(read, door);
        if (refusal !== null) add(refusal);
      }
    }
  }
  add({ kind: "wrong_door", scheme: "panel" });
  add({ kind: "wrong_door", scheme: "mcp" });
  add({ kind: "unknown_scheme", scheme: "x".repeat(500) });
  add({ kind: "unknown_scheme", scheme: "😀".repeat(9) });
  return errors;
}

describe("the wasm service URI decisions match the pre-migration TypeScript", () => {
  it.each(values.map((value, index) => [index, value] as const))("parseServiceUri case %s %j", (_index, value) => {
    expect(parseServiceUri(value)).toEqual(oracleParse(value));
  });

  it.each(values.map((value, index) => [index, value] as const))("serviceNameOf case %s %j", (_index, value) => {
    expect(serviceNameOf(value)).toBe(oracleNameOf(value));
  });

  it.each(values.map((value, index) => [index, value] as const))(
    "door, format and sentence over case %s %j",
    (_index, value) => {
      const read = oracleParse(value);
      if (read === null || !oracleIsUri(read)) return;
      expect(formatServiceUri(read)).toBe(oracleFormat(read));
      for (const door of doors) {
        expect(doorRefusal(read, door)).toEqual(oracleDoorRefusal(read, door));
      }
    },
  );

  it.each(oracleErrors().flatMap((error, index) => doors.map((door) => [index, door, error] as const)))(
    "serviceUriSentence case %s at %s",
    (_index, door, error) => {
      expect(serviceUriSentence(error, door)).toBe(oracleSentence(error, door));
    },
  );

  it("bounds the echoed scheme in a refusal sentence", () => {
    const read = parseServiceUri(`${"x".repeat(500)}://terminal`);
    expect(read).not.toBeNull();
    const sentence = serviceUriSentence(read as Exclude<typeof read, ServiceUri | null>, "device");
    expect(sentence.length).toBeLessThan(160);
    expect(sentence).toContain("…");
  });
});
