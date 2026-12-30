/**
 * The operation-records page: this machine's reusable AI-recorded procedures.
 *
 * Scope (design §7): list + detail, search/status/tag filters, create/edit with validation and
 * stale-revision conflict reload, delete-to-recycle-bin and restore/purge confirmations, copy as
 * Markdown, repro action display, recent loop history with failing actions, and a running-loop
 * card with a Stop control. Records live on each machine only: when the topbar selects a remote
 * machine the page explains that and calls nothing.
 *
 * There is no manual sign-off control here: a record is trusted by its provenance and its latest
 * repro evidence (`last_loop`), and the page is an optional dashboard for the operator.
 */
import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { Modal } from "../Modal";
import { ErrorLine } from "../ui/ErrorLine";
import { Notice } from "../ui/Notice";
import { Skeleton } from "../ui/Skeleton";
import { callTool as defaultCallTool, type Grant } from "../terminal";
import { copyText } from "./clipboard";
import { useLocale, useTr } from "./locale";
import { RecordFieldsEditor } from "./DRecordsWorkbenchBits";
import {
  actorLabel,
  EMPTY_USAGE,
  emptyRecordForm,
  expectText,
  FORM_FIELD_TO_ERROR,
  findRunningLoop,
  formatDuration,
  formatRelative,
  formatStamp,
  isLoopLive,
  isRedactedNotice,
  lastLoopDetailLabel,
  lastLoopTone,
  latestLoopIteration,
  loopFailedActions,
  loopFailedIteration,
  loopFailurePreview,
  loopFromActiveLoop,
  loopIterationText,
  loopRecordTitle,
  loopRunningLine,
  loopStateLabel,
  loopTone,
  loopsForRecord,
  mergeLoopDetails,
  mergeLoopSummary,
  recordMarkdown,
  recordToForm,
  sourceLabel,
  summaryLoopLabel,
  tagOptions,
  usageDisplay,
  validateRecordForm,
  visibleRecords,
  type LoopSummary,
  type OperationRecord,
  type RecordFieldKey,
  type RecordFilter,
  type RecordFormErrors,
  type RecordFormValues,
  type RecordSort,
  type RecordStatusFilter,
  type RecordSummary,
  type RecordsUsage,
  type Tr
} from "./dRecordsModel";
import {
  createRecordsApi,
  failureCopy,
  recordsFailureFrom,
  type RecordsApi,
  type RecordsFailure,
  type RecordsToolInvoker
} from "./recordsApi";
import "./dRecords.css";

export type DRecordsProps = {
  /** The local page's grant (`{deviceId, envelope: null}`); null means no machine is ready yet. */
  grant: Grant | null;
  /** Injected caller for tests or an alternate transport; defaults to the page's `callTool`. */
  callTool?: RecordsToolInvoker;
  /** True while the topbar targets a remote machine: explain local-only scope and call nothing. */
  remote?: boolean;
  /**
   * Controlled selected record id (`#records/<id>`), including `null` for the bare list route.
   * Omit it to let the page keep its own selection (it then auto-selects the first record once).
   */
  recordId?: string | null;
  onSelectRecord?: (id: string | null) => void;
  /** Injectable clock for deterministic relative times and loop elapsed time. */
  nowMs?: number;
  /** Tells the shell a loop is running so the rail can show its "loop running" marker. */
  onRunningLoopsChange?: (running: boolean) => void;
  /** Bump to request a refetch (for example when returning to the page). */
  refreshToken?: number;
};

function fieldControlId(prefix: string, key: RecordFieldKey): string {
  if (key === "repro") return `${prefix}-repro-root`;
  return `${prefix}-${key}`;
}

const FIELD_ORDER: readonly RecordFieldKey[] = ["title", "scenario", "steps", "verification", "notes", "tags", "repro"];

function InlineFailure({ failure, tr, action }: { failure: RecordsFailure; tr: Tr; action?: ReactNode }) {
  const copy = failureCopy(failure, tr);
  return (
    <div className="d-records-failure" data-lf-records-error={copy.code ?? failure.kind}>
      <ErrorLine title={copy.raw ?? undefined}>{copy.text}</ErrorLine>
      <p className="d-records-next">
        {tr("下一步：", "Next: ")}
        {copy.next}
      </p>
      {action}
    </div>
  );
}

/** The create/edit dialog: six content fields plus optional repro, validation and conflict reload. */
function RecordFormModal({
  api,
  mode,
  record,
  tr,
  onClose,
  onSaved
}: {
  api: RecordsApi;
  mode: "create" | "edit";
  record: OperationRecord | null;
  tr: Tr;
  onClose: () => void;
  onSaved: (saved: { id: string; created: boolean }) => void;
}) {
  const prefix = "d-records-form";
  const [values, setValues] = useState<RecordFormValues>(() => (record === null ? emptyRecordForm() : recordToForm(record)));
  const [errors, setErrors] = useState<RecordFormErrors>({});
  const [revision, setRevision] = useState<number | null>(record?.revision ?? null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<RecordsFailure | null>(null);
  const [conflict, setConflict] = useState<{
    latestRevision: number | null;
    loading: boolean;
    reloaded: boolean;
    reloadFailure: RecordsFailure | null;
  } | null>(null);

  const onChange = (field: keyof RecordFormValues, value: string) => {
    setValues((previous) => ({ ...previous, [field]: value }));
    setErrors((previous) => {
      const key = FORM_FIELD_TO_ERROR[field];
      if (previous[key] === undefined && previous.form === undefined) return previous;
      const next = { ...previous };
      delete next[key];
      delete next.form;
      return next;
    });
  };

  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    const result = validateRecordForm(values, tr);
    if (!result.ok || result.fields === null) {
      setErrors(result.errors);
      const first = FIELD_ORDER.find((key) => result.errors[key] !== undefined);
      if (first !== undefined) document.getElementById(fieldControlId(prefix, first))?.focus();
      return;
    }
    setErrors({});
    setFailure(null);
    setBusy(true);
    try {
      if (mode === "create") {
        const saved = await api.save(result.fields);
        onSaved({ id: saved.id, created: true });
      } else if (record !== null) {
        await api.update(record.id, revision ?? record.revision, result.fields);
        onSaved({ id: record.id, created: false });
      }
    } catch (cause) {
      const normalized = recordsFailureFrom(cause);
      setFailure(normalized);
      if (normalized.code === "record_conflict") {
        const copy = failureCopy(normalized, tr);
        setConflict({ latestRevision: copy.latestRevision, loading: false, reloaded: false, reloadFailure: null });
      }
      if (normalized.code === "record_invalid" && normalized.field !== null) {
        const key = FIELD_ORDER.find((candidate) => candidate === normalized.field);
        if (key !== undefined) {
          setErrors((previous) => ({ ...previous, [key]: failureCopy(normalized, tr).text }));
        }
      }
    } finally {
      setBusy(false);
    }
  };

  const reloadLatest = async () => {
    if (record === null || conflict === null || conflict.loading || busy) return;
    setConflict({ ...conflict, loading: true, reloadFailure: null });
    try {
      const latest = await api.get(record.id);
      setValues(recordToForm(latest));
      setRevision(latest.revision);
      setErrors({});
      setFailure(null);
      setConflict({ latestRevision: latest.revision, loading: false, reloaded: true, reloadFailure: null });
    } catch (cause) {
      setConflict({ ...conflict, loading: false, reloadFailure: recordsFailureFrom(cause) });
    }
  };

  const title = mode === "create" ? tr("新建操作档案", "New operation record") : tr("编辑操作档案", "Edit operation record");
  const showConflictReload = failure !== null && conflict !== null && !conflict.reloaded && record !== null;

  return (
    <Modal
      title={title}
      onClose={() => {
        if (!busy) onClose();
      }}
    >
      <form className="d-records-form" onSubmit={submit} noValidate data-lf-records-form={mode}>
        {mode === "edit" && record !== null && (
          <p className="d-records-form-meta" data-lf-records-form-revision={revision ?? ""}>
            {tr("当前 revision：", "Current revision: ")}
            {revision ?? "—"}
            {" · "}
            {tr("保存时会带上这个 revision，若已被别处更新会提示冲突而不是覆盖。", "Saving carries this revision; if it changed elsewhere you will see a conflict instead of an overwrite.")}
          </p>
        )}
        {failure !== null && <InlineFailure failure={failure} tr={tr} />}
        {showConflictReload && conflict !== null && (
          <div className="d-records-conflict">
            <p className="d-records-muted">
              {conflict.latestRevision !== null
                ? tr(`机器上的最新 revision 是 ${conflict.latestRevision}；载入后核对再保存。`, `The machine's current revision is ${conflict.latestRevision}; reload, compare, then save.`)
                : tr("载入最新版本并核对后再保存，不会静默覆盖。", "Reload the latest revision, compare, then save; nothing is overwritten silently.")}
            </p>
            <div className="d-records-form-actions">
              <button
                type="button"
                className="d-records-btn"
                onClick={() => void reloadLatest()}
                disabled={conflict.loading || busy}
                data-lf-records-reload-latest="true"
              >
                {conflict.loading ? tr("正在载入…", "Loading…") : tr("重新载入最新版本", "Reload the latest revision")}
              </button>
            </div>
          </div>
        )}
        {conflict?.reloadFailure != null && <InlineFailure failure={conflict.reloadFailure} tr={tr} />}
        {conflict?.reloaded === true && (
          <Notice tone="info">
            {tr(
              `已载入最新版本（revision ${revision ?? "—"}）；请核对内容后再保存。`,
              `Loaded the latest revision (revision ${revision ?? "—"}); compare the content, then save.`
            )}
          </Notice>
        )}
        {errors.form !== undefined && <ErrorLine>{errors.form}</ErrorLine>}
        <RecordFieldsEditor
          values={values}
          errors={errors}
          onChange={onChange}
          disabled={busy}
          idPrefix={prefix}
          tr={tr}
        />
        <div className="d-records-form-actions">
          <button type="button" className="d-records-btn" onClick={onClose} disabled={busy}>
            {tr("取消", "Cancel")}
          </button>
          <button type="submit" className="d-records-btn d-records-btn-primary" disabled={busy} data-lf-records-submit="true">
            {busy
              ? tr("保存中…", "Saving…")
              : mode === "create"
                ? tr("保存档案", "Save record")
                : tr("保存修改", "Save changes")}
          </button>
        </div>
      </form>
    </Modal>
  );
}

