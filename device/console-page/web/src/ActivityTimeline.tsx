import { Fragment, useEffect, useId, useMemo, useRef, useState } from "react";
import type { AuditLine, AuditSource, Device, TokenMeta } from "./api";
import {
  ACTIVITY_LIMIT,
  capSentence,
  windowLoadingSentence,
  type WindowCounts
} from "./activityMerge";
import { isChannelBoundary, isClientCall } from "./activitySummary";
import { auditFailed, inDay } from "./auditFilter";
import { dayCut, dayIndex, dayLabel, todayWindow } from "./auditTime";
import { useLiveTools } from "./useLiveTools";
import { spanText } from "./age";
import { Clock, clock } from "./Clock";
import { ageAt, clockTime, shortId } from "./format";
import { auditWindowSpan } from "./auditSource";
import { AuditSourceLine } from "./AuditSourceLine";
import { ConsoleCaller } from "./CallerMark";
import { JoinLine, JoinMark, joinRecordSentence } from "./JoinMark";
import { markOf, type JoinMarks } from "./joinMarks";
import {
  EMPTY_MACHINE,
  machineRecordSentence,
  machineSentence,
  type MachineCounts
} from "./machineRows";
import { journalRowSentence, useJournalRow } from "./useJournalRow";
import { EvidenceInspector } from "./EvidenceInspector";
import { SegmentedTabs, type Segment } from "./SegmentedTabs";
import { EmptyState } from "./ui/EmptyState";
import "./styles/activity.css";

/** S5 §6.5's one 1.5px ink-line icon for an empty record. */
function EmptyIcon() {
  return (
    <svg className="empty-state-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor"
      strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M3 12h4l2.5-6 4 12 2.5-6h5" />
    </svg>
  );
}

/**
 * The counts of a window nothing was asked about: a fleet window, a filtered day with no calls, or a
 * console whose join read has not answered. It asks about nothing, so the footer says nothing.
 */
const EMPTY_JOIN = { one: 0, console: 0, unknown: 0, asked: 0 };
import { tokenFact } from "./tokenFact";
import { useMediaQuery } from "./useMediaQuery";

/**
 * The activity as a record: what happened, when, on which machine.
 *
 * Outside, one line per action — the time, a sentence, the machine, the outcome. Inside (a click),
 * the evidence for that one call: the command as it was sent, the output tail, the session, and the
 * places to go and watch it. The list is the summary; the panel is the proof.
 *
 * A row fetched from the audit file has no evidence, because the file never carried arguments. It
 * says so rather than drawing an empty panel. A live row whose tool has no evidence template is a
 * different case: it is the call's own result, and the panel must not blame the audit file for what
 * the tool never offered.
 */

/**
 * How many calls a stretch must hold before its summary is drawn above its rows.
 *
 * Ten rows is about one screen at this density: below it the boundary label is still in view while
 * the rows it counts are, so moving it would announce a handful of rows rather than let a reader
 * skip them. The measured outlier was 470 rows / 25,850 px / 46% of the timeline — far past any
 * screen — and that is the one whose summary must arrive before the walk, not after it.
 */
const STRETCH_HEADER_ROWS = 10;

/**
 * How many of a day's newest rows are drawn before the rest go behind one door.
 *
 * Measured on the operator's page: 692 calls sat under `Today` and `main` was 73,740 px tall at
 * 1440, so the day was a wall whose end nobody reached. Sixty rows is about four screens — past
 * what a reader scans and short of a wall — and the day's own count and span still arrive at the top.
 */
export const DAY_VISIBLE = 60;

type Day = { key: string; label: string; lines: AuditLine[] };

/**
 * Days newest first, each day's rows newest first (the list arrives that way).
 *
 * **THE DAY'S CUT IS THE ONE THE COUNT USED (the forty-fourth list).** This grouped rows at the
 * BROWSER's local midnight while `/audit/day` counted from the CONSOLE HOST's. Measured: from a
 * browser set to `America/New_York` (midnight 05:00Z) the page drew the `Today` label over rows
 * from 07:48Z onward while the day line above it had counted from 00:00Z - one interval name over
 * two intervals. The server now publishes `day_start_ms`, so the labels cut where the count cut, on
 * any browser. `null` (an answer that carries no cut) keeps the browser's own day, which is the
 * honest fallback for an older console. The naming itself lives in `auditTime.ts`, shared with the
 * Table, so the two views cannot place one row on two days.
 */
export function groupDays(lines: AuditLine[], now = Date.now(), cutMs: number | null = null): Day[] {
  const cut = dayCut(cutMs, now);
  const days: Day[] = [];
  for (const line of lines) {
    const key = String(dayIndex(line.ts_ms, cut));
    const last = days[days.length - 1];
    if (last && last.key === key) last.lines.push(line);
    else days.push({ key, label: dayLabel(line.ts_ms, now, cut), lines: [line] });
  }
  return days;
}

/**
 * The row's tone, which is the audit's own rule rather than a second opinion: a device's JSON-RPC
 * error is HTTP 200 and still a failure, and `ok: false` says so directly.
 */
function tone(line: AuditLine): "ok" | "bad" | "warn" {
  if (auditFailed(line)) return "bad";
  // The audit's generic failure marker, from before the status existed.
  if (line.detail === "error") return "warn";
  return "ok";
}

/**
 * Whether a value is shaped like a device id: the console mints them as 64 hex characters.
 *
 * A `device_id` is not always an id. A 403 `device_not_permitted` records the requested machine's
 * *name* in the field (audit-39 F2), so only this shape may be read as an id the fleet can lack.
 */
function isDeviceId(value: string): boolean {
  return /^[0-9a-f]{64}$/i.test(value);
}

/**
 * The fleet machine a recorded `device_id` names, by id or by name.
 *
 * A name the fleet knows is that machine, not an identity the fleet lacks: the live audit carries
 * `"device_id": "DESKTOP-84T3LIN"` for a machine whose fleet id is 64 hex.
 */
function fleetMachine(devices: Device[], value: string | null | undefined): Device | null {
  if (!value) return null;
  const byId = devices.find((device) => device.id === value);
  if (byId) return byId;
  const name = value.toLowerCase();
  return devices.find((device) => (device.name ?? "").toLowerCase() === name) ?? null;
}

/**
 * The machine a row belongs to: the fleet id when the record names the machine by id or by name,
 * else the recorded value itself (a retired id, or a name no machine carries).
 */
function machineKey(devices: Device[], value: string | null | undefined): string {
  if (!value) return "";
  return fleetMachine(devices, value)?.id ?? value;
}

function machineName(devices: Device[], id: string | null | undefined): string | null {
  if (!id) return null;
  const device = fleetMachine(devices, id);
  if (device) return device.name ?? device.id;
  return shortId(id);
}

function text(evidence: Record<string, unknown>, key: string): string | null {
  const value = evidence[key];
  return typeof value === "string" && value !== "" ? value : null;
}

function list(evidence: Record<string, unknown>, key: string): string[] {
  const value = evidence[key];
  return Array.isArray(value) ? value.filter((entry): entry is string => typeof entry === "string") : [];
}

/** The command as the caller wrote it, one string. */
function commandLine(evidence: Record<string, unknown>): string | null {
  const command = text(evidence, "command");
  if (!command) return null;
  const args = list(evidence, "args");
  return [command, ...args].join(" ");
}

const DETAIL_LABELS: Record<string, string> = {
  path: "Path",
  url: "URL",
  host: "Host",
  session: "Session",
  shell: "Shell",
  bytes: "Size",
  display: "Display",
  timeout_ms: "Timeout",
  query: "Query",
  exit_code: "Exit",
  timed_out: "Timed out"
};

/** One evidence key as a fact, or `null` when the value is not one this panel can show. */
function fact(evidence: Record<string, unknown>, key: string, label: string): readonly [string, string] | null {
  const value = evidence[key];
  if (typeof value === "string" && value !== "") return [label, value];
  if (typeof value === "number") {
    const shown = key === "bytes" ? `${value} B` : key === "timeout_ms" ? `${value} ms` : String(value);
    return [label, shown];
  }
  if (typeof value === "boolean") return [label, value ? "yes" : "no"];
  return null;
}

/**
 * The captured frame itself: the one piece of evidence an event cannot carry.
 *
 * The image is fetched lazily from the console's memory, behind the session the page already holds.
 * A load failure is a sentence, not a broken-image icon: the id may have been evicted, or the
 * console may have restarted since the row arrived.
 */
