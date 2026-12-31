/**
 * Workbench records linkage (2.2.23): the selected local task's related operation records, the
 * task-row record counts, and the linked "save as record" write.
 *
 * Local machine only. One `records.list({limit:50})` seeds the task-row counts by `task_id`; the
 * selected task's chips come from `records.search({taskId, limit:50})`, re-read once per
 * selection, after an operator save, or on Retry. There is no polling and no SSE for records.
 * When a remote machine is selected (or there is no grant/task) the hook clears its state and
 * issues no call. Sequence numbers discard stale list/search answers, and a failed read stays a
 * normalized `RecordsFailure` so the thread shows a bounded failure plus Retry instead of an
 * empty-state lie.
 *
 * `save(fields, key)` writes through `records.save` with the task id and the caller's per-opening
 * idempotency key. On success it refreshes the selected task's search; when that refresh fails
 * the saved record is inserted optimistically so a successful write is never hidden. A save
 * failure returns `{ok:false, error}` and leaves the records/counts untouched.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { Grant } from "../terminal";
import type { AiTask } from "./localAiModel";
import { createRecordsApi, recordsFailureFrom, type RecordsFailure, type RecordsToolInvoker } from "./recordsApi";
import { relatedChipsFromSummaries, type RecordFields, type RelatedRecordChip } from "./dRecordsModel";

export type WorkbenchRecordsState = "idle" | "loading" | "ok" | "failed";

export type WorkbenchRecordSaveResult =
  | { ok: true; id: string; title: string }
  | { ok: false; error: RecordsFailure };

export type WorkbenchRecords = {
  records: readonly RelatedRecordChip[];
  state: WorkbenchRecordsState;
  error: RecordsFailure | null;
  counts: Readonly<Record<string, number>>;
  save(fields: RecordFields, key: string): Promise<WorkbenchRecordSaveResult>;
  retry(): void;
};

export type WorkbenchRecordsOptions = {
  grant: Grant | null;
  remote: boolean;
  task: AiTask | null;
  call?: RecordsToolInvoker;
};

type TaskRead = {
  taskId: string;
  state: "loading" | "ok" | "failed";
  error: RecordsFailure | null;
  chips: RelatedRecordChip[];
};

function usableGrant(grant: Grant | null): Grant | null {
  if (grant === null || typeof grant.deviceId !== "string" || grant.deviceId === "") return null;
  return grant;
}

function countByTask(rows: readonly { taskId: string | null }[]): Record<string, number> {
  const counts: Record<string, number> = {};
  for (const row of rows) {
    if (row.taskId === null || row.taskId === "") continue;
    counts[row.taskId] = (counts[row.taskId] ?? 0) + 1;
  }
  return counts;
}

const NO_COUNTS: Readonly<Record<string, number>> = {};
const NO_RECORDS: readonly RelatedRecordChip[] = [];

export function useWorkbenchRecords(options: WorkbenchRecordsOptions): WorkbenchRecords {
  const { grant, remote, task, call } = options;
  const taskId = task?.id ?? null;
  const localGrant = usableGrant(grant);
  const active = !remote && localGrant !== null && taskId !== null;

  // Rebuilding the API on a fresh `grant` object identity would refire the read effects on every
  // render, so the client is keyed by the device/grant availability and reads the latest grant.
  const grantRef = useRef<Grant | null>(localGrant);
  grantRef.current = localGrant;
  const grantDevice = remote ? "" : (localGrant?.deviceId ?? "");
  const hasTask = taskId !== null;
  const api = useMemo(() => {
    const current = grantRef.current;
    if (remote || grantDevice === "" || !hasTask || current === null) return null;
    return createRecordsApi(current, call);
  }, [remote, grantDevice, hasTask, call]);

  const [selectedRead, setSelectedRead] = useState<TaskRead | null>(null);
  const [seedCounts, setSeedCounts] = useState<Record<string, number>>({});
  const [listFailure, setListFailure] = useState<RecordsFailure | null>(null);
  const [retryTick, setRetryTick] = useState(0);
  const listSeq = useRef(0);
  const searchSeq = useRef(0);
  const apiRef = useRef(api);
  apiRef.current = api;
  const activeRef = useRef(active);
  activeRef.current = active;
  const taskIdRef = useRef(taskId);
  taskIdRef.current = taskId;

  // Leaving the local machine (remote selected, no grant or no task) clears every read and
  // invalidates answers that are still in flight; nothing is requested in this state.
  useEffect(() => {
    if (active) return;
    listSeq.current += 1;
    searchSeq.current += 1;
    setSelectedRead(null);
    setSeedCounts({});
    setListFailure(null);
  }, [active]);

  // Task-row count seed: one newest-50 list read, only while a local task is selected.
  useEffect(() => {
    if (!active || api === null) return;
    let cancelled = false;
    const seq = ++listSeq.current;
    setListFailure(null);
    void (async () => {
      try {
        const page = await api.list({ limit: 50 });
        if (cancelled || seq !== listSeq.current || !activeRef.current) return;
        setSeedCounts(countByTask(page.records));
        setListFailure(null);
      } catch (cause) {
        if (cancelled || seq !== listSeq.current || !activeRef.current) return;
        setListFailure(recordsFailureFrom(cause));
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [active, api, retryTick]);

  // The selected task's chips: search once per selection (and on Retry).
  useEffect(() => {
    if (!active || api === null || taskId === null) return;
    let cancelled = false;
    const seq = ++searchSeq.current;
    setSelectedRead({ taskId, state: "loading", error: null, chips: [] });
    void (async () => {
      try {
        const page = await api.search({ taskId, limit: 50 });
        if (cancelled || seq !== searchSeq.current || !activeRef.current || taskIdRef.current !== taskId) return;
        setSelectedRead({ taskId, state: "ok", error: null, chips: relatedChipsFromSummaries(page.records) });
      } catch (cause) {
        if (cancelled || seq !== searchSeq.current || !activeRef.current || taskIdRef.current !== taskId) return;
        setSelectedRead({ taskId, state: "failed", error: recordsFailureFrom(cause), chips: [] });
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [active, api, taskId, retryTick]);

  const current = active && selectedRead !== null && selectedRead.taskId === taskId ? selectedRead : null;
  const searchFailure = current !== null && current.state === "failed" ? current.error : null;
  const loading = active && (current === null || current.state === "loading");
  const state: WorkbenchRecordsState = !active
    ? "idle"
    : searchFailure !== null || listFailure !== null
      ? "failed"
      : loading
        ? "loading"
        : "ok";
  const error = searchFailure ?? listFailure;
  const records = current !== null ? current.chips : NO_RECORDS;

  const counts = useMemo<Readonly<Record<string, number>>>(() => {
    if (!active || taskId === null) return NO_COUNTS;
    const next: Record<string, number> = { ...seedCounts };
    // A successful search is fresher than the newest-50 seed for this task, including a real
    // zero. A failed search leaves the seed count alone rather than claiming zero.
    if (current !== null && current.state === "ok") next[taskId] = current.chips.length;
    return next;
  }, [active, taskId, seedCounts, current]);

  const save = useCallback(async (fields: RecordFields, key: string): Promise<WorkbenchRecordSaveResult> => {
    const activeTaskId = taskIdRef.current;
    const currentApi = apiRef.current;
    if (!activeRef.current || currentApi === null || activeTaskId === null) {
      return { ok: false, error: recordsFailureFrom(new Error("no local task is selected for this record")) };
    }
    let savedId: string;
    let savedTitle = fields.title;
    try {
      const result = await currentApi.save(fields, key, activeTaskId);
      savedId = result.id;
    } catch (cause) {
      return { ok: false, error: recordsFailureFrom(cause) };
    }
    if (!activeRef.current || taskIdRef.current !== activeTaskId) {
      return { ok: true, id: savedId, title: savedTitle };
    }
    const seq = ++searchSeq.current;
    try {
      const page = await currentApi.search({ taskId: activeTaskId, limit: 50 });
      if (activeRef.current && taskIdRef.current === activeTaskId && seq === searchSeq.current) {
        const chips = relatedChipsFromSummaries(page.records);
        const match = page.records.find((row) => row.id === savedId);
        if (match !== undefined) savedTitle = match.title;
        setSelectedRead({ taskId: activeTaskId, state: "ok", error: null, chips });
      }
    } catch {
      if (activeRef.current && taskIdRef.current === activeTaskId && seq === searchSeq.current) {
        setSelectedRead((previous) => {
          if (previous === null || previous.taskId !== activeTaskId) return previous;
          if (previous.chips.some((chip) => chip.id === savedId)) return previous;
          return {
            ...previous,
            state: "ok",
            error: null,
            chips: [
              ...previous.chips,
              {
                id: savedId,
                title: savedTitle,
                tags: [...fields.tags],
                useCount: 0,
                lastLoopState: null,
                updatedAtMs: null
              }
            ]
          };
        });
      }
    }
    return { ok: true, id: savedId, title: savedTitle };
  }, []);

  const retry = useCallback(() => setRetryTick((tick) => tick + 1), []);

  return { records, state, error, counts, save, retry };
}
