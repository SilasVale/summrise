// Dual-run equivalence for the fleetRecord.ts merge migration to Rust/wasm.
//
// The oracle below is the pre-migration TypeScript pure logic, copied verbatim
// (fleetFallbackKey / fleetContribution / mergeFleetRows) at the migration commit. The candidate
// is the same inputs through the wasm-backed exports of fleetRecord.ts. Same input must give same
// output over the existing cases and the boundaries between them: the trace as the join, the
// composite key that names the machine, the `(machine, sequence)` deduplication, and the merged
// time order.
// The Rust unit tests in device/console-logic run the identical tables natively.
import { describe, expect, it } from "vitest";
import type {
  AuditLine,
  Device,
  MachineDayAnswer,
  MachineReadAnswer
} from "./api";
import { shortId } from "./format";
import {
  FLEET_MACHINES,
  fleetContribution,
  fleetDay,
  fleetDayNote,
  fleetPlan,
  fleetSentence,
  mergeFleetRows,
  type FleetMachineRead,
  type FleetPlan
} from "./fleetRecord";

// ── Oracle: the pre-migration pure logic, verbatim ──────────────────────────────────────────

function oracleFleetFallbackKey(line: AuditLine): string {
  return `${line.device_id ?? ""}\u0000${line.ts_ms}\u0000${line.tool ?? ""}\u0000${line.status}`;
}

function oracleFleetContribution(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  if (machineRows.length === 0) return [];
  const traces = new Set<string>();
  const untracedConsoleKeys = new Set<string>();
  const everyConsoleKey = new Set<string>();
  for (const line of consoleLines) {
    const traced = line.kind === "mcp" && typeof line.trace === "string" && line.trace !== "";
    if (traced) traces.add(line.trace as string);
    everyConsoleKey.add(oracleFleetFallbackKey(line));
    if (!traced) untracedConsoleKeys.add(oracleFleetFallbackKey(line));
  }
  const seen = new Set<string>();
  return machineRows.filter((row) => {
    if (typeof row.machine_seq === "number") {
      const position = `${row.device_id ?? ""}\u0000${row.machine_seq}`;
      if (seen.has(position)) return false;
      seen.add(position);
    }
    const traced = typeof row.trace === "string" && row.trace !== "";
    if (!traced) return !everyConsoleKey.has(oracleFleetFallbackKey(row));
    if (traces.has(row.trace as string)) return false;
    return !untracedConsoleKeys.has(oracleFleetFallbackKey(row));
  });
}

function oracleMergeFleetRows(
  consoleLines: AuditLine[],
  machineRows: readonly AuditLine[]
): AuditLine[] {
  if (machineRows.length === 0) return consoleLines;
  const contributed = oracleFleetContribution(consoleLines, machineRows);
  if (contributed.length === 0) return consoleLines;
  return [...consoleLines, ...contributed].sort((left, right) => right.ts_ms - left.ts_ms);
}

// ── Cases: the existing suite's shapes and the boundaries between them ─────────────────────

function line(over: Partial<AuditLine> = {}): AuditLine {
  return {
    ts_ms: Date.parse("2026-11-13T10:00:00.000Z"),
    kind: "mcp",
    device_id: "A",
    status: 200,
    tool: "files.read",
    ...over
  };
}