function CapturedFrame(props: { src: string; capturedAt: number }) {
  const [failed, setFailed] = useState(false);
  if (failed) {
    return (
      <p className="hint evidence-shot-missing">
        The captured frame could not be loaded; the console forgets old images when it restarts.
      </p>
    );
  }
  return (
    <figure className="evidence-shot">
      <img
        src={props.src}
        alt="The screen at the moment of the capture"
        loading="lazy"
        onError={() => setFailed(true)}
      />
      <figcaption>
        <span>Captured at {clock(props.capturedAt)}</span>
        <span className="evidence-shot-note">
          Kept in the console's memory; a restart forgets it.
        </span>
      </figcaption>
    </figure>
  );
}

/** The evidence panel for one row. */
/**
 * **WHAT THE MACHINE EXPECTED, BESIDE WHAT IT REFUSED (the hundred-and-eighty-seventh list).** A row that fails with
 * `the arguments do not match the tool's input schema` names no argument, and the reader cannot fix an integration from that
 * sentence. The console already holds the answer: the machine's own catalogue carries each tool's `inputSchema`, so the evidence
 * panel names the fields — required first — from the catalogue the Tools tab draws.
 *
 * **READ THROUGH THE SHARED CACHE**: `useLiveTools` caches per device for 30 s, so opening three refused rows on one machine costs
 * one read, and the panel says nothing at all when the catalogue has no such tool (an older build, or a name the device dropped).
 */
function ExpectedArguments(props: { deviceId: string; tool: string }) {
  const live = useLiveTools(props.deviceId);
  const tool = live.tools.find((entry) => entry.name === props.tool);
  const schema = tool?.inputSchema;
  if (schema === null || typeof schema !== "object") return null;
  const raw = schema as Record<string, unknown>;
  const required = Array.isArray(raw.required) ? raw.required.filter((name): name is string => typeof name === "string") : [];
  const props2 = (raw.properties !== null && typeof raw.properties === "object" ? raw.properties : {}) as Record<string, unknown>;
  const optional = Object.keys(props2).filter((name) => !required.includes(name));
  if (required.length === 0 && optional.length === 0) return null;
  return (
    <div className="evidence-expected">
      <dt>This machine expects</dt>
      <dd>
        {required.map((name) => (
          <span key={name} className="chip chip-required">
            {name} · required
          </span>
        ))}
        {optional.map((name) => (
          <span key={name} className="chip">
            {name}
          </span>
        ))}
      </dd>
    </div>
  );
}

/**
 * **THE MACHINE'S OWN COPY, READ BACK (round 9).** A proxied call's audit line names the machine
 * journal sequence of its outcome half. Opening the record asks `journal.read` for exactly that row:
 * one small request, only for a record someone opened, and its answer states the machine's own facts
 * instead of asking the reader to trust the console's.
 */
function MachineRowBack(props: { deviceId: string; seq: number; trace: string | null }) {
  const row = useJournalRow(props.deviceId, props.seq, props.trace);
  const sentence = journalRowSentence(row, props.seq);
  return (
    <span className="hint evidence-machine-row">
      {sentence ?? `Reading row ${props.seq} from the machine…`}
    </span>
  );
}

function Evidence(props: {
  line: AuditLine;
  /** What the machine said about this one call: the join's own word, when there is one. */
  join: "one" | "console" | "unknown";
  tokenNames: ReadonlyMap<string, string>;
  onWatch?: (deviceId: string) => void;
  onManageToken?: (tokenId: string) => void;
  /**
   * **ONE CLICK FROM A ROW TO ITS TOOL (the hundred-and-eighty-eighth list).** Chasing an integration that keeps failing means
   * reading every row of one tool, and the record had no way from a single row to that set: the tool was a fact to read. The
   * button in the evidence panel sets the page's own tool filter.
   */
  onFilterTool?: (tool: string) => void;
}) {
  const line = props.line;
  const evidence = line.evidence;
  const command = evidence ? commandLine(evidence) : null;
  const input = evidence ? text(evidence, "input") : null;
  const output = evidence ? text(evidence, "output") : null;
  const shot = evidence ? text(evidence, "shot") : null;
  const capturedAt =
    evidence && typeof evidence.captured_at_ms === "number" ? evidence.captured_at_ms : line.ts_ms;
  const facts = evidence
    ? Object.entries(DETAIL_LABELS)
        .map(([key, label]) => fact(evidence, key, label))
        .filter((entry): entry is readonly [string, string] => entry !== null)
    : [];
  const failed = auditFailed(line);
  const live = line.live === true;
  const detail = line.detail && line.detail !== "" ? line.detail : null;
  const canWatch = line.device_id && line.tool?.startsWith("terminal.");
  const empty = !command && !input && !output && !shot && facts.length === 0;

  return (
    <div className="evidence">
      <section className="evidence-result">
        <p className="evidence-label">Outcome</p>
        <dl className="evidence-facts">
          <div>
            <dt>Status</dt>
            <dd className={failed ? "is-bad" : "is-ok"}>{line.status || "—"}</dd>
          </div>
          {typeof line.ms === "number" && (
            <div>
              <dt>Took</dt>
              <dd>{line.ms} ms</dd>
            </div>
          )}
          {detail && (
            <div className="evidence-detail">
              <dt>Detail</dt>
              <dd className={failed ? "is-bad" : undefined} title={detail}>
                {detail}
              </dd>
            </div>
          )}
          {failed && detail !== null && /input schema/i.test(detail) && line.tool && line.device_id && (
            <ExpectedArguments deviceId={line.device_id} tool={line.tool} />
          )}
        </dl>
      </section>
      <div className="evidence-main">
        {shot && <CapturedFrame src={shot} capturedAt={capturedAt} />}
        {command && (
          <section className="evidence-block">
            <p className="evidence-label">Command</p>
            <pre className="evidence-command">{command}</pre>
          </section>
        )}
        {input && (
          <section className="evidence-block">
            <p className="evidence-label">Input</p>
            <pre className="evidence-command">{input}</pre>
          </section>
        )}
        {output && (
          <section className="evidence-block">
            <p className="evidence-label">Output</p>
            <pre className="evidence-output">{output}</pre>
          </section>
        )}
        {empty && (
          <p className="hint">
            {evidence
              ? "This call carried nothing the console can show."
              : live
                ? "This tool reports its result only."
                : "This row comes from the audit file, which never carries arguments — only the outcome. New calls open with their command and output."}
          </p>
        )}
      </div>
      <div className="evidence-side">
        <section className="evidence-section">
          <p className="evidence-label">Call context</p>
          <dl className="evidence-facts">
            {line.tool && (
              <div>
                <dt>Tool</dt>
                <dd className="mono" title={line.tool}>
                  {line.tool}
                  {props.onFilterTool && (
                    <button type="button" className="mini" onClick={() => props.onFilterTool?.(line.tool as string)}>
                      All rows
                    </button>
                  )}
                </dd>
              </div>
            )}
            <div>
              <dt>Token</dt>
              <dd>
                {tokenFact(line, props.tokenNames)}
                {line.token_id && props.onManageToken && (
                  <button
                    type="button"
                    className="mini"
                    onClick={() => props.onManageToken?.(line.token_id as string)}
                  >
                    Manage
                  </button>
                )}
              </dd>
            </div>
            {facts.map(([label, value]) => (
              <div key={label}>
                <dt>{label}</dt>
                <dd
                  className={label === "Path" || label === "Session" ? "mono" : undefined}
                  title={value}
                >
                  {value}
                </dd>
              </div>
            ))}
          </dl>
        </section>
        {(joinRecordSentence(props.join) !== null || typeof line.machine_seq === "number" ||
          machineRecordSentence(line) !== null) && (
          <section className="evidence-section">
            <p className="evidence-label">Retention</p>
            <dl className="evidence-facts">
              {joinRecordSentence(props.join) !== null && (
                <div>
                  <dt>Journal</dt>
                  <dd>{joinRecordSentence(props.join)}</dd>
                </div>
              )}
              {typeof line.machine_seq === "number" && (
                <div>
                  <dt>Machine sequence</dt>
                  <dd className="mono">{line.machine_seq}</dd>
                </div>
              )}
              {typeof line.machine_seq === "number" && line.device_id && line.door === undefined && (
                <div>
                  <dt>The machine's own row</dt>
                  <dd>
                    <MachineRowBack
                      deviceId={line.device_id}
                      seq={line.machine_seq}
                      trace={line.trace ?? null}
                    />
                  </dd>
                </div>
              )}
              {machineRecordSentence(line) !== null && (
                <div>
                  <dt>Record</dt>
                  <dd>{machineRecordSentence(line)}</dd>
                </div>
              )}
            </dl>
          </section>
        )}
        {canWatch && (
          <button
            type="button"
            className="evidence-go"
            title="Opens this machine's terminal, newest session first"
            onClick={(event) => {
              event.stopPropagation();
              props.onWatch?.(line.device_id as string);
            }}
          >
            Open the terminal
          </button>
        )}
      </div>
    </div>
  );
}

