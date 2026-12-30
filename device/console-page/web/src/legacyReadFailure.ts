/**
 * Read-failure copy for the legacy console panels (`MemoryPanel`, `PluginList`, `ServicesWatched`,
 * `SystemPage`), which the served local page does not mount. Their old sentence blamed the network
 * ("check that the machine is online") even when the machine had answered and refused the read.
 * The same split the current page uses applies here: a machine answer is quoted visibly, and only
 * a failed link keeps the reachability sentence.
 */
import { ToolError } from "./terminal";

const REFUSED_WITHOUT_REASON = "the machine refused the read without giving a reason";

export type LegacyReadFailure = { text: string; detail?: string; answered: boolean };

/** The machine's own reason when the failure is a device answer, otherwise `null` (transport). */
export function legacyMachineAnswer(cause: unknown): string | null {
  if (!(cause instanceof ToolError) || !cause.fromDevice) return null;
  const reason = cause.message.trim();
  return reason === "" ? REFUSED_WITHOUT_REASON : reason;
}

/** One sentence that keeps the machine's refusal visible instead of hiding it in a tooltip. */
export function legacyAnsweredFailure(subject: string, reason: string | null | undefined): LegacyReadFailure {
  const clean = (reason ?? "").trim();
  return {
    text: `${subject} could not be read; the machine answered: ${clean === "" ? REFUSED_WITHOUT_REASON : clean}`,
    answered: true
  };
}

/** A failed link: the panel's reachability sentence with the raw detail kept as a disclosure. */
export function legacyTransportFailure(text: string, detail?: string): LegacyReadFailure {
  const clean = (detail ?? "").trim();
  return { text, ...(clean === "" ? {} : { detail: clean }), answered: false };
}
