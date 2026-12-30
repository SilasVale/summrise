/**
 * Pure workbench pieces for operation records: the shared field editor (used by the records page
 * and the optional save form), related-record chips for a task thread, and the optional
 * "save as operation record" form. Nothing here calls a tool; the parent owns the commit and can
 * mount these inside DHome later without changing the task thread's read-only rules.
 */
import { useState, type FormEvent, type ReactNode } from "react";
import { ErrorLine } from "../ui/ErrorLine";
import {
  emptyRecordForm,
  FORM_FIELD_TO_ERROR,
  lastLoopStateLabel,
  parseTagInput,
  RECORDS_LIMITS,
  relatedGroupLabel,
  validateRecordForm,
  type RecordFieldKey,
  type RecordFields,
  type RecordFormErrors,
  type RecordFormValues,
  type RelatedRecordChip,
  type Tr
} from "./dRecordsModel";

export type RecordFieldsEditorProps = {
  values: RecordFormValues;
  errors: RecordFormErrors;
  onChange: (field: keyof RecordFormValues, value: string) => void;
  disabled?: boolean;
  /** Prefix for input ids so two editors on one page never collide. */
  idPrefix: string;
  tr: Tr;
};

/** The six content fields plus the optional repro block: labels, live counts and field errors. */
export function RecordFieldsEditor({ values, errors, onChange, disabled = false, idPrefix, tr }: RecordFieldsEditorProps) {
  const id = (name: string) => `${idPrefix}-${name}`;
  const errorId = (name: string) => `${id(name)}-error`;
  const invalid = (key: RecordFieldKey) => (errors[key] ? { "aria-invalid": true as const, "aria-describedby": errorId(key) } : {});
  const errorLine = (key: RecordFieldKey) =>
    errors[key] ? (
      <p className="d-records-field-error" id={errorId(key)} data-lf-records-field-error={key}>
        {errors[key]}
      </p>
    ) : null;

  const stepCount = values.stepsText.split(/\r?\n/).filter((line) => line.trim() !== "").length;
  const tagCount = parseTagInput(values.tagsText).length;
  const field = (key: keyof RecordFormValues) => (event: { target: { value: string } }) => onChange(key, event.target.value);

  return (
    <div className="d-records-fields">
      <div className="d-records-field">
        <div className="d-records-field-head">
          <label htmlFor={id("title")}>{tr("标题", "Title")}</label>
          <span className="d-records-count" aria-hidden="true">
            {values.title.length} / {RECORDS_LIMITS.titleChars}
          </span>
        </div>
        <input
          id={id("title")}
          type="text"
          value={values.title}
          onChange={field("title")}
          disabled={disabled}
          maxLength={RECORDS_LIMITS.titleChars + 40}
          autoComplete="off"
          aria-required="true"
          {...invalid("title")}
        />
        {errorLine("title")}
      </div>

      <div className="d-records-field">
        <div className="d-records-field-head">
          <label htmlFor={id("scenario")}>{tr("场景", "Scenario")}</label>
          <span className="d-records-count" aria-hidden="true">
            {values.scenario.length} / {RECORDS_LIMITS.scenarioChars}
          </span>
        </div>
        <textarea
          id={id("scenario")}
          value={values.scenario}
          onChange={field("scenario")}
          disabled={disabled}
          rows={2}
          aria-required="true"
          aria-describedby={errors.scenario ? errorId("scenario") : `${id("scenario")}-hint`}
          {...invalid("scenario")}
        />
        <p className="d-records-hint" id={`${id("scenario")}-hint`}>
          {tr("什么时候用、症状或触发条件。", "When to use it: the symptom, trigger or goal.")}
        </p>
        {errorLine("scenario")}
      </div>

      <div className="d-records-field">
        <div className="d-records-field-head">
          <label htmlFor={id("steps")}>{tr("步骤（每行一条）", "Steps (one per line)")}</label>
          <span className="d-records-count" aria-hidden="true">
            {stepCount} / {RECORDS_LIMITS.stepsMax} · {tr("最多", "up to")} {RECORDS_LIMITS.stepChars} {tr("字符/条", "chars each")}
          </span>
        </div>
        <textarea
          id={id("steps")}
          value={values.stepsText}
          onChange={field("stepsText")}
          disabled={disabled}
          rows={6}
          aria-required="true"
          {...invalid("steps")}
        />
        {errorLine("steps")}
      </div>

      <div className="d-records-field">
        <div className="d-records-field-head">
          <label htmlFor={id("verification")}>{tr("验证（可选）", "Verification (optional)")}</label>
          <span className="d-records-count" aria-hidden="true">
            {values.verification.length} / {RECORDS_LIMITS.verificationChars}
          </span>
        </div>
        <textarea
          id={id("verification")}
          value={values.verification}
          onChange={field("verification")}
          disabled={disabled}
          rows={2}
          aria-describedby={errors.verification ? errorId("verification") : `${id("verification")}-hint`}
          {...invalid("verification")}
        />
        <p className="d-records-hint" id={`${id("verification")}-hint`}>
          {tr("怎么确认成功（写给人/AI 读）；机器判定写在 repro 的 expect 里。", "How to confirm success for a person or AI; machine checks belong in repro.expect.")}
        </p>
        {errorLine("verification")}
      </div>

      <div className="d-records-field">
        <div className="d-records-field-head">
          <label htmlFor={id("notes")}>{tr("注意（可选）", "Notes (optional)")}</label>
          <span className="d-records-count" aria-hidden="true">
            {values.notes.length} / {RECORDS_LIMITS.notesChars}
          </span>
        </div>
        <textarea id={id("notes")} value={values.notes} onChange={field("notes")} disabled={disabled} rows={2} {...invalid("notes")} />
        {errorLine("notes")}
      </div>

      <div className="d-records-field">
        <div className="d-records-field-head">
          <label htmlFor={id("tags")}>{tr("标签（逗号分隔，可选）", "Tags (comma separated, optional)")}</label>
          <span className="d-records-count" aria-hidden="true">
            {tagCount} / {RECORDS_LIMITS.tagsMax}
          </span>
        </div>
        <input
          id={id("tags")}
          type="text"
          value={values.tagsText}
          onChange={field("tagsText")}
          disabled={disabled}
          autoComplete="off"
          aria-describedby={errors.tags ? errorId("tags") : `${id("tags")}-hint`}
          {...invalid("tags")}
        />
        <p className="d-records-hint" id={`${id("tags")}-hint`}>
          {tr("检索用；不区分大小写，最多 16 个、每个 64 字符。", "For retrieval; case-insensitive, up to 16 tags of 64 characters.")}
        </p>
        {errorLine("tags")}
      </div>

      <fieldset className="d-records-repro-edit">
        <legend>{tr("复现动作（repro，可选）", "Repro actions (repro, optional)")}</legend>
        <p className="d-records-hint">
          {tr(
            "带 repro.actions 的档案可以由 AI 通过循环反复运行；页面只编辑和展示动作，不在这里发起循环。",
            "A record with repro.actions can be run repeatedly by an AI loop; this page only edits and shows the actions, it does not start loops here."
          )}
        </p>
        <div className="d-records-field">
          <label htmlFor={id("repro-root")}>{tr("工作目录（workspace_root）", "Workspace root")}</label>
          <input
            id={id("repro-root")}
            type="text"
            value={values.reproWorkspaceRoot}
            onChange={field("reproWorkspaceRoot")}
            disabled={disabled}
            autoComplete="off"
            spellCheck={false}
            placeholder="C:\\work\\project"
            {...invalid("repro")}
          />
        </div>
        <div className="d-records-field">
          <div className="d-records-field-head">
            <label htmlFor={id("repro-actions")}>{tr("动作数组（JSON，1–20 个）", "Actions array (JSON, 1–20)")}</label>
          </div>
          <textarea
            id={id("repro-actions")}
            className="d-records-json"
            value={values.reproActionsText}
            onChange={field("reproActionsText")}
            disabled={disabled}
            rows={6}
            spellCheck={false}
            placeholder={'[\n  { "tool": "runs.exec", "arguments": { "command": "npm test" }, "expect": { "exit_code": 0 } }\n]'}
            {...invalid("repro")}
          />
          <p className="d-records-hint" id={`${id("repro")}-hint`}>
            {tr(
              "动作里的路径与工作目录都必须在 workspace_root 内；不需要复现就同时留空。",
              "Every action path and working directory must stay inside the workspace root; leave both blank to remove the repro."
            )}
          </p>
          {errorLine("repro")}
        </div>
      </fieldset>
    </div>
  );
}

