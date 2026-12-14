// The page's half of the service namespace (ADR `arch-a3-namespace-design.md` §3-§4, N3): the
// golden cases are mirrored from the protocol's fixture (`device/protocol/tests/fixtures/
// service_uri.json`), so the page and the console parse one grammar rather than two.
import { describe, expect, it } from "vitest";
import {
  doorRefusal,
  formatServiceUri,
  isServiceUri,
  parseServiceUri,
  serviceUriSentence,
  type ServiceUri
} from "./service-uri";

const PANEL_ID = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/** The parsed URI, or a readable failure: the parser's union is not convenient in an expect(). */
function accepted(value: string): ServiceUri {
  const read = parseServiceUri(value);
  if (read === null || !isServiceUri(read)) throw new Error(`${value} did not parse as a URI: ${JSON.stringify(read)}`);
  return read;
}

function refused(value: string): string {
  const read = parseServiceUri(value);
  if (read === null) return "not a uri";
  if (isServiceUri(read)) return `accepted: ${formatServiceUri(read)}`;
  return read.kind;
}

describe("parseServiceUri", () => {
  it("accepts the golden v1 addresses, in their canonical spelling", () => {
    // The protocol fixture's three accepted URIs, byte for byte.
    expect(accepted("mcp://terminal")).toEqual({ scheme: "mcp", name: "terminal" });
    expect(accepted("mcp://gpu-0.node-1")).toEqual({ scheme: "mcp", name: "gpu-0.node-1" });
    expect(accepted(`panel://${PANEL_ID}`)).toEqual({ scheme: "panel", name: PANEL_ID });
    // Canonical form is lowercase scheme + :// + the authority as given: a ServiceName has no
    // alternate spelling, so formatting a parsed URI returns the input.
    for (const text of ["mcp://terminal", "mcp://gpu-0.node-1", `panel://${PANEL_ID}`]) {
      expect(formatServiceUri(accepted(text))).toBe(text);
    }
  });

  it("is not a URI without the marker, so the bare-name path stays byte for byte", () => {
    // ADR D11/D9: every value without :// is the legacy device argument, never a URI attempt.
    for (const bare of ["files", "ALPHA", "a".repeat(64), "gpu-0.node-1", "", "mcp:terminal"]) {
      expect(parseServiceUri(bare)).toBeNull();
    }
  });

  it("normalizes the scheme but never the authority", () => {
    expect(accepted("MCP://terminal")).toEqual({ scheme: "mcp", name: "terminal" });
    expect(formatServiceUri(accepted("MCP://terminal"))).toBe("mcp://terminal");
    // `Files` is not a ServiceName: uppercase is the authority's error, not the scheme's.
    expect(refused("MCP://Files")).toBe("authority");
    expect(accepted("Panel://terminal")).toEqual({ scheme: "panel", name: "terminal" });
  });

  it("refuses an unknown scheme instead of re-reading it as a name", () => {
    expect(refused("http://terminal")).toBe("unknown_scheme");
    expect(refused("file:///etc")).toBe("unknown_scheme");
    expect(refused("://terminal")).toBe("unknown_scheme");
  });

  it("refuses a missing authority", () => {
    expect(refused("mcp://")).toBe("missing_authority");
    expect(refused("panel://")).toBe("missing_authority");
  });

  it("refuses a reserved part rather than truncating it", () => {
    // ADR §3/§4 P4: a path, query, fragment, userinfo, port or percent-encoding is reserved for a
    // later version; the first reserved character in authority order is the one named.
    expect(refused("mcp://x/y")).toBe("reserved_part");
    expect(refused("mcp://x?y")).toBe("reserved_part");
    expect(refused("mcp://x#y")).toBe("reserved_part");
    expect(refused("mcp://x@y")).toBe("reserved_part");
    expect(refused("mcp://x%2e")).toBe("reserved_part");
    expect(refused("mcp://x:1")).toBe("reserved_part");
    expect(parseServiceUri("mcp://x?y/z")).toEqual({ kind: "reserved_part", part: "?" });
  });

  it("keeps the one name rule: 1..64 bytes of a-z, 0-9, dot and dash, no empty segment", () => {
    expect(refused(`mcp://${"a".repeat(64)}`)).not.toBe("authority");
    expect(refused(`mcp://${"a".repeat(65)}`)).toBe("authority");
    expect(refused("mcp://A")).toBe("authority");
    expect(refused("mcp://a..b")).toBe("authority");
    expect(refused("mcp://.a")).toBe("authority");
    expect(refused("mcp://a.")).toBe("authority");
    expect(refused("mcp://a_b")).toBe("authority");
    expect(refused("mcp://ä")).toBe("authority");
  });
});

describe("doorRefusal", () => {
  it("names the door that serves a scheme at the wrong one", () => {
    // ADR D7: a well-formed URI at the wrong door is refused before any lookup, and the refusal
    // says which door serves it.
    expect(doorRefusal(accepted(`panel://${PANEL_ID}`), "device")).toEqual({
      kind: "wrong_door",
      scheme: "panel"
    });
    expect(doorRefusal(accepted("mcp://terminal"), "panel")).toEqual({
      kind: "wrong_door",
      scheme: "mcp"
    });
    expect(doorRefusal(accepted("mcp://terminal"), "device")).toBeNull();
    expect(doorRefusal(accepted(`panel://${PANEL_ID}`), "panel")).toBeNull();
  });
});

describe("serviceUriSentence", () => {
  it("states a wrong door in the console's own bounded words", () => {
    // The same sentences the console's doors answer with (B2/B4), so the page does not invent a
    // second vocabulary for one refusal.
    const panel = doorRefusal(accepted(`panel://${PANEL_ID}`), "device")!;
    expect(serviceUriSentence(panel, "device")).toBe(
      "panel:// addresses the device panel; pass mcp:// or a device id/name"
    );
    const mcp = doorRefusal(accepted("mcp://terminal"), "panel")!;
    expect(serviceUriSentence(mcp, "panel")).toBe(
      "mcp:// addresses an MCP service; pass panel:// or a device id"
    );
  });

  it("bounds what it echoes back", () => {
    // A refusal is a sentence, not the input: a scheme longer than a screen is cut, never repeated.
    const read = parseServiceUri(`${"x".repeat(500)}://terminal`);
    expect(read).not.toBeNull();
    expect(isServiceUri(read!)).toBe(false);
    const sentence = serviceUriSentence(read as Exclude<typeof read, ServiceUri | null>, "device");
    expect(sentence.length).toBeLessThan(160);
    expect(sentence).toContain("…");
  });
});
