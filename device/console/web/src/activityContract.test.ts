import { readFileSync, readdirSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, expectTypeOf, it } from "vitest";
import {
  parseWorkspaceEventV1,
  parseWorkspaceViewV1,
  type WorkspaceEventV1,
  type WorkspaceSessionV1,
  type WorkspaceViewV1
} from "./activityContract";

interface ManifestEntry {
  file: string;
  kind: "projection" | "adapter";
  profile: "workspace" | "activity";
  schema: string;
  input: string;
  expected?: string;
  query?: string;
  time_labels: string;
}

const here = path.dirname(fileURLToPath(import.meta.url));
const fixtureDirectory = path.resolve(here, "../../../activity-contract/v1/fixtures");
const manifest = JSON.parse(readFileSync(path.join(fixtureDirectory, "manifest.json"), "utf8")) as {
  schema_version: number;
  fixtures: ManifestEntry[];
};
const fixtures = manifest.fixtures.map((entry) => ({
  ...entry,
  value: JSON.parse(readFileSync(path.join(fixtureDirectory, entry.file), "utf8")) as Record<string, unknown>
}));
const workspaceFixtures = fixtures.filter(({ profile }) => profile === "workspace");
const runningFixture = fixtures.find(({ file }) => file === "workspace-running-update.json");
if (!runningFixture) throw new Error("Canonical running-update fixture is missing");
const canonicalView = runningFixture.value.expected as WorkspaceViewV1;

function freshView(): WorkspaceViewV1 {
  return JSON.parse(JSON.stringify(canonicalView)) as WorkspaceViewV1;
}

function expectRejected(mutate: (view: WorkspaceViewV1) => void): void {
  const view = freshView();
  mutate(view);
  expect(() => parseWorkspaceViewV1(view)).toThrow();
}