/**
 * **A ROW'S KEY NAMES EVERYTHING THAT MAKES IT ONE ROW (round 13).** A fleet window draws several
 * journals, and two machines can write the same instant, tool and outcome — a key without the
 * machine made React reuse one row for the other and duplicate nodes when the list changed. Two
 * calls on the *same* machine can collide the same way (a retry loop), so the journal's own position
 * is part of the key when the row has one, and the console's trace otherwise.
 */
export function timelineRowKey(line: AuditLine): string {
  const differs = line.machine_seq ?? line.trace ?? "";
  return `${line.device_id ?? ""}-${differs}-${line.ts_ms}-${line.tool ?? line.kind}-${line.status}`;
}

/** One stretch of work: a run of rows on one machine, none more than a minute apart. */
type Stretch = { start: number; count: number; spanMs: number };

/**
 * The stretches of one day, newest first.
 *
 * A stretch begins where the machine changes or a minute passes — the same rule that draws the
 * hairline. Computing every stretch once lets the list know a brace of rows is long before it draws
 * the first of them; the old form could only count backwards from a boundary it had already passed.
 */
function dayStretches(lines: readonly AuditLine[]): Stretch[] {
  const stretches: Stretch[] = [];
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    const previous = lines[index - 1];
    const begins =
      previous === undefined ||
      previous.device_id !== line.device_id ||
      Math.abs(previous.ts_ms - line.ts_ms) > 60_000;
    if (begins) {
      stretches.push({ start: index, count: 1, spanMs: 0 });
    } else {
      const stretch = stretches[stretches.length - 1];
      stretch.count += 1;
      // The list is newest first: the span runs from the stretch's first row to its newest.
      stretch.spanMs = Math.abs(line.ts_ms - lines[stretch.start].ts_ms);
    }
  }
  return stretches;
}

/** One count of calls, in the one spelling the stretch labels and the day's door share. */
/**
 * **A LINE THIS PAGE DREW IS NOT A CLIENT CALL, AND THE DAY BLOCK SAYS SO (the hundred-and-twentieth list).**
 *
 * Measured on the live console, all three statements true at once:
 *
 *     Today: 543 client calls, 17 failed.        the DAY's CLIENT CALLS (the header's unit)
 *     939 client calls in this window · …        the WINDOW's (a different interval, 19 h 32 m)
 *     547 calls · 16:00 → 05:14                  **the ROWS this page drew for today**
 *
 * **547 and 543 are four apart, and nothing on the page says why** — the four are console reads and polls, which the
 * header's word `client calls` deliberately excludes (the hub keeps its own repeats sentence for exactly this
 * distinction). `dayText` and the stretch labels count LINES; the header counts CLIENT CALLS. **Two units do not get
 * one word**, so the line's own noun is `lines` and the header keeps `client calls`.
 */
function linesText(count: number): string {
  return `${count} ${count === 1 ? "line" : "lines"}`;
}

/** What a stretch held, in the one spelling both forms use. */
function stretchText(stretch: Stretch): string {
  const calls = linesText(stretch.count);
  return stretch.spanMs > 0 ? `${calls} · ${spanText(stretch.spanMs)}` : calls;
}

/**
 * The day's own count and span, in the page's existing vocabulary: `692 lines · 11:52 → 12:43`.
 *
 * **THE NOUN IS `lines`, NOT `calls` (the hundred-and-twentieth list).** This count is every ROW the day holds —
 * drawn ones and the ones behind its door — and the header's `client calls` is a different population, four of them
 * apart on the measured page. `linesText` is the stretch label's own noun, and `clockTime` is the summary line's own
 * clock, so the door states the day in the words the page already uses instead of a second format. The rows arrive
 * newest first, so the span runs from the day's first row to its last.
 */
function dayText(lines: readonly AuditLine[]): string {
  const calls = linesText(lines.length);
  if (lines.length === 0) return calls;
  const newest = lines[0].ts_ms;
  const oldest = lines[lines.length - 1].ts_ms;
  const span = `${clockTime(oldest)} → ${clockTime(newest)}`;
  // One moment, or two ends inside the same minute, has no span to draw: the arrow would point from
  // one moment to itself and claim a stretch that is not there (the provenance line's own rule).
  if (oldest === newest || clockTime(oldest) === clockTime(newest)) return calls;
  return `${calls} · ${span}`;
}

/**
 * The day's own word for its door: `today`, `yesterday`, or the date as the day label spells it.
 *
 * The door is a sentence about the day it sits in, so it must not say "today" about Saturday when it
 * is drawn under Saturday's label; the label's own words are the ones that are true there.
 */
function dayWord(label: string): string {
  if (label === "Today") return "today";
  if (label === "Yesterday") return "yesterday";
  return label;
}

/**
 * The door's wire key in words a person reads (A5). `panel`, `mesh`, `loopback` and `console` are
 * the machine's own names for how a call reached it; printed bare they are jargon, so the chip says
 * who opened the way. An unrecognized door keeps its key, under the same sentence.
 */
function doorWords(door: string): string {
  switch (door) {
    case "console":
      return "the console";
    case "panel":
      return "the machine's panel";
    case "mesh":
      return "a paired machine";
    case "loopback":
      return "the machine's endpoint";
    default:
      return `the ${door}`;
  }
}

/** A chronological record selector; the evidence lives in the separate inspector. */
function Row(props: {
  line: AuditLine;
  /** What the machine said about this call, when the page asked (the ledger's third item). */
  join: JoinMarks | null;
  devices: Device[];
  open: boolean;
  stretch: boolean;
  nowMs: number;
  inspectorId: string;
  onToggle: (opener: HTMLButtonElement) => void;
}) {
  const line = props.line;
  const kind = tone(line);
  const machine = machineName(props.devices, line.device_id);
  // Only a row with something behind it is a control; a grant or a token row is a fact to read.
  const openable = Boolean(line.evidence || line.tool);
  const className =
    "timeline-row" + (props.open ? " is-open is-selected" : "") + (props.stretch ? " is-stretch" : "");
  const contents = (
    <>
      <Clock ts={line.ts_ms} />
      <span className="timeline-rail" aria-hidden="true">
        <span className="timeline-dot" data-tone={kind} />
      </span>
      <span className="timeline-words">
        <span className="timeline-sentence">{line.sentence ?? line.tool ?? line.kind}</span>
        <span className="timeline-facts">
          {machine && <span className="timeline-machine">{machine}</span>}
          {machine && (
            <span className="timeline-sep" aria-hidden="true">
              ·
            </span>
          )}
          <span className="timeline-age">{ageAt(line.ts_ms, props.nowMs)}</span>
          {/* The console's own calls stay in the record; the quiet word is how a reader tells them
              from the AI's without opening the evidence. */}
          {line.caller === "console" && <ConsoleCaller className="timeline-caller" />}
          {/* **THE DOOR IS THE CALLER (round 8).** A row the console never proxied has no `caller`
              field — that word is the console's. What it has is the door the call arrived by, and
              this is where a console row says `console`; one column answers "who" for every row. */}
          {typeof line.machine_seq === "number" && line.door ? (
            <span
              className="timeline-door"
              // The door's wire key is not a sentence: name the route in words a person reads.
              title={
                line.door === "console"
                  ? "This call went through the console to the machine."
                  : `This call did not go through the console; it arrived through the ${line.door}.`
              }
            >
              arrived through {doorWords(line.door)}
            </span>
          ) : null}
          {/* **THE ONE MARK A ROW CAN WEAR (the ledger's third item).** The console's line and the
              machine's journal pair on `trace.call`; this is the row whose other half the machine's
              journal has rotated away. A joined call and an unchecked one both draw nothing — the
              first because the records agree, the second because no machine was asked. */}
          <JoinMark kind={markOf(props.join, line)} />
          {/* The outcome is a word, not the HTTP code: a device's JSON-RPC refusal is a failed call
              that crossed the console as 200, and "200" read as success. The code and the detail are
              still the evidence panel's facts for anyone who needs them. */}
          {kind !== "ok" && (
            <span className={"timeline-outcome is-" + kind} title={line.detail ?? undefined}>
              {kind === "bad" ? "failed" : "error"}
            </span>
          )}
          {typeof line.ms === "number" && line.ms > 0 && (
            <span className="timeline-ms">{line.ms} ms</span>
          )}
        </span>
      </span>
      {openable && (
        <span className={"timeline-chev" + (props.open ? " is-open is-selected" : "")} aria-hidden="true">
          ⌄
        </span>
      )}
    </>
  );

  return (
    <li className={className}>
      {openable ? (
        <button
          type="button"
          className="timeline-line"
          aria-expanded={props.open}
          aria-controls={props.open ? props.inspectorId : undefined}
          onClick={(event) => props.onToggle(event.currentTarget)}
        >
          {contents}
        </button>
      ) : (
        <div className="timeline-line is-static">{contents}</div>
      )}

    </li>
  );
}

