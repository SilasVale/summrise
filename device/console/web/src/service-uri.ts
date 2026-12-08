/**
 * The page's parser for the v1 service namespace: `mcp://<service>` and `panel://<authority>`.
 *
 * It mirrors the protocol's `ServiceUri` (`device/protocol/src/service.rs`, ADR
 * `arch-a3-namespace-design.md` §3-§4), case for case, so the page and the console read one grammar
 * rather than two:
 *
 * - **`://` is the marker.** A value without it is not a URI at all: it keeps the legacy bare-name
 *   path byte for byte (D9/D11). This is why `parseServiceUri` answers `null` rather than an error.
 * - **The scheme is a closed set.** `mcp` and `panel`, compared ASCII case-insensitively; anything
 *   else is refused, never re-read as a name (D1).
 * - **The authority is the existing service-name production**, no second schema (D2): 1..=64 bytes
 *   of `a-z`, `0-9`, `.` and `-`, dot segments non-empty.
 * - **Anything after the authority is reserved, not truncated**: `/`, `?`, `#`, `@`, `%`, `:` are
 *   refused so a v1 reader never guesses at a v2 address (D5).
 * - **The door decides the scheme's meaning** (D7): `mcp` at the MCP door, `panel` at the panel
 *   door. `doorRefusal` is that check, kept separate from parsing.
 */

export type UriScheme = "mcp" | "panel";

/** The two doors the page speaks to: the aggregate MCP argument, and the device panel. */
export type ServiceDoor = "device" | "panel";

/** A parsed address. `name` is the authority exactly as sent (a ServiceName has no alt spelling). */
export type ServiceUri = { scheme: UriScheme; name: string };

/** A `://` value that is not a usable address. Every variant is displayable and bounded. */
export type ServiceUriError =
  | { kind: "unknown_scheme"; scheme: string }
  | { kind: "missing_authority" }
  | { kind: "reserved_part"; part: string }
  | { kind: "authority"; reason: string }
  | { kind: "wrong_door"; scheme: UriScheme };

/** What one value read as: no marker (`null`), a parsed URI, or a refusal. */
export type ServiceUriRead = ServiceUri | ServiceUriError;

/** The reserved characters, refused in the order they appear in the authority. */
const RESERVED = "/?#@%:";

/** A name is at most this many bytes, the same bound the protocol's `ServiceName` has. */
const NAME_MAX = 64;

/** How much of a refused scheme a sentence echoes: a refusal names the problem, bounded. */
const SCHEME_SHOWN = 16;

export function isServiceUri(read: ServiceUriRead): read is ServiceUri {
  return "scheme" in read && "name" in read;
}

function nameByteLength(name: string): number {
  return new TextEncoder().encode(name).length;
}

/** The one name rule (P5), with a short reason a sentence can carry. */
function nameError(name: string): ServiceUriError | null {
  if (nameByteLength(name) > NAME_MAX) {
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

/**
 * Parse one device argument.
 *
 * `null` means "no `://`", the caller keeps the legacy path. A refusal means the value tried to be
 * an address and is not one; the caller refuses rather than falling back to a device lookup.
 */
export function parseServiceUri(value: string): ServiceUriRead | null {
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
  return nameError(authority) ?? { scheme, name: authority };
}

/**
 * Whether a parsed URI is at the door that serves it (D7).
 *
 * `device` is the aggregate MCP argument, whose authority is a service name; `panel` is the
 * device panel, whose authority is a device id. A URI at the wrong door is refused before any
 * lookup, so it is not an oracle for the other door's set.
 */
export function doorRefusal(uri: ServiceUri, door: ServiceDoor): ServiceUriError | null {
  const expected: UriScheme = door === "device" ? "mcp" : "panel";
  return uri.scheme === expected ? null : { kind: "wrong_door", scheme: uri.scheme };
}

/** The canonical spelling: lowercase scheme, `://`, the authority as given. */
export function formatServiceUri(uri: ServiceUri): string {
  return `${uri.scheme}://${uri.name}`;
}

/** The name a value resolves as, or null when it is a `://` value the page refuses. */
export function serviceNameOf(value: string): string | null {
  const read = parseServiceUri(value);
  if (read === null) return value;
  return isServiceUri(read) ? read.name : null;
}

function boundedScheme(scheme: string): string {
  return scheme.length <= SCHEME_SHOWN ? scheme : `${scheme.slice(0, SCHEME_SHOWN)}…`;
}

/**
 * One refusal as a sentence, in the console's bounded voice.
 *
 * The wrong-door sentences are the console's own (B2 for `panel://` at the MCP door, B4 for the
 * reverse), so the page and the door do not say one refusal two ways.
 */
export function serviceUriSentence(error: ServiceUriError, door: ServiceDoor): string {
  switch (error.kind) {
    case "wrong_door":
      return error.scheme === "panel"
        ? "panel:// addresses the device panel; pass mcp:// or a device id/name"
        : "mcp:// addresses an MCP service; pass panel:// or a device id";
    case "unknown_scheme":
      return `${boundedScheme(error.scheme)}:// is not a service address; pass ${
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
