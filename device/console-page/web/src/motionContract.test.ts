// Design rule 6: motion explains a change, in 120-180 ms, and reduced motion keeps the page
// complete. This reads the stylesheets (the durations and the animation names), not the rendered
// page: motion-gate.mjs owns "nothing moves under reduce" in a real browser, and this owns "every
// duration is the interaction token or inside the band, and every named animation is accounted
// for". Measured at 718fe1a2: --dur-interaction 120ms; sheet-in 180ms and live-in 160ms (both
// normalized to the token by this change); live-pulse 1.8s twice (whitelisted below); 0.01ms caps
// in the reduced-motion blanket; no `transition: all`.
import { describe, expect, it } from "vitest";
import { readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../../../..");
const read = (name: string) => readFileSync(path.join(here, name), "utf8");
const contract = JSON.parse(readFileSync(path.join(repo, "docs/superpowers/specs/layout-contract.json"), "utf8")) as {
  motion: { interactionMs: number; cap: string; reducedMotion: string; namedAnimationsStop: boolean };
};

const BAND_MS = { min: 120, max: 180 };
const TOKEN = "var(--dur-interaction)";
const REDUCE = "@media (prefers-reduced-motion: reduce)";

// Named animations that are a steady-state indicator, not an explanation of a change. A state
// dot that pulses while a stream is live is saying "still here", not "this just changed"; the
// pulse is infinite, and the reduced-motion blanket stops it. Each entry must say why and how
// many uses it covers, so a new use of the same name is a visible failure rather than a silent
// extension of the exception.
const STATE_ANIMATIONS: Record<string, { maxMs: number; occurrences: number; why: string }> = {
  "live-pulse": {
    maxMs: 1800,
    occurrences: 2,
    why: "steady-state live indicator (the dot breathes while the stream is live), not a change explanation; infinite, and reduced motion stops it (app.css's reduce block)"
  },
  "skeleton-pulse": {
    maxMs: 1800,
    occurrences: 1,
    why: "steady-state reading indicator (the loading skeleton breathes while a read is in flight), not a change explanation; infinite, and it is declared only under @media (prefers-reduced-motion: no-preference) so a reader who asks for reduce never runs it (app.css)"
  }
};

/** The stylesheet without comments: a commented-out duration is not a duration. */
function withoutComments(source: string): string {
  return source.replace(/\/\*[\s\S]*?\*\//g, "");
}

/** The stylesheet without one whole at-rule block (the reduced-motion blanket's 0.01ms caps). */
function withoutBlock(source: string, header: string): string {
  const start = source.indexOf(header);
  if (start < 0) throw new Error(`motion contract: ${header} is no longer in the stylesheet`);
  const open = source.indexOf("{", start);
  let depth = 0;
  for (let index = open; index < source.length; index += 1) {
    if (source[index] === "{") depth += 1;
    else if (source[index] === "}") {
      depth -= 1;
      if (depth === 0) return source.slice(0, start) + source.slice(index + 1);
    }
  }
  throw new Error(`motion contract: ${header} has no closing brace`);
}

const appCss = withoutBlock(withoutComments(read("app.css")), REDUCE);
const tokensCss = withoutComments(read("tokens.css"));

const keyframeNames = [...appCss.matchAll(/@keyframes\s+([\w-]+)/g)].map((match) => match[1]);

function declaredToken(source: string, name: string): string {
  const match = new RegExp(`--${name}\\s*:\\s*([^;]+);`).exec(source);
  if (!match) throw new Error(`motion contract: --${name} is not declared`);
  return match[1].trim();
}

function toMs(value: string, unit: string): number {
  return unit === "s" ? Number(value) * 1000 : Number(value);
}

type Declaration = { property: string; value: string; line: number };

function motionDeclarations(source: string): Declaration[] {
  const found: Declaration[] = [];
  const pattern = /(?:^|[;{])\s*(transition|animation)(-duration)?\s*:\s*([^;{}]+);/g;
  for (const match of source.matchAll(pattern)) {
    const line = source.slice(0, match.index).split("\n").length;
    found.push({ property: match[1] + (match[2] ?? ""), value: match[3].trim(), line });
  }
  return found;
}

const declarations = motionDeclarations(appCss);

function durations(part: string): number[] {
  return [...part.matchAll(/\b(\d*\.?\d+)(ms|s)\b/g)].map((match) => toMs(match[1], match[2]));
}

describe("motion contract (rule 6)", () => {
  it("keeps --dur-interaction in the band and equal to the layout contract", () => {
    const token = declaredToken(tokensCss, "dur-interaction");
    const match = /^(\d*\.?\d+)(ms|s)$/.exec(token);
    expect(match, `--dur-interaction is ${token}`).not.toBeNull();
    const duration = toMs(match![1], match![2]);
    expect(duration).toBeGreaterThanOrEqual(BAND_MS.min);
    expect(duration).toBeLessThanOrEqual(BAND_MS.max);
    expect(duration).toBe(contract.motion.interactionMs);
  });

  it("gives every transition a token or in-band duration, and never animates everything", () => {
    const offenders: string[] = [];
    for (const declaration of declarations.filter((entry) => entry.property.startsWith("transition"))) {
      if (/\ball\b/.test(declaration.value)) offenders.push(`line ${declaration.line}: transition: all`);
      for (const part of declaration.value.split(",")) {
        if (/^\s*none\s*$/.test(part)) continue;
        const measured = durations(part);
        const hasToken = part.includes(TOKEN);
        if (!hasToken && !measured.length) offenders.push(`line ${declaration.line}: no duration in ${part.trim()}`);
        for (const duration of measured) {
          if (duration < BAND_MS.min || duration > BAND_MS.max) offenders.push(`line ${declaration.line}: ${duration}ms outside ${BAND_MS.min}-${BAND_MS.max}ms (${part.trim()})`);
        }
      }
    }
    expect(offenders).toEqual([]);
  });

  it("accounts for every named animation: in-band, or a whitelisted state indicator", () => {
    const offenders: string[] = [];
    const used = new Map<string, number>();
    for (const declaration of declarations.filter((entry) => entry.property === "animation")) {
      for (const part of declaration.value.split(",")) {
        if (/^\s*none\b/.test(part)) continue;
        const name = keyframeNames.find((candidate) => new RegExp(`\\b${candidate}\\b`).test(part));
        if (!name) { offenders.push(`line ${declaration.line}: animation without a declared keyframe name (${part.trim()})`); continue; }
        used.set(name, (used.get(name) ?? 0) + 1);
        if (part.includes(TOKEN)) continue; // the shared interaction token is in-band by the first test
        const measured = durations(part);
        if (!measured.length) { offenders.push(`line ${declaration.line}: ${name} has no duration`); continue; }
        const exception = STATE_ANIMATIONS[name];
        for (const duration of measured) {
          if (exception) {
            if (duration > exception.maxMs) offenders.push(`line ${declaration.line}: ${name} ${duration}ms exceeds its whitelisted ${exception.maxMs}ms`);
          } else if (duration < BAND_MS.min || duration > BAND_MS.max) {
            offenders.push(`line ${declaration.line}: ${name} ${duration}ms outside ${BAND_MS.min}-${BAND_MS.max}ms`);
          }
        }
      }
    }
    expect(offenders).toEqual([]);
    for (const [name, exception] of Object.entries(STATE_ANIMATIONS)) {
      expect(exception.why.trim().length, `${name} whitelist needs a reason`).toBeGreaterThan(0);
      expect(used.get(name) ?? 0, `${name} whitelist covers a different number of uses`).toBe(exception.occurrences);
    }
  });

  it("leaves no keyframe orphaned and no named animation unaccounted", () => {
    const referenced = new Set<string>();
    for (const declaration of declarations.filter((entry) => entry.property === "animation")) {
      for (const name of keyframeNames) if (new RegExp(`\\b${name}\\b`).test(declaration.value)) referenced.add(name);
    }
    expect(keyframeNames.filter((name) => !referenced.has(name))).toEqual([]);
  });
});
