import type { Device, TokenKind, TokenMeta } from "./api";
import { shortId } from "./format";
import { tokenMergeRowsDecision, tokenScopeDecision, tokenScopeLabelDecision } from "./logic";

/** Which endpoint a token belongs to: one device's, the fleet endpoint's, or not recorded. */
export type TokenScope = TokenKind | "unknown";

/**
 * The door a record opens: `/mcp/all` for a fleet token, `/mcp/<short device>` for a device token.
 *
 * The console writes `kind` on every record, so a normal read is that fact. A payload from before
 * the field existed is read from the scope shape — `device_ids` is the fleet scope, a non-empty
 * `device_id` the single-machine one. When neither fact is there the answer is `unknown`: a door
 * the page cannot prove must not be printed as the other one.
 *
 * The decision is Rust's (`token_scope_json` in device/console-logic, via `./logic`).
 */
export function tokenScope(
  entry: Pick<TokenMeta, "kind" | "device_id" | "device_ids">
): TokenScope {
  return tokenScopeDecision(entry) as TokenScope;
}

/** The Scope cell's words, and the `title` that keeps each label honest. */
export type ScopeWords = { door: string; label: string; title: string };

/**
 * The Scope column: which endpoint this token opens, and what it can actually reach.
 *
 * The door is the first line — `fleet · /mcp/all` versus `device · /mcp/<short>` — because a token
 * is refused at the wrong endpoint, and a machine count alone cannot say where the credential
 * belongs. The reach follows: a device token names its machine ("this machine" only when this is
 * the sheet's machine), and an aggregate says how many machines it was minted for. `/mcp/all`
 * enforces that recorded list literally, so a machine enrolled after minting is not covered and the
 * title says so rather than letting a count read as "everything".
 *
 * The words are decided in Rust (`token_scope_label_json`); this seam spells `shortId` for every
 * id the record names and hands the spellings over, because that cut is the format family's,
 * decided in `format.ts` — the wasm decision reads the map, never re-cuts an id.
 */
export function scopeLabel(
  entry: Pick<TokenMeta, "kind" | "device_id" | "device_ids">,
  machines: readonly Pick<Device, "id" | "name">[] = [],
  currentDeviceId: string | null = null
): ScopeWords {
  const shortNames: Record<string, string> = {};
  for (const id of entry.device_ids ?? []) shortNames[id] = shortId(id);
  if (entry.device_id) shortNames[entry.device_id] = shortId(entry.device_id);
  return tokenScopeLabelDecision(entry, machines, currentDeviceId, shortNames);
}

/**
 * One list of the whole registry: newest first, each record once.
 *
 * The created row is appended by the same function, which is how a mint shows up before the next
 * read lands; a record both the read and the create carry is the same record and appears once.
 *
 * Dedupe (first copy wins) and the primary order (`created_at_ms` descending) are Rust's
 * (`token_merge_rows_json`). The `localeCompare` tie-break stays here: ICU collation is a
 * platform service, and JS sort is stable, so re-sorting Rust's output with the full old
 * comparator lands exactly the old order — id tie-break inside one creation millisecond, and
 * collate-equal distinct ids keep their first-seen order, as they did when this sort was the
 * only one.
 */
export function mergeTokenRows(...sources: readonly TokenMeta[][]): TokenMeta[] {
  const rows = tokenMergeRowsDecision(sources) as TokenMeta[];
  return rows.sort(
    (left, right) => right.created_at_ms - left.created_at_ms || left.id.localeCompare(right.id)
  );
}
