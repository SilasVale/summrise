/**
 * Structural equality for JSON-shaped values, used to keep an unchanged answer's array identity.
 *
 * The page re-reads its data on its poll and reread paths. `fetch` answers with freshly parsed objects even
 * when nothing was written, so every reread used to hand the tree a new array identity and invalidate
 * every memo that depends on it. Comparing the answer with the one in hand first lets the state
 * setter keep the old array when the content is the same, and the memos stay warm.
 *
 * This is a compare, not a serialisation: it walks only until the first difference (the newest audit
 * line usually differs first), allocates nothing beyond `Object.keys`, and compares primitives with
 * `Object.is`. It is exact for what `JSON.parse` produces: null, booleans, numbers, strings, arrays
 * and plain objects. It is deliberately not a general-purpose deep-equal: dates, maps and class
 * instances never come out of a JSON answer.
 */
export function sameJson(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true;
  if (a === null || b === null) return false;
  if (typeof a !== "object" || typeof b !== "object") return false;
  const aIsArray = Array.isArray(a);
  if (aIsArray !== Array.isArray(b)) return false;
  if (aIsArray) {
    const left = a as unknown[];
    const right = b as unknown[];
    if (left.length !== right.length) return false;
    for (let index = 0; index < left.length; index += 1) {
      if (!sameJson(left[index], right[index])) return false;
    }
    return true;
  }
  const left = a as Record<string, unknown>;
  const right = b as Record<string, unknown>;
  const keys = Object.keys(left);
  if (keys.length !== Object.keys(right).length) return false;
  for (const key of keys) {
    if (!(key in right) || !sameJson(left[key], right[key])) return false;
  }
  return true;
}