function containsPersonalPath(fixtureTexts: string[]): boolean {
  const personalPath = /(?:^|[\s"'`])(?:\/home\/|\/Users\/|[A-Za-z]:\/Users\/)/i;
  const visit = (value: unknown): boolean => {
    if (typeof value === "string") {
      const normalized = value.replace(/\\/g, "/").replace(/\/{2,}/g, "/");
      return personalPath.test(normalized);
    }
    if (Array.isArray(value)) return value.some(visit);
    if (value !== null && typeof value === "object") return Object.values(value).some(visit);
    return false;
  };
  return fixtureTexts.some((text) => visit(JSON.parse(text) as unknown));
}

describe("Activity Contract V1 canonical fixtures", () => {
  it("loads exactly the sorted fixture set named by the canonical manifest", () => {
    const files = readdirSync(fixtureDirectory).filter((file) => file.endsWith(".json") && file !== "manifest.json").sort();
    const listed = manifest.fixtures.map(({ file }) => file);
    expect(manifest.schema_version).toBe(1);
    expect(listed).toEqual(files);
    expect(new Set(listed).size).toBe(listed.length);
  });

  it.each(workspaceFixtures)("parses canonical Workspace fixture $file", ({ value, kind }) => {
    if (kind === "projection") {
      expect(parseWorkspaceViewV1(value.expected)).toBe(value.expected);
    } else {
      expect(parseWorkspaceEventV1(value.expected_workspace)).toBe(value.expected_workspace);
    }
  });

  it("keeps repeated call ids distinct across separate boot-scoped snapshots", () => {
    const beforeRestart = freshView();
    const afterRestart = freshView();
    afterRestart.events[0].source_boot = "boot-fixture-b";
    afterRestart.events[0].key = "boot-fixture-b:7";
    expect(parseWorkspaceViewV1(beforeRestart).events[0].key).not.toBe(
      parseWorkspaceViewV1(afterRestart).events[0].key
    );
  });

  it("allows whole-window counts to exceed the returned page when truncated", () => {
    const view = freshView();
    view.counts.calls = 1_000;
    view.truncated = true;
    expect(parseWorkspaceViewV1(view)).toBe(view);
  });

  it("accepts explicit null Session and transaction attribution for Machine work", () => {
    const view = freshView();
    view.selected_session = null;
    view.machine_work = true;
    view.events[0].session = null;
    view.events[0].txn = null;
    expect(parseWorkspaceViewV1(view)).toBe(view);
  });

  it("contains no panel token, bearer credential, or personal filesystem path", () => {
    const fixtureTexts = fixtures.map(({ file }) => readFileSync(path.join(fixtureDirectory, file), "utf8"));
    const text = fixtureTexts.join("\n");
    expect(text).not.toMatch(/"?panel_token"?\s*[:=]|\bbearer\s+[A-Za-z0-9._~+/-]+=*/i);
    expect(containsPersonalPath(fixtureTexts)).toBe(false);
  });

  it.each([
    { name: "escaped Windows backslashes", json: '{"path":"C:\\\\Users\\\\alice\\\\file"}' },
    { name: "Windows forward slashes", json: '{"path":"C:/Users/alice/file"}' },
  ])("rejects personal paths spelled with $name", ({ json }) => {
    expect(containsPersonalPath([json])).toBe(true);
  });

  it("allows synthetic fixture paths that are not personal paths", () => {
    const json = JSON.stringify({
      cwd: "/recorded/path",
      plugin_path: "/fixture/plugin",
      url: "https://example.test",
    });
    expect(containsPersonalPath([json])).toBe(false);
  });
});

describe("parseWorkspaceViewV1", () => {
  it.each([null, undefined, [], "workspace", 1])("rejects non-object input %j", (value) => {
    expect(() => parseWorkspaceViewV1(value)).toThrow();
  });

  it.each([0, 2, "1", null])("rejects malformed schema_version %j", (schema_version) => {
    const view = freshView() as unknown as Record<string, unknown>;
    view.schema_version = schema_version;
    expect(() => parseWorkspaceViewV1(view)).toThrow();
  });

  it("rejects a missing schema_version", () => {
    expectRejected((view) => { delete (view as Partial<WorkspaceViewV1>).schema_version; });
  });

  it("rejects a missing nullable selected_session field", () => {
    expectRejected((view) => { delete (view as Partial<WorkspaceViewV1>).selected_session; });
  });

  it("rejects an empty event source_boot", () => {
    expectRejected((view) => { view.events[0].source_boot = ""; });
  });

  it("rejects a key that does not serialize the boot and call identity", () => {
    expectRejected((view) => { view.events[0].key = "boot-fixture-b:7"; });
  });

  it("rejects a missing event source_boot", () => {
    expectRejected((view) => { delete (view.events[0] as Partial<WorkspaceEventV1>).source_boot; });
  });

  it("rejects a missing event key", () => {
    expectRejected((view) => { delete (view.events[0] as Partial<WorkspaceEventV1>).key; });
  });

  it("rejects duplicate boot-scoped event keys", () => {
    expectRejected((view) => {
      view.events.push({ ...view.events[0], id: 8 });
      view.counts.calls = 2;
    });
  });

  it("rejects events from mixed boots in one WorkspaceView", () => {
    expectRejected((view) => {
      view.events.push({
        ...view.events[0],
        source_boot: "boot-fixture-b",
        key: "boot-fixture-b:7"
      });
      view.counts.calls = 2;
    });
  });

  it.each(["denied", "OK", "", null])("rejects invalid call status %j", (status) => {
    expectRejected((view) => { (view.events[0] as unknown as Record<string, unknown>).status = status; });
  });

  it.each(["desktop", "Terminal", "", null])("rejects invalid resource group %j", (group) => {
    expectRejected((view) => { (view.events[0] as unknown as Record<string, unknown>).group = group; });
  });

  it("rejects a non-array sessions field", () => {
    expectRejected((view) => { (view as unknown as Record<string, unknown>).sessions = {}; });
  });

  it("rejects a non-array events field", () => {
    expectRejected((view) => { (view as unknown as Record<string, unknown>).events = {}; });
  });

  it("rejects a sparse Session array instead of skipping its missing element", () => {
    expectRejected((view) => { view.sessions = Array(1); });
  });

  it("rejects a sparse event array instead of skipping its missing element", () => {
    expectRejected((view) => {
      view.events = Array(1);
      view.counts.calls = 1;
    });
  });

  it.each(["created", "idle", "working", "closed", "unknown"] as const)(
    "accepts the closed Session state %s",
    (state) => {
      const view = freshView();
      view.sessions[0].state = state;
      expect(parseWorkspaceViewV1(view)).toBe(view);
    }
  );

  it.each(["paused", "Working", "", null])("rejects invalid Session state %j", (state) => {
    expectRejected((view) => {
      (view.sessions[0] as unknown as Record<string, unknown>).state = state;
    });
  });

  it("keeps the Session state type as narrow as the runtime vocabulary", () => {
    expectTypeOf<WorkspaceSessionV1["state"]>().toEqualTypeOf<
      "created" | "idle" | "working" | "closed" | "unknown"
    >();
  });

  it("rejects a nested Session with a non-string id", () => {
    expectRejected((view) => { (view.sessions[0] as unknown as Record<string, unknown>).id = 7; });
  });

  it("rejects a nested Session missing alive", () => {
    expectRejected((view) => { delete (view.sessions[0] as Partial<WorkspaceSessionV1>).alive; });
  });

  it("rejects a nested Session with a negative timestamp", () => {
    expectRejected((view) => { view.sessions[0].started_at_ms = -1; });
  });

  it("rejects duplicate Session ids", () => {
    expectRejected((view) => { view.sessions.push({ ...view.sessions[0] }); });
  });

  it.each([
    { name: "selected Session", selected: true, machine: false, missing: false, valid: true },
    { name: "Machine work", selected: false, machine: true, missing: false, valid: true },
    { name: "missing Session", selected: false, machine: false, missing: true, valid: true },
    { name: "Machine work with a selected Session", selected: true, machine: true, missing: false, valid: false },
    { name: "a selected Session marked missing", selected: true, machine: false, missing: true, valid: false },
    { name: "a selected Session with Machine and missing flags", selected: true, machine: true, missing: true, valid: false },
    { name: "no selection without Machine work or missing Session", selected: false, machine: false, missing: false, valid: false },
    { name: "Machine work marked missing", selected: false, machine: true, missing: true, valid: false },
  ])("enforces the $name selection combination", ({ selected, machine, missing, valid }) => {
    const view = freshView();
    view.selected_session = selected ? view.sessions[0].id : null;
    view.machine_work = machine;
    view.missing_session = missing;
    view.events = [];
    view.counts = { calls: 0, failures: 0, refusals: 0 };
    view.truncated = false;
    if (valid) {
      expect(parseWorkspaceViewV1(view)).toBe(view);
    } else {
      expect(() => parseWorkspaceViewV1(view)).toThrow();
    }
  });

  it("rejects Machine work with Session-attributed events", () => {
    expectRejected((view) => {
      view.selected_session = null;
      view.machine_work = true;
    });
  });

  it("rejects a selected Session absent from the Session list", () => {
    expectRejected((view) => { view.sessions = []; });
  });

  it("rejects events whose Session attribution differs from the selection", () => {
    expectRejected((view) => {
      view.sessions.push({ ...view.sessions[0], id: "session-other" });
      view.selected_session = "session-other";
    });
  });

  it.each(["missing_session", "audit_unreadable"] as const)("rejects %s with returned events", (field) => {
    expectRejected((view) => { view[field] = true; });
  });

  it.each(["missing_session", "audit_unreadable"] as const)("rejects %s with nonzero counts", (field) => {
    expectRejected((view) => {
      view[field] = true;
      view.events = [];
      view.counts.calls = 1;
      view.truncated = true;
    });
  });

  it("rejects a nested event with a non-numeric id", () => {
    expectRejected((view) => { (view.events[0] as unknown as Record<string, unknown>).id = "7"; });
  });

  it("rejects a nested event with a fractional timestamp", () => {
    expectRejected((view) => { view.events[0].at_ms = 1.5; });
  });

  it("rejects a nested event with an unsafe integer identity", () => {
    expectRejected((view) => { view.events[0].id = Number.MAX_SAFE_INTEGER + 1; });
  });

  it("rejects a nested event missing time", () => {
    expectRejected((view) => { delete (view.events[0] as Partial<WorkspaceEventV1>).time; });
  });

  it("rejects a nested event missing optional attribution instead of inferring it", () => {
    expectRejected((view) => { delete (view.events[0] as Partial<WorkspaceEventV1>).session; });
  });

  it("rejects a nested event missing optional transaction attribution", () => {
    expectRejected((view) => { delete (view.events[0] as Partial<WorkspaceEventV1>).txn; });
  });

  it("rejects a nested event with non-string attribution", () => {
    expectRejected((view) => { (view.events[0] as unknown as Record<string, unknown>).txn = 1; });
  });

  it("rejects unknown root fields", () => {
    expectRejected((view) => { (view as unknown as Record<string, unknown>).panel_token = "must-not-pass"; });
  });

  it("rejects unknown nested Session fields", () => {
    expectRejected((view) => { (view.sessions[0] as unknown as Record<string, unknown>).extra = true; });
  });

  it("rejects unknown nested event fields", () => {
    expectRejected((view) => { (view.events[0] as unknown as Record<string, unknown>).extra = true; });
  });

  it("rejects counts smaller than the returned event page", () => {
    expectRejected((view) => { view.counts.calls = 0; });
  });

  it.each(["calls", "failures", "refusals"] as const)("rejects negative %s counts", (field) => {
    expectRejected((view) => { view.counts[field] = -1; });
  });

  it("rejects fractional counts", () => {
    expectRejected((view) => { view.counts.calls = 1.5; });
  });

  it("rejects failure counts above the whole-window call count", () => {
    expectRejected((view) => { view.counts.failures = 2; });
  });

  it("rejects refusal counts above the whole-window call count", () => {
    expectRejected((view) => { view.counts.refusals = 2; });
  });

  it("rejects failure plus refusal counts above total calls", () => {
    expectRejected((view) => {
      view.counts = { calls: 1, failures: 1, refusals: 1 };
      view.truncated = true;
    });
  });

  it("rejects untruncated whole-window counts larger than the returned page", () => {
    expectRejected((view) => { view.counts.calls = 2; });
  });

  it("rejects a returned failure omitted from failure counts", () => {
    expectRejected((view) => { view.events[0].status = "failed"; });
  });

  it("rejects a returned refusal omitted from refusal counts", () => {
    expectRejected((view) => { view.events[0].status = "refused"; });
  });

  it("rejects more than the 50-event cap", () => {
    expectRejected((view) => {
      view.events = Array.from({ length: 51 }, (_, index) => ({
        ...view.events[0],
        id: index + 1,
        key: `boot-fixture-a:${index + 1}`
      }));
      view.counts.calls = 51;
    });
  });

  it.each(["machine_work", "missing_session", "audit_unreadable", "truncated"] as const)(
    "rejects a non-boolean %s field",
    (field) => {
      expectRejected((view) => { (view as unknown as Record<string, unknown>)[field] = "false"; });
    }
  );
});