const cases: Array<[string, AuditLine[], AuditLine[]]> = [
  [
    "the console's row wins the same trace",
    [line({ trace: "t-1", ts_ms: 2_000 })],
    [line({ trace: "t-1", ts_ms: 2_000, machine_seq: 4, door: "panel" })]
  ],
  [
    "a call only the machine holds, in time order",
    [line({ trace: "t-1", ts_ms: Date.parse("2026-11-13T10:00:04.000Z") })],
    [
      line({
        trace: "t-2",
        ts_ms: Date.parse("2026-11-13T10:00:03.000Z"),
        machine_seq: 4,
        door: "panel"
      })
    ]
  ],
  [
    "two machines' untraced rows on one clock",
    [line({ device_id: "A", ts_ms: 1_000 })],
    [
      line({ device_id: "A", ts_ms: 1_000, machine_seq: 1, door: "panel" }),
      line({ device_id: "B", ts_ms: 1_000, machine_seq: 1, door: "panel" })
    ]
  ],
  [
    "one machine row repeated across pages",
    [],
    [
      line({ trace: "m-1", machine_seq: 7, door: "panel" }),
      line({ trace: "m-1", machine_seq: 7, door: "panel" })
    ]
  ],
  [
    "the same sequence from two machines",
    [],
    [
      line({ device_id: "A", trace: "m-1", machine_seq: 7, door: "panel" }),
      line({ device_id: "B", trace: "m-2", machine_seq: 7, door: "panel" })
    ]
  ],
  [
    "a machine row without a sequence",
    [],
    [
      line({ trace: "m-1", door: "panel" }),
      line({ trace: "m-2", door: "panel" })
    ]
  ],
  [
    "a console row with a trace but not an mcp kind",
    [line({ kind: "grant", trace: "g-1" })],
    [line({ trace: "g-1", machine_seq: 3, door: "panel" })]
  ],
  [
    "empty traces on both sides",
    [line({ trace: "" })],
    [line({ trace: "", machine_seq: 2, door: "panel" })]
  ],
  [
    "a tie keeps the console's row first",
    [line({ ts_ms: 5_000, tool: "console", trace: "c" })],
    [line({ ts_ms: 5_000, tool: "machine", trace: "m", machine_seq: 5, door: "panel" })]
  ],
  ["no machine rows", [line({ trace: "t-1" })], []],
  ["no console rows", [], [line({ trace: "m-1", machine_seq: 1, door: "panel" })]],
  ["both empty", [], []]
];

describe("the fleet rows merge matches the pre-migration logic", () => {
  for (const [name, consoleLines, machineRows] of cases) {
    it(name, () => {
      expect(fleetContribution(consoleLines, machineRows)).toEqual(
        oracleFleetContribution(consoleLines, machineRows)
      );
      expect(mergeFleetRows(consoleLines, machineRows)).toEqual(
        oracleMergeFleetRows(consoleLines, machineRows)
      );
    });
  }

  it("keeps the console's own array when nothing was added", () => {
    const consoleLines = [line({ trace: "t-1" })];
    expect(mergeFleetRows(consoleLines, [])).toBe(consoleLines);
    expect(mergeFleetRows(consoleLines, [line({ trace: "t-1", machine_seq: 2 })])).toBe(
      consoleLines
    );
  });
});

// ── Oracle: the pre-migration fleetPlan family, verbatim ────────────────────────────────────
//
// The pure logic the wasm now decides, copied at the migration commit: the cap split, which
// answers count as answered or journal-less, what is missing from the day and why, and the two
// sentences' exact grammar, including the three-names-then-a-count list.

const ORACLE_FLEET_MACHINES = 8;

function oracleLabel(device: Device): string {
  return device.name ?? shortId(device.id);
}

function oraclePageAnswered(read: FleetMachineRead): boolean {
  const answer = read.page.answer;
  return answer !== null && !answer.unknown && answer.journal;
}

function oracleDayAnswered(read: FleetMachineRead): boolean {
  const answer = read.day.answer;
  return answer !== null && !answer.unknown && answer.journal;
}

function oracleJournalLess(read: FleetMachineRead): boolean {
  const saysNo = (answer: MachineReadAnswer | MachineDayAnswer | null) =>
    answer !== null && !answer.unknown && !answer.journal;
  return saysNo(read.page.answer) || saysNo(read.day.answer);
}

function oracleDayMissing(read: FleetMachineRead): string | null {
  if (oracleDayAnswered(read) || oracleJournalLess(read)) return null;
  if (read.day.state === "failed") return "did not answer";
  if (read.day.state === "read") return "does not offer its journal";
  return null;
}

function oracleFleetPlan(devices: readonly Device[]): FleetPlan {
  const online = devices.filter((device) => device.online);
  return {
    asked: online.slice(0, ORACLE_FLEET_MACHINES),
    beyond: online.slice(ORACLE_FLEET_MACHINES),
    offline: devices.filter((device) => !device.online)
  };
}