type MachineOption = { id: string; name: string; known: boolean; title: string };

/**
 * The machines the timeline can scope to: every registered machine, then any id the lines name
 * that the fleet no longer lists, then the active filter if it is neither.
 *
 * A chip is a scope, not only a filter over the lines in hand: another machine's chip must stay
 * reachable while one machine's window is on screen. A machine with no line in this window still
 * gets a chip, and selecting it reads that machine's window instead of filtering this one.
 *
 * A line's `device_id` is not always a machine id. A refusal records the requested machine's name
 * there (audit-39 F2), so a value that names a fleet machine is that machine's line and is folded
 * into its chip: the page must never call a machine that is in the fleet "not in the fleet". Only
 * a value shaped like an id (64 hex) that the fleet does not list keeps a chip of its own, with
 * what the record proves: `old id · <prefix> · <age of its newest line>`. A name no machine
 * carries is neither: it stays in the row's own record, because a name is not an id whose history
 * a scope can read. A filter the table set on such an id while this window has no line for it
 * keeps a chip without an age, so the filter stays visible and clearable without inventing a date.
 *
 * `goneId` is the one id that gets none: the page has already fallen back from it because `/fleet`
 * answered without it (audit-38 F8), and the page's fallback sentence is where that id is explained.
 * Its rows stay in the window — a removed machine's past activity is still the record — but a chip
 * here would present the selection the page just said is not in the fleet as a scope.
 */
function machineOptions(
  lines: AuditLine[],
  devices: Device[],
  active: string,
  goneId: string | null,
  nowMs: number
): MachineOption[] {
  const present = new Map<string, { name: string; known: boolean; newestMs: number | null }>();
  for (const device of devices) {
    present.set(device.id, { name: device.name ?? device.id, known: true, newestMs: null });
  }
  for (const line of lines) {
    const value = line.device_id;
    if (!value || value === goneId) continue;
    // The value names a fleet machine by its name: it already has that machine's chip. Skipping it
    // here is what keeps `old id · DESKTOP-84T3… · 37m ago` from sitting beside the live machine.
    const key = machineKey(devices, value);
    if (key !== value) continue;
    const entry = present.get(key);
    if (entry?.known) continue;
    if (entry) {
      if (entry.newestMs === null || line.ts_ms > entry.newestMs) entry.newestMs = line.ts_ms;
      continue;
    }
    // Only an id-shaped value can be a machine the fleet lost. A name is the record's own: drawing
    // it as an old id would invent a retired machine out of a refusal's device name.
    if (!isDeviceId(key)) continue;
    present.set(key, { name: "", known: false, newestMs: line.ts_ms });
  }
  // The table's device select offers the audit's retired ids too, so the shared filter can be an
  // id this window has no line for. Keep that filter visible and clearable, but claim no age: the
  // window has no line that could prove one. A name-shaped filter is left to the record like a
  // name-shaped line.
  if (active !== "" && active !== goneId && !present.has(active) && isDeviceId(active)) {
    present.set(active, { name: "", known: false, newestMs: null });
  }
  return Array.from(present, ([id, entry]) => {
    if (entry.known) {
      return { id, name: entry.name, known: true, title: id };
    }
    const age = entry.newestMs === null ? null : ageAt(entry.newestMs, nowMs);
    return {
      id,
      name: `old id · ${shortId(id)}${age === null ? "" : ` · ${age}`}`,
      known: false,
      title:
        age === null
          ? `not in the fleet: ${id}; no line in the loaded window`
          : `not in the fleet: ${id}; newest line ${age}`
    };
  });
}

/**
 * The dated record: days, rows, the machine chips and one search.
 *
 * The timeline keeps only the filters it can honour. The scope toggle, the time window, the token
 * and the status describe columns of the table; here a row is narrowed by the machine that wrote it
 * and by what its sentence, tool, machine or detail says.
 */