export type RelatedRecordsChipsProps = {
  records: readonly RelatedRecordChip[];
  onOpen: (id: string) => void;
  tr: Tr;
  /** Overrides the default "操作档案 N 条" group label. */
  label?: string;
};

/** Related record chips for a task thread: click opens the record, the evidence stays visible. */
export function RelatedRecordsChips({ records, onOpen, tr, label }: RelatedRecordsChipsProps) {
  if (records.length === 0) return null;
  return (
    <div className="d-records-related" data-lf-related-records="true">
      <span className="d-records-related-label">{label ?? relatedGroupLabel(records.length, tr)}</span>
      <div className="d-records-related-list">
        {records.map((chip) => (
          <button
            key={chip.id}
            type="button"
            className="d-records-related-chip"
            onClick={() => onOpen(chip.id)}
            data-lf-related-record={chip.id}
            aria-label={`${tr("打开操作档案：", "Open operation record: ")}${chip.title}`}
          >
            <span className="d-records-related-title">{chip.title}</span>
            <span className="d-records-related-meta">
              {chip.lastLoopState === null ? tr("未复现", "Not reproduced") : lastLoopStateLabel(chip.lastLoopState, tr)}
              {" · "}
              {tr(`使用 ${chip.useCount} 次`, `used ${chip.useCount}×`)}
            </span>
          </button>
        ))}
      </div>
    </div>
  );
}

