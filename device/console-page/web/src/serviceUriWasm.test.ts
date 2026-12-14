// Dual-run equivalence for the service-uri.ts migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (nameByteLength / nameError / parseServiceUri / doorRefusal / formatServiceUri / serviceNameOf /
// boundedScheme / serviceUriSentence) at the migration commit. The candidate is the same inputs
// through the wasm-backed exports of service-uri.ts. Same input must give same output over the
// existing cases and the boundaries between them: the golden v1 addresses, the bare-name path,
// the normalized scheme and the never-normalized authority, the closed scheme set, the missing
// authority, the reserved characters in authority order, the one name rule at 64/65 bytes and for
// multibyte text, both doors, and the bounded echo of a long refused scheme.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import {
  doorRefusal,
  formatServiceUri,
  isServiceUri,
  parseServiceUri,
  serviceNameOf,
  serviceUriSentence,
  type ServiceUri,
  type ServiceUriError
} from "./service-uri";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

const ORACLE_RESERVED = "/?#@%:";
const ORACLE_NAME_MAX = 64;
const ORACLE_SCHEME_SHOWN = 16;

type OracleUriScheme = "mcp" | "panel";
type OracleDoor = "device" | "panel";
type OracleServiceUri = { scheme: OracleUriScheme; name: string };
type OracleServiceUriError =
  | { kind: "unknown_scheme"; scheme: string }
  | { kind: "missing_authority" }
  | { kind: "reserved_part"; part: string }
  | { kind: "authority"; reason: string }
  | { kind: "wrong_door"; scheme: OracleUriScheme };
type OracleServiceUriRead = OracleServiceUri | OracleServiceUriError;

function oracleNameByteLength(name: string): number {
  return new TextEncoder().encode(name).length;
}

function oracleNameError(name: string): OracleServiceUriError | null {
  if (oracleNameByteLength(name) > ORACLE_NAME_MAX) {
    return { kind: "authority", reason: `a service name is at most ${ORACLE_NAME_MAX} bytes` };
  }
  if (!/^[a-z0-9.-]+$/.test(name)) {
    return { kind: "authority", reason: "a service name is a-z, 0-9, '.' and '-' only" };
  }
  if (name.startsWith(".") || name.endsWith(".") || name.includes("..")) {
    return { kind: "authority", reason: "a service name has no empty dot segment" };
  }
  return null;
}

function oracleParseServiceUri(value: string): OracleServiceUriRead | null {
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
    if (ORACLE_RESERVED.includes(part)) return { kind: "reserved_part", part };
  }
  return oracleNameError(authority) ?? { scheme, name: authority };
}

function oracleDoorRefusal(
  uri: OracleServiceUri,
  door: OracleDoor
): OracleServiceUriError | null {
  const expected: OracleUriScheme = door === "device" ? "mcp" : "panel";
  return uri.scheme === expected ? null : { kind: "wrong_door", scheme: uri.scheme };
}

function oracleFormatServiceUri(uri: OracleServiceUri): string {
  return `${uri.scheme}://${uri.name}`;
}

function oracleServiceNameOf(value: string): string | null {
  const read = oracleParseServiceUri(value);
  if (read === null) return value;
  return "scheme" in read && "name" in read ? read.name : null;
}

function oracleBoundedScheme(scheme: string): string {
  return scheme.length <= ORACLE_SCHEME_SHOWN ? scheme : `${scheme.slice(0, ORACLE_SCHEME_SHOWN)}…`;
}

function oracleServiceUriSentence(error: OracleServiceUriError, door: OracleDoor): string {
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

// ── Cases: the existing suite's tables and the boundaries between them ─────────────────────

const PANEL_ID = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

const parseCases = [
  "mcp://terminal",
  "mcp://gpu-0.node-1",
  `panel://${PANEL_ID}`,
  "MCP://terminal",
  "MCP://Files",
  "Panel://terminal",
  "files",
  "ALPHA",
  "",
  "mcp:terminal",
  "http://terminal",
  "file:///etc",
  "://terminal",
  "mcp://",
  "panel://",
  "mcp://x/y",
  "mcp://x?y",
  "mcp://x#y",
  "mcp://x@y",
  "mcp://x%2e",
  "mcp://x:1",
  "mcp://x?y/z",
  `mcp://${"a".repeat(64)}`,
  `mcp://${"a".repeat(65)}`,
  "mcp://A",
  "mcp://a..b",
  "mcp://.a",
  "mcp://a.",
  "mcp://a_b",
  "mcp://ä",
  `${"x".repeat(500)}://terminal`,
  `${"x".repeat(16)}://terminal`,
  `${"x".repeat(17)}://terminal`
];

describe("parseServiceUri matches the pre-migration grammar", () => {
  for (const value of parseCases) {
    it(JSON.stringify(value.length > 40 ? `${value.slice(0, 40)}…` : value), () => {
      expect(parseServiceUri(value)).toEqual(oracleParseServiceUri(value));
      expect(serviceNameOf(value)).toEqual(oracleServiceNameOf(value));
      const read = parseServiceUri(value);
      if (read !== null && isServiceUri(read)) {
        expect(formatServiceUri(read)).toBe(oracleFormatServiceUri(read));
      }
    });
  }
});

describe("doorRefusal matches the pre-migration rule", () => {
  const uris: ServiceUri[] = [
    { scheme: "mcp", name: "terminal" },
    { scheme: "panel", name: PANEL_ID }
  ];
  for (const uri of uris) {
    for (const door of ["device", "panel"] as const) {
      it(`${uri.scheme} at ${door}`, () => {
        expect(doorRefusal(uri, door)).toEqual(oracleDoorRefusal(uri, door));
      });
    }
  }
});

describe("serviceUriSentence matches the pre-migration wording", () => {
  const errors: ServiceUriError[] = [
    { kind: "wrong_door", scheme: "panel" },
    { kind: "wrong_door", scheme: "mcp" },
    { kind: "unknown_scheme", scheme: "http" },
    { kind: "unknown_scheme", scheme: "x".repeat(500) },
    { kind: "missing_authority" },
    { kind: "reserved_part", part: "?" },
    { kind: "authority", reason: "a service name is a-z, 0-9, '.' and '-' only" }
  ];
  for (const error of errors) {
    for (const door of ["device", "panel"] as const) {
      it(`${error.kind} at ${door}`, () => {
        expect(serviceUriSentence(error, door)).toBe(oracleServiceUriSentence(error, door));
      });
    }
  }
});