export function ActivityTimeline(props: {
  lines: AuditLine[];
  devices: Device[];
  /** The operator's token registry, so a row can name a token instead of showing its id. */
  tokens?: TokenMeta[];
  onWatch?: (deviceId: string) => void;
  /** Open the Connect sheet on the token a record names. */
  onManageToken?: (tokenId: string) => void;
  /** Set the page's tool filter from a row's evidence (the hundred-and-eighty-eighth list). */
  onFilterTool?: (tool: string) => void;
  /**
   * **WHAT THE MACHINE SAID ABOUT THE CALLS THIS WINDOW DRAWS (the ledger's third item).** Each row's
   * audit line and the machine's own `call.*` pair carry one `trace.call`; this is the answer to
   * "which of them does the journal still hold". Absent for a fleet window — no single journal answers
   * for it — and then nothing is marked and the footer says nothing.
   */
  join?: JoinMarks | null;
  /**
   * **WHAT THE MACHINE'S OWN RECORD ADDED (round 8).** The rows the journal contributed and the
   * read's own outcome, for the one line under the window. A fleet window has no one machine's
   * counts: it passes `fleet` instead, and this stays absent.
   */
  machine?: MachineCounts | null;
  /**
   * **THE FLEET'S OWN RECORD (round 13).** A fleet window fans out to the online machines, and this
   * is what that fan-out read: `line` is the footer's one sentence (what the machines' journals
   * added, whose record was not read, the machines the cap left out), and `journal` is whether any
   * machine answered for a journal at all — the empty state's grammar, which says a direct call is
   * read from the machine's journal rather than lost. Absent on a machine window.
   */
  fleet?: { line: string | null; journal: boolean } | null;
  /**
   * **PAGING THE MACHINE'S WINDOW (round 10).** Ask the machine for the next older page of its
   * journal. Absent for a fleet window, and while the machine's oldest fetched row is already at the
   * start of the window this page draws.
   */
  onMachineOlder?: () => void;
  empty?: string;
  /** The empty state's one action: open the Connect sheet for the current machine. */
  onConnect?: () => void;
  /**
   * A fixed clock, for a page that is paused: the age column stops at this moment instead of
   * counting up, and the 1 s ticker that would move it is not started.
   */
  nowMs?: number;
  /** The search text, shared with the table's "What happened" field. */
  query?: string;
  onQuery?: (value: string) => void;
  /**
   * **THE MIDNIGHT THE DAY'S COUNT CUT AT (the forty-fourth list).** `/audit/day` answers it, and the
   * labels group at that moment instead of the browser's — one interval name for one interval, on
   * any browser. Absent (an older console) keeps the browser's day.
   */
  dayStartMs?: number | null;
  /** The machine the rows are narrowed to, or "" for every machine. */
  device?: string;
  onDevice?: (value: string) => void;
  /**
   * The selected id the page has fallen back from because `/fleet` answered without it (audit-38
   * F8). The id gets no machine chip — not from its lines, not as an active filter — because the
   * page's fallback sentence already says it is not in the fleet. Its rows still draw.
   */
  goneId?: string | null;
  /**
   * The "Clients only" control, shared with the page so the choice survives a view switch. Its count
   * is the fetched window's, labelled beside the control; the page header stays the day's sentence.
   * Uncontrolled when the timeline is rendered on its own.
   */
  clientsOnly?: boolean;
  onClientsOnly?: (next: boolean) => void;
  /**
   * **THE VERDICT'S MOST ALARMING NUMBER, ONE CLICK FROM ITS ROWS (the hundred-and-eighty-fourth list).** The header says
   * `51 failed`; the Timeline had no way to show ONLY those rows — the Table's own status filter lived behind the other view, so the
   * number was a fact with no door. The page owns the choice (shared with the Table), the timeline draws the control.
   */
  status?: "all" | "ok" | "failed";
  onStatus?: (next: "all" | "ok" | "failed") => void;
  /**
   * The hub's one folded chip: the console's own reads in this day, counted and off by default.
   * The page owns the rows and the toggle; the timeline draws the control. Activity never passes
   * it, because the audit's default is every caller and its "Clients only" chip is the narrowing.
   */
  consoleReads?: { count: number; shown: boolean; onToggle: () => void };
  /**
   * The hub's third fold: the day's rows that belong to neither the AI nor the console. They are
   * real lines whose caller was never recorded, so the page counts them and offers them rather than
   * letting the day read as only the client's calls plus the console's reads. Activity never passes
   * it: there every caller is drawn by default.
   */
  unattributed?: { count: number; shown: boolean; onToggle: () => void };
  /**
   * The hub's own window sentence, when its controls are not the cap sentence's two counts. The
   * page owns the counts (three drawable buckets plus the withheld rows) and the fold, so it owns
   * the sentence; the timeline only draws it in the place the cap sentence goes.
   */
  windowSentence?: string | null;
  /**
   * The machine chips and the search. The hub's timeline is already one machine's day, so it turns
   * them off rather than offering an All machines chip over one machine's lines.
   */
  showFilters?: boolean;
  /**
   * True when the list handed in was cut at [`ACTIVITY_LIMIT`] rather than being everything there
   * was. The page says so above the rows; the timeline alone cannot tell a full day from a capped
   * one, so it never guesses.
   */
  capped?: boolean;
  /**
   * The machine whose window was cut, when the window is one machine's; `null` for the fleet's.
   * The cap sentence names it, because the rows behind the cut are that machine's, not the fleet's.
   */
  cappedMachine?: string | null;
  /**
   * True when the fetched window came back with exactly the requested limit. This is not `capped`:
   * the page dropped nothing, but the server answered a full window and cannot prove an older line
   * exists. The sentence names the window's limit and claims nothing beyond it.
   */
  atLimit?: boolean;
  /**
   * What this view withheld from the fetched window: the drawn count, the fetch's count, and the
   * channel boundaries and repeated keys the merge did not draw. The cap sentence names them; a
   * view that has none of the facts keeps its simpler sentence.
   */
  windowCounts?: WindowCounts | null;
  /**
   * True while a changed scope's window is being read. The rows still in hand belong to the previous
   * window, so the list shows one reading line instead of drawing another window's rows.
   */
  loading?: boolean;
  /**
   * True when that read failed: the old scope's rows still may not be drawn under this scope, but
   * the list must not keep saying it is reading. The page's own notice states the failure.
   */
  loadingFailed?: boolean;
  /** The machine whose window is being read, or `null` for the fleet's. */
  loadingMachine?: string | null;
  /**
   * True when the page holds no audit window because its read is still out, or failed. The empty
   * sentence is a claim about the record ("No activity yet"), and a list that was not read cannot
   * make it; the page states the read instead. Live rows are still drawn, because they are real and
   * the page's notice says they are what it has.
   */
  unread?: boolean;
  /**
   * The file the window is read from, as `/audit/source` served it. The line beside the cap
   * sentence states it; absent or unreadable facts draw nothing rather than a guess.
   */
  source?: AuditSource | null;
}) {
  const [now, setNow] = useState(() => Date.now());
  const [openKey, setOpenKey] = useState<string | null>(null);
  const inspectorId = useId();
  const opener = useRef<HTMLButtonElement>(null);
  const record = useRef<HTMLElement>(null);
  const closeInspector = () => {
    setOpenKey(null);
    if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
    else record.current?.focus({ preventScroll: true });
  };
  const selectRecord = (key: string, button: HTMLButtonElement) => {
    if (openKey === key) {
      closeInspector();
      return;
    }
    opener.current = button;
    setOpenKey(key);
  };
  /**
   * The days the operator has opened past [`DAY_VISIBLE`], keyed by day key.
   *
   * The fold is the day's own, so opening today must not open yesterday; expanding a day stays
   * expanded while live rows arrive, because the key it is held by is the date, not the rows.
   */
  const [openDays, setOpenDays] = useState<Record<string, boolean>>({});
  // Uncontrolled when rendered on its own; the page passes the shared values so a search survives
  // the switch to the table and back.
  const [ownQuery, setOwnQuery] = useState("");
  const [ownDevice, setOwnDevice] = useState("");
  const filterable = props.showFilters !== false;
  // **THE PHONE KEEPS THE LIVE MACHINES, NOT THE FLEET'S HISTORY.** A retired id is already an
  // option in the Table's Device filter, and at 390 the two dated chips took two full rows between
  // the page's head and the first record. They are dropped at 390 — unless one IS the active scope,
  // which must stay visible and clearable — so the record starts above the fold (audit-40 F5).
  const phone = useMediaQuery("(max-width: 639px)");
  const query = filterable ? (props.query ?? ownQuery) : "";
  const setQuery = props.onQuery ?? setOwnQuery;
  const device = filterable ? (props.device ?? ownDevice) : "";
  const setDevice = props.onDevice ?? setOwnDevice;
  // The shared filter normally holds a fleet id, but it can also hold a name a refusal recorded in
  // `device_id`. Resolve it to the machine it names before the chips and rows ask what is selected
  // (audit-39 F2), so a name never becomes a second, retired-looking scope beside the machine.
  const scope = machineKey(props.devices, device);
  // **THE PAGE'S SUBJECT IS THE AI'S WORK.** One chip narrows the timeline to the calls a client can
  // be proven to have made (its caller, or a token on a row with no console mark), using the same
  // rule as the header's day count. It is a view control, not a scope: the window stays the one the
  // machine chips read, and the control's own count is how many rows it would draw from that
  // window. The header's `client calls` number is the day's and never this one.
  // **THE PHONE SHOWS THE RECORD FIRST (the hundred-and-thirty-fourth list).** Measured 2026-11-11 at
  // 390 x 844: the three filter blocks stacked to 320 px and the first record began at **y = 676** —
  // two rows above the bottom bar. Collapsed behind one button, the same page starts the record at
  // **y = 428**: five rows. The desktop keeps its row open by default (the record already starts
  // above the fold there), but the same button folds it: one disclosure, both widths.
  const [filtersOpen, setFiltersOpen] = useState(!phone);
  const [ownClientsOnly, setOwnClientsOnly] = useState(false);
  const clientsOnly = filterable && (props.clientsOnly ?? ownClientsOnly);
  const [ownStatus, setOwnStatus] = useState<"all" | "ok" | "failed">("all");
  const status = props.status ?? ownStatus;
  const setStatus = (next: "all" | "ok" | "failed") => {
    if (props.onStatus) props.onStatus(next);
    else setOwnStatus(next);
  };
  const setClientsOnly = (next: boolean) => {
    if (props.onClientsOnly) props.onClientsOnly(next);
    else setOwnClientsOnly(next);
  };
  // How many narrowings are on. The button states the number so a collapsed block cannot hide a filter
  // the reader forgot — a hidden control that still filters is the defect this list must not create.
  const activeFilterCount =
    (scope ? 1 : 0) + (clientsOnly ? 1 : 0) + (status !== "all" ? 1 : 0) + (query.trim() ? 1 : 0);
  // **THE ROWS ARE CALLS, NOT CHANNEL FACTS.** `device.left` / `device.joined` are in the audit so a
  // fleet row can measure an absence, but a person watching the machine's work must not read them
  // as work. They are dropped before the chips, the counts and the days are derived.
  const rows = useMemo(
    () => props.lines.filter((line) => !isChannelBoundary(line)),
    [props.lines]
  );
  const paused = props.nowMs !== undefined;
  useEffect(() => {
    if (paused) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [paused]);

  const at = props.nowMs ?? now;
  const machineLine = machineSentence(props.machine ?? EMPTY_MACHINE);
  const fleetLine = props.fleet?.line ?? null;
  const needle = query.trim().toLowerCase();
  const tokenNames = useMemo(
    () => new Map((props.tokens ?? []).map((entry) => [entry.id, entry.name])),
    [props.tokens]
  );
  const machines = useMemo(
    () => machineOptions(rows, props.devices, scope, props.goneId ?? null, at),
    [rows, props.devices, scope, props.goneId, at]
  );
  // The rows the machine and search filters keep, before the caller filter. The "Clients only"
  // control counts this same set: its number is the rows it would draw in the fetched window, not
  // the day's client-call number above (nineteenth item 5's two windows).
  const matching = useMemo(() => {
    if (needle === "" && scope === "") return rows;
    return rows.filter((line) => {
      if (scope !== "" && machineKey(props.devices, line.device_id) !== scope) return false;
      if (needle === "") return true;
      const machine = line.device_id ? machineName(props.devices, line.device_id) : null;
      return [line.sentence, line.tool, line.detail, machine]
        .filter((value): value is string => typeof value === "string")
        .some((value) => value.toLowerCase().includes(needle));
    });
  }, [rows, props.devices, scope, needle]);
  const filtered = useMemo(() => {
    const byCaller = clientsOnly ? matching.filter(isClientCall) : matching;
    if (status === "all") return byCaller;
    // **THE FAILURE FILTER KEEPS THE DAY IT SITS UNDER.** The hub's door promises "today's failed
    // calls" and the day header above this list counts `/audit/day`'s local day, so a row the day
    // never counted is not "failed today": the chip keeps the half-open window, not every failed
    // row the fetched window happens to hold. The cut is the console host's (`day_start_ms`,
    // falling back to the browser's own midnight for an older console) and the caller scope stays
    // this control's own choice - the door opens it with "Clients only" when the count meant that.
    const day = todayWindow(props.dayStartMs ?? null, at);
    if (status === "failed") {
      return byCaller.filter((line) => auditFailed(line) && inDay(line, day));
    }
    return byCaller.filter((line) => !auditFailed(line) && inDay(line, day));
  }, [matching, clientsOnly, status, props.dayStartMs, at]);
  const clientCalls = useMemo(() => matching.filter(isClientCall).length, [matching]);
  // **THE WINDOW'S SPAN IS WHAT MAKES ITS COUNT READABLE.** The measured page put the day's `18
  // client calls` over `486 rows in this window`; the fetched window covered 24 h 37 m and nothing
  // said so, so two true counts looked contradictory. The span is the fetched lines' own first and
  // last moment — not the filter's subset — because "this window" is the read, not the control's
  // selection. One line has no span to state.
  const windowSpan = useMemo(() => auditWindowSpan(props.lines), [props.lines]);
  const windowSpanMs =
    windowSpan === null ? 0 : windowSpan.newest_ts_ms - windowSpan.oldest_ts_ms;
  // **WHETHER THE READ CROSSES THE DAY'S CUT** — the fact that makes a window count larger than the day's.
  const crossesCut =
    windowSpan !== null &&
    props.dayStartMs !== undefined &&
    props.dayStartMs !== null &&
    windowSpan.oldest_ts_ms < props.dayStartMs;
  // The active scope is never hidden: a filter the page is applying but not showing is a trap.
  const shownMachines = phone
    ? machines.filter((machine) => machine.known || machine.id === scope)
    : machines;
  // The rows group at the DAY'S own cut when the answer names one (the forty-fourth list): the
  // label over a list and the count above it must be about the same interval on any browser.
  const days = groupDays(filtered, at, props.dayStartMs ?? null);
  const selected = props.loading || props.loadingFailed
    ? null
    : filtered.find((line) => timelineRowKey(line) === openKey) ?? null;
  useEffect(() => {
    if (openKey !== null && selected === null) setOpenKey(null);
  }, [openKey, selected]);
  const filtering = needle !== "" || scope !== "" || clientsOnly || status !== "all";
  const deviceLabel = scope !== "" ? (machineName(props.devices, scope) ?? scope) : "";
  // **THE CAP SENTENCE QUALIFIES THE COUNT IT SITS BESIDE.** It used to be the record's footer, 70,000
  // px down the page: the row that says how many lines were dropped came after 888 lines nobody could
  // reach. It belongs above the first day label now, where the count it qualifies is — and when there
  // is no day to sit above, the footer still holds it rather than the sentence vanishing.
  const cappedSentence =
    props.windowSentence != null || props.capped || props.atLimit
      ? props.windowSentence ??
        capSentence(
          ACTIVITY_LIMIT,
          props.cappedMachine ?? null,
          props.capped ? "capped" : "at-limit",
          props.windowCounts ?? null
        )
      : null;

  return (
    <div className="activity-timeline">
      {(filterable || props.consoleReads !== undefined || (props.unattributed?.count ?? 0) > 0) && (
      <div className="activity-filterbar">
      {/* THE HUB IS THE AI'S WORK; THE CONSOLE'S READS ARE ONE CHIP AWAY. The page hands in the
          rows it drew, so this is only the control: it says how many console rows are folded and
          adds them when pressed. It is rendered even when the list is empty, so an empty hub names
          what is hidden instead of offering nothing to reach it. */}
      {props.consoleReads && (
        <div className="chips timeline-console-reads">
          <button
            type="button"
            className="chip"
            aria-pressed={props.consoleReads.shown}
            title="Add the console's own reads to this list; they are not an AI client's calls"
            onClick={props.consoleReads.onToggle}
          >
            Show console reads · {props.consoleReads.count}
          </button>
        </div>
      )}
      {/* THE ROWS NOBODY CAN ATTRIBUTE GET A CONTROL, NOT A SILENCE. Activity's header has always
          counted them; the hub used to fold the day to the client's calls and leave them out of
          every count. The chip's number is that same bucket. It is offered only when there is one:
          a zero is already stated by Activity's header and would be noise on every machine. */}
      {props.unattributed && props.unattributed.count > 0 && (
        <div className="chips timeline-unattributed">
          <button
            type="button"
            className="chip"
            aria-pressed={props.unattributed.shown}
            title="Add the lines whose caller was never recorded; they are neither the AI's calls nor the console's reads"
            onClick={props.unattributed.onToggle}
          >
            No caller recorded · {props.unattributed.count}
          </button>
        </div>
      )}
      {filterable && (
        <button
          type="button"
          className="activity-filters-toggle"
          aria-expanded={filtersOpen}
          aria-controls="activity-filters"
          onClick={() => setFiltersOpen((open) => !open)}
        >
          Filters
          {activeFilterCount > 0 && (
            <span className="activity-filters-count">{activeFilterCount} active</span>
          )}
        </button>
      )}
      {filterable && filtersOpen && (
        <div className="timeline-filters" id="activity-filters">
          {/* THE SEARCH FIELD IS DRAWN FIRST (grid row 1, both columns), so it is first in the DOM
              too: a keyboard user must not meet the chips before the field above them. */}
          <label className="audit-field timeline-search">
            <span>Search activity</span>
            <input
              type="search"
              value={query}
              placeholder="sentence, tool, machine or detail"
              onChange={(event) => setQuery(event.target.value)}
            />
          </label>
          <div className="filter-block">
            <span className="filter-label" id="timeline-machines-label">
              Machines
            </span>
            {/*
             * S5 §6.2/§4: the machine scope uses the same SegmentedTabs component and geometry as
             * the view tabs. `chip` is retained on each option so the browser gate's existing
             * `.timeline-machines .chip` selectors still name the very same controls.
             */}
            <SegmentedTabs<string>
              label="Filter by machine"
              variant="filter"
              className="chips timeline-machines"
              buttonClassName="chip"
              // The chips are keyed by resolved scope, not by the raw filter: a name-shaped filter
              // is the same machine as its fleet id (a11y audit P1). This keeps the roving Tab stop
              // and the pressed state on the same option.
              value={scope}
              onChange={setDevice}
              segments={[
                { value: "", label: "All machines", pressed: scope === "" },
                ...shownMachines.map((machine) => ({
                  value: machine.id,
                  label: machine.name,
                  title: machine.title,
                  pressed: scope === machine.id,
                  className: machine.known ? undefined : "is-old"
                }))
              ] satisfies Segment<string>[]}
            />
          </div>
          <div className="filter-block filter-block-callers">
            <span className="filter-label" id="timeline-callers-label">
              Callers
            </span>
            {/*
             * Two independent narrowings share one track; `pressed` keeps them independent while
             * `value` only parks the roving tabindex. "Clients only" stays the first option so the
             * gate's `.timeline-callers button` text assertion still reads the same control.
             */}
            <SegmentedTabs<string>
              label="Callers"
              variant="filter"
              className="chips timeline-callers"
              buttonClassName="chip"
              value={clientsOnly ? "clients" : status === "failed" ? "failed" : "clients"}
              onChange={(next) => {
                if (next === "clients") setClientsOnly(!clientsOnly);
                else setStatus(status === "failed" ? "all" : "failed");
              }}
              segments={[
                {
                  value: "clients", label: "Clients only", pressed: clientsOnly,
                  describedBy: "timeline-clients-window",
                  title: "Only calls a client made: the caller says so, or the row carries a token"
                },
                {
                  value: "failed", label: "Failures only", pressed: status === "failed",
                  title: "Only today's exchanges that failed - the day the header counts"
                }
              ]}
            />
          </div>
        </div>
      )}
      {filterable && (
        /* **THE COUNT IS THE RECORD'S LINE, NOT A FILTER ROW (the ninety-fourth list).** Measured 1,440 x 900:
           it wrapped to TWO LINES inside the 320 px callers block, which made that block **91 px** while the
           machines block beside it was 49 - so the record's first row sat at **455 of a 900 px viewport**.
           It is a sentence about the READ (its count, its start, its length), so it takes its own line under
           the controls. Drawn in EVERY state, because a narrowed search can leave no day to hang it from and
           the chip's `aria-describedby` must never dangle. */
                <span
                  className="filter-count"
                  id="timeline-clients-window"
                  // **THE WINDOW'S COUNT CARRIES ITS OWN INTERVAL (the forty-fifth list).** The sentence
                  // beside it names its start and length in prose; these are the same two facts as
                  // numbers, so a gate can compare them with the day's interval above instead of parsing
                  // two English sentences. The window is the READ's span, not the filter's subset.
                  data-interval-kind="window"
                  data-interval-from={windowSpan?.oldest_ts_ms ?? undefined}
                  data-interval-to={windowSpan?.newest_ts_ms ?? undefined}
                >
                  {/* **THE COUNT NAMES THE NOUN IT COUNTED.** It is always the client-call subset of
                        the fetched window; while the chip is off the list beside it draws every caller,
                        so `353 rows` named the wrong thing and read as the window's size (audit-43 F6).
                        Pressed, the subset is the list and `rows` is true. */}
                    {clientCalls}{" "}
                    {clientsOnly
                      ? clientCalls === 1
                        ? "row"
                        : "rows"
                      : clientCalls === 1
                        ? "client call"
                        : "client calls"}
                    {/* **THE COUNT'S QUALIFIER MUST BE THE COUNT'S SET (the thirty-seventh list).**
                        Measured after typing a search that matched nothing: `0 client calls in this
                        window · spanning 10 h 50 m`, where the `0` is the SEARCH-FILTERED client-call
                        count and the span is the UNFILTERED window's — a `·` joining two different
                        measurements as if one described the other, under a head that still said
                        `Today: 876 client calls`. When the list is narrowed the sentence says so, and the
                        span is withheld while it is: the span belongs to the read, and the read is not
                        what the reader is looking at. */}
                    {/* The query itself is NOT repeated here: the empty state below already quotes it
                        once, and a reader who is looking at their own search does not need it echoed in
                        a subordinate count. `matching the search` says which set the number is of. */}
                    {needle !== "" || scope !== "" ? (
                      // One separator, not two: the fragments are joined by the page's own `·`, so
                      // `on Beta in this window` reads as one clause rather than `on Beta  in this`.
                      // One space, one clause: the separators are inside each fragment so the sentence
                      // cannot pick up a second space from a conditional that did not fire.
                      <>
                        {needle !== "" ? " matching the search" : ""}
                        {scope !== "" ? ` on ${deviceLabel}` : ""}
                        {" in the loaded window"}
                      </>
                    ) : (
                      <>
                        {/* **THE WINDOW NAMES WHERE IT STARTS, NOT ONLY HOW LONG IT IS (the
                            forty-third list).** Measured live at 19:48: the header said `Today: 206
                            client calls` and this line said `629 client calls in this window · spanning
                            12 h 15 m` — both true, and 629 > 206 for a reason nothing on the page said:
                            a 12 h 15 m window read at 19:48 STARTS AT 07:33, so it never crosses midnight
                            and the day's 206 cannot be a subset of it. A span alone cannot say that; the
                            START can, and it is the fact that reconciles the two numbers. */}
                        {" in the loaded window"}
                        {windowSpan !== null
                          ? ` · from ${clockTime(windowSpan.oldest_ts_ms)}` +
                            (windowSpanMs > 0 ? `, spanning ${spanText(windowSpanMs)}` : "")
                          : ""}
                        {/* **AND IT SAYS WHETHER IT CROSSES THE DAY'S CUT, WHICH IS THE ONLY FACT THAT
                            RECONCILES THE TWO COUNTS (the hundred-and-twentieth list).** Measured live on
                            `0.3.273-ux192`: `Today: 543 client calls` over `939 client calls in this
                            window · from 09:40, spanning 19 h 32 m`. Both true, and **939 > 543** for a
                            reason the page left the reader to subtract: 09:40 + 19 h 32 m reaches PAST
                            midnight, so the day's calls are a subset of the window's. The forty-third
                            list added the START for exactly this, and the start alone still asks the
                            reader to do the arithmetic. One clause states the conclusion. */}
                        {crossesCut ? " — the day's calls are a subset of these" : ""}
                      </>
                    )}
                </span>
      )}
      </div>
      )}
      <div className="activity-layout">
        <section ref={record} className="panel activity-record" role="region" aria-label="Evidence" tabIndex={-1}>
          <header className="activity-record-head">
            <h2>Chronological record</h2>
            <span className="hint">Select a call to inspect its evidence</span>
          </header>
      {props.loading && !props.loadingFailed && (
        // **A LOADING STATE RESERVES THE SHAPE, NOT A SENTENCE (the eightieth list).** Measured 2026-11-10
        // with every read held 3.5 s: this page drew one 12 px sentence where the record will go, in no
        // live region, while the contract's `loading` atom — three rows with the card's corner, padding
        // and gap, the read's own label in a `role="status"` — was drawn on TWO pages of seven. The atom's
        // own reason says why the sentence is the wrong shape: "It is NOT a word in a result line: a
        // loading state is not a result, and the count line is drawn only when it has a count." This line
        // sits where the day labels go, which is a result line.
        <div
          className="skeleton-list timeline-skeleton"
          aria-label={windowLoadingSentence(props.loadingMachine ?? null)}
          role="status"
        >
          {[0, 1, 2].map((row) => (
            <div className="skeleton-row" key={row}>
              <span className="skeleton skeleton-name" />
              <span className="skeleton skeleton-line" />
            </div>
          ))}
        </div>
      )}
      {!props.loading && (days.length === 0 ? (
        props.unread ? null : filtering ? (
          // A filter that hides every row is not "nothing happened": the page names what narrowed
          // the list and keeps the way back next to it.
          <EmptyState
            as="div"
            className="timeline-empty timeline-empty-filtered"
            icon={<EmptyIcon />}
            action={
              <div className="timeline-empty-actions">
                {clientsOnly && (
                  <button type="button" onClick={() => setClientsOnly(false)}>
                    Show every caller
                  </button>
                )}
                {needle !== "" && (
                  <button type="button" onClick={() => setQuery("")}>
                    Clear search
                  </button>
                )}
                {device !== "" && (
                  <button type="button" onClick={() => setDevice("")}>
                    Clear machine filter
                  </button>
                )}
              </div>
            }
          >
            <p className="hint" role="status">
              {status !== "all"
                ? `No ${status === "failed" ? "failed" : "successful"} ${clientsOnly ? "client calls" : "activity"}${
                    needle !== "" ? ` matching “${query.trim()}”` : ""
                  }${device !== "" ? ` on ${deviceLabel}` : ""} in the loaded window.`
                : clientsOnly
                ? `No client calls${needle !== "" ? ` match “${query.trim()}”` : ""}${
                    device !== "" ? ` on ${deviceLabel}` : ""
                  } in the loaded window.`
                : needle !== ""
                  ? `No activity matches “${query.trim()}”${device !== "" ? ` on ${deviceLabel}` : ""}.`
                  : `No activity on ${deviceLabel}.`}
            </p>
          </EmptyState>
        ) : (
          <EmptyState
            as="div"
            className="timeline-empty"
            icon={<EmptyIcon />}
          >
            {/*
             * S5 §6.5 — one icon, ONE sentence (at most two lines), one action. The old copy had
             * three explanatory paragraphs; the journal boundary is still stated in the footer,
             * so it is not lost, only no longer repeated here.
             */}
            <p className="hint" role="status">
              {props.empty ??
                (props.machine?.journal === true || props.fleet?.journal === true
                  ? "No activity yet — direct calls live in each machine's own journal."
                  : "No activity yet — connect a client to route the first call here.")}
            </p>
            <div className="timeline-empty-actions">
              <button type="button" className="primary" onClick={() => props.onConnect?.()}>
                Connect a client
              </button>
            </div>
          </EmptyState>
        )
      ) : (
        <div className="timeline">
          {days.map((day, dayIndex) => {
            const stretches = dayStretches(day.lines);
            const orderAt = new Map(stretches.map((stretch, order) => [stretch.start, order]));
            // **A DAY IS ITS NEWEST ROWS, THEN ONE DOOR.** The measured day was 692 rows and a 73,740 px
            // `main`; sixty rows is about four screens, and the rest is a line that states the day's
            // own count and span rather than a wall nobody reaches the end of.
            const open = openDays[day.key] === true;
            const shown = open ? day.lines : day.lines.slice(0, DAY_VISIBLE);
            const hidden = day.lines.length - shown.length;
            const foldable = !open && day.lines.length > DAY_VISIBLE;
            return (
              <section key={day.key} className="timeline-day" aria-label={day.label}>
                {/* **THE CAP SENTENCE IS ABOVE THE FIRST DAY LABEL.** It counts the rows the first day
                    introduces; at the record's footer it landed 70,000 px down the page, after 888
                    rows nobody could reach the end of. */}
                {dayIndex === 0 && cappedSentence !== null && (
                  <p className="hint timeline-capped">{cappedSentence}</p>
                )}
                {/* **EVERY DAY SAYS WHAT IT HOLDS (the ninety-third list).** Measured 2026-11-11 on the
                    served build with a seeded record of two days: a day's children were its label and its
                    rows and NOTHING else, while `dayText(lines)` — which builds "22 calls · 15:30 → 15:34" —
                    was drawn in exactly one place, the DOOR's title and facts, i.e. only when the day is
                    longer than the 60 rows drawn. So "what does this day hold?" was answered on a long day and
                    unanswerable on a short one: one question, one page, two behaviours, decided by a number
                    the reader cannot see.
                    **AND THE FACTS ARE THE HEADING'S SIBLING, NOT ITS CHILD**, so the day's heading name stays
                    exactly what the day is called: a reader who jumps by heading hears "Today", "Monday,
                    11/9" — the record's structure — instead of a heading whose name ends in a clock range. */}
                <div className="timeline-day-head is-sticky">
                  <h3 className="timeline-day-label">{day.label}</h3>
                  <span className="timeline-day-facts">{dayText(day.lines)}</span>
                </div>
                <ol className="timeline-rows">
                  {shown.map((line, index) => {
                    const key = timelineRowKey(line);
                    const order = orderAt.get(index);
                    const current = order === undefined ? null : stretches[order];
                    const previous = order !== undefined && order > 0 ? stretches[order - 1] : null;
                    // A stretch worth more than a screen says what it is before its first row.
                    const header =
                      current !== null && current.count > STRETCH_HEADER_ROWS ? current : null;
                    // Everything shorter keeps the form it had: the label arrives where the stretch
                    // ends. One call is not a stretch; its row already says what happened.
                    const footer =
                      previous !== null &&
                      previous.count > 1 &&
                      previous.count <= STRETCH_HEADER_ROWS
                        ? previous
                        : null;
                    const newStretch = order !== undefined && order > 0;
                    return (
                      <Fragment key={`stretch-${key}`}>
                        {footer && (
                          // `listitem` cannot be named: an aria-label here is dropped by every
                          // screen reader. The sentence goes inside the row as sr-only text.
                          <li className="timeline-stretch">
                            <span className="sr-only">one stretch of work ends </span>
                            <span className="timeline-stretch-text">{stretchText(footer)}</span>
                          </li>
                        )}
                        {header && (
                          <li className="timeline-stretch is-header">
                            <span className="sr-only">the stretch below begins </span>
                            <span className="timeline-stretch-text">{stretchText(header)}</span>
                          </li>
                        )}
                        <Row
                          line={line}
                          join={props.join ?? null}
                          devices={props.devices}
                          open={openKey === key}
                          stretch={newStretch}
                          nowMs={at}
                          inspectorId={inspectorId}
                          onToggle={(button) => selectRecord(key, button)}
                        />
                      </Fragment>
                    );
                  })}
                </ol>
                {foldable && (
                  // **ONE MUTED DOOR, THE DAY'S OWN COUNT ON IT.** The door says what is behind it, and
                  // the day's count and span on the same line say what the whole day is: the words are
                  // the stretch label's noun and the provenance line's clock, so the fold states the
                  // day in the page's own vocabulary rather than a second, differently-shaped number.
                  <button
                    type="button"
                    className="timeline-more"
                    title={`${dayText(day.lines)}; the newest ${DAY_VISIBLE} are drawn`}
                    onClick={() => setOpenDays((current) => ({ ...current, [day.key]: true }))}
                  >
                    <span className="timeline-more-door">
                      Show the rest of {dayWord(day.label)} ({hidden} more)
                    </span>
                    <span className="timeline-more-facts">{dayText(day.lines)}</span>
                  </button>
                )}
              </section>
            );
          })}
        </div>
      ))}
      {/* The technical hints are the record's footer, not its preface: what was drawn and what was
          read are facts to consult after the day, not a banner above it. They stay quiet and last.
          The cap sentence is the exception: it moved above the first day label, because it counts
          the rows there. With no day to sit above — a filtered day with no rows, or an unread one —
          it stays here rather than vanishing from a page that has the fact. */}
      {!props.loading && (
        <footer className="timeline-footer">
          {days.length === 0 && cappedSentence !== null && (
            <p className="hint timeline-capped">{cappedSentence}</p>
          )}
          <AuditSourceLine source={props.source} window={windowSpan} />
          {/* The same fact the table states, in the same words: what the machine's journal no
              longer holds. Silent when it holds everything the window drew. */}
          <JoinLine counts={props.join?.counts ?? EMPTY_JOIN} error={props.join?.error ?? null} />
          {/* The machine's own window, in the page's voice: silent when it added nothing and every
              call was already the console's; a count when it added rows, and the reason when it could
              not be read — never silence that would read as "the machine recorded nothing". */}
          {machineLine !== null && <p className="hint timeline-machine-read">{machineLine}</p>}
          {fleetLine !== null && <p className="hint timeline-machine-read">{fleetLine}</p>}
          {/* **THE MACHINE'S RECORD IS DEEPER THAN ONE PAGE (round 10).** The control is drawn while
              the machine holds an older row and the page was given a way to ask; asking deepens the
              drawn list rather than the console's 1 000-line cut. A failed older page keeps the rows
              already drawn and turns this into a retry, never into silence. */}
          {props.machine?.more === true && props.onMachineOlder !== undefined && (
            <p className="hint timeline-machine-pages">
              <button
                type="button"
                className="link timeline-machine-more"
                onClick={props.onMachineOlder}
                disabled={props.machine.readingOlder}
                aria-busy={props.machine.readingOlder}
              >
                {props.machine.readingOlder
                  ? "Reading older rows…"
                  : "Read older rows from the machine"}
              </button>
            </p>
          )}
          {props.machine?.olderError != null && (
            // A failed page is the answer to a button the operator pressed: it is announced
            // assertively, like the fault it is, rather than sitting silently below the rows.
            <p className="hint timeline-machine-error" role="alert">
              The older rows could not be read:{" "}
              {props.machine.olderError.replace(/\.$/, "")}.
            </p>
          )}
          {props.machine?.paged === true &&
            props.machine.more === false &&
            props.machine.journal === true && (
              <p className="hint timeline-machine-end">
                The machine's journal has no rows older than this.
              </p>
            )}
        </footer>
      )}
        </section>
        <EvidenceInspector
          id={inspectorId}
          selectedKey={selected === null ? null : openKey}
          summary={selected === null ? undefined : `${selected.tool ?? selected.kind} · ${machineName(props.devices, selected.device_id) ?? "Console record"} · ${clock(selected.ts_ms)}`}
          onClose={closeInspector}
        >
          {selected !== null && (
            <Evidence
              key={openKey}
              line={selected}
              join={markOf(props.join ?? null, selected)}
              tokenNames={tokenNames}
              onWatch={props.onWatch}
              onManageToken={props.onManageToken}
              onFilterTool={props.onFilterTool}
            />
          )}
        </EvidenceInspector>
      </div>
    </div>
  );
}
