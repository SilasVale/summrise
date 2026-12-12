import { describe, expect, it } from "vitest";
import {
  fleetNewestVersion,
  releaseTarget,
  versionBelow,
  versionEqual,
  versionRelation,
  type Release,
  type VersionRelation
} from "./versions";

/**
 * Dual-run equivalence for the version vocabulary: the pre-migration versions.ts logic, copied
 * verbatim below as an oracle, against the wasm-backed candidate in `versions.ts`, over the same
 * version pairs and fleet tables.
 */

// ── Oracle: the pre-migration versions.ts logic, verbatim ──────────────────────────────────

function versionBelowO(
  running: string | null | undefined,
  installer: string | null | undefined
): boolean {
  return compareVersionsO(running, installer) === -1;
}

function versionRelationO(
  running: string | null | undefined,
  release: string | null | undefined
): VersionRelation | null {
  const comparison = compareVersionsO(running, release);
  if (comparison === null) return null;
  return comparison === 0 ? "current" : comparison < 0 ? "behind" : "ahead";
}

function versionEqualO(
  left: string | null | undefined,
  right: string | null | undefined
): boolean {
  const a = parseVersionO(left);
  const b = parseVersionO(right);
  if (a === null || b === null) return false;
  const length = Math.max(a.length, b.length);
  for (let index = 0; index < length; index += 1) {
    if ((a[index] ?? 0) !== (b[index] ?? 0)) return false;
  }
  return true;
}

function parseVersionO(value: string | null | undefined): number[] | null {
  if (typeof value !== "string" || value.trim() === "") return null;
  const parts = value.trim().split(".");
  const numbers: number[] = [];
  for (const part of parts) {
    if (!/^\d+$/.test(part)) return null;
    const number = Number(part);
    if (!Number.isSafeInteger(number)) return null;
    numbers.push(number);
  }
  return numbers;
}

function compareVersionsO(
  left: string | null | undefined,
  right: string | null | undefined
): -1 | 0 | 1 | null {
  const a = parseVersionO(left);
  const b = parseVersionO(right);
  if (a === null || b === null) return null;
  const length = Math.max(a.length, b.length);
  for (let index = 0; index < length; index += 1) {
    const leftPart = a[index] ?? 0;
    const rightPart = b[index] ?? 0;
    if (leftPart !== rightPart) return leftPart < rightPart ? -1 : 1;
  }
  return 0;
}

function fleetNewestVersionO(devices: readonly { version?: string | null }[]): string | null {
  let newest: string | null = null;
  for (const device of devices) {
    const version = device.version;
    if (!version) continue;
    if (newest === null || versionBelowO(newest, version)) newest = version;
  }
  return newest;
}

function releaseTargetO(
  devices: readonly { version?: string | null }[],
  installer: { available?: boolean; version?: string | null } | null
): Release | null {
  const newest = fleetNewestVersionO(devices);
  const staged = installer?.available ? (installer.version ?? null) : null;
  if (newest === null) return staged === null ? null : { version: staged, from: "installer" };
  if (staged === null) return { version: newest, from: "fleet" };
  return versionBelowO(newest, staged)
    ? { version: staged, from: "installer" }
    : { version: newest, from: "fleet" };
}

// ── The tables ─────────────────────────────────────────────────────────────────────────────

const VERSIONS: (string | null | undefined)[] = [
  undefined,
  null,
  "",
  " ",
  "0.3.290",
  "0.3.290.0",
  "0.3.9",
  "0.3.10",
  "0.3",
  "1.2.3.4",
  "nightly",
  "0.3.290.1",
  "00.3.290",
  " 0.3.290 "
];

const DEVICE_LISTS: { version?: string | null }[][] = [
  [],
  [{}],
  [{ version: null }],
  [{ version: "" }],
  [{ version: "0.3.290" }],
  [{ version: "0.3.290" }, { version: "0.3.292" }, { version: "0.3.10" }],
  [{ version: "nightly" }, { version: "0.3.290" }],
  [{ version: "0.3.10" }, { version: "0.3.9" }]
];

const INSTALLERS: ({ available?: boolean; version?: string | null } | null)[] = [
  null,
  {},
  { available: false, version: "0.3.292" },
  { available: true, version: "0.3.292" },
  { available: true, version: "0.3.289" },
  { available: true, version: null },
  { available: true }
];

describe("versions wasm dual-run", () => {
  it("below, relation and equal match the oracle over every version pair", () => {
    for (const left of VERSIONS) {
      for (const right of VERSIONS) {
        expect(versionBelow(left, right)).toEqual(versionBelowO(left, right));
        expect(versionRelation(left, right)).toEqual(versionRelationO(left, right));
        expect(versionEqual(left, right)).toEqual(versionEqualO(left, right));
      }
    }
  });

  it("fleetNewestVersion matches the oracle over every device list", () => {
    for (const devices of DEVICE_LISTS) {
      expect(fleetNewestVersion(devices)).toEqual(fleetNewestVersionO(devices));
    }
  });

  it("releaseTarget matches the oracle over every device list × installer", () => {
    for (const devices of DEVICE_LISTS) {
      for (const installer of INSTALLERS) {
        expect(releaseTarget(devices, installer)).toEqual(releaseTargetO(devices, installer));
      }
    }
  });
});
