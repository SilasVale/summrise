import {
  versionsBelow,
  versionsEqual,
  versionsFleetNewest,
  versionsRelation,
  versionsReleaseTarget
} from "./logic";

/**
 * Whether the running version is numerically older than the staged installer's.
 *
 * The fleet's only cue about an update is this comparison, so it may not guess. A version is a
 * sequence of numbers separated by dots — `0.3.9` is older than `0.3.10`, which a string compare
 * would order the other way — and anything else (a null, an empty value, a pre-release suffix) is
 * not a comparable version. The caller gets `false` for an unknown side, which draws no cue: the
 * row says "behind X" only when it can prove both versions.
 *
 * Missing trailing zeroes are equal (`0.3.284` and `0.3.284.0` are the same release), so the shorter
 * side is padded before the walk.
 *
 * The decisions are Rust (`versions_*` in `device/console-logic`, reached through `./logic`).
 */
export function versionBelow(
  running: string | null | undefined,
  installer: string | null | undefined
): boolean {
  return versionsBelow(running, installer);
}

/** Which side of the staged release a running build is on, or null when either is no version. */
export type VersionRelation = "current" | "behind" | "ahead";

/**
 * The one answer the Machine tab's update card gives: is this machine current with the release?
 *
 * `versionBelow` answers only "behind", which the fleet's attention cue needs and nothing else can
 * spell. The Machine tab also has to say "ahead" — the measured 9VH ran 0.3.292 while the release
 * was 0.3.291 — and "current" when the two name the same release, trailing zeroes included. An
 * unknown side answers `null` and the card says the release is unknown rather than inventing one.
 */
export function versionRelation(
  running: string | null | undefined,
  release: string | null | undefined
): VersionRelation | null {
  return versionsRelation(running, release);
}

/**
 * Whether two dotted versions name the same release.
 *
 * The update story compares what the running process records with the version the updater says it
 * applied; those are two fields written by two builds of the device. `0.3.284` and `0.3.284.0` are
 * the same release, and a value that is not a version proves nothing about another value — so an
 * unknown side answers false and the caller draws no "this is the running one" claim.
 */
export function versionEqual(
  left: string | null | undefined,
  right: string | null | undefined
): boolean {
  return versionsEqual(left, right);
}

/**
 * **ONE MACHINE HAS ONE CURRENCY — AND ONE PLACE DEFINES IT (the thirty-fourth list).** Home's
 * attention block and the machine's own Machine tab used to compute their target separately: Home
 * took the newer of the fleet's newest build and the staged installer, the tab took the installer
 * alone, so one machine read `behind 0.3.292` in Needs attention and `current (the release)` on its
 * own page in one visit. These two functions are the single definition both callers use.
 *
 * `releaseTarget` answers the newer of the two; `from` says which number it is, so a sentence can
 * name its subject in words instead of saying "the release" about a file the fleet has outrun.
 */
export type Release = { version: string; from: "fleet" | "installer" };

/** The newest build any machine reports, or null when none reported one. */
export function fleetNewestVersion(
  devices: readonly { version?: string | null }[]
): string | null {
  return versionsFleetNewest(devices);
}

/** The build machines are measured against: the newer of their own newest and the installer. */
export function releaseTarget(
  devices: readonly { version?: string | null }[],
  installer: { available?: boolean; version?: string | null } | null
): Release | null {
  return versionsReleaseTarget(devices, installer);
}