function oracleNotCounted(reads: readonly FleetMachineRead[], plan: FleetPlan): number {
  const missing = plan.asked.filter((device) => {
    const read = reads.find((entry) => entry.device.id === device.id);
    if (read === undefined) return true;
    if (oracleDayAnswered(read) || oracleJournalLess(read)) return false;
    return true;
  });
  return missing.length + plan.beyond.length + plan.offline.length;
}

function oracleFleetDay(reads: readonly FleetMachineRead[], plan: FleetPlan) {
  const answered = reads.filter(oracleDayAnswered);
  if (answered.length === 0) return null;
  let calls = 0;
  let failed = 0;
  let more = false;
  for (const read of answered) {
    const answer = read.day.answer as MachineDayAnswer;
    calls += answer.calls.loopback.calls;
    failed += answer.calls.loopback.failed;
    more = more || answer.more;
  }
  return { calls, failed, more, unread: oracleNotCounted(reads, plan) };
}

function oracleListNames(names: readonly string[]): string {
  if (names.length <= 3) return names.join(", ");
  return `${names.slice(0, 3).join(", ")} and ${names.length - 3} more`;
}

function oracleFleetDayNote(
  reads: readonly FleetMachineRead[],
  plan: FleetPlan
): string | null {
  if (reads.some((read) => read.day.state === "reading" || read.page.state === "reading")) {
    return null;
  }
  const missing: string[] = [];
  for (const device of plan.asked) {
    const read = reads.find((entry) => entry.device.id === device.id);
    const why = read === undefined ? "did not answer" : oracleDayMissing(read);
    if (why !== null) missing.push(`${oracleLabel(device)} (${why})`);
  }
  for (const device of plan.offline) missing.push(`${oracleLabel(device)} (offline)`);
  for (const device of plan.beyond) missing.push(`${oracleLabel(device)} (not asked)`);
  if (missing.length === 0) return null;
  if (plan.asked.length === 0 && plan.offline.length > 0) {
    return "The direct calls were not counted: no machine in this fleet is online.";
  }
  const machines = missing.length === 1 ? "1 machine" : `${missing.length} machines`;
  return `The direct calls of ${machines} were not counted: ${oracleListNames(missing)}.`;
}

function oracleFleetSentence(
  reads: readonly FleetMachineRead[],
  plan: FleetPlan,
  contributed: number
): string | null {
  const parts: string[] = [];
  if (contributed > 0) {
    const verb = contributed === 1 ? "is" : "are";
    parts.push(`${contributed} of these calls ${verb} on the machines' records, not this console's.`);
  }
  const unread: string[] = [];
  for (const read of reads) {
    if (read.page.state === "reading" || read.page.state === "idle") continue;
    if (oraclePageAnswered(read) || oracleJournalLess(read)) continue;
    const reason =
      read.page.state === "failed" ? "did not answer" : "does not offer its journal";
    unread.push(`${oracleLabel(read.device)} (${reason})`);
  }
  for (const device of plan.offline) unread.push(`${oracleLabel(device)} (offline)`);
  if (unread.length > 0) {
    const machines = unread.length === 1 ? "1 machine" : `${unread.length} machines`;
    parts.push(`The journal of ${machines} was not read: ${oracleListNames(unread)}.`);
  }
  if (plan.beyond.length > 0) {
    const machines =
      plan.beyond.length === 1 ? "1 more machine was" : `${plan.beyond.length} more machines were`;
    parts.push(`${machines} not asked (the page reads at most ${ORACLE_FLEET_MACHINES}).`);
  }
  return parts.length === 0 ? null : parts.join(" ");
}

// ── Cases: the existing suite's shapes and the boundaries between them ─────────────────────

function fleetDev(id: string, over: Partial<Device> = {}): Device {
  return { id, name: null, online: true, version: null, last_seen_ms: null, ...over };
}

function fleetPageOver(deviceId: string, over: Partial<MachineReadAnswer> = {}): MachineReadAnswer {
  return {
    device: deviceId,
    journal: true,
    oldest_seq: 1,
    last_seq: 10,
    rows: [],
    more: false,
    read_at_ms: 1,
    unknown: false,
    ...over
  };
}

