/**
 * Pure workbench pieces for operation records: related-record chips for a task thread. Nothing
 * here calls a tool; the parent owns opening a record, and the task thread stays read-only.
 * Operation records are saved and updated only by the AI through MCP, so there is no client-side
 * field editor or "save as record" form.
 */
import { lastLoopStateLabel, relatedGroupLabel, type RelatedRecordChip, type Tr } from "./dRecordsModel";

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