export type SaveAsRecordFormProps = {
  /** Prefill: task title/plan steps (converted with the same key names as RecordFormValues). */
  prefill?: Partial<RecordFormValues>;
  heading?: string;
  submitLabel?: string;
  busy?: boolean;
  /** A parent-rendered error line (already "cause + next step") shown above the fields. */
  error?: ReactNode;
  onCreate: (fields: RecordFields) => void | Promise<void>;
  onCancel?: () => void;
  tr: Tr;
};

/**
 * Optional workbench fallback: save a task's repeatable procedure as an operation record. It is
 * not required for the flywheel (the AI saves records itself) and it never touches the task.
 */
export function SaveAsRecordForm({ prefill, heading, submitLabel, busy = false, error, onCreate, onCancel, tr }: SaveAsRecordFormProps) {
  const [values, setValues] = useState<RecordFormValues>(() => ({ ...emptyRecordForm(), ...prefill }));
  const [errors, setErrors] = useState<RecordFormErrors>({});

  const onChange = (key: keyof RecordFormValues, value: string) => {
    setValues((previous) => ({ ...previous, [key]: value }));
    setErrors((previous) => {
      const errorKey = FORM_FIELD_TO_ERROR[key];
      if (previous[errorKey] === undefined && previous.form === undefined) return previous;
      const next = { ...previous };
      delete next[errorKey];
      delete next.form;
      return next;
    });
  };

  const submit = (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    if (busy) return;
    const result = validateRecordForm(values, tr);
    if (!result.ok || result.fields === null) {
      setErrors(result.errors);
      const first = (Object.keys(result.errors) as RecordFieldKey[]).find((key) => key !== "form");
      if (first !== undefined) document.getElementById(`d-records-preset-${first === "repro" ? "repro-root" : first}`)?.focus();
      return;
    }
    setErrors({});
    void onCreate(result.fields);
  };

  return (
    <form className="d-records-preset" onSubmit={submit} data-lf-record-preset="true">
      <h3>{heading ?? tr("保存为操作档案", "Save as operation record")}</h3>
      <p className="d-records-hint">
        {tr(
          "可选兜底：AI 通常会自动保存档案；这里补写一条不会改变任务状态。",
          "Optional fallback: the AI normally saves its own record; adding one here does not change the task."
        )}
      </p>
      {error}
      {errors.form ? <ErrorLine>{errors.form}</ErrorLine> : null}
      <RecordFieldsEditor values={values} errors={errors} onChange={onChange} disabled={busy} idPrefix="d-records-preset" tr={tr} />
      <div className="d-records-form-actions">
        {onCancel ? (
          <button type="button" className="d-records-btn" onClick={onCancel} disabled={busy}>
            {tr("取消", "Cancel")}
          </button>
        ) : null}
        <button type="submit" className="d-records-btn d-records-btn-primary" disabled={busy} data-lf-record-preset-submit="true">
          {busy ? tr("保存中…", "Saving…") : (submitLabel ?? tr("保存为操作档案", "Save as operation record"))}
        </button>
      </div>
    </form>
  );
}