/** One confirmation dialog (delete to recycle bin / permanent purge); default focus is Cancel. */
function ConfirmDialog({
  title,
  children,
  confirmLabel,
  busyLabel,
  busy,
  danger = false,
  failure,
  failureAction,
  onConfirm,
  onClose,
  tr
}: {
  title: string;
  children: ReactNode;
  confirmLabel: string;
  busyLabel?: string;
  busy: boolean;
  danger?: boolean;
  failure: RecordsFailure | null;
  failureAction?: ReactNode;
  onConfirm: () => void;
  onClose: () => void;
  tr: Tr;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  return (
    <Modal
      title={title}
      onClose={() => {
        if (!busy) onClose();
      }}
      initialFocus={cancelRef}
    >
      <div className="d-records-confirm" data-lf-records-confirm="true">
        {children}
        {failure !== null && <InlineFailure failure={failure} tr={tr} action={failureAction} />}
        <div className="d-records-form-actions">
          <button ref={cancelRef} type="button" className="d-records-btn" onClick={onClose} disabled={busy} data-lf-records-cancel="true">
            {tr("取消", "Cancel")}
          </button>
          <button
            type="button"
            className={danger ? "d-records-btn d-records-btn-danger-solid" : "d-records-btn d-records-btn-primary"}
            onClick={onConfirm}
            disabled={busy}
            data-lf-records-dialog-confirm="true"
          >
            {busy ? (busyLabel ?? tr("处理中…", "Working…")) : confirmLabel}
          </button>
        </div>
      </div>
    </Modal>
  );
}

function stateSummary(usage: RecordsUsage, tr: Tr): { full: boolean; text: string; next: string } | null {
  const info = usageDisplay(usage, tr);
  if (info.full) {
    return {
      full: true,
      text:
        info.fullReason === "count"
          ? tr(`活跃档案已满：${info.active}。`, `Active records are full: ${info.active}.`)
          : tr(`活跃档案已满：${info.bytes}。`, `Active records are full: ${info.bytes}.`),
      next: tr(
        "删除旧的或低价值档案（移入回收站释放活跃额度；回收站自动清理最旧项），再保存新档案。AI 保存时也会收到 records_full 并自行清理重试。",
        "Delete old or low-value records (they move to the recycle bin, which frees active space and auto-cleans) before saving. The AI also receives records_full and cleans up itself."
      )
    };
  }
  if (info.nearFull) {
    return {
      full: false,
      text: tr(`活跃档案接近上限：${info.active} · ${info.bytes}。`, `Active records are near the cap: ${info.active} · ${info.bytes}.`),
      next: tr(
        "可以先删除不再需要的档案释放额度；回收站不占活跃额度。",
        "You can delete records that are no longer needed to free space; the recycle bin does not count against active space."
      )
    };
  }
  return null;
}

export function DRecords(props: DRecordsProps) {
  const { grant, remote = false } = props;
  const tr = useTr();
  const [locale] = useLocale();

  // A ref keeps an inline `callTool` prop from retriggering every effect when the page re-renders.
  const callRef = useRef<RecordsToolInvoker>(props.callTool ?? defaultCallTool);
  callRef.current = props.callTool ?? defaultCallTool;
  const deviceId = grant?.deviceId ?? null;
  const api = useMemo<RecordsApi | null>(() => {
    if (deviceId === null) return null;
    return createRecordsApi({ deviceId, envelope: null }, (g, name, args) => callRef.current(g, name, args));
  }, [deviceId]);

  const controlled = props.recordId !== undefined;
  const [internalSelected, setInternalSelected] = useState<string | null>(null);
  const selectedId = controlled ? props.recordId ?? null : internalSelected;
  const onSelectRecord = props.onSelectRecord;
  const select = useCallback(
    (id: string | null) => {
      // Keep the internal selection in sync even while controlled: when the parent route returns
      // to the bare list (`recordId` becomes undefined) the page must not revive a stale id.
      setInternalSelected(id);
      onSelectRecord?.(id);
    },
    [onSelectRecord]
  );

  // ── filters and toolbar ───────────────────────────────────────────────────────────────────
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState<RecordStatusFilter>("all");
  const [tagFilter, setTagFilter] = useState<string[]>([]);
  const [sort, setSort] = useState<RecordSort>("recent");
  const queryValue = query.trim();
  const tagsKey = tagFilter.join("\u0000");

  // ── list data ─────────────────────────────────────────────────────────────────────────────
  const [reloadNonce, setReloadNonce] = useState(0);
  const [loadState, setLoadState] = useState<"loading" | "ready" | "error">("loading");
  const [loadFailure, setLoadFailure] = useState<RecordsFailure | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [scopeRecords, setScopeRecords] = useState<RecordSummary[]>([]);
  const [usage, setUsage] = useState<RecordsUsage>(() => ({ ...EMPTY_USAGE }));
  const [trashFailure, setTrashFailure] = useState<RecordsFailure | null>(null);
  const listSeq = useRef(0);
  const autoSelected = useRef(false);

  // ── loops ─────────────────────────────────────────────────────────────────────────────────
  const [loopsNonce, setLoopsNonce] = useState(0);
  const [loops, setLoops] = useState<LoopSummary[]>([]);
  const [loopDetails, setLoopDetails] = useState<Record<string, LoopSummary>>({});
  const [loopsFailure, setLoopsFailure] = useState<RecordsFailure | null>(null);
  const loopsSeq = useRef(0);
  const [loopActionFailure, setLoopActionFailure] = useState<RecordsFailure | null>(null);

  // ── detail ────────────────────────────────────────────────────────────────────────────────
  const [detailNonce, setDetailNonce] = useState(0);
  const [detail, setDetail] = useState<OperationRecord | null>(null);
  const [detailPhase, setDetailPhase] = useState<"idle" | "loading" | "ready" | "error">("idle");
  const [detailFailure, setDetailFailure] = useState<RecordsFailure | null>(null);
  const detailSeq = useRef(0);
  const [detailActionFailure, setDetailActionFailure] = useState<RecordsFailure | null>(null);

  // ── transient feedback, modals and icons ───────────────────────────────────────────────────
  const [flash, setFlash] = useState<{ tone: "ok" | "error"; text: string } | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [formModal, setFormModal] = useState<{ mode: "create" | "edit"; record: OperationRecord | null } | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<OperationRecord | null>(null);
  const [deleteFailure, setDeleteFailure] = useState<RecordsFailure | null>(null);
  const [purgeTarget, setPurgeTarget] = useState<OperationRecord | null>(null);
  const [purgeFailure, setPurgeFailure] = useState<RecordsFailure | null>(null);
  const [dialogBusy, setDialogBusy] = useState(false);

  const refreshList = useCallback(() => setReloadNonce((value) => value + 1), []);
  const refreshLoops = useCallback(() => setLoopsNonce((value) => value + 1), []);
  const refreshDetail = useCallback(() => setDetailNonce((value) => value + 1), []);
  const refreshAll = useCallback(() => {
    setReloadNonce((value) => value + 1);
    setLoopsNonce((value) => value + 1);
    setDetailNonce((value) => value + 1);
  }, []);

  // A status change is a new dataset: show the list skeleton instead of the previous bucket.
  useEffect(() => {
    if (remote || api === null) return;
    setLoadState("loading");
    setLoadFailure(null);
    setScopeRecords([]);
  }, [scope, api, remote]);

  // List load: `records.list` for browsing and `records.search` for a query/tag search (full-text
  // across steps/notes lives on the machine); the recycle-bin count comes from the same usage
  // block or a second list call.
  useEffect(() => {
    if (remote || api === null) return;
    let cancelled = false;
    const seq = ++listSeq.current;
    const searching = queryValue !== "" || tagFilter.length > 0;
    const bucketDeleted = scope === "deleted";
    const delay = searching ? 150 : 0;

    const run = async () => {
      setRefreshing(true);
      try {
        const tags = [...tagFilter];
        const scopePromise = bucketDeleted
          ? searching
            ? api.search({ query: queryValue, tags, deleted: true, limit: 50 })
            : api.list({ deleted: true, limit: 50 })
          : searching
            ? api.search({ query: queryValue, tags, deleted: false, limit: 50 })
            : api.list({ limit: 50 });
        const trashPromise: Promise<{ ok: true; value: Awaited<ReturnType<RecordsApi["list"]>> } | { ok: false; error: unknown } | null> =
          bucketDeleted
            ? Promise.resolve(null)
            : api.list({ deleted: true, limit: 50 }).then(
                (value) => ({ ok: true as const, value }),
                (error: unknown) => ({ ok: false as const, error })
              );
        const [scopeResult, trashResult] = await Promise.all([
          scopePromise.then(
            (value) => ({ ok: true as const, value }),
            (error: unknown) => ({ ok: false as const, error })
          ),
          trashPromise
        ]);
        if (cancelled || seq !== listSeq.current) return;
        if (!scopeResult.ok) {
          setLoadFailure(recordsFailureFrom(scopeResult.error));
          setLoadState("error");
          return;
        }
        const page = scopeResult.value;
        const nextUsage: RecordsUsage = { ...page.usage };
        if (trashResult !== null) {
          if (trashResult.ok) {
            if (nextUsage.activeCount === null) nextUsage.activeCount = trashResult.value.usage.activeCount;
            if (nextUsage.deletedCount === null) {
              nextUsage.deletedCount = trashResult.value.usage.deletedCount ?? trashResult.value.records.length;
            }
            if (nextUsage.deletedBytes === null) nextUsage.deletedBytes = trashResult.value.usage.deletedBytes;
            setTrashFailure(null);
          } else {
            setTrashFailure(recordsFailureFrom(trashResult.error));
          }
        }
        setScopeRecords(page.records);
        setUsage(nextUsage);
        setLoadFailure(null);
        setLoadState("ready");
        if (bucketDeleted) setTrashFailure(null);
        if (!controlled && !autoSelected.current && page.records.length > 0) {
          autoSelected.current = true;
          setInternalSelected(page.records[0]!.id);
        }
      } catch (cause) {
        if (cancelled || seq !== listSeq.current) return;
        setLoadFailure(recordsFailureFrom(cause));
        setLoadState("error");
      } finally {
        if (!cancelled && seq === listSeq.current) setRefreshing(false);
      }
    };

    const timer = window.setTimeout(() => void run(), delay);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [api, remote, scope, queryValue, tagsKey, reloadNonce, props.refreshToken, controlled, tagFilter]);

  // Loop list: recent loops for the history plus a live status read of the running loop (one per
  // device). Refreshes on load, after Stop, on an explicit refresh, or when the token changes.
  useEffect(() => {
    if (remote || api === null) return;
    let cancelled = false;
    const seq = ++loopsSeq.current;
    const run = async () => {
      try {
        const list = await api.loops.list(50);
        if (cancelled || seq !== loopsSeq.current) return;
        let detailRead: LoopSummary | null = null;
        if (list.running !== null) {
          try {
            detailRead = await api.loops.status(list.running.loopId, 0);
          } catch {
            detailRead = null;
          }
        }
        if (cancelled || seq !== loopsSeq.current) return;
        setLoops(list.loops);
        if (detailRead !== null) {
          const read = detailRead;
          setLoopDetails((previous) => ({ ...previous, [read.loopId]: read }));
        }
        setLoopsFailure(null);
      } catch (cause) {
        if (cancelled || seq !== loopsSeq.current) return;
        setLoopsFailure(recordsFailureFrom(cause));
      }
    };
    void run();
    return () => {
      cancelled = true;
    };
  }, [api, remote, loopsNonce, props.refreshToken]);

  // Selected record: read the full record (content, provenance, last_loop, active_loop).
  useEffect(() => {
    if (remote || api === null || selectedId === null) {
      detailSeq.current += 1;
      setDetail(null);
      setDetailFailure(null);
      setDetailPhase("idle");
      return;
    }
    let cancelled = false;
    const seq = ++detailSeq.current;
    setDetailPhase("loading");
    setDetailFailure(null);
    setDetailActionFailure(null);
    setDetail((previous) => (previous !== null && previous.id === selectedId ? previous : null));
    void (async () => {
      try {
        const record = await api.get(selectedId);
        if (cancelled || seq !== detailSeq.current) return;
        setDetail(record);
        setDetailPhase("ready");
      } catch (cause) {
        if (cancelled || seq !== detailSeq.current) return;
        setDetailFailure(recordsFailureFrom(cause));
        setDetailPhase("error");
        setDetail(null);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [api, remote, selectedId, detailNonce]);

  const now = props.nowMs ?? Date.now();

  const filter: RecordFilter = useMemo(() => ({ query, status: scope, tags: tagFilter }), [query, scope, tagsKey]);
  const visible = useMemo(() => visibleRecords(scopeRecords, filter, sort), [scopeRecords, filter, sort]);
  const options = useMemo(() => tagOptions(scopeRecords, tagFilter), [scopeRecords, tagsKey]);
  const usageInfo = usageDisplay(usage, tr);
  const stateNotice = stateSummary(usage, tr);

  const mergedLoops = useMemo(() => mergeLoopDetails(loops, loopDetails), [loops, loopDetails]);
  const runningFromList = findRunningLoop(mergedLoops);
  const activeFromDetail = detail?.activeLoop ? loopFromActiveLoop(detail.activeLoop, detail) : null;
  const runningLoop = useMemo<LoopSummary | null>(() => {
    if (runningFromList !== null) {
      if (detail?.activeLoop && detail.activeLoop.loopId === runningFromList.loopId) {
        return mergeLoopSummary(runningFromList, loopFromActiveLoop(detail.activeLoop, detail));
      }
      return runningFromList;
    }
    if (activeFromDetail !== null && isLoopLive(activeFromDetail.state)) {
      const listed = mergedLoops.find((loop) => loop.loopId === activeFromDetail.loopId);
      return listed ? mergeLoopSummary(listed, activeFromDetail) : activeFromDetail;
    }
    return null;
  }, [runningFromList, activeFromDetail, detail, mergedLoops]);

  const runningId = runningLoop?.loopId ?? null;
  const runningNotified = useRef<boolean | null>(null);
  const onRunningLoopsChange = props.onRunningLoopsChange;
  useEffect(() => {
    const running = runningId !== null;
    if (runningNotified.current === running) return;
    runningNotified.current = running;
    onRunningLoopsChange?.(running);
  }, [runningId, onRunningLoopsChange]);

  const history = useMemo<LoopSummary[]>(() => {
    if (detail === null) return [];
    const base = loopsForRecord(mergedLoops, detail.id);
    const active = detail.activeLoop;
    if (active === null) return base;
    const activeLoop = loopFromActiveLoop(active, detail);
    if (base.some((loop) => loop.loopId === active.loopId)) {
      return base.map((loop) => (loop.loopId === active.loopId ? mergeLoopSummary(loop, activeLoop) : loop));
    }
    return [activeLoop, ...base];
  }, [detail, mergedLoops]);

  const selectedSummary = selectedId === null ? null : scopeRecords.find((record) => record.id === selectedId) ?? null;

  // ── actions ───────────────────────────────────────────────────────────────────────────────
  const clearFilters = () => {
    setQuery("");
    setTagFilter([]);
  };

  const toggleTag = (tag: string) => {
    setTagFilter((previous) => {
      const exists = previous.some((item) => item.toLowerCase() === tag.toLowerCase());
      return exists ? previous.filter((item) => item.toLowerCase() !== tag.toLowerCase()) : [...previous, tag];
    });
    setDetailActionFailure(null);
  };

  const openCreate = () => {
    setFlash(null);
    setDetailActionFailure(null);
    setFormModal({ mode: "create", record: null });
  };

  const openEdit = (record: OperationRecord) => {
    setFlash(null);
    setDetailActionFailure(null);
    setFormModal({ mode: "edit", record });
  };

  const onFormSaved = (saved: { id: string; created: boolean }) => {
    setFormModal(null);
    if (saved.created) {
      setScope("all");
      setQuery("");
      setTagFilter([]);
      setSort("recent");
      autoSelected.current = true;
      select(saved.id);
      setFlash({ tone: "ok", text: tr("已保存新档案。", "New record saved.") });
    } else {
      setFlash({ tone: "ok", text: tr("已保存修改。", "Changes saved.") });
    }
    setReloadNonce((value) => value + 1);
    setDetailNonce((value) => value + 1);
    setLoopsNonce((value) => value + 1);
  };

  const copyMarkdown = async (record: OperationRecord) => {
    setFlash(null);
    setDetailActionFailure(null);
    const text = recordMarkdown(record, tr, locale);
    const copied = await copyText(text);
    if (copied) {
      setFlash({ tone: "ok", text: tr("已复制 Markdown 到剪贴板。", "Markdown copied to the clipboard.") });
    } else {
      setFlash({
        tone: "error",
        text: tr(
          "复制失败：浏览器拒绝了剪贴板访问。请检查剪贴板权限后重试，或在详情里手动选择文本复制。",
          "Copy failed: the browser refused clipboard access. Check clipboard permission and retry, or select the text in the detail pane manually."
        )
      });
    }
  };

  const restoreRecord = async (record: OperationRecord) => {
    if (api === null || busy !== null) return;
    setDetailActionFailure(null);
    setFlash(null);
    setBusy(`restore:${record.id}`);
    try {
      await api.restore(record.id, record.revision);
      autoSelected.current = true;
      setScope("all");
      select(record.id);
      setFlash({ tone: "ok", text: tr(`已把「${record.title}」恢复到活跃档案。`, `Restored "${record.title}" to active records.`) });
      setReloadNonce((value) => value + 1);
      setDetailNonce((value) => value + 1);
    } catch (cause) {
      setDetailActionFailure(recordsFailureFrom(cause));
    } finally {
      setBusy(null);
    }
  };

  const stopLoop = async (loop: LoopSummary) => {
    if (api === null || busy !== null) return;
    setLoopActionFailure(null);
    setFlash(null);
    setBusy(`stop:${loop.loopId}`);
    try {
      const stopped = await api.loops.stop(loop.loopId);
      const merged = mergeLoopSummary(loopDetails[loop.loopId] ?? loop, stopped);
      setLoops((previous) => previous.map((item) => (item.loopId === loop.loopId ? mergeLoopSummary(item, merged) : item)));
      setLoopDetails((previous) => ({ ...previous, [stopped.loopId]: mergeLoopSummary(previous[stopped.loopId] ?? loop, stopped) }));
      setFlash({
        tone: "ok",
        text:
          stopped.state === "running" || stopped.state === "stopping"
            ? tr("已请求停止循环：当前动作结束后不再开始下一轮。", "Stop requested: no next iteration starts after the current action finishes.")
            : tr("循环已停止。", "The loop stopped.")
      });
      setLoopsNonce((value) => value + 1);
      setDetailNonce((value) => value + 1);
    } catch (cause) {
      setLoopActionFailure(recordsFailureFrom(cause));
    } finally {
      setBusy(null);
    }
  };

  const confirmDelete = async () => {
    if (api === null || deleteTarget === null || dialogBusy) return;
    setDialogBusy(true);
    setDeleteFailure(null);
    try {
      await api.remove(deleteTarget.id, deleteTarget.revision);
      const title = deleteTarget.title;
      setDeleteTarget(null);
      setDetail(null);
      setDetailPhase("idle");
      select(null);
      setFlash({
        tone: "ok",
        text: tr(`已把「${title}」移到回收站；可在「已删除（回收站）」中恢复。`, `"${title}" moved to the recycle bin; restore it under "Deleted (recycle bin)".`)
      });
      setReloadNonce((value) => value + 1);
    } catch (cause) {
      setDeleteFailure(recordsFailureFrom(cause));
    } finally {
      setDialogBusy(false);
    }
  };

  const confirmPurge = async () => {
    if (api === null || purgeTarget === null || dialogBusy) return;
    setDialogBusy(true);
    setPurgeFailure(null);
    try {
      await api.purge(purgeTarget.id);
      const title = purgeTarget.title;
      const id = purgeTarget.id;
      setPurgeTarget(null);
      if (selectedId === id) {
        setDetail(null);
        setDetailPhase("idle");
        select(null);
      }
      setFlash({ tone: "ok", text: tr(`已永久删除「${title}」。`, `Permanently deleted "${title}".`) });
      setReloadNonce((value) => value + 1);
    } catch (cause) {
      setPurgeFailure(recordsFailureFrom(cause));
    } finally {
      setDialogBusy(false);
    }
  };

  const closeForm = () => setFormModal(null);
  const closeDelete = () => {
    if (dialogBusy) return;
    setDeleteTarget(null);
    setDeleteFailure(null);
  };
  const closePurge = () => {
    if (dialogBusy) return;
    setPurgeTarget(null);
    setPurgeFailure(null);
  };

  // ── remote: local-only explanation, no tool calls ──────────────────────────────────────────
  if (remote) {
    return (
      <main className="d-page-main d-records-main" id="main" tabIndex={-1} data-lf-main="true" data-lf-page="records" data-lf-records-remote="true">
        <div className="d-records-wrap">
          <header className="d-records-head">
            <div>
              <h1 className="d-records-title">{tr("操作档案", "Records")}</h1>
              <p className="d-records-desc">
                {tr("AI 记录的可复用操作步骤；只存在这台电脑上。", "Reusable procedures recorded by the AI; they stay on this machine.")}
              </p>
            </div>
          </header>
          <Notice tone="info" title={tr("操作档案按机器保存在本机，不随群组同步。", "Operation records belong to each machine and are not synced across the group.")}>
            {tr(
              "操作档案按机器保存在各台机器本机，不会随群组同步。当前顶栏选的是远程机器，无法从这里读取它的档案；请在那台机器上打开本机页面查看。",
              "Operation records are kept on each machine and are not synced across the group. The topbar currently selects a remote machine, so its records cannot be read from here; open the local page on that machine to see them."
            )}
          </Notice>
        </div>
      </main>
    );
  }

  const noMatch = queryValue !== "" || tagFilter.length > 0;
  const canUsePage = api !== null;
  const detailBusy = detailPhase === "loading" && detail === null;
  const detailLoadingStale = detailPhase === "loading" && detail !== null;
  const detailShowFailure = detailFailure !== null && detailPhase === "error";

  return (
    <main className="d-page-main d-records-main" id="main" tabIndex={-1} data-lf-main="true" data-lf-page="records">
      <div className="d-records-wrap">
        <header className="d-records-head" data-lf-records-head="true">
          <div className="d-records-head-main">
            <h1 className="d-records-title">{tr("操作档案", "Records")}</h1>
            <p className="d-records-desc">
              {tr("AI 记录的可复用操作步骤；只存在这台电脑上。", "Reusable procedures recorded by the AI; they stay on this machine.")}
            </p>
            <p className="d-records-usage" data-lf-records-usage="true">
              <span>{usageInfo.active}</span>
              <span aria-hidden="true"> · </span>
              <span>{usageInfo.bytes}</span>
              {usageInfo.deleted !== null && (
                <>
                  <span aria-hidden="true"> · </span>
                  <span>{usageInfo.deleted}</span>
                </>
              )}
            </p>
          </div>
          <div className="d-records-head-actions">
            <button
              type="button"
              className="d-records-btn d-records-btn-ghost"
              onClick={refreshAll}
              disabled={!canUsePage || refreshing}
              data-lf-records-refresh="true"
            >
              {refreshing ? tr("刷新中…", "Refreshing…") : tr("刷新", "Refresh")}
            </button>
            <button
              type="button"
              className="d-records-btn d-records-btn-primary"
              onClick={openCreate}
              disabled={!canUsePage || formModal !== null}
              data-lf-records-new="true"
            >
              + {tr("新建", "New")}
            </button>
          </div>
        </header>

        {stateNotice !== null && (
          <div className="d-records-notice" data-lf-records-full={stateNotice.full ? "true" : "near"}>
            <Notice tone="warn">
              {stateNotice.text} {stateNotice.next}
            </Notice>
          </div>
        )}

        {usage.skippedLines > 0 && (
          <details className="d-records-corrupt" data-lf-records-corrupt={usage.skippedLines}>
            <summary>
              {tr(
                `有 ${usage.skippedLines} 行损坏/截断的日志被跳过`,
                `${usage.skippedLines} corrupt or truncated journal line${usage.skippedLines === 1 ? "" : "s"} skipped`
              )}
            </summary>
            <p>
              {tr(
                `启动回放时跳过了 ${usage.skippedLines} 行无法解析的记录日志；其余档案正常可用，本次运行没有因此失败。新操作会继续追加到日志末尾。`,
                `${usage.skippedLines} unreadable line${usage.skippedLines === 1 ? " was" : "s were"} skipped when replaying the record journal; the remaining records work and the boot did not fail. New operations append after them.`
              )}
            </p>
          </details>
        )}

        {usage.loadError !== null && (
          <div className="d-records-notice">
            <Notice tone="warn">
              {tr("启动加载档案时遇到问题：", "Loading the records at startup reported a problem: ")}
              {usage.loadError}
            </Notice>
          </div>
        )}

        {trashFailure !== null && (
          <div className="d-records-notice" data-lf-records-trash-error="true">
            <InlineFailure
              failure={trashFailure}
              tr={tr}
              action={
                <button type="button" className="d-records-btn" onClick={refreshAll}>
                  {tr("重试", "Retry")}
                </button>
              }
            />
          </div>
        )}

        {flash !== null && (
          <div className="d-records-flash" data-lf-records-flash={flash.tone}>
            <Notice tone={flash.tone === "error" ? "error" : "info"}>{flash.text}</Notice>
          </div>
        )}

        {runningLoop !== null && (
          <section className="d-records-loopcard" data-lf-records-loop="running" data-lf-records-loop-id={runningLoop.loopId} aria-label={tr("运行中的循环", "Running loop")}>
            <div className="d-records-loopcard-main">
              <p className="d-records-loopcard-kicker">
                <span className="d-records-dot" aria-hidden="true" />
                {tr("循环中", "Loop running")}
              </p>
              <p className="d-records-loopcard-title">
                {loopRecordTitle(runningLoop, scopeRecords, detail) || runningLoop.loopId}
              </p>
              <p className="d-records-loopcard-line" data-lf-records-loop-progress="true">
                {loopRunningLine(runningLoop, now, tr)}
              </p>
              {runningLoop.lastError !== null && (
                <p className="d-records-loopcard-error" data-lf-records-loop-error="true">
                  {runningLoop.lastError}
                </p>
              )}
              {(() => {
                const latest = latestLoopIteration(runningLoop);
                if (latest === null) return null;
                return (
                  <details className="d-records-loopcard-details" data-lf-records-loop-latest="true">
                    <summary>
                      {tr(
                        `最近一次结果（第 ${latest.iteration ?? "—"} 次）`,
                        `Latest result (iteration ${latest.iteration ?? "—"})`
                      )}
                    </summary>
                    <p className="d-records-loopcard-line">
                      {latest.ok === true ? tr("通过", "passed") : latest.ok === false ? tr("失败", "failed") : tr("结果未知", "outcome unknown")}
                      {latest.durationMs !== null ? ` · ${tr("耗时 ", "took ")}${formatDuration(latest.durationMs)}` : ""}
                    </p>
                    {latest.actions.length > 0 && (
                      <ul className="d-records-failed-actions">
                        {latest.actions.map((action, index) => (
                          <li key={`${runningLoop.loopId}-latest-${index}`}>
                            <code>{action.tool}</code>
                            {" · "}
                            {action.outcome ?? tr("结果未知", "unknown")}
                            {action.exitCode !== null ? ` · exit ${action.exitCode}` : ""}
                            {action.runId !== null ? ` · run ${action.runId}` : ""}
                            {action.error !== null ? ` · ${action.error}` : ""}
                          </li>
                        ))}
                      </ul>
                    )}
                    {latest.failurePreview !== null && (
                      <pre className="d-records-failure-preview" data-lf-records-failure-preview="true">
                        {latest.failurePreview}
                      </pre>
                    )}
                  </details>
                );
              })()}
            </div>
            <div className="d-records-loopcard-actions">
              <button
                type="button"
                className="d-records-btn d-records-btn-danger"
                onClick={() => void stopLoop(runningLoop)}
                disabled={busy !== null}
                data-lf-records-stop={runningLoop.loopId}
              >
                {busy === `stop:${runningLoop.loopId}` ? tr("正在停止…", "Stopping…") : tr("停止", "Stop")}
              </button>
            </div>
          </section>
        )}
        {loopActionFailure !== null && (
          <div className="d-records-notice" data-lf-records-loop-action-error="true">
            <InlineFailure failure={loopActionFailure} tr={tr} />
          </div>
        )}
        {loopsFailure !== null && (
          <div className="d-records-notice" data-lf-records-loops-error="true">
            <InlineFailure
              failure={loopsFailure}
              tr={tr}
              action={
                <button type="button" className="d-records-btn" onClick={refreshLoops}>
                  {tr("重试", "Retry")}
                </button>
              }
            />
          </div>
        )}

        {/* toolbar */}
        <div className="d-records-toolbar" role="search" aria-label={tr("搜索与筛选操作档案", "Search and filter operation records")}>
          <label className="d-records-search">
            <span className="sr-only">{tr("搜索操作档案", "Search operation records")}</span>
            <input
              type="search"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder={tr("搜索标题、场景、步骤、验证、注意点、标签", "Search title, scenario, steps, verification, notes, tags")}
              aria-label={tr("搜索操作档案", "Search operation records")}
              autoComplete="off"
              data-lf-records-search="true"
            />
          </label>
          <label className="d-records-select">
            <span>{tr("状态", "Status")}</span>
            <select
              value={scope}
              onChange={(event) => {
                setScope(event.target.value as RecordStatusFilter);
                setDetailActionFailure(null);
              }}
              aria-label={tr("按状态筛选", "Filter by status")}
              data-lf-records-status="true"
            >
              <option value="all">{tr("全部", "All")}</option>
              <option value="failed">{tr("上次循环失败", "Last loop failed")}</option>
              <option value="deleted">{tr("已删除（回收站）", "Deleted (recycle bin)")}</option>
            </select>
          </label>
          <div className="d-records-sort" role="group" aria-label={tr("排序", "Sort")}>
            <button
              type="button"
              className={sort === "recent" ? "on" : ""}
              aria-pressed={sort === "recent"}
              onClick={() => setSort("recent")}
              data-lf-records-sort="recent"
            >
              {tr("最近更新", "Recently updated")}
            </button>
            <button
              type="button"
              className={sort === "most_used" ? "on" : ""}
              aria-pressed={sort === "most_used"}
              onClick={() => setSort("most_used")}
              data-lf-records-sort="most-used"
            >
              {tr("最常使用", "Most used")}
            </button>
          </div>
          {(noMatch || filter.status !== "all") && (
            <button type="button" className="d-records-linkbtn" onClick={clearFilters} data-lf-records-clear-filters="true">
              {tr("清除搜索和标签", "Clear search and tags")}
            </button>
          )}
        </div>
        {queryValue !== "" && (
          <p className="d-records-sortnote">
            {tr(
              "搜索时按相关度排序（同分依次看复现证据、使用次数、更新时间）。",
              "While searching, results rank by relevance (ties: repro evidence, use count, recency)."
            )}
          </p>
        )}
        {options.length > 0 && (
          <div className="d-records-tagfilter" role="group" aria-label={tr("按标签筛选（选中标签全部命中）", "Filter by tags (all selected tags must match)")}>
            <span className="d-records-tagfilter-label">
              {tr("标签", "Tags")}
              {tagFilter.length > 0 ? ` · ${tr("全部命中", "all must match")}` : ""}
            </span>
            {options.map((option) => {
              const selected = tagFilter.some((tag) => tag.toLowerCase() === option.tag.toLowerCase());
              return (
                <button
                  key={option.tag}
                  type="button"
                  className={"d-records-tag" + (selected ? " on" : "")}
                  aria-pressed={selected}
                  onClick={() => toggleTag(option.tag)}
                  data-lf-records-tag={option.tag}
                >
                  {option.tag}
                  {option.count > 0 ? <span className="d-records-tag-count"> {option.count}</span> : null}
                </button>
              );
            })}
          </div>
        )}

        <div className="d-records-workspace">
          <section className="d-records-listpane" aria-label={tr("操作档案列表", "Operation record list")} aria-busy={loadState === "loading" || undefined}>
            {scope === "deleted" && (
              <p className="d-records-trash-note" data-lf-records-trash-note="true">
                {tr(
                  "回收站里的档案不占活跃额度；超过 200 条或 8 MiB 时会自动清理最旧的已删除档案。你也可以在这里恢复或永久删除。",
                  "Recycle-bin records do not count against active space; beyond 200 records or 8 MiB the oldest deleted records are cleaned automatically. You can restore or permanently delete them here."
                )}
              </p>
            )}
            {api === null && (
              <div className="d-records-state" data-lf-records-state="unavailable">
                <p className="d-records-muted">
                  {tr(
                    "本机页面尚未就绪，暂时读不到操作档案；等本机服务启动后点「刷新」。",
                    "The local page is not ready yet, so the records cannot be read; once the local service is up, click Refresh."
                  )}
                </p>
              </div>
            )}
            {api !== null && loadState === "loading" && (
              <div className="d-records-state" data-lf-records-state="loading">
                <Skeleton label={tr("正在读取操作档案", "Reading operation records")}>
                  <Skeleton.Row />
                  <Skeleton.Row />
                  <Skeleton.Row />
                </Skeleton>
              </div>
            )}
            {api !== null && loadState === "error" && loadFailure !== null && (
              <div className="d-records-state" data-lf-records-state="error">
                <InlineFailure
                  failure={loadFailure}
                  tr={tr}
                  action={
                    <button type="button" className="d-records-btn" onClick={refreshList} data-lf-records-retry="true">
                      {tr("重试", "Retry")}
                    </button>
                  }
                />
              </div>
            )}
            {api !== null && loadState === "ready" && visible.length === 0 && (
              <div className="d-records-empty" data-lf-records-empty={noMatch ? "filter" : scope} data-lf-records-state="empty">
                {noMatch ? (
                  <>
                    <p>{tr("没有匹配的档案。", "No records match.")}</p>
                    <button type="button" className="d-records-btn" onClick={clearFilters}>
                      {tr("清除搜索和标签", "Clear search and tags")}
                    </button>
                  </>
                ) : scope === "deleted" ? (
                  <p>
                    {tr(
                      "回收站是空的。删除的档案会先到这里；超过 200 条或 8 MiB 时自动清理最旧的已删除档案。",
                      "The recycle bin is empty. Deleted records arrive here first; beyond 200 records or 8 MiB the oldest deleted ones are cleaned automatically."
                    )}
                  </p>
                ) : scope === "failed" ? (
                  <>
                    <p>{tr("没有上次循环失败的档案。", "No records whose last loop failed.")}</p>
                    <button type="button" className="d-records-btn" onClick={() => setScope("all")}>
                      {tr("查看全部档案", "Show all records")}
                    </button>
                  </>
                ) : (
                  <>
                    <p>
                      {tr(
                        "还没有操作档案。AI 完成任务时会自动保存一条；你也可以点「新建」。",
                        "No operation records yet. The AI saves one when it finishes a repeatable task; you can also click New."
                      )}
                    </p>
                    <button type="button" className="d-records-btn d-records-btn-primary" onClick={openCreate} data-lf-records-empty-new="true">
                      + {tr("新建", "New")}
                    </button>
                  </>
                )}
              </div>
            )}
            {api !== null && loadState === "ready" && visible.length > 0 && (
              <>
                <p className="d-records-count">
                  {tr(`显示 ${visible.length} 条`, `${visible.length} shown`)}
                  {refreshing ? ` · ${tr("正在刷新…", "refreshing…")}` : ""}
                </p>
                <ul className="d-records-list" aria-label={tr("操作档案", "Operation records")}>
                  {visible.map((summary) => {
                    const selected = selectedId === summary.id;
                    const loopText = summaryLoopLabel(summary, mergedLoops, tr);
                    const tone = lastLoopTone(summary.lastLoopState);
                    return (
                      <li key={summary.id}>
                        <button
                          type="button"
                          className={"d-records-row" + (selected ? " on" : "")}
                          aria-current={selected ? "true" : undefined}
                          onClick={() => {
                            setDetailActionFailure(null);
                            select(summary.id);
                          }}
                          data-lf-records-row={summary.id}
                        >
                          <span className="d-records-row-top">
                            <span className="d-records-row-title">{summary.title}</span>
                            <span className={`d-records-badge d-records-badge-${tone}`}>{loopText}</span>
                          </span>
                          <span className="d-records-row-scenario">
                            {summary.scenarioPreview !== "" ? summary.scenarioPreview : tr("（没有场景摘要）", "(no scenario preview)")}
                          </span>
                          {summary.tags.length > 0 && (
                            <span className="d-records-row-tags">
                              {summary.tags.map((tag) => (
                                <span key={tag} className="d-records-tag d-records-tag-static">
                                  {tag}
                                </span>
                              ))}
                            </span>
                          )}
                          <span className="d-records-row-meta">
                            {tr(`使用 ${summary.useCount} 次`, `used ${summary.useCount}×`)}
                            {" · "}
                            {formatRelative(summary.updatedAtMs, now, tr, locale)}
                            {summary.hasRepro ? ` · ${tr("有复现动作", "has repro")}` : ""}
                            {summary.deleted ? ` · ${tr("已删除", "deleted")}` : ""}
                            {summary.redacted ? ` · ${tr("已脱敏", "redacted")}` : ""}
                          </span>
                        </button>
                      </li>
                    );
                  })}
                </ul>
              </>
            )}
          </section>

          <article
            className="d-records-detailpane"
            aria-label={tr("档案详情", "Record details")}
            data-lf-records-detail={detail?.id ?? selectedId ?? ""}
            aria-busy={detailLoadingStale || undefined}
          >
            {selectedId === null ? (
              <div className="d-records-placeholder" data-lf-records-detail-empty="true">
                <p>
                  {tr(
                    "从左侧选择一条档案，查看完整步骤、来源与循环记录。",
                    "Select a record on the left to see its steps, provenance and loop history."
                  )}
                </p>
              </div>
            ) : detailShowFailure && detailFailure !== null ? (
              <div data-lf-records-detail-error="true">
                <InlineFailure
                  failure={detailFailure}
                  tr={tr}
                  action={
                    <div className="d-records-form-actions">
                      <button type="button" className="d-records-btn" onClick={refreshDetail}>
                        {tr("重试", "Retry")}
                      </button>
                      <button type="button" className="d-records-btn" onClick={() => select(null)}>
                        {tr("回到列表", "Back to the list")}
                      </button>
                    </div>
                  }
                />
              </div>
            ) : detailBusy || (detail === null && detailPhase !== "idle") ? (
              <div data-lf-records-detail-state="loading">
                <Skeleton label={tr("正在读取档案详情", "Reading the record")}>
                  <Skeleton.Text lines={3} />
                  <Skeleton.Block height={72} />
                  <Skeleton.Text lines={4} />
                </Skeleton>
              </div>
            ) : detail === null ? (
              <div className="d-records-placeholder">
                <p>{tr("这条档案暂时没有载入。", "This record is not loaded yet.")}</p>
              </div>
            ) : (
              <div className="d-records-detail" data-lf-records-detail-body="true">
                <header className="d-records-detail-head">
                  <h2 className="d-records-detail-title">{detail.title}</h2>
                  <p className="d-records-detail-badges">
                    <span className={`d-records-badge d-records-badge-${detail.deleted ? "warn" : "neutral"}`}>
                      {detail.deleted ? tr("已删除（回收站）", "Deleted (recycle bin)") : sourceLabel(detail.source, tr)}
                    </span>
                    {detail.redacted && <span className="d-records-badge d-records-badge-warn">{tr("已脱敏", "Redacted")}</span>}
                    {detail.repro !== null && <span className="d-records-badge d-records-badge-neutral">{tr("可复现", "Has repro")}</span>}
                    <span className="d-records-rev">
                      {tr("revision", "revision")} {detail.revision}
                    </span>
                  </p>
                </header>

                {detailActionFailure !== null && (
                  <div data-lf-records-detail-action-error="true">
                    <InlineFailure failure={detailActionFailure} tr={tr} />
                  </div>
                )}

                <p className="d-records-detail-loop" data-lf-records-last-loop="true">
                  {tr("上次循环：", "Last loop: ")}
                  {lastLoopDetailLabel(detail.lastLoop, selectedSummary?.lastLoopState ?? null, tr)}
                  {detail.lastLoop?.atMs && detail.lastLoop.atMs !== null ? ` · ${formatStamp(detail.lastLoop.atMs, locale)}` : ""}
                  {detail.lastLoop?.failedIteration && detail.lastLoop.failedIteration !== null
                    ? ` · ${tr(`第 ${detail.lastLoop.failedIteration} 次失败`, `iteration ${detail.lastLoop.failedIteration} failed`)}`
                    : ""}
                  {detail.activeLoop !== null && (
                    <>
                      {" · "}
                      <span className="d-records-active-loop">
                        {tr("循环运行中", "A loop is running")}
                        {detail.activeLoop.iteration !== null ? tr(`：第 ${detail.activeLoop.iteration} 次`, `: iteration ${detail.activeLoop.iteration}`) : ""}
                      </span>
                    </>
                  )}
                </p>

                {isRedactedNotice(detail, tr) !== null && (
                  <div className="d-records-notice">
                    <Notice tone="warn">{isRedactedNotice(detail, tr)}</Notice>
                  </div>
                )}

                <section className="d-records-section">
                  <h3>{tr("场景", "Scenario")}</h3>
                  <p className="d-records-prose">{detail.scenario}</p>
                </section>

                <section className="d-records-section">
                  <h3>{tr("步骤", "Steps")}</h3>
                  <ol className="d-records-steps">
                    {detail.steps.map((step, index) => (
                      <li key={index}>{step}</li>
                    ))}
                  </ol>
                </section>

                {detail.verification !== "" && (
                  <section className="d-records-section">
                    <h3>{tr("验证", "Verification")}</h3>
                    <p className="d-records-prose">{detail.verification}</p>
                  </section>
                )}

                {detail.notes !== "" && (
                  <section className="d-records-section">
                    <h3>{tr("注意", "Notes")}</h3>
                    <p className="d-records-prose">{detail.notes}</p>
                  </section>
                )}

                {detail.tags.length > 0 && (
                  <section className="d-records-section">
                    <h3>{tr("标签", "Tags")}</h3>
                    <p className="d-records-taglist">
                      {detail.tags.map((tag) => (
                        <span key={tag} className="d-records-tag d-records-tag-static">
                          {tag}
                        </span>
                      ))}
                    </p>
                  </section>
                )}

                <section className="d-records-section" data-lf-records-provenance="true">
                  <h3>{tr("来源", "Provenance")}</h3>
                  <dl className="d-records-source">
                    <div>
                      <dt>{tr("作者", "Author")}</dt>
                      <dd>
                        {actorLabel(detail.author, tr)}
                        {" · "}
                        {sourceLabel(detail.source, tr)}
                      </dd>
                    </div>
                    <div>
                      <dt>{tr("最后修改", "Last changed")}</dt>
                      <dd>
                        {actorLabel(detail.updatedBy, tr)}
                        {" · "}
                        {formatStamp(detail.updatedAtMs, locale)}
                      </dd>
                    </div>
                    <div>
                      <dt>{tr("机器", "Machine")}</dt>
                      <dd>
                        <code>{detail.machineId ?? "—"}</code>
                      </dd>
                    </div>
                    <div>
                      <dt>{tr("来源任务", "Task")}</dt>
                      <dd>{detail.taskId !== null ? <code>{detail.taskId}</code> : "—"}</dd>
                    </div>
                    <div>
                      <dt>{tr("运行引用", "Runs")}</dt>
                      <dd>
                        {detail.runIds.length > 0 ? (
                          detail.runIds.map((runId, index) => (
                            <span key={runId}>
                              {index > 0 ? ", " : ""}
                              <code>{runId}</code>
                            </span>
                          ))
                        ) : (
                          "—"
                        )}
                      </dd>
                    </div>
                    {detail.client !== null && (
                      <div>
                        <dt>{tr("客户端", "Client")}</dt>
                        <dd>
                          {detail.client.name}
                          {detail.client.version !== null ? ` ${detail.client.version}` : ""}
                        </dd>
                      </div>
                    )}
                    <div>
                      <dt>{tr("使用次数", "Uses")}</dt>
                      <dd>
                        {tr(`${detail.useCount} 次`, `${detail.useCount}×`)}
                        {detail.lastUsedAtMs !== null
                          ? ` · ${tr("最后使用", "last used")} ${formatStamp(detail.lastUsedAtMs, locale)}`
                          : ` · ${tr("还没有被 AI 读取过", "not read by an AI yet")}`}
                      </dd>
                    </div>
                    <div>
                      <dt>{tr("创建时间", "Created")}</dt>
                      <dd>{formatStamp(detail.createdAtMs, locale)}</dd>
                    </div>
                  </dl>
                </section>

                <section className="d-records-section" data-lf-records-repro="true">
                  <h3>{tr("复现动作（repro）", "Repro actions (repro)")}</h3>
                  {detail.repro !== null ? (
                    <>
                      <p className="d-records-repro-root">
                        {tr("工作目录：", "Workspace root: ")}
                        <code>{detail.repro.workspaceRoot}</code>
                      </p>
                      <ol className="d-records-repro-actions">
                        {detail.repro.actions.map((action, index) => (
                          <li key={index} className="d-records-repro-action">
                            <div className="d-records-repro-action-head">
                              <code className="d-records-repro-tool">{action.tool}</code>
                              <span className="d-records-muted">
                                {tr("通过条件：", "Passes when: ")}
                                {expectText(action.expect, tr)}
                              </span>
                            </div>
                            <pre className="d-records-repro-args">
                              <code>{JSON.stringify(action.arguments)}</code>
                            </pre>
                          </li>
                        ))}
                      </ol>
                      <p className="d-records-hint">
                        {tr(
                          "带动作清单的档案可由 AI 通过 loops.start 反复运行；页面只展示清单并允许停止运行中的循环，不在这里发起循环。",
                          "Records with an action list can be run repeatedly by an AI through loops.start; this page shows the list and can stop a running loop, it does not start loops."
                        )}
                      </p>
                    </>
                  ) : (
                    <p className="d-records-muted">
                      {tr(
                        "这条档案没有 repro.actions：循环只能运行带动作清单的档案。",
                        "This record has no repro.actions; loops can only run records with an action list."
                      )}
                    </p>
                  )}
                </section>

                <section className="d-records-section" data-lf-records-loop-history="true">
                  <h3>{tr("循环历史（最近 50 次）", "Loop history (newest 50)")}</h3>
                  {history.length === 0 ? (
                    <p className="d-records-muted">
                      {tr(
                        "还没有循环记录；AI 用 loops.start 运行这份 repro 后，结果会出现在这里。",
                        "No loops yet; results appear here after the AI runs this repro with loops.start."
                      )}
                    </p>
                  ) : (
                    <ul className="d-records-loops">
                      {history.map((loop) => {
                        const failedIteration = loopFailedIteration(loop);
                        const failedActions = loopFailedActions(loop);
                        const preview = loopFailurePreview(loop) ?? loop.lastError;
                        const elapsed =
                          loop.startedAtMs !== null && loop.endedAtMs !== null ? loop.endedAtMs - loop.startedAtMs : null;
                        return (
                          <li key={loop.loopId} className="d-records-loop" data-lf-records-loop-row={loop.loopId} data-lf-records-loop-state={loop.state}>
                            <div className="d-records-loop-head">
                              <span className={`d-records-badge d-records-badge-${loopTone(loop.state)}`}>{loopStateLabel(loop.state, tr)}</span>
                              <code className="d-records-loop-id">{loop.loopId}</code>
                              <span className="d-records-muted">{loopIterationText(loop, tr)}</span>
                              {loop.failures !== null && loop.failures > 0 && (
                                <span className="d-records-muted">{tr(`失败 ${loop.failures} 次`, `${loop.failures} failed`)}</span>
                              )}
                              {elapsed !== null && <span className="d-records-muted">{tr("耗时 ", "took ")}{formatDuration(elapsed)}</span>}
                              {loop.startedAtMs !== null && (
                                <span className="d-records-muted">{formatStamp(loop.startedAtMs, locale)}</span>
                              )}
                            </div>
                            <p className="d-records-loop-meta">
                              {loop.failedIteration !== null && (
                                <span>{tr(`失败发生在第 ${loop.failedIteration} 次`, `failed at iteration ${loop.failedIteration}`)}</span>
                              )}
                              {loop.stopReason !== null && (
                                <span>
                                  {tr("停止原因：", "stop reason: ")}
                                  {loop.stopReason}
                                </span>
                              )}
                              {loop.recordRevision !== null && (
                                <span>{tr(`动作来自 revision ${loop.recordRevision}`, `actions from revision ${loop.recordRevision}`)}</span>
                              )}
                              {loop.taskId !== null && (
                                <span>
                                  {tr("发起任务：", "task: ")}
                                  <code>{loop.taskId}</code>
                                </span>
                              )}
                              {loop.startedBy !== null && (
                                <span>
                                  {tr("发起者：", "started by: ")}
                                  {loop.startedBy}
                                </span>
                              )}
                            </p>
                            {failedIteration !== null && (failedActions.length > 0 || preview !== null) && (
                              <div className="d-records-loop-failure" data-lf-records-loop-failure="true">
                                {failedActions.length > 0 && (
                                  <ul className="d-records-failed-actions">
                                    {failedActions.map((action, index) => (
                                      <li key={`${loop.loopId}-${index}`}>
                                        <code>{action.tool}</code>
                                        {" · "}
                                        {action.outcome ?? tr("失败", "failed")}
                                        {action.exitCode !== null ? ` · exit ${action.exitCode}` : ""}
                                        {action.runId !== null ? ` · run ${action.runId}` : ""}
                                        {action.error !== null ? ` · ${action.error}` : ""}
                                      </li>
                                    ))}
                                  </ul>
                                )}
                                {preview !== null && (
                                  <pre className="d-records-failure-preview" data-lf-records-failure-preview="true">
                                    {preview}
                                  </pre>
                                )}
                              </div>
                            )}
                            {failedIteration === null && loop.lastError !== null && (
                              <pre className="d-records-failure-preview" data-lf-records-failure-preview="true">
                                {loop.lastError}
                              </pre>
                            )}
                          </li>
                        );
                      })}
                    </ul>
                  )}
                </section>

                <div className="d-records-detail-actions" data-lf-records-actions="true">
                  {detail.deleted ? (
                    <>
                      <button
                        type="button"
                        className="d-records-btn d-records-btn-primary"
                        onClick={() => void restoreRecord(detail)}
                        disabled={busy !== null || dialogBusy}
                        data-lf-records-restore="true"
                      >
                        {busy === `restore:${detail.id}` ? tr("正在恢复…", "Restoring…") : tr("恢复", "Restore")}
                      </button>
                      <button
                        type="button"
                        className="d-records-btn d-records-btn-danger"
                        onClick={() => {
                          setPurgeFailure(null);
                          setPurgeTarget(detail);
                        }}
                        disabled={busy !== null || dialogBusy}
                        data-lf-records-purge="true"
                      >
                        {tr("永久删除", "Delete permanently")}
                      </button>
                    </>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="d-records-btn d-records-btn-primary"
                        onClick={() => openEdit(detail)}
                        disabled={detailPhase === "loading" || busy !== null || dialogBusy}
                        data-lf-records-edit="true"
                      >
                        {tr("编辑", "Edit")}
                      </button>
                      <button
                        type="button"
                        className="d-records-btn"
                        onClick={() => void copyMarkdown(detail)}
                        disabled={busy !== null || dialogBusy}
                        data-lf-records-copy="true"
                      >
                        {tr("复制 Markdown", "Copy Markdown")}
                      </button>
                      <button
                        type="button"
                        className="d-records-btn d-records-btn-danger"
                        onClick={() => {
                          setDeleteFailure(null);
                          setDeleteTarget(detail);
                        }}
                        disabled={busy !== null || dialogBusy}
                        data-lf-records-delete="true"
                      >
                        {tr("删除", "Delete")}
                      </button>
                    </>
                  )}
                </div>
              </div>
            )}
          </article>
        </div>
      </div>

      {formModal !== null && api !== null && (
        <RecordFormModal
          api={api}
          mode={formModal.mode}
          record={formModal.record}
          tr={tr}
          onClose={closeForm}
          onSaved={onFormSaved}
        />
      )}

      {deleteTarget !== null && (
        <ConfirmDialog
          title={tr("移到回收站？", "Move to the recycle bin?")}
          confirmLabel={tr("移到回收站", "Move to recycle bin")}
          busyLabel={tr("正在移动…", "Moving…")}
          busy={dialogBusy}
          failure={deleteFailure}
          failureAction={
            deleteFailure !== null ? (
              <button
                type="button"
                className="d-records-btn"
                onClick={() => {
                  setDeleteTarget(null);
                  setDeleteFailure(null);
                  refreshAll();
                }}
                disabled={dialogBusy}
              >
                {tr("刷新最新状态", "Refresh the latest state")}
              </button>
            ) : undefined
          }
          onConfirm={() => void confirmDelete()}
          onClose={closeDelete}
          tr={tr}
        >
          <p>
            {tr("把「", "Move “")}
            <strong>{deleteTarget.title}</strong>
            {tr(
              "」移到回收站？档案不会立即消失：它进入回收站后不再占活跃额度，可在「已删除（回收站）」里恢复。",
              "” to the recycle bin? It is not gone immediately: in the recycle bin it no longer counts against active space and can be restored under “Deleted (recycle bin)”."
            )}
          </p>
          <p className="d-records-muted">
            {tr(
              "回收站超过 200 条或 8 MiB 时会自动清理最旧的已删除档案；永久删除只在回收站里进行。",
              "Beyond 200 records or 8 MiB the recycle bin auto-cleans the oldest deleted records; permanent deletion only happens from the recycle bin."
            )}
          </p>
        </ConfirmDialog>
      )}

      {purgeTarget !== null && (
        <ConfirmDialog
          title={tr("永久删除这条档案？", "Delete this record permanently?")}
          confirmLabel={tr("永久删除", "Delete permanently")}
          busyLabel={tr("正在删除…", "Deleting…")}
          busy={dialogBusy}
          danger
          failure={purgeFailure}
          failureAction={
            purgeFailure !== null ? (
              <button
                type="button"
                className="d-records-btn"
                onClick={() => {
                  setPurgeTarget(null);
                  setPurgeFailure(null);
                  refreshAll();
                }}
                disabled={dialogBusy}
              >
                {tr("刷新最新状态", "Refresh the latest state")}
              </button>
            ) : undefined
          }
          onConfirm={() => void confirmPurge()}
          onClose={closePurge}
          tr={tr}
        >
          <p>
            {tr("永久删除「", "Permanently delete “")}
            <strong>{purgeTarget.title}</strong>
            {tr("」？删除后无法恢复，也不会再出现在任何列表里。", "”? This cannot be undone and the record will appear in no list again.")}
          </p>
          <p className="d-records-muted">
            {tr(
              "只影响这条回收站档案；其他档案、任务记录与运行记录不受影响。",
              "Only this recycle-bin record is affected; other records, tasks and runs stay as they are."
            )}
          </p>
        </ConfirmDialog>
      )}
    </main>
  );
}