function fleetDayAnswer(
  deviceId: string,
  loopback: { calls: number; failed: number } = { calls: 0, failed: 0 },
  over: Partial<MachineDayAnswer> = {}
): MachineDayAnswer {
  return {
    device: deviceId,
    journal: true,
    day_start_ms: 1_000,
    day_end_ms: 2_000,
    oldest_seq: 1,
    last_seq: 10,
    scanned: 5,
    more: false,
    calls: {
      console: { calls: 0, failed: 0 },
      panel: { calls: 0, failed: 0 },
      mesh: { calls: 0, failed: 0 },
      loopback,
      unknown: { calls: 0, failed: 0 }
    },
    read_at_ms: 1,
    unknown: false,
    ...over
  };
}

function fleetRead(
  d: Device,
  over: { page?: Partial<FleetMachineRead["page"]>; day?: Partial<FleetMachineRead["day"]> } = {}
): FleetMachineRead {
  return {
    device: d,
    page: { state: "read", answer: fleetPageOver(d.id), error: null, ...over.page },
    day: { state: "read", answer: fleetDayAnswer(d.id), error: null, ...over.day }
  };
}

describe("the fleet plan and day match the pre-migration logic", () => {
  it("splits ten online machines at the cap", () => {
    const devices = Array.from({ length: 10 }, (_, index) => fleetDev(`D${index}`));
    expect(fleetPlan(devices)).toEqual(oracleFleetPlan(devices));
    expect(FLEET_MACHINES).toBe(ORACLE_FLEET_MACHINES);
  });

  it("leaves nobody beyond at exactly the cap", () => {
    const devices = Array.from({ length: 8 }, (_, index) => fleetDev(`D${index}`));
    expect(fleetPlan(devices)).toEqual(oracleFleetPlan(devices));
  });

  it("keeps offline machines apart from the ones beyond the cap", () => {
    const devices = [fleetDev("A"), fleetDev("B", { online: false }), fleetDev("C")];
    expect(fleetPlan(devices)).toEqual(oracleFleetPlan(devices));
    expect(fleetPlan([])).toEqual(oracleFleetPlan([]));
  });

  it("adds only the loopback bucket of the answered machines", () => {
    const a = fleetDev("A");
    const b = fleetDev("B");
    const reads = [
      fleetRead(a, {
        day: {
          answer: fleetDayAnswer("A", { calls: 2, failed: 1 }, {
            calls: {
              console: { calls: 7, failed: 3 },
              panel: { calls: 4, failed: 0 },
              mesh: { calls: 1, failed: 1 },
              loopback: { calls: 2, failed: 1 },
              unknown: { calls: 9, failed: 9 }
            }
          })
        }
      }),
      fleetRead(b, { day: { answer: fleetDayAnswer("B", { calls: 3, failed: 0 }) } })
    ];
    const plan = oracleFleetPlan([a, b]);
    expect(fleetDay(reads, plan)).toEqual(oracleFleetDay(reads, plan));
  });

  it("counts a cut scan and every kind of machine it could not ask", () => {
    const devices = [fleetDev("A"), fleetDev("B"), fleetDev("C", { online: false })];
    const reads = [
      fleetRead(devices[0], {
        day: { answer: fleetDayAnswer("A", { calls: 1, failed: 0 }, { more: true }) }
      }),
      fleetRead(devices[1], { day: { state: "failed", answer: null, error: "boom" } })
    ];
    const plan = oracleFleetPlan(devices);
    expect(fleetDay(reads, plan)).toEqual(oracleFleetDay(reads, plan));
  });

  it("takes a journal-less machine from either answer", () => {
    const devices = [fleetDev("A"), fleetDev("B")];
    const plan = oracleFleetPlan(devices);
    const fromPage = [
      fleetRead(devices[0]),
      fleetRead(devices[1], {
        page: { answer: fleetPageOver("B", { journal: false }) },
        day: { state: "failed", answer: null, error: "boom" }
      })
    ];
    expect(fleetDay(fromPage, plan)).toEqual(oracleFleetDay(fromPage, plan));
    const fromDay = [
      fleetRead(devices[0], { day: { answer: fleetDayAnswer("A", { calls: 2, failed: 0 }) } }),
      fleetRead(devices[1], {
        day: { answer: fleetDayAnswer("B", { calls: 0, failed: 0 }, { journal: false }) }
      })
    ];
    expect(fleetDay(fromDay, plan)).toEqual(oracleFleetDay(fromDay, plan));
  });

  it("keeps a refreshing answer and floors a day with no answer yet", () => {
    const devices = [fleetDev("A"), fleetDev("B"), fleetDev("C", { online: false })];
    const reads = [
      fleetRead(devices[0], {
        day: { state: "reading", answer: fleetDayAnswer("A", { calls: 2, failed: 0 }) }
      }),
      fleetRead(devices[1], { day: { state: "reading", answer: null } })
    ];
    const plan = oracleFleetPlan(devices);
    expect(fleetDay(reads, plan)).toEqual(oracleFleetDay(reads, plan));
  });

  it("counts an asked machine with no read entry as missing, and has no number when none answered", () => {
    const devices = [fleetDev("A"), fleetDev("B", { online: false })];
    const plan = oracleFleetPlan(devices);
    expect(fleetDay([], fleetPlan([fleetDev("A"), fleetDev("B")])))
      .toEqual(oracleFleetDay([], fleetPlan([fleetDev("A"), fleetDev("B")])));
    const failed = [
      fleetRead(devices[0], { day: { state: "failed", answer: null, error: "boom" } })
    ];
    expect(fleetDay(failed, plan)).toEqual(oracleFleetDay(failed, plan));
  });

  it("names the machines whose direct calls are missing, and why", () => {
    const devices = [
      fleetDev("A", { name: "DESKTOP-A" }),
      fleetDev("B", { name: "DESKTOP-B" }),
      fleetDev("C", { name: "DESKTOP-C", online: false })
    ];
    const reads = [
      fleetRead(devices[0], { day: { answer: fleetDayAnswer("A") } }),
      fleetRead(devices[1], { day: { state: "failed", answer: null, error: "boom" } })
    ];
    const plan = oracleFleetPlan(devices);
    expect(fleetDayNote(reads, plan)).toEqual(oracleFleetDayNote(reads, plan));
  });

  it("names an unknown day as not offering its journal", () => {
    const a = fleetDev("A", { name: "DESKTOP-A" });
    const reads = [
      fleetRead(a, { day: { answer: fleetDayAnswer("A", { calls: 0, failed: 0 }, { unknown: true }) } })
    ];
    const plan = oracleFleetPlan([a]);
    expect(fleetDayNote(reads, plan)).toEqual(oracleFleetDayNote(reads, plan));
  });

  it("does not name a journal-less machine as missing from the day", () => {
    const a = fleetDev("A", { name: "DESKTOP-A" });
    const reads = [
      fleetRead(a, {
        page: { answer: fleetPageOver("A", { journal: false }) },
        day: { state: "failed", answer: null, error: "boom" }
      })
    ];
    const plan = oracleFleetPlan([a]);
    expect(fleetDayNote(reads, plan)).toEqual(oracleFleetDayNote(reads, plan));
  });

  it("is silent when every machine answered and while either read is in flight", () => {
    const a = fleetDev("A");
    const plan = oracleFleetPlan([a]);
    expect(fleetDayNote([fleetRead(a)], plan)).toEqual(oracleFleetDayNote([fleetRead(a)], plan));
    const dayReading = [fleetRead(a, { day: { state: "reading", answer: null } })];
    expect(fleetDayNote(dayReading, plan)).toEqual(oracleFleetDayNote(dayReading, plan));
    const pageReading = [fleetRead(a, { page: { state: "reading", answer: null } })];
    expect(fleetDayNote(pageReading, plan)).toEqual(oracleFleetDayNote(pageReading, plan));
  });

  it("says a fleet with no online machine was not counted, and lists at most three names", () => {
    const offline = [fleetDev("A", { online: false }), fleetDev("B", { online: false })];
    expect(fleetDayNote([], oracleFleetPlan(offline))).toEqual(
      oracleFleetDayNote([], oracleFleetPlan(offline))
    );
    expect(fleetDayNote([], oracleFleetPlan([]))).toEqual(
      oracleFleetDayNote([], oracleFleetPlan([]))
    );
    const fleet = [
      fleetDev("A", { name: "DESKTOP-A" }),
      fleetDev("B", { name: "DESKTOP-B", online: false }),
      fleetDev("C", { name: "DESKTOP-C", online: false }),
      fleetDev("D", { name: "DESKTOP-D", online: false }),
      fleetDev("E", { name: "DESKTOP-E", online: false })
    ];
    const reads = [
      fleetRead(fleet[0], { day: { state: "failed", answer: null, error: "boom" } })
    ];
    const plan = oracleFleetPlan(fleet);
    expect(fleetDayNote(reads, plan)).toEqual(oracleFleetDayNote(reads, plan));
  });

  const sentenceCases: Array<[string, FleetMachineRead[], FleetPlan, number]> = [
    [
      "the calls the machines' records added",
      [fleetRead(fleetDev("A")), fleetRead(fleetDev("B"))],
      oracleFleetPlan([fleetDev("A"), fleetDev("B")]),
      7
    ],
    [
      "one added call, singular",
      [fleetRead(fleetDev("A"))],
      oracleFleetPlan([fleetDev("A")]),
      1
    ],
    [
      "nothing added and every record read",
      [fleetRead(fleetDev("A"))],
      oracleFleetPlan([fleetDev("A")]),
      0
    ],
    [
      "a record still in flight is not named",
      [
        fleetRead(fleetDev("A")),
        fleetRead(fleetDev("B"), { page: { state: "reading", answer: null } })
      ],
      oracleFleetPlan([fleetDev("A"), fleetDev("B")]),
      0
    ],
    [
      "a record not yet started is not named",
      [
        fleetRead(fleetDev("A")),
        fleetRead(fleetDev("B"), {
          page: { state: "idle", answer: null },
          day: { state: "idle", answer: null }
        })
      ],
      oracleFleetPlan([fleetDev("A"), fleetDev("B")]),
      0
    ]
  ];

  for (const [name, reads, plan, contributed] of sentenceCases) {
    it(`the sentence is silent or speaks correctly: ${name}`, () => {
      expect(fleetSentence(reads, plan, contributed)).toEqual(
        oracleFleetSentence(reads, plan, contributed)
      );
    });
  }

  it("names the records not read and the machines beyond the cap", () => {
    const devices = Array.from({ length: 10 }, (_, index) =>
      fleetDev(`D${index}`, { name: `DESKTOP-${index}` })
    );
    const plan = oracleFleetPlan(devices);
    const reads = [
      fleetRead(devices[0], { page: { state: "failed", answer: null, error: "boom" } }),
      fleetRead(devices[2], { page: { answer: fleetPageOver("D2", { unknown: true }) } }),
      fleetRead(devices[8])
    ];
    expect(fleetSentence(reads, plan, 0)).toEqual(oracleFleetSentence(reads, plan, 0));
  });

  it("lists at most three offline names, then a count", () => {
    const fleet = [
      fleetDev("A", { name: "DESKTOP-A" }),
      fleetDev("B", { name: "DESKTOP-B", online: false }),
      fleetDev("C", { name: "DESKTOP-C", online: false }),
      fleetDev("D", { name: "DESKTOP-D", online: false }),
      fleetDev("E", { name: "DESKTOP-E", online: false })
    ];
    const plan = oracleFleetPlan(fleet);
    const reads = [fleetRead(fleet[0])];
    expect(fleetSentence(reads, plan, 0)).toEqual(oracleFleetSentence(reads, plan, 0));
  });

  it("names exactly one machine beyond the cap, singular", () => {
    const devices = Array.from({ length: 9 }, (_, index) => fleetDev(`D${index}`));
    const plan = oracleFleetPlan(devices);
    expect(fleetSentence([], plan, 0)).toEqual(oracleFleetSentence([], plan, 0));
  });
});
